//! Decoder for an already authorized, verified coherent v4 snapshot.
//! This module does not open/identify SQLite, authorize a caller, recover a
//! registry, interpret an exit as live evidence, or export any raw context.
use super::{ExitCode, MAX_RECEIPTS, Millis, WireState};
use std::{collections::BTreeSet, fmt};

/// The eight exact v4 storage columns. A trusted offline snapshot reader
/// must first check schema, coherence, access and *actual* SQLite storage
/// classes. These typed borrows do not prove any of those preconditions.
/// No owner/request/fingerprint value is retained in historical output.
#[derive(Clone, Copy)]
pub struct LegacyReceiptRow<'a> {
    pub id: &'a str,
    pub owner: &'a str,
    pub req: &'a str,
    pub fingerprint: &'a str,
    pub state: &'a str,
    pub code: Option<i64>,
    pub created: i64,
    pub updated: i64,
}
impl fmt::Debug for LegacyReceiptRow<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("LegacyReceiptRow([redacted])")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoricalDisposition {
    /// The persisted state was nonterminal. No conclusion about current
    /// work, successful interruption, or eventual exit follows.
    Unresolved,
    /// The snapshot records a terminal label; not live/OS quiescence proof.
    RecordedTerminal,
}

/// Historical metadata only. No ID, scope, request key, fingerprint, runner,
/// process state, clocks from another source, or live-model conversion.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct HistoricalReceipt {
    recorded: WireState,
    code: Option<ExitCode>,
    created: Millis,
    updated: Millis,
}

impl fmt::Debug for HistoricalReceipt {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("HistoricalReceipt([redacted])")
    }
}

impl HistoricalReceipt {
    /// Always pairs the recorded v4 spelling with its historical category.
    /// An old "running" row is returned as Unresolved, not as a running job.
    pub fn recorded_state(self) -> (HistoricalDisposition, &'static str) {
        let disposition = if self.recorded.is_active() {
            HistoricalDisposition::Unresolved
        } else {
            HistoricalDisposition::RecordedTerminal
        };
        (disposition, self.recorded.wire())
    }

    pub fn recorded_exit_code(self) -> Option<i64> {
        self.code.map(ExitCode::get)
    }

    pub fn created_at(self) -> u64 {
        self.created.get()
    }

    pub fn updated_at(self) -> u64 {
        self.updated.get()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoricalFormatError {
    InvalidSelector,
    InvalidRow,
    DuplicateRow,
    TooManyRows,
}
impl fmt::Display for HistoricalFormatError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::InvalidSelector => "invalid historical receipt selector",
            Self::InvalidRow => "invalid historical receipt row",
            Self::DuplicateRow => "duplicate historical receipt identity",
            Self::TooManyRows => "historical receipt row limit exceeded",
        })
    }
}
impl std::error::Error for HistoricalFormatError {}

fn lower_hex(b: u8) -> bool {
    b.is_ascii_digit() || matches!(b, b'a'..=b'f')
}

/// Exactly v4's UUID spelling check; this is not a UUID/version proof.
fn v4_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                lower_hex(c)
            }
        })
}

fn opaque_legacy_field(input: &str) -> bool {
    // Format check only. No decoding, hashing, comparison against secrets,
    // canonicalization, re-keying or construction of live scope values.
    input.len() == 64 && input.bytes().all(lower_hex)
}

fn recorded_v4_label(label: &str) -> Option<WireState> {
    // Intentionally pinned allowlist, not WireState::ALL: a future live
    // state must not be silently accepted as a historical v4 row.
    Some(match label {
        "queued" => WireState::Queued,
        "awaiting_approval" => WireState::AwaitingApproval,
        "running" => WireState::Running,
        "cancelling" => WireState::Cancelling,
        "succeeded" => WireState::Succeeded,
        "failed" => WireState::Failed,
        "cancelled" => WireState::Cancelled,
        "blocked" => WireState::Blocked,
        "interrupted" => WireState::Interrupted,
        _ => return None,
    })
}

fn decode(row: LegacyReceiptRow<'_>) -> Result<HistoricalReceipt, HistoricalFormatError> {
    let invalid = HistoricalFormatError::InvalidRow;
    if !v4_id(row.id)
        || !opaque_legacy_field(row.owner)
        || !opaque_legacy_field(row.req)
        || !opaque_legacy_field(row.fingerprint)
    {
        return Err(invalid);
    }
    let recorded = recorded_v4_label(row.state).ok_or(invalid)?;
    let code = row
        .code
        .map(|code| ExitCode::new(code).ok_or(invalid))
        .transpose()?;
    if !recorded.accepts(code) {
        return Err(invalid);
    }
    // v4 uses wall time. A rollback can make updated smaller than created;
    // accepting it does not confer freshness or permit retention decisions.
    let timestamp = |signed| {
        u64::try_from(signed)
            .ok()
            .and_then(Millis::new)
            .ok_or(invalid)
    };
    Ok(HistoricalReceipt {
        recorded,
        code,
        created: timestamp(row.created)?,
        updated: timestamp(row.updated)?,
    })
}

/// Offline inspection of a coherent *already authorized* snapshot of this
/// v4 table. Neither selector nor slice authenticates, authorizes, re-scopes
/// or proves file ownership. Never call this as a cross-owner/client lookup.
/// Reject the entire slice on any bad or duplicate row before returning its
/// one selected historical result. No retention/recovery logic runs here.
pub fn inspect_selected_v4_receipt(
    rows: &[LegacyReceiptRow<'_>],
    selected_id: &str,
) -> Result<Option<HistoricalReceipt>, HistoricalFormatError> {
    if rows.len() > MAX_RECEIPTS {
        return Err(HistoricalFormatError::TooManyRows);
    }
    if !v4_id(selected_id) {
        return Err(HistoricalFormatError::InvalidSelector);
    }
    let mut ids = BTreeSet::new();
    let mut key_pairs = BTreeSet::new();
    let mut selected = None;
    for row in rows.iter().copied() {
        let receipt = decode(row)?;
        // Enforce both v4 SQL uniqueness rules on bounded validated inputs.
        // These collections borrow opaque format fields during this call only.
        if !ids.insert(row.id) || !key_pairs.insert((row.owner, row.req)) {
            return Err(HistoricalFormatError::DuplicateRow);
        }
        if row.id == selected_id {
            selected = Some(receipt);
        }
    }
    Ok(selected)
}

#[cfg(test)]
mod tests;
