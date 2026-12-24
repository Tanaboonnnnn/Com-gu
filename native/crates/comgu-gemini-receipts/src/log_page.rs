//! Bounded Gemini log cursor planning, not a buffer, parser, or read adapter.
use super::{
    Access, Error, JobId, MAX_JS_SAFE_INT, Operation, OwnerEpoch, ReceiptGeneration, ReceiptKey,
    Registry,
};

const MAX_WINDOW_ENTRIES: u64 = 128;

/// The trusted transport converts JSON to one of these only inside the lazy
/// callback, after receipt admission. Integers must be losslessly represented.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum LogCursorInput {
    Omitted,
    Integer(i64),
    Other,
}

/// Opaque planner correlation for this exact receipt and owner epoch.
/// A reused public ID cannot carry an older receipt's observations.
/// This is not itself a permission grant, ring generation pin, or a
/// cross-request ticket. An adapter must confirm the actual owned window.
#[derive(Copy, Clone, Eq, PartialEq)]
pub struct LogBinding {
    owner: OwnerEpoch,
    key: ReceiptKey,
    id: JobId,
    generation: ReceiptGeneration,
}

#[derive(Copy, Clone)]
enum Window {
    Retained { oldest: u64, next: u64 },
    ConfirmedAbsent,
    Unavailable,
}

#[derive(Copy, Clone)]
pub struct LogWindowObservation {
    binding: LogBinding,
    window: Window,
}

impl LogBinding {
    /// The current owned in-memory entries occupy [oldest, next).
    /// Only call after observing the retained range for this binding.
    pub fn retained(self, oldest: u64, next: u64) -> LogWindowObservation {
        LogWindowObservation {
            binding: self,
            window: Window::Retained { oldest, next },
        }
    }

    /// Authoritative absence of an in-memory window, e.g. a verified cold
    /// restart or eviction, never an IO error or unknown owner.
    pub fn confirmed_absent(self) -> LogWindowObservation {
        LogWindowObservation {
            binding: self,
            window: Window::ConfirmedAbsent,
        }
    }

    pub fn unavailable(self) -> LogWindowObservation {
        LogWindowObservation {
            binding: self,
            window: Window::Unavailable,
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct LogPageSlice {
    pub offset: usize,
    pub count: usize,
}

/// Metadata only. The slice is local to the observed window, not a claim
/// that a later window at the same offset is equivalent. Never publish
/// this internal plan as the public tool response.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct LogPagePlan {
    pub cursor: u64,
    pub next_cursor: u64,
    pub window_slice: Option<LogPageSlice>,
    pub logs_lost: bool,
    pub truncated: bool,
}

impl Registry {
    /// Order mirrors legacy readLogs: current grant for Logs, owner state and
    /// exact scoped receipt, then cursor interpretation, then owner metadata.
    /// The callbacks are trusted synchronous adapter seams, not public input.
    /// They must not read or return any log content here. Real transport must
    /// bind subsequent bytes to the same window, bound serialized bytes and
    /// recheck live scope before releasing anything.
    pub fn plan_log_page(
        &self,
        access: Access,
        id: JobId,
        parse_cursor: impl FnOnce() -> LogCursorInput,
        observe: impl FnOnce(LogBinding) -> LogWindowObservation,
    ) -> Result<LogPagePlan, Error> {
        let scope = access.check(Operation::Logs)?;
        self.open()?;
        let row = self.find(scope, id)?;
        let cursor = match parse_cursor() {
            LogCursorInput::Omitted => 0,
            LogCursorInput::Integer(n) if (0..=MAX_JS_SAFE_INT).contains(&n) => n as u64,
            _ => return Err(Error::BadLogCursor),
        };
        let binding = LogBinding {
            owner: self.owner,
            key: row.key,
            id: row.id,
            generation: self.reply_generation(row.id)?,
        };
        let observation = observe(binding);
        if observation.binding != binding {
            return Err(Error::Unavailable);
        }
        let (oldest, next) = match observation.window {
            Window::ConfirmedAbsent => {
                return Ok(LogPagePlan {
                    cursor,
                    next_cursor: cursor,
                    window_slice: None,
                    logs_lost: true,
                    truncated: true,
                });
            }
            Window::Unavailable => return Err(Error::Unavailable),
            Window::Retained { oldest, next } => (oldest, next),
        };
        if next > MAX_JS_SAFE_INT as u64 || oldest > next || next - oldest > MAX_WINDOW_ENTRIES {
            return Err(Error::Unavailable);
        }
        if cursor > next {
            return Err(Error::BadLogCursor);
        }
        let from = cursor.max(oldest);
        // Both differences are within the checked retained-window size.
        Ok(LogPagePlan {
            cursor,
            next_cursor: next,
            window_slice: Some(LogPageSlice {
                offset: (from - oldest) as usize,
                count: (next - from) as usize,
            }),
            logs_lost: false,
            truncated: cursor < oldest,
        })
    }
}
