#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

#[path = "../../readonly-composition/tests/support/fixture.rs"]
mod discovery;
#[path = "support/fixed_read.rs"]
mod fixed_read;

use comgu_approved_read::ApprovedRoot;
use comgu_approved_read_text::BoundTextRoot;
use comgu_core_mcp_admission::{Purpose, RouteCredentials, Surface};
use discovery::{CORE, DESKTOP, Harness};
use fixed_read::{Authority, Binding, Denial, Format, Slot, begin_fixed_read};
use serde_json::{Value, json};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

const BODY: &[u8] = "\u{feff}start\r\nไทย\r\n\r\nend\r\n".as_bytes();
const REQUEST_ID: &str = "fixed-owned-read";
const TEMP_ROOT: &str = "/fixture/owned.txt";

struct SyntheticOwner {
    active: Mutex<Active>,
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
            active: Mutex::new(Active {
                binding: binding(),
                grant: Some(root),
                routes: creds(),
                running: true,
            }),
        }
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
    RouteCredentials::new(CORE, DESKTOP).unwrap()
}
fn path(lane: Surface) -> Vec<u8> {
    match lane {
        Surface::Core => [b"/mcp/core/".as_slice(), CORE].concat(),
        Surface::Desktop => [b"/mcp/desktop/".as_slice(), DESKTOP].concat(),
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
    owner.active.lock().unwrap().routes = RouteCredentials::new(next_key, DESKTOP).unwrap();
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
