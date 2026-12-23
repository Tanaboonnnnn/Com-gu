//! V4A patch hunks and markers, ported from `hunk.ts` (`codex-rs/apply-patch`).

pub const BEGIN_PATCH_MARKER: &str = "*** Begin Patch";
pub const END_PATCH_MARKER: &str = "*** End Patch";
pub const ADD_FILE_MARKER: &str = "*** Add File: ";
pub const DELETE_FILE_MARKER: &str = "*** Delete File: ";
pub const UPDATE_FILE_MARKER: &str = "*** Update File: ";
pub const MOVE_TO_MARKER: &str = "*** Move to: ";
pub const EOF_MARKER: &str = "*** End of File";
pub const CHANGE_CONTEXT_MARKER: &str = "@@ ";
pub const EMPTY_CHANGE_CONTEXT_MARKER: &str = "@@";

/// One update chunk: an optional context anchor plus old/new lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateFileChunk {
    pub change_context: Option<String>,
    pub old_lines: Vec<String>,
    pub new_lines: Vec<String>,
    pub context_line_indices: Vec<(usize, usize)>,
    pub is_end_of_file: bool,
}

impl UpdateFileChunk {
    #[must_use]
    pub fn new() -> Self {
        Self {
            change_context: None,
            old_lines: Vec::new(),
            new_lines: Vec::new(),
            context_line_indices: Vec::new(),
            is_end_of_file: false,
        }
    }

    pub(crate) fn push_context_line(&mut self, line: String) {
        self.context_line_indices
            .push((self.old_lines.len(), self.new_lines.len()));
        self.old_lines.push(line.clone());
        self.new_lines.push(line);
    }
}

impl Default for UpdateFileChunk {
    fn default() -> Self {
        Self::new()
    }
}

/// One parsed hunk. Paths keep the exact spelling the patch used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hunk {
    AddFile {
        path: String,
        contents: String,
    },
    DeleteFile {
        path: String,
    },
    UpdateFile {
        path: String,
        move_path: Option<String>,
        chunks: Vec<UpdateFileChunk>,
    },
}

impl Hunk {
    /// The path reported in the summary: the move destination for a rename hunk.
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::AddFile { path, .. } | Self::DeleteFile { path } => path,
            Self::UpdateFile {
                move_path: Some(move_path),
                ..
            } => move_path,
            Self::UpdateFile {
                path,
                move_path: None,
                ..
            } => path,
        }
    }

    /// The path whose contents the hunk reads or mutates: the source for an update.
    #[must_use]
    pub fn source_path(&self) -> &str {
        match self {
            Self::AddFile { path, .. }
            | Self::DeleteFile { path }
            | Self::UpdateFile { path, .. } => path,
        }
    }
}
