//! Path-free failure classes for the File engine adapter.

use std::fmt;

/// Stable failure class. Messages never contain a hidden physical root path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    InvalidRoot,
    UnknownRoot,
    RootUnavailable,
    PathDenied,
    NotFound,
    AccessDenied,
    NotRegular,
    NotDirectory,
    AlreadyExists,
    DirectoryNotEmpty,
    TooLarge,
    InvalidLimit,
    InvalidRange,
    UnsupportedText,
    InvalidArgument,
    Unavailable,
    ReadFailed,
    WriteFailed,
}

/// One refusal or failure with a caller-safe message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileError {
    kind: ErrorKind,
    message: String,
}

impl FileError {
    pub(crate) fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for FileError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.message)
    }
}

impl std::error::Error for FileError {}

pub(crate) fn invalid_root(message: &'static str) -> FileError {
    FileError::new(ErrorKind::InvalidRoot, message)
}

pub(crate) fn root_unavailable(alias: &str) -> FileError {
    FileError::new(
        ErrorKind::RootUnavailable,
        format!(
            "Root \"/{alias}\" is not available or changed on disk. Remove it and approve the folder again."
        ),
    )
}

pub(crate) fn path_denied(message: impl Into<String>) -> FileError {
    FileError::new(ErrorKind::PathDenied, message)
}

pub(crate) fn unsupported_text() -> FileError {
    FileError::new(
        ErrorKind::UnsupportedText,
        "file is outside the supported UTF-8 text subset",
    )
}
