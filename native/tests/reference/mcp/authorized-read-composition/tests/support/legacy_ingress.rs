//! One in-memory legacy read in the excluded Linux developer fixture.
//! Neither Raw HTTP nor the fixture identity is a production authorization API.
use super::{
    SyntheticOwner,
    discovery::{Object, Reject, header, read_post_json, with_bounded_post},
    fixed_read::{
        Binding, Denial, FIRST_LINE, FIXED_PATH, Format, Frame, LAST_LINE, MAX_BYTES, Slot,
        begin_fixed_read_with_id,
    },
};
use comgu_core_mcp_envelope::read_arguments::{Value, normalize};
use serde::Deserialize;

const BODY_LIMIT: usize = 4 * 1024;
const HOST: &str = "127.0.0.1";

pub(super) struct Connection<'a> {
    owner: &'a SyntheticOwner,
    binding: Binding,
}

impl<'a> Connection<'a> {
    pub(super) fn open(owner: &'a SyntheticOwner) -> Option<Self> {
        Some(Self {
            owner,
            binding: owner.take_legacy_connection()?,
        })
    }

    pub(super) fn serve(self, mut wire: &[u8], after_read: impl FnOnce()) -> Result<Frame, Denial> {
        let mut slot = Slot::for_binding(self.binding);
        with_bounded_post(&mut wire, HOST, |wire, path, headers| {
            let route = path.as_bytes();
            // This early observation does not admit I/O. The existing fixed
            // read checks the same owner again before touching the descriptor.
            if !self.owner.currently_grants(self.binding, route) {
                return Err(Reject::NotFound);
            }
            for name in ["mcp-protocol-version", "mcp-method", "mcp-name"] {
                if header(headers, name)?.is_some() {
                    return Err(Reject::Unsupported);
                }
            }
            let Object(request): Object<ReadRequest> = read_post_json(wire, headers, BODY_LIMIT)?;
            if !wire.is_empty() || !request.is_fixed_legacy_read() {
                return Err(Reject::Unsupported);
            }
            let prepared = begin_fixed_read_with_id(
                self.owner,
                route,
                self.binding,
                Format::Legacy,
                &request.id,
            )
            .map_err(|_| Reject::NotFound)?;
            // The test can interpose here without touching the held grant,
            // request bytes, prepared response or memory sink directly.
            after_read();
            prepared.publish(&mut slot).map_err(|_| Reject::NotFound)
        })
        .map_err(|_| Denial::NotAvailable)?;
        slot.take().ok_or(Denial::NotAvailable)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadRequest {
    jsonrpc: String,
    id: String,
    method: String,
    params: Object<ReadParams>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadParams {
    name: String,
    arguments: Object<ReadFields>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFields {
    paths: Vec<String>,
    start_line: f64,
    end_line: f64,
    max_bytes: f64,
}

impl ReadRequest {
    fn is_fixed_legacy_read(&self) -> bool {
        let params = &self.params.0;
        if self.jsonrpc != "2.0"
            || self.method != "tools/call"
            || params.name != "read"
            || self.id.is_empty()
            || self.id.len() > 64
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return false;
        }
        let args = &params.arguments.0;
        let paths: Vec<_> = args.paths.iter().map(|p| Some(p.as_str())).collect();
        normalize(&[
            ("paths", Value::Array(&paths)),
            ("start_line", Value::Number(args.start_line)),
            ("end_line", Value::Number(args.end_line)),
            ("max_bytes", Value::Number(args.max_bytes)),
        ])
        .is_ok_and(|args| {
            args.paths() == [FIXED_PATH]
                && args.start_line() == Some(FIRST_LINE)
                && args.end_line() == Some(LAST_LINE)
                && args.max_bytes() == Some(MAX_BYTES)
        })
    }
}
