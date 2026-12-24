//! Conservative matching of the first private-worker response, pinned to Cua 0.82.1.
//!
//! No Cua dependency, authentication, asset verification, process ownership, timeout,
//! desktop permission assertion, launch, dispatch or runtime completion is provided here.
#![forbid(unsafe_code)]

use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};
use std::{
    fmt,
    io::{BufRead, Read},
    marker::PhantomData,
};

/// Host defense-in-depth budget for this metadata message, including the LF.
/// This is intentionally not a limit on any future GUI image/operation response.
pub const MAX_INIT_BYTES: usize = 4096;

#[derive(Debug, Eq, PartialEq)]
pub enum InitError {
    OwnerEvidence,
    Frame,
    Read,
    Shape,
    Binding,
    Contract,
}

/// The wire matches expectations, not proof of GUI readiness or authority.
#[derive(Debug, Eq, PartialEq)]
pub struct MatchingInit(());

/// An expected wire tuple supplied by the trusted owner from the still-owned
/// process handle and locally generated per-child values. Construction cannot
/// authenticate the origin of these inputs; never pass model/provider data.
pub struct ExpectedInit<'a> {
    child_pid: u32,
    generation: &'a str,
    host_label: &'a str,
}

impl<'a> ExpectedInit<'a> {
    pub fn from_owned_child(
        child_pid: u32,
        generation: &'a str,
        host_label: &'a str,
    ) -> Result<Self, InitError> {
        if child_pid == 0 || !canonical_v4(generation.as_bytes()) || !valid_host_label(host_label) {
            return Err(InitError::OwnerEvidence);
        }
        Ok(Self {
            child_pid,
            generation,
            host_label,
        })
    }

    /// Consume exactly one expected init from its inherited private pipe.
    /// The owner supplies bounded-deadline I/O (even during a partial line), a
    /// trusted process handle and a small underlying buffer. On any error the
    /// caller must quarantine the generation, not scan for another frame.
    pub fn read_once(self, input: &mut impl BufRead) -> Result<MatchingInit, InitError> {
        let mut buf = Vec::with_capacity(MAX_INIT_BYTES + 1);
        input
            .take((MAX_INIT_BYTES + 1) as u64)
            .read_until(b'\n', &mut buf)
            .map_err(|_| InitError::Read)?;
        if buf.len() > MAX_INIT_BYTES || buf.pop() != Some(b'\n') || buf.contains(&b'\r') {
            return Err(InitError::Frame);
        }
        let Object(envelope): Object<Envelope<'_>> =
            serde_json::from_slice(&buf).map_err(|_| InitError::Shape)?;
        let Object(result) = envelope.result;
        let Object(metadata) = result.metadata;
        if !envelope.ok || envelope.completion != "completed" || !result.ready {
            return Err(InitError::Shape);
        }
        if envelope.request_id != 0
            || envelope.generation != self.generation
            || result.pid != self.child_pid
            || metadata.pid != self.child_pid
            || result.host_bundle_id != self.host_label
        {
            return Err(InitError::Binding);
        }
        if envelope.protocol_version != 1
            || metadata.driver_version != "0.82.1"
            || metadata.contract_version != "0.9.0"
            || metadata.tools_list_schema_version != "1"
            || metadata.capability_version != "1"
            || metadata.mcp_protocol_version != "2025-06-18"
            || !metadata.embedded
        {
            return Err(InitError::Contract);
        }
        Ok(MatchingInit(()))
    }
}

fn canonical_v4(bytes: &[u8]) -> bool {
    bytes.len() == 36
        && bytes[14] == b'4'
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
        && bytes.iter().enumerate().all(|(i, &b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

fn valid_host_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 127
        && label.as_bytes()[0].is_ascii_alphanumeric()
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

// The private wire emits objects. Serde's derived structs also accept lists;
// force map at each layer before letting the typed visitor inspect every key.
// This preserves duplicate and unknown-key checks without a JSON Value pass.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

struct ObjectVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
    type Value = Object<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a private-worker init JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map)).map(Object)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<'a> {
    protocol_version: u32,
    request_id: u64,
    generation: &'a str,
    ok: bool,
    completion: &'a str,
    #[serde(borrow)]
    result: Object<InitResult<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InitResult<'a> {
    ready: bool,
    pid: u32,
    host_bundle_id: &'a str,
    #[serde(borrow)]
    metadata: Object<Metadata<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata<'a> {
    driver_version: &'a str,
    contract_version: &'a str,
    tools_list_schema_version: &'a str,
    capability_version: &'a str,
    mcp_protocol_version: &'a str,
    pid: u32,
    embedded: bool,
    // Exact Native ABI metadata has a present JSON null; only the outer
    // response echoes the configured host label at this pinned revision.
    #[serde(rename = "host_bundle_id")]
    _required_null_host_bundle_id: (),
}
