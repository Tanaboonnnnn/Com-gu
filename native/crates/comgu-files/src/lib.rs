#![forbid(unsafe_code)]
//! Public File engine adapter over host-approved roots.
//!
//! The host registers canonical local folders under lowercase virtual aliases
//! through [`ApprovedRoots`]. Requests name virtual paths (`/alias/...`) or
//! native absolute spellings inside an approved root; both converge on the same
//! canonical target and authorization checks. Operations are bounded, recheck
//! the authority before mutation and delivery, and return path-free errors that
//! never disclose a hidden physical root.
//!
//! This crate is a library adapter: it does not open a listener, register an
//! MCP tool, discover profiles, or launch processes.

mod authority;
mod engine;
mod error;
mod glob;
mod mutation;
mod path;
mod search;
mod text;

pub use authority::{
    ApprovedRoots, RESERVED_ROOT_NAMES, RootAuthority, RootSnapshot, normalise_root_name,
    unique_root_name, valid_alias,
};
pub use engine::{
    CreateRequest, CreateResult, DEFAULT_EXCLUDES, DEFAULT_LIST_ENTRIES, DeleteRequest,
    DeleteResult, EntryKind, FileEngine, FileMetadata, ListEntry, ListRequest, ListResult,
    MAX_LIST_ENTRIES, MAX_READ_BYTES, MAX_WRITE_BYTES, MoveRequest, MoveResult, ReadBytesRequest,
    ReadBytesResult, ReadRequest, ReadResult, RenameRequest, RenameResult, ResolvedPath,
    WriteRequest, WriteResult,
};
pub use error::{ErrorKind, FileError};
pub use glob::{GLOB_SCAN_LIMIT, GlobExpansion, GlobTruncation, MAX_GLOB_MATCHES, has_glob};
pub use mutation::{OWNER_AUTHORITY_REVOKED, OwnerAuthority, claim_mutation};
pub use search::{
    MAX_CONTENT_FILE_BYTES, SearchHit, SearchMode, SearchRequest, SearchResult, SearchStop,
};
pub use text::{DEFAULT_MAX_BYTES, MAX_BYTES, MAX_LINE_NUMBER, is_image_extension};
