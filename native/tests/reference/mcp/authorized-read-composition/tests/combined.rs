#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

#[path = "../../readonly-composition/tests/support/fixture.rs"]
mod discovery;
#[path = "support/fixed_read.rs"]
mod fixed_read;
#[path = "support/legacy_ingress.rs"]
mod legacy_ingress;

use comgu_approved_read::ApprovedRoot;
use comgu_approved_read_text::BoundTextRoot;
use comgu_core_mcp_admission::{Purpose, RouteCredentials, Surface};
use discovery::{CORE, DESKTOP, Harness};
use fixed_read::{Authority, Binding, Denial, Format, Slot, begin_fixed_read};
use legacy_ingress::Connection;
use serde_json::{Value, json};
use std::cell::Cell;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;

const BODY: &[u8] = "\u{feff}start\r\nไทย\r\n\r\nend\r\n".as_bytes();
const REQUEST_ID: &str = "fixed-owned-read";
const TEMP_ROOT: &str = "/fixture/owned.txt";
const GEMINI: &[u8; 43] = &[b'C'; 43];

struct SyntheticOwner {
    active: Mutex<Active>,
    read_attempts: AtomicU64,
    legacy_connection_taken: AtomicBool,
}

struct Active {
    binding: Binding,
    grant: Option<Arc<BoundTextRoot>>,
    routes: RouteCredentials,
    running: bool,
}

impl Active {
    fn current_grant(&self, binding: Binding, route: &[u8]) -> Option<&Arc<BoundTextRoot>> {
        if !self.running || self.binding != binding {
            return None;
        }
        let admitted = self.routes.admit_path(route).ok()?;
        if admitted.purpose() != Purpose::Mcp || admitted.surface() != binding.lane {
            return None;
        }
        self.grant.as_ref()
    }
}

// This is only the test owner of one disposable config, grant and epoch,
// not v5's missing product authorization service.
impl Authority for SyntheticOwner {
    fn grant(&self, binding: Binding, route: &[u8]) -> Option<Arc<BoundTextRoot>> {
        self.active
            .lock()
            .ok()?
            .current_grant(binding, route)
            .cloned()
    }

    fn note_read_attempt(&self) {
        self.read_attempts.fetch_add(1, Ordering::Relaxed);
    }

    fn commit_current(
        &self,
        binding: Binding,
        route: &[u8],
        granted: &Arc<BoundTextRoot>,
        put: impl FnOnce(),
    ) -> Result<(), Denial> {
        let live = self.active.lock().map_err(|_| Denial::NotAvailable)?;
        let now = live
            .current_grant(binding, route)
            .ok_or(Denial::NotAvailable)?;
        if !Arc::ptr_eq(now, granted) {
            return Err(Denial::NotAvailable);
        }
        // Authorization and publication are linearized under the same lock.
        // put() here can publish only the fixed internal memory slot.
        put();
        Ok(())
    }
}

impl SyntheticOwner {
    fn new(root: Arc<BoundTextRoot>) -> Self {
        Self {
            read_attempts: AtomicU64::new(0),
            legacy_connection_taken: AtomicBool::new(false),
            active: Mutex::new(Active {
                binding: binding(),
                grant: Some(root),
                routes: creds(),
                running: true,
            }),
        }
    }

    // A connection is allocated by the local fixture owner, not reconstructed
    // from the request. Holding it alone never implies a live read grant.
    fn take_legacy_connection(&self) -> Option<Binding> {
        let state = self.active.lock().ok()?;
        if !state.running || self.legacy_connection_taken.swap(true, Ordering::Relaxed) {
            return None;
        }
        Some(state.binding)
    }

    fn currently_grants(&self, binding: Binding, route: &[u8]) -> bool {
        self.active
            .lock()
            .is_ok_and(|state| state.current_grant(binding, route).is_some())
    }

    fn revoke(&self) {
        let mut state = self.active.lock().unwrap();
        state.binding.generation += 1;
        state.grant = None;
    }

    fn regrant(&self, same: Arc<BoundTextRoot>) {
        let mut state = self.active.lock().unwrap();
        state.binding.generation += 1;
        state.grant = Some(same);
    }

    fn stop(&self) {
        let mut state = self.active.lock().unwrap();
        state.running = false;
        state.grant = None;
    }
}

struct Disposable(PathBuf);

impl Disposable {
    fn create() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "comgu-fixed-read-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        let file = path.join("owned.txt");
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(file)
            .unwrap()
            .write_all(BODY)
            .unwrap();
        Self(path)
    }
    fn grant(&self) -> Arc<BoundTextRoot> {
        let root =
            ApprovedRoot::from_trusted_directory(fs::File::open(&self.0).unwrap().into()).unwrap();
        Arc::new(BoundTextRoot::new(root, "fixture").unwrap())
    }
}
impl Drop for Disposable {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn binding() -> Binding {
    Binding {
        connection: 7,
        lane: Surface::Core,
        generation: 1,
    }
}
fn creds() -> RouteCredentials {
    RouteCredentials::from_pair(CORE, DESKTOP).unwrap()
}
fn path(lane: Surface) -> Vec<u8> {
    match lane {
        Surface::Core => [b"/mcp/core/".as_slice(), CORE].concat(),
        Surface::Desktop => [b"/mcp/desktop/".as_slice(), DESKTOP].concat(),
        Surface::Gemini => [b"/mcp/gemini/".as_slice(), GEMINI].concat(),
    }
}

fn project(raw: &Value, format: Format) -> Value {
    let result = &raw["result"];
    let item = &result["content"][0];
    let text = item["text"].as_str().unwrap();
    let mut lines = text.split('\n');
    let summary = lines
        .next()
        .unwrap()
        .strip_prefix("--- ")
        .unwrap()
        .strip_suffix(" ---")
        .unwrap();
    let (path, selection) = summary.split_once(" — lines ").unwrap();
    let (range, total) = selection.split_once(" of ").unwrap();
    let (start, end) = range.split_once('-').unwrap();
    let remaining: Vec<_> = lines.collect();
    assert_eq!(
        remaining.last().unwrap(),
        &"(more lines follow — continue from line 4)"
    );
    assert_eq!(result["content"].as_array().unwrap().len(), 1);
    let mut output = json!({
        "jsonrpc":raw["jsonrpc"],"id":raw["id"],
        "topKeys":keys(raw),"resultKeys":keys(result),"contentKeys":keys(item),
        "contentType":item["type"],"virtualPath":path,
        "firstLine":start.parse::<usize>().unwrap(),"lastLine":end.parse::<usize>().unwrap(),
        "totalLines":total.parse::<usize>().unwrap(),"more":true,
        "numberedText":remaining[..remaining.len()-1].join("\n")
    });
    if format == Format::Modern {
        output["resultType"] = result["resultType"].clone();
        output["metaKeys"] = json!(keys(&result["_meta"]));
    }
    output
}

fn keys(map: &Value) -> Vec<&str> {
    let mut result: Vec<_> = map
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    result.sort_unstable();
    result
}

fn roundtrip_pair(payload: &[u8]) -> Vec<u8> {
    // Private socketpair has no local address, bind, listen, external peer or TCP.
    let (mut writer, reader) = UnixStream::pair().unwrap();
    writer
        .set_write_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    reader
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    writer.write_all(payload).unwrap();
    writer.shutdown(std::net::Shutdown::Write).unwrap();
    let mut got = Vec::new();
    reader.take(2049).read_to_end(&mut got).unwrap();
    got
}

#[test]
fn authorized_descriptor_result_matches_pinned_schema_through_memory_and_socketpair() {
    let fixed: Value = serde_json::from_str(include_str!("../pinned-fixed-read.json")).unwrap();
    let rendered_hex = BODY
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    assert_eq!(fixed["dataHex"], rendered_hex);
    let fixture = Disposable::create();
    let owner = SyntheticOwner::new(fixture.grant());
    let route = path(Surface::Core);
    for (key, fmt) in [("legacy", Format::Legacy), ("current", Format::Modern)] {
        let prepared = begin_fixed_read(&owner, &route, binding(), fmt).unwrap();
        assert!(!format!("{prepared:?}").contains(TEMP_ROOT));
        assert!(!format!("{prepared:?}").contains("ไทย"));
        let mut slot = Slot::for_binding(binding());
        prepared.publish(&mut slot).unwrap();
        let frame = slot.take().unwrap();
        assert_eq!(frame.media, fixed[key]["media"]);
        assert!(frame.bytes.len() <= 2048);
        let pair = roundtrip_pair(&frame.bytes);
        assert_eq!(pair, frame.bytes);
        for bytes in [&frame.bytes, &pair] {
            let body = std::str::from_utf8(bytes).unwrap();
            let blob = if fmt == Format::Legacy {
                assert_eq!(
                    body.lines()
                        .filter(|l| l.starts_with("event:"))
                        .collect::<Vec<_>>(),
                    ["event: message"]
                );
                let frames = body
                    .lines()
                    .filter_map(|l| l.strip_prefix("data: "))
                    .collect::<Vec<_>>();
                assert_eq!(frames.len(), 1);
                frames[0]
            } else {
                body
            };
            let json: Value = serde_json::from_str(blob).unwrap();
            assert_eq!(json["id"], REQUEST_ID);
            assert_eq!(project(&json, fmt), fixed[key]["projection"]);
        }
    }
}

#[test]
fn revoked_or_stopped_or_regranted_while_result_is_pending_never_publishes() {
    let fixture = Disposable::create();
    let grant = fixture.grant();
    let admit = path(Surface::Core);
    let mut target = Slot::for_binding(binding());
    let owner = SyntheticOwner::new(grant.clone());
    let pending = begin_fixed_read(&owner, &admit, binding(), Format::Legacy).unwrap();
    owner.revoke();
    owner.regrant(grant.clone());
    assert_eq!(pending.publish(&mut target), Err(Denial::NotAvailable));
    assert!(target.take().is_none());
    assert_eq!(
        begin_fixed_read(&owner, &admit, binding(), Format::Legacy).unwrap_err(),
        Denial::NotAvailable
    );
    let replaced_owner = SyntheticOwner::new(grant.clone());
    let pending = begin_fixed_read(&replaced_owner, &admit, binding(), Format::Legacy).unwrap();
    replaced_owner.stop();
    assert_eq!(pending.publish(&mut target), Err(Denial::NotAvailable));
    assert!(target.take().is_none());
    assert_eq!(
        begin_fixed_read(&replaced_owner, &admit, binding(), Format::Legacy).unwrap_err(),
        Denial::NotAvailable
    );
    let another = SyntheticOwner::new(grant);
    let pending = begin_fixed_read(&another, &admit, binding(), Format::Modern).unwrap();
    // Even replaying the same metadata does not permit exchange of descriptors.
    another.active.lock().unwrap().grant = Some(fixture.grant());
    assert_eq!(pending.publish(&mut target), Err(Denial::NotAvailable));
    assert!(target.take().is_none());
}

#[test]
fn discovery_and_other_or_wrong_surface_do_not_get_a_read_grant() {
    let fixture = Disposable::create();
    let owner = SyntheticOwner::new(fixture.grant());
    let core = path(Surface::Core);
    let desktop = path(Surface::Desktop);
    let metadata = [b"/.well-known/oauth-protected-resource".as_slice(), &core].concat();
    for (admit, bind) in [
        (&desktop, binding()),
        (&metadata, binding()),
        (
            &core,
            Binding {
                connection: 8,
                ..binding()
            },
        ),
        (
            &core,
            Binding {
                generation: 0,
                ..binding()
            },
        ),
        (
            &core,
            Binding {
                lane: Surface::Desktop,
                ..binding()
            },
        ),
    ] {
        assert_eq!(
            begin_fixed_read(&owner, admit.as_slice(), bind, Format::Legacy).unwrap_err(),
            Denial::NotAvailable
        );
    }
    let pending = begin_fixed_read(&owner, &core, binding(), Format::Legacy).unwrap();
    let mut wrong = Slot::for_binding(Binding {
        connection: 8,
        ..binding()
    });
    assert_eq!(pending.publish(&mut wrong), Err(Denial::NotAvailable));
    assert!(wrong.take().is_none());

    let host = "127.0.0.1";
    let mut harness = Harness::new();
    for (body, expected) in [
        (
            json!({"jsonrpc":"2.0","id":7,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"fixed-fixture","version":"1"}}}),
            "HTTP/1.1 200",
        ),
        (
            json!({"jsonrpc":"2.0","id":8,"method":"tools/list","params":{}}),
            "HTTP/1.1 200",
        ),
        (
            json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"read","arguments":{"paths":[TEMP_ROOT]}}}),
            "HTTP/1.1 400",
        ),
    ] {
        let text = body.to_string();
        let wire = format!(
            "POST {} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{text}",
            std::str::from_utf8(&path(Surface::Core)).unwrap(),
            text.len()
        );
        let mut reply = Vec::new();
        harness
            .serve_one(wire.as_bytes(), &mut reply, host)
            .unwrap();
        let reply = String::from_utf8(reply).unwrap();
        assert!(reply.starts_with(expected), "{reply}");
        assert!(!reply.contains("ไทย"));
    }
}

#[test]
fn credential_replacement_prevents_pending_delivery_and_slot_is_one_shot() {
    let fixture = Disposable::create();
    let owner = SyntheticOwner::new(fixture.grant());
    let old = path(Surface::Core);
    let pending = begin_fixed_read(&owner, &old, binding(), Format::Legacy).unwrap();
    let next_key = &[b'C'; 43];
    let new = [b"/mcp/core/".as_slice(), next_key].concat();
    // Hold generation constant solely to exercise independent fresh route
    // evaluation. Actual product credential changes must rotate scope too.
    owner.active.lock().unwrap().routes = RouteCredentials::from_pair(next_key, DESKTOP).unwrap();
    let mut slot = Slot::for_binding(binding());
    assert_eq!(pending.publish(&mut slot), Err(Denial::NotAvailable));
    assert!(slot.take().is_none());
    assert_eq!(
        begin_fixed_read(&owner, &old, binding(), Format::Legacy).unwrap_err(),
        Denial::NotAvailable
    );
    begin_fixed_read(&owner, &new, binding(), Format::Legacy)
        .unwrap()
        .publish(&mut slot)
        .unwrap();
    assert!(slot.take().is_some());
    let repeated = begin_fixed_read(&owner, &new, binding(), Format::Legacy).unwrap();
    assert_eq!(repeated.publish(&mut slot), Err(Denial::NotAvailable));
    assert!(slot.take().is_none());
}

fn legacy_read_json(id: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"read",
        "arguments":{"paths":[TEMP_ROOT],"start_line":2,"end_line":3,"max_bytes":1024}}})
}
fn legacy_post(route: &[u8], host: &str, body: &Value) -> Vec<u8> {
    let body = body.to_string();
    let route = std::str::from_utf8(route).unwrap();
    format!(
        "POST {route} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

#[test]
fn legacy_request_reaches_owned_descriptor_and_echoes_parsed_id() {
    let pinned: Value = serde_json::from_str(include_str!("../pinned-fixed-read.json")).unwrap();
    let fixture = Disposable::create();
    for id in [REQUEST_ID, "separate-request-2"] {
        let owner = SyntheticOwner::new(fixture.grant());
        let wire = legacy_post(&path(Surface::Core), "127.0.0.1", &legacy_read_json(id));
        let result = Connection::open(&owner).unwrap().serve(&wire, || {});
        let frame = result.expect("bounded legacy ingress must perform the owned read");
        assert_eq!(owner.read_attempts.load(Ordering::Relaxed), 1);
        assert!(Connection::open(&owner).is_none());
        assert_eq!(frame.media, pinned["legacy"]["media"]);
        assert!(frame.bytes.len() <= 2048);
        let text = std::str::from_utf8(&frame.bytes).unwrap();
        let data = text
            .strip_prefix("event: message\ndata: ")
            .and_then(|rest| rest.strip_suffix("\n\n"))
            .unwrap();
        assert!(!data.contains('\n'));
        let parsed: Value = serde_json::from_str(data).unwrap();
        assert_eq!(parsed["id"], id);
        let mut expected = pinned["legacy"]["projection"].clone();
        expected["id"] = json!(id);
        assert_eq!(project(&parsed, Format::Legacy), expected);
    }
}

#[test]
fn legacy_refusals_never_enter_read_or_release_a_frame() {
    let fixture = Disposable::create();
    let core = path(Surface::Core);
    let desktop = path(Surface::Desktop);
    let metadata = [b"/.well-known/oauth-protected-resource".as_slice(), &core].concat();
    let body = legacy_read_json(REQUEST_ID);
    let mut path_not_granted = body.clone();
    path_not_granted["params"]["arguments"]["paths"] = json!(["/fixture/not-in-spec.txt"]);
    let mut bad_args = body.clone();
    bad_args["params"]["arguments"]["start_line"] = json!(0);
    let mut bad_method = body.clone();
    bad_method["method"] = json!("tools/list");
    let mut extra_field = body.clone();
    extra_field["params"]["connection"] = json!(7);
    let mut oversized = body.clone();
    oversized["id"] = json!("q".repeat(4096));
    let good_frame = legacy_post(&core, "127.0.0.1", &body);
    let mut unconsumed = good_frame.clone();
    unconsumed.push(b' ');
    for (wire, disable_grant) in [
        (legacy_post(&desktop, "127.0.0.1", &body), false),
        (legacy_post(&metadata, "127.0.0.1", &body), false),
        (legacy_post(&core, "fixture.invalid", &body), false),
        (legacy_post(&core, "127.0.0.1", &path_not_granted), false),
        (legacy_post(&core, "127.0.0.1", &bad_args), false),
        (legacy_post(&core, "127.0.0.1", &bad_method), false),
        (legacy_post(&core, "127.0.0.1", &extra_field), false),
        (legacy_post(&core, "127.0.0.1", &oversized), false),
        (unconsumed, false),
        (good_frame, true),
    ] {
        let owner = SyntheticOwner::new(fixture.grant());
        if disable_grant {
            owner.revoke();
        }
        let prepared = Cell::new(false);
        let result = Connection::open(&owner)
            .unwrap()
            .serve(&wire, || prepared.set(true));
        assert_eq!(result.err(), Some(Denial::NotAvailable));
        assert_eq!(owner.read_attempts.load(Ordering::Relaxed), 0);
        assert!(!prepared.get());
    }
}

#[test]
fn legacy_revocation_after_descriptor_read_withholds_frame() {
    let fixture = Disposable::create();
    let owner = SyntheticOwner::new(fixture.grant());
    let wire = legacy_post(
        &path(Surface::Core),
        "127.0.0.1",
        &legacy_read_json(REQUEST_ID),
    );
    let prepared = Cell::new(false);
    let result = Connection::open(&owner).unwrap().serve(&wire, || {
        assert_eq!(owner.read_attempts.load(Ordering::Relaxed), 1);
        prepared.set(true);
        owner.revoke();
    });
    assert!(
        prepared.get(),
        "revoke only after actual bounded read returns"
    );
    assert_eq!(result.err(), Some(Denial::NotAvailable));
}
