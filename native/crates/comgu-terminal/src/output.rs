use std::collections::VecDeque;

/// Absolute byte offset into a session's output stream. Cursors are stable
/// across reads and never move backwards.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct OutputCursor(u64);

impl OutputCursor {
    pub const fn start() -> Self {
        Self(0)
    }

    pub const fn position(self) -> u64 {
        self.0
    }
}

/// One bounded read from a session's output ring buffer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputChunk {
    pub data: Vec<u8>,
    pub next: OutputCursor,
    /// Bytes dropped from the bounded buffer before this chunk that the cursor
    /// had not yet read. Reported once, then the cursor advances past them.
    pub omitted: u64,
    /// Total bytes dropped from the bounded buffer since the session started.
    pub dropped_total: u64,
    /// The output stream reached EOF (the process and pseudo-terminal closed).
    pub closed: bool,
}

pub(crate) struct OutputBuffer {
    ring: VecDeque<u8>,
    limit: usize,
    total: u64,
    closed: bool,
}

impl OutputBuffer {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            ring: VecDeque::new(),
            limit,
            total: 0,
            closed: false,
        }
    }

    pub(crate) fn push(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.total = self.total.saturating_add(data.len() as u64);
        if data.len() >= self.limit {
            self.ring.clear();
            self.ring.extend(&data[data.len() - self.limit..]);
            return;
        }
        let overflow = (self.ring.len() + data.len()).saturating_sub(self.limit);
        if overflow > 0 {
            self.ring.drain(..overflow);
        }
        self.ring.extend(data);
    }

    pub(crate) fn close(&mut self) {
        self.closed = true;
    }

    pub(crate) fn read(&self, cursor: OutputCursor, max_bytes: usize) -> OutputChunk {
        let base = self.total - self.ring.len() as u64;
        let omitted = base.saturating_sub(cursor.0);
        let start = cursor.0.max(base).min(self.total);
        let available = self.total - start;
        let take = available.min(max_bytes as u64) as usize;
        let offset = (start - base) as usize;
        let data: Vec<u8> = self.ring.iter().skip(offset).take(take).copied().collect();
        OutputChunk {
            data,
            next: OutputCursor(start + take as u64),
            omitted,
            dropped_total: base,
            closed: self.closed,
        }
    }
}
