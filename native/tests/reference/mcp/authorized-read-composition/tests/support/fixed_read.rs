//! Internal developer seam for one known fixture read. This module cannot
//! accept a network/client command, open a root or run an arbitrary tool.
use comgu_approved_read_text::BoundTextRoot;
use comgu_core_mcp_admission::Surface;
use serde_json::json;
use std::{fmt, sync::Arc};

pub(super) const FIXED_PATH: &str = "/fixture/owned.txt";
pub(super) const FIRST_LINE: u32 = 2;
pub(super) const LAST_LINE: u32 = 3;
pub(super) const MAX_BYTES: u32 = 1024;
const TOTAL_FRAME_LIMIT: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Binding {
    pub(super) connection: u64,
    pub(super) lane: Surface,
    pub(super) generation: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Format {
    Legacy,
    Modern,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Denial {
    NotAvailable,
}

/// Implemented only by the trusted synthetic owner. The seam does not read
/// settings or infer live grants from route matching or cached discovery.
/// The owner linearizes recheck and the single bounded memory publication.
pub(super) trait Authority {
    fn grant(&self, binding: Binding, route: &[u8]) -> Option<Arc<BoundTextRoot>>;
    fn note_read_attempt(&self);
    fn commit_current(
        &self,
        binding: Binding,
        route: &[u8],
        granted: &Arc<BoundTextRoot>,
        put: impl FnOnce(),
    ) -> Result<(), Denial>;
}

// No Debug for raw frame bytes.
pub(super) struct Frame {
    pub(super) media: &'static str,
    pub(super) bytes: Vec<u8>,
}

pub(super) struct Slot {
    destination: Binding,
    frame: Option<Frame>,
    used: bool,
}

impl Slot {
    pub(super) fn for_binding(destination: Binding) -> Self {
        Self {
            destination,
            frame: None,
            used: false,
        }
    }
    pub(super) fn take(&mut self) -> Option<Frame> {
        self.frame.take()
    }
}

pub(super) struct Prepared<'a, A> {
    owner: &'a A,
    presented_route: &'a [u8],
    binding: Binding,
    root: Arc<BoundTextRoot>,
    frame: Frame,
}

impl<A> fmt::Debug for Prepared<'_, A> {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.write_str("Prepared([redacted])")
    }
}

impl<A: Authority> Prepared<'_, A> {
    pub(super) fn publish(self, slot: &mut Slot) -> Result<(), Denial> {
        if slot.used || slot.destination != self.binding {
            return Err(Denial::NotAvailable);
        }
        // Same exact owner reference borrowed from admission. The sole
        // callback only assigns to an in-memory one-shot slot, never I/O.
        self.owner
            .commit_current(self.binding, self.presented_route, &self.root, || {
                slot.frame = Some(self.frame);
                slot.used = true;
            })
    }
}

pub(super) fn begin_fixed_read<'a, A: Authority>(
    owner: &'a A,
    presented_route: &'a [u8],
    binding: Binding,
    format: Format,
) -> Result<Prepared<'a, A>, Denial> {
    begin_fixed_read_with_id(owner, presented_route, binding, format, "fixed-owned-read")
}

pub(super) fn begin_fixed_read_with_id<'a, A: Authority>(
    owner: &'a A,
    presented_route: &'a [u8],
    binding: Binding,
    format: Format,
    id: &str,
) -> Result<Prepared<'a, A>, Denial> {
    if binding.lane != Surface::Core {
        return Err(Denial::NotAvailable);
    }
    let root = owner
        .grant(binding, presented_route)
        .ok_or(Denial::NotAvailable)?;
    owner.note_read_attempt();
    let read = root
        .read_range(
            FIXED_PATH,
            Some(FIRST_LINE as usize),
            Some(LAST_LINE as usize),
            Some(MAX_BYTES as usize),
        )
        .map_err(|_| Denial::NotAvailable)?;
    let section = read.section;
    if section.last_line < section.first_line {
        return Err(Denial::NotAvailable);
    }
    // v4 timestamps/size labels are outside this safe projection; not copied
    // from a capture or approximated without actual evidence.
    let mut text = format!(
        "--- {} — lines {}-{} of {} ---\n{}",
        section.virtual_path,
        section.first_line,
        section.last_line,
        section.total_lines,
        section.numbered_text
    );
    if read.has_more {
        text.push_str(&format!(
            "\n(more lines follow — continue from line {})",
            section.last_line + 1
        ));
    }
    let mut result = json!({"content":[{"type":"text","text":text}]});
    if format == Format::Modern {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({"io.modelcontextprotocol/serverInfo":
            {"name":"comgu-native-fixed-read-fixture","version":"0.0.0"}});
    }
    let wire = json!({"jsonrpc":"2.0","id":id,"result":result});
    let payload = serde_json::to_string(&wire).map_err(|_| Denial::NotAvailable)?;
    let (media, bytes) = if format == Format::Legacy {
        (
            "text/event-stream",
            format!("event: message\ndata: {payload}\n\n").into_bytes(),
        )
    } else {
        ("application/json", payload.into_bytes())
    };
    if bytes.len() > TOTAL_FRAME_LIMIT {
        return Err(Denial::NotAvailable);
    }
    Ok(Prepared {
        owner,
        presented_route,
        binding,
        root,
        frame: Frame { media, bytes },
    })
}
