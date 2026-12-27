#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_backend::NativeCoreBackend;
use comgu_files::ApprovedRoots;
use comgu_jobs::{
    CancelOutcome, EffectClass, HandlerRegistry, JobCompletion, JobContext, JobError, JobHandler,
    JobRuntime, JobState, Mode, RuntimeConfig, SubmitRequest,
};
use comgu_mcp_server::{EffectiveCapabilities, LiveContext};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::*;

struct Fixture {
    _scratch: Scratch,
    root: PathBuf,
    roots: Arc<ApprovedRoots>,
    backend: NativeCoreBackend,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let scratch = Scratch::new(label);
        let root = scratch.dir("project");
        scratch.file("project/a.txt", b"alpha\nbeta\ngamma\n");
        scratch.file("project/sub/b.txt", b"nested\n");
        scratch.dir("project/empty");
        scratch.file("project/pic.png", &tiny_png());
        scratch.file("project/bin.dat", b"a\0b");
        let roots = Arc::new(ApprovedRoots::new());
        roots.add_root("project", &root).unwrap();
        let backend = NativeCoreBackend::new(Arc::clone(&roots));
        Self {
            _scratch: scratch,
            root,
            roots,
            backend,
        }
    }
}

fn wait_for_state(backend: &NativeCoreBackend, id: &str, state: JobState) -> comgu_jobs::JobRecord {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Some(job)) = backend.job_status(id) {
            if job.state == state {
                return job;
            }
        }
        assert!(
            Instant::now() < deadline,
            "job {id} did not reach {state:?}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn initialize_list_and_read_real_file_over_tokenized_loopback() {
    let fixture = Fixture::new("read");
    let server = TestServer::start(fixture.backend.clone(), read_browse_live());
    assert!(server.server.core_url().starts_with("http://127.0.0.1:"));
    assert_ne!(server.port(), 0);

    let init = server.initialize();
    assert_eq!(init.status, 200);
    assert_eq!(init.media(), Some("text/event-stream"));
    let rpc = init.sse_json();
    assert_eq!(rpc["result"]["serverInfo"]["name"], "ComGu Core");
    assert_eq!(rpc["result"]["serverInfo"]["version"], SERVER_VERSION);

    let list = server.list(false);
    assert_eq!(tool_names(&list), ["read", "view_image", "find"]);

    let call = server.call(json!(11), "read", json!({ "paths": ["/project/a.txt"] }));
    assert_eq!(call.status, 200);
    assert_eq!(call.media(), Some("text/event-stream"));
    let rpc = call.sse_json();
    assert_eq!(rpc["id"], 11);
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("--- /project/a.txt — lines 1-3 of 3, 17 B, modified "),
        "{text}"
    );
    assert!(text.contains("\n1\talpha\n2\tbeta\n3\tgamma"), "{text}");
    assert!(!text.contains("more lines follow"), "{text}");
    assert_no_physical_leak(text, &fixture.root);

    // A native absolute path inside the approved root converges on the same
    // virtual path and returns the same content.
    let native_path = native(&fixture.root.join("a.txt"));
    let native_call = server.call(json!(12), "read", json!({ "paths": [native_path] }));
    let rpc = native_call.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("--- /project/a.txt — lines 1-3 of 3, 17 B, modified "),
        "{text}"
    );
    assert!(text.contains("\n1\talpha\n2\tbeta\n3\tgamma"), "{text}");
    assert_no_physical_leak(text, &fixture.root);

    // Inclusive 1-based line range.
    let ranged = server.call(
        json!(13),
        "read",
        json!({ "paths": ["/project/a.txt"], "start_line": 2, "end_line": 2 }),
    );
    let rpc = ranged.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("--- /project/a.txt — lines 2-2 of 3, 17 B, modified "),
        "{text}"
    );
    assert!(
        text.contains("\n2\tbeta\n(more lines follow — continue from line 3)"),
        "{text}"
    );

    // Directory listing is one level deep, directories first then names.
    let dir = server.call(json!(14), "read", json!({ "paths": ["/project"] }));
    let rpc = dir.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("--- /project — 5 entries, one level ---\n"),
        "{text}"
    );
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[1], "d empty");
    assert_eq!(lines[2], "d sub");
    assert_eq!(lines[3], "f a.txt  17 B");
    assert_eq!(lines[4], "f bin.dat  3 B");
    assert_eq!(lines[5], "f pic.png  68 B");
    assert_no_physical_leak(text, &fixture.root);

    let empty = server.call(json!(15), "read", json!({ "paths": ["/project/empty"] }));
    let text = empty.sse_json()["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(text, "--- /project/empty — empty folder ---");

    // Modern envelope call returns application/json with resultType.
    let modern = server.modern_call(json!("m1"), "read", json!({ "paths": ["/project/a.txt"] }));
    assert_eq!(modern.status, 200);
    assert_eq!(modern.media(), Some("application/json"));
    let rpc = modern.json();
    assert_eq!(rpc["result"]["resultType"], "complete");
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("\n1\talpha")
    );
}

#[test]
fn live_guard_refusal_after_permission_revoke_and_operation_time_checks() {
    let fixture = Fixture::new("live");
    let server = TestServer::start(fixture.backend.clone(), read_browse_live());

    let ok = server.call(json!(1), "read", json!({ "paths": ["/project/a.txt"] }));
    let text = ok.sse_json()["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text.contains("\n1\talpha"), "{text}");

    // Revoke every capability: cached names stay listed, the live guard refuses.
    server.set_live(LiveContext::default());
    let cached = server.list(false);
    assert_eq!(tool_names(&cached), ["read", "view_image", "find"]);
    let refused = server.call(json!(2), "read", json!({ "paths": ["/project/a.txt"] }));
    let rpc = refused.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("TOOL_DISABLED: read is disabled by the current ComGu permissions."),
        "{text}"
    );
    assert!(!text.contains("alpha"), "{text}");

    // Re-granting read lets the same exposed tool run again.
    server.set_live(read_browse_live());
    let regranted = server.call(json!(3), "read", json!({ "paths": ["/project/a.txt"] }));
    let text = regranted.sse_json()["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text.contains("\n1\talpha"), "{text}");

    // Metadata-only: file content is withheld, metadata is returned.
    server.set_live(metadata_only_live());
    let meta = server.call(json!(4), "read", json!({ "paths": ["/project/a.txt"] }));
    let rpc = meta.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with(
            "--- /project/a.txt ---\npath: /project/a.txt\ntype: file\nsize: 17 B\nmodified: "
        ),
        "{text}"
    );
    assert!(
        text.ends_with("\n(file contents need the Read files permission)"),
        "{text}"
    );
    assert!(!text.contains("alpha"), "{text}");

    // Read on but Browse off: directory listing is refused with the v4 section.
    server.set_live(LiveContext {
        capabilities: EffectiveCapabilities {
            read: true,
            metadata: true,
            ..Default::default()
        },
    });
    let dir = server.call(json!(5), "read", json!({ "paths": ["/project"] }));
    let rpc = dir.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(
        text,
        "--- /project ---\nTOOL_DISABLED: listing folders needs the Browse folders permission."
    );

    // Search revoked: find is refused by the live guard.
    server.set_live(LiveContext {
        capabilities: EffectiveCapabilities {
            read: true,
            search: false,
            ..Default::default()
        },
    });
    let find = server.call(json!(6), "find", json!({ "query": "beta" }));
    let rpc = find.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("TOOL_DISABLED: find is disabled by the current ComGu permissions."),
        "{text}"
    );
}

#[test]
fn find_tool_searches_approved_roots_and_refuses_unsupported_shapes() {
    let fixture = Fixture::new("find");
    let server = TestServer::start(fixture.backend.clone(), read_browse_live());

    let content = server.call(
        json!(1),
        "find",
        json!({ "query": "beta", "mode": "content" }),
    );
    let rpc = content.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("1 matches\n/project/a.txt:2: beta\n\nfiles_scanned: "),
        "{text}"
    );
    assert!(
        text.contains("\nresults_returned: 1\ncontent_file_limit: 2.0 MB"),
        "{text}"
    );
    assert_no_physical_leak(text, &fixture.root);

    let name = server.call(json!(2), "find", json!({ "query": "a.txt" }));
    let text = name.sse_json()["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        text.starts_with("1 matches\n/project/a.txt\n\nfiles_scanned: "),
        "{text}"
    );
    assert!(!text.contains("content_file_limit"), "{text}");

    let none = server.call(json!(3), "find", json!({ "query": "zzz" }));
    let text = none.sse_json()["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text.starts_with("No matches\n\nfiles_scanned: "), "{text}");

    // Explicit file scope with a native path spelling.
    let native_path = native(&fixture.root.join("a.txt"));
    let scoped = server.call(
        json!(4),
        "find",
        json!({ "query": "beta", "mode": "content", "path": native_path }),
    );
    let text = scoped.sse_json()["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        text.starts_with("1 matches\n/project/a.txt:2: beta\n\nfiles_scanned: 1"),
        "{text}"
    );

    // Regex content search matches per line with the same bounds as literal search.
    let regex = server.call(
        json!(5),
        "find",
        json!({ "query": "b.*a", "mode": "content", "regex": true }),
    );
    let rpc = regex.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("1 matches\n/project/a.txt:2: beta\n\nfiles_scanned: "),
        "{text}"
    );
    assert!(
        text.contains("\nresults_returned: 1\ncontent_file_limit: 2.0 MB"),
        "{text}"
    );
    assert_no_physical_leak(text, &fixture.root);

    let regex_case_sensitive = server.call(
        json!(8),
        "find",
        json!({ "query": "B.*A", "mode": "content", "regex": true, "case_sensitive": true }),
    );
    let text = regex_case_sensitive.sse_json()["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text.starts_with("No matches\n\nfiles_scanned: "), "{text}");

    let invalid_regex = server.call(
        json!(9),
        "find",
        json!({ "query": "b(", "mode": "content", "regex": true }),
    );
    let rpc = invalid_regex.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Invalid search regex: "), "{text}");
    assert_no_physical_leak(text, &fixture.root);

    // regex=true is only valid with mode=content.
    let bad_regex = server.call(json!(6), "find", json!({ "query": "beta", "regex": true }));
    let rpc = bad_regex.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "Invalid arguments for find: regex=true is only valid with mode=content"
    );

    // Missing path is path-free.
    let missing = server.call(
        json!(7),
        "find",
        json!({ "query": "beta", "path": "/project/missing" }),
    );
    let rpc = missing.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(text, "file not found");
    assert_no_physical_leak(text, &fixture.root);
}

#[test]
fn unsupported_tools_return_honest_unavailable_refusals() {
    let fixture = Fixture::new("unavailable");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());

    let listed = server.list(false);
    assert_eq!(
        tool_names(&listed),
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );

    let cases = [
        ("exec_command", json!({ "cmd": "echo hi" })),
        ("write_stdin", json!({ "session_id": 1 })),
    ];
    for (index, (tool, arguments)) in cases.iter().enumerate() {
        let response = server.call(json!(index + 1), tool, arguments.clone());
        let rpc = response.sse_json();
        assert_eq!(rpc["result"]["isError"], true, "{tool}: {rpc}");
        let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with(&format!(
                "TOOL_UNAVAILABLE: {tool} is not available in this native Core build"
            )),
            "{tool}: {text}"
        );
        assert_no_physical_leak(text, &fixture.root);
    }

    // session and agents are gone from the v5 Core surface: unknown tools.
    for (index, removed) in ["session", "agents"].iter().enumerate() {
        let response = server.call(json!(10 + index), removed, json!({ "action": "search" }));
        let rpc = response.sse_json();
        assert_eq!(rpc["error"]["code"], -32602, "{removed}: {rpc}");
        assert_eq!(
            rpc["error"]["message"],
            format!("Tool {removed} not found"),
            "{removed}"
        );
    }

    // The live guard still wins when the permission is off.
    server.set_live(LiveContext {
        capabilities: EffectiveCapabilities {
            read: false,
            command: false,
            ..Default::default()
        },
    });
    let view = server.call(
        json!(20),
        "view_image",
        json!({ "path": "/project/pic.png" }),
    );
    let rpc = view.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("TOOL_DISABLED: view_image is disabled")
    );
    let patch = server.call(
        json!(21),
        "apply_patch",
        json!({ "patch": "*** Begin Patch\n*** Add File: /project/blocked.txt\n+no\n*** End Patch" }),
    );
    let rpc = patch.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("TOOL_DISABLED: apply_patch is disabled")
    );
    assert!(!fixture.root.join("blocked.txt").exists());
    let exec = server.call(json!(22), "exec_command", json!({ "cmd": "echo hi" }));
    let rpc = exec.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("TOOL_DISABLED: exec_command is disabled")
    );
}

#[test]
fn gemini_combined_path_serves_core_tools_and_desktop_seam() {
    let fixture = Fixture::new("gemini");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    let gemini = server.gemini_path();

    let listed = server.post(&gemini, &list_body(false));
    assert_eq!(
        tool_names(&listed),
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );

    // Core tools on the combined path reach the real File engine.
    let read = server.post(
        &gemini,
        &call_body(json!(1), "read", json!({ "paths": ["/project/a.txt"] })),
    );
    let rpc = read.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("\n1\talpha"), "{text}");
    assert_no_physical_leak(text, &fixture.root);

    let image = server
        .post(
            &gemini,
            &call_body(json!(6), "view_image", json!({"path":"/project/pic.png"})),
        )
        .sse_json();
    assert!(image["result"].get("isError").is_none(), "{image}");
    assert_eq!(image["result"]["content"][0]["mimeType"], "image/png");
    assert_eq!(image["result"]["content"][0]["data"], tiny_png_base64());
    let patch = server.post(
        &gemini,
        &call_body(json!(7), "apply_patch", json!({
            "patch":"*** Begin Patch\n*** Update File: /project/a.txt\n@@\n-alpha\n+updated\n*** End Patch"
        })),
    ).sse_json();
    assert!(patch["result"].get("isError").is_none(), "{patch}");
    assert_eq!(
        std::fs::read(fixture.root.join("a.txt")).unwrap(),
        b"updated\nbeta\ngamma\n"
    );

    // Command tools share the Core grant and dispatch to the same backend;
    // this fixture has no process engine wired, so they refuse with the
    // fixed unavailable message rather than an unknown-tool error.
    for (id, tool, arguments) in [
        (
            json!(8),
            "exec_command",
            json!({"cmd":"echo hi","request_id":"fixture"}),
        ),
        (json!(9), "write_stdin", json!({"session_id":1,"chars":""})),
    ] {
        let response = server.post(&gemini, &call_body(id, tool, arguments));
        assert_eq!(response.status, 200);
        let rpc = response.sse_json();
        assert_eq!(rpc["result"]["isError"], true, "{tool}: {rpc}");
        assert_eq!(
            rpc["result"]["content"][0]["text"],
            format!(
                "TOOL_UNAVAILABLE: {tool} is not available in this native Core build: no process engine is wired."
            )
        );
    }

    // No desktop backend is wired in this fixture, so the combined surface
    // lists no Desktop tools and refuses them as unknown tools.
    for (id, tool, arguments) in [
        (json!(2), "observe", json!({ "what": "windows" })),
        (
            json!(3),
            "computer",
            json!({ "actions": [{ "type": "wait", "ms": 0 }] }),
        ),
    ] {
        let response = server.post(&gemini, &call_body(id, tool, arguments));
        let rpc = response.sse_json();
        assert_eq!(rpc["error"]["code"], -32602, "{tool}: {rpc}");
        assert_eq!(rpc["error"]["message"], format!("Tool {tool} not found"));
    }

    // session and agents stay unknown on the combined path too.
    for (id, removed) in [(json!(4), "session"), (json!(5), "agents")] {
        let response = server.post(&gemini, &call_body(id, removed, json!({})));
        let rpc = response.sse_json();
        assert_eq!(rpc["error"]["code"], -32602, "{removed}: {rpc}");
        assert_eq!(rpc["error"]["message"], format!("Tool {removed} not found"));
    }

    // ChatGPT Core and Desktop paths keep their own tool sets.
    let core = server.list(false);
    assert_eq!(
        tool_names(&core),
        [
            "read",
            "view_image",
            "apply_patch",
            "exec_command",
            "write_stdin"
        ]
    );
    let desktop = server.post(&server.desktop_path(), &list_body(false));
    assert_eq!(desktop.status, 200);
    assert_eq!(tool_names(&desktop), Vec::<String>::new());
}

#[test]
fn path_free_errors_never_disclose_physical_roots() {
    let fixture = Fixture::new("errors");
    let server = TestServer::start(fixture.backend.clone(), read_browse_live());

    let missing = server.call(
        json!(1),
        "read",
        json!({ "paths": ["/project/missing.txt"] }),
    );
    let rpc = missing.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(text, "--- /project/missing.txt — ERROR ---\nfile not found");
    assert_no_physical_leak(text, &fixture.root);

    let outside = server.call(json!(2), "read", json!({ "paths": ["/etc/passwd"] }));
    let rpc = outside.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("--- /etc/passwd — ERROR ---\n"), "{text}");
    assert!(text.contains("Approved roots: /project"), "{text}");
    assert_no_physical_leak(text, &fixture.root);

    let traversal = server.call(
        json!(3),
        "read",
        json!({ "paths": ["/project/../secret.txt"] }),
    );
    let rpc = traversal.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(
        text,
        "--- /project/../secret.txt — ERROR ---\npath traversal (\"..\") is not allowed"
    );
    assert_no_physical_leak(text, &fixture.root);

    let glob = server.call(json!(4), "read", json!({ "paths": ["/project/*.txt"] }));
    let rpc = glob.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("--- /project/a.txt — lines 1-3 of 3, 17 B, modified "),
        "{text}"
    );
    assert!(text.contains("\n1\talpha\n2\tbeta\n3\tgamma"), "{text}");
    assert_no_physical_leak(text, &fixture.root);

    // A native path outside every approved root is refused without echoing
    // the physical root.
    let outside_native = if cfg!(windows) {
        r"C:\Windows\win.ini".to_owned()
    } else {
        "/etc/passwd".to_owned()
    };
    let native_outside = server.call(json!(5), "read", json!({ "paths": [outside_native] }));
    let rpc = native_outside.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("native path is not inside an approved folder. Approved roots: /project"),
        "{text}"
    );
    assert_no_physical_leak(text, &fixture.root);

    // An image read returns the same validated image block view_image produces.
    let image = server.call(json!(6), "read", json!({ "paths": ["/project/pic.png"] }));
    let rpc = image.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let content = rpc["result"]["content"].as_array().unwrap();
    assert_eq!(content.len(), 2, "{rpc}");
    assert_eq!(content[0]["type"], "text");
    assert_eq!(
        content[0]["text"],
        "--- /project/pic.png — 68 B image/png ---"
    );
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/png");
    assert_eq!(content[1]["data"], tiny_png_base64());
    assert_no_physical_leak(&image.text(), &fixture.root);

    // Binary reads are still refused by the engine, not decoded or faked.
    let binary = server.call(json!(7), "read", json!({ "paths": ["/project/bin.dat"] }));
    let rpc = binary.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(
        text,
        "--- /project/bin.dat — ERROR ---\nfile is outside the supported UTF-8 text subset"
    );
}

fn png_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                0xedb8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    crc ^ 0xffff_ffff
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut chunk = Vec::with_capacity(12 + data.len());
    chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
    chunk.extend_from_slice(kind);
    chunk.extend_from_slice(data);
    let crc = png_crc32(&chunk[4..]);
    chunk.extend_from_slice(&crc.to_be_bytes());
    chunk
}

fn png_with_ancillary_payload(payload_len: usize) -> Vec<u8> {
    let valid = tiny_png();
    let mut out = valid[..8].to_vec();
    let mut offset = 8;
    let mut inserted = false;
    while offset + 12 <= valid.len() {
        let length = u32::from_be_bytes(valid[offset..offset + 4].try_into().unwrap()) as usize;
        let end = offset + 12 + length;
        if !inserted && &valid[offset + 4..offset + 8] == b"IDAT" {
            out.extend_from_slice(&png_chunk(b"prVt", &vec![b'a'; payload_len]));
            inserted = true;
        }
        out.extend_from_slice(&valid[offset..end]);
        offset = end;
    }
    out
}

#[test]
fn read_globs_and_images_match_v4_shapes() {
    let fixture = Fixture::new("read-glob-image");
    std::fs::write(
        fixture.root.join("broken.png"),
        b"\x89PNG\r\n\x1a\nnot really",
    )
    .unwrap();
    std::fs::write(
        fixture.root.join("large.png"),
        png_with_ancillary_payload(400_000),
    )
    .unwrap();
    let server = TestServer::start(fixture.backend.clone(), read_browse_live());

    // A glob with no matches is a note, not a failed call.
    let none = server.call(
        json!(1),
        "read",
        json!({ "paths": ["/project/**/*.nothing"] }),
    );
    let rpc = none.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(text, "/project/**/*.nothing: no matches");
    assert_no_physical_leak(text, &fixture.root);

    // A glob expands inside its approved root and a range applies to every match.
    let ranged = server.call(
        json!(2),
        "read",
        json!({ "paths": ["/project/**/*.txt"], "start_line": 1, "end_line": 1 }),
    );
    let rpc = ranged.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("--- /project/a.txt — lines 1-1 of 3, 17 B, modified "),
        "{text}"
    );
    assert!(
        text.contains("--- /project/sub/b.txt — lines 1-1 of 1, 7 B, modified "),
        "{text}"
    );
    assert!(
        text.contains("(start_line/end_line applied to each of the 2 files this call resolved to; every header states the lines actually returned)"),
        "{text}"
    );
    assert_no_physical_leak(text, &fixture.root);

    // A glob that matches images returns image blocks alongside the text headers;
    // invalid and over-budget images stay per-path error sections.
    let image_glob = server.call(json!(3), "read", json!({ "paths": ["/project/*.png"] }));
    let rpc = image_glob.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let content = rpc["result"]["content"].as_array().unwrap();
    assert_eq!(content.len(), 2, "{rpc}");
    assert_eq!(content[0]["type"], "text");
    let text = content[0]["text"].as_str().unwrap();
    assert!(
        text.contains("--- /project/broken.png — ERROR ---\nunable to process image: invalid or unsupported image data"),
        "{text}"
    );
    assert!(
        text.contains("--- /project/large.png — ERROR ---\nImage response would exceed read's 512.0 KB aggregate output cap; use view_image for this file."),
        "{text}"
    );
    assert!(
        text.contains("--- /project/pic.png — 68 B image/png ---"),
        "{text}"
    );
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/png");
    assert_eq!(content[1]["data"], tiny_png_base64());
    assert_no_physical_leak(&image_glob.text(), &fixture.root);

    // Glob traversal and non-folder bases fail closed without leaking physical roots.
    for (id, pattern) in [
        (json!(4), "/project/../*.txt"),
        (json!(5), "/project/*/../*.txt"),
        (json!(6), "/project/**/../*.txt"),
    ] {
        let traversal = server.call(id, "read", json!({ "paths": [pattern] }));
        let rpc = traversal.sse_json();
        assert_eq!(rpc["result"]["isError"], true, "{pattern}: {rpc}");
        let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(text, "path traversal (\"..\") is not allowed", "{pattern}");
        assert_no_physical_leak(text, &fixture.root);
    }
    let file_base = server.call(
        json!(7),
        "read",
        json!({ "paths": ["/project/a.txt/*.txt"] }),
    );
    let rpc = file_base.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "/project/a.txt is not a folder, so it cannot be globbed"
    );

    // With Read off, an image path returns metadata only, like any other file.
    server.set_live(metadata_only_live());
    let meta = server.call(json!(8), "read", json!({ "paths": ["/project/pic.png"] }));
    let rpc = meta.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let content = rpc["result"]["content"].as_array().unwrap();
    assert_eq!(content.len(), 1);
    let text = content[0]["text"].as_str().unwrap();
    assert!(
        text.starts_with(
            "--- /project/pic.png ---\npath: /project/pic.png\ntype: file\nsize: 68 B\nmodified: "
        ),
        "{text}"
    );
    assert!(
        text.ends_with("\n(file contents need the Read files permission)"),
        "{text}"
    );
    assert_no_physical_leak(text, &fixture.root);
    server.set_live(read_browse_live());

    // More than 20 matches is reported rather than silently cut.
    let many = fixture.root.join("many");
    std::fs::create_dir_all(&many).unwrap();
    for index in 0..21 {
        std::fs::write(many.join(format!("match-{index:02}.txt")), b"x\n").unwrap();
    }
    let overflow = server.call(
        json!(9),
        "read",
        json!({ "paths": ["/project/many/*.txt"] }),
    );
    let rpc = overflow.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("/project/many/*.txt: more than 20 matches, narrow the pattern"),
        "{text}"
    );
    assert!(
        text.contains("--- /project/many/match-00.txt — lines 1-1 of 1"),
        "{text}"
    );
    assert!(!text.contains("match-20.txt"), "{text}");

    // Expansion stops at 40 targets across all requested paths.
    let three = fixture.root.join("three");
    std::fs::create_dir_all(&three).unwrap();
    for index in 0..3 {
        std::fs::write(three.join(format!("t{index}.txt")), b"x\n").unwrap();
    }
    let paths: Vec<String> = (0..15).map(|_| "/project/three/*.txt".to_owned()).collect();
    let capped = server.call(json!(10), "read", json!({ "paths": paths }));
    let rpc = capped.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("(stopped expanding at 40 paths)"), "{text}");

    // An exhausted glob scan is reported instead of claiming there were no matches.
    let broad = fixture.root.join("glob-scan-cap");
    std::fs::create_dir_all(&broad).unwrap();
    for index in 0..5_000 {
        std::fs::write(broad.join(format!("{index:05}.txt")), b"").unwrap();
    }
    std::fs::write(
        broad.join("zzzzz.needle.ts"),
        b"export const needle = true;\n",
    )
    .unwrap();
    let scan = server.call(
        json!(11),
        "read",
        json!({ "paths": ["/project/glob-scan-cap/**/*.needle.ts"] }),
    );
    let rpc = scan.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("/project/glob-scan-cap/**/*.needle.ts: glob scan stopped after 5000 entries before finding a match; narrow the pattern or start from a deeper folder"),
        "{text}"
    );
    assert!(!text.contains(": no matches"), "{text}");
}

#[test]
fn read_argument_validation_partial_failures_and_budget_refusals() {
    let fixture = Fixture::new("args");
    let server = TestServer::start(fixture.backend.clone(), read_browse_live());

    let missing_paths = server.call(json!(1), "read", json!({}));
    let rpc = missing_paths.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "Invalid arguments for read: paths is required"
    );

    let empty = server.call(json!(2), "read", json!({ "paths": [] }));
    assert_eq!(
        empty.sse_json()["result"]["content"][0]["text"],
        "Invalid arguments for read: paths must contain 1 to 20 entries"
    );

    let extra = server.call(
        json!(3),
        "read",
        json!({ "paths": ["/project/a.txt"], "extra": true }),
    );
    assert_eq!(
        extra.sse_json()["result"]["content"][0]["text"],
        "Invalid arguments for read: unexpected property"
    );

    let bad_range = server.call(
        json!(4),
        "read",
        json!({ "paths": ["/project/a.txt"], "start_line": 0 }),
    );
    assert_eq!(
        bad_range.sse_json()["result"]["content"][0]["text"],
        "Invalid arguments for read: start_line is out of range"
    );

    let bad_limit = server.call(
        json!(5),
        "read",
        json!({ "paths": ["/project/a.txt"], "max_bytes": 1 }),
    );
    let rpc = bad_limit.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(
        text,
        "--- /project/a.txt — ERROR ---\nfull text exceeds read budget"
    );

    let past_end = server.call(
        json!(6),
        "read",
        json!({ "paths": ["/project/a.txt"], "start_line": 10 }),
    );
    let rpc = past_end.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with(
            "--- /project/a.txt — no lines in that range; the file has 3, 17 B, modified "
        ),
        "{text}"
    );
    assert!(!text.contains("\n1\t"), "{text}");

    // Partial multi-read keeps the useful file and reports the stale one.
    let partial = server.call(
        json!(7),
        "read",
        json!({ "paths": ["/project/missing.txt", "/project/a.txt"] }),
    );
    let rpc = partial.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("--- /project/missing.txt — ERROR ---\nfile not found\n\n--- /project/a.txt — lines 1-3 of 3"),
        "{text}"
    );
    assert!(text.contains("\n1\talpha\n2\tbeta\n3\tgamma"), "{text}");

    // A range applied to several files is stated out loud.
    let ranged = server.call(
        json!(8),
        "read",
        json!({ "paths": ["/project/a.txt", "/project/sub/b.txt"], "start_line": 1, "end_line": 1 }),
    );
    let rpc = ranged.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("(start_line/end_line applied to each of the 2 files this call resolved to; every header states the lines actually returned)"),
        "{text}"
    );
    assert!(
        text.contains("\n1\talpha\n(more lines follow — continue from line 2)"),
        "{text}"
    );
    assert!(text.contains("\n1\tnested"), "{text}");
}

#[test]
fn auth_is_not_weakened_with_the_real_backend() {
    let fixture = Fixture::new("auth");
    let server = TestServer::start(fixture.backend.clone(), read_browse_live());
    let body = call_body(json!(1), "read", json!({ "paths": ["/project/a.txt"] }));
    let wrong_token = "Z".repeat(43);

    for path in [
        "/mcp/core/wrong-token".to_owned(),
        format!("/mcp/core/{wrong_token}"),
        format!("/mcp/desktop/{CORE}"),
        format!("/mcp/core/{DESKTOP}"),
        "/mcp/core".to_owned(),
        "/".to_owned(),
    ] {
        let response = server.post(&path, &body);
        assert_eq!(response.status, 404, "{path}");
        assert_eq!(response.json(), json!({ "error": "not_found" }), "{path}");
        assert!(!response.text().contains("alpha"), "{path}");
    }

    // The Desktop surface never exposes Core tools, even with its own token.
    let desktop = server.post(&server.desktop_path(), &body);
    assert_eq!(desktop.status, 200);
    let rpc = desktop.sse_json();
    assert_eq!(rpc["error"]["code"], -32602);
    assert_eq!(rpc["error"]["message"], "Tool read not found");
    assert!(!desktop.text().contains("alpha"));

    // Non-loopback Host and Origin are still refused.
    let bad_host = post_json(
        server.port(),
        "files.example.com",
        &server.core_path(),
        &body,
    );
    assert_eq!(bad_host.status, 403);
    assert_eq!(bad_host.json(), json!({ "error": "forbidden_host" }));
    let bad_origin = server.post_headers(
        &server.core_path(),
        &body,
        &[("Origin", "https://evil.example.com")],
    );
    assert_eq!(bad_origin.status, 403);
    assert_eq!(bad_origin.json(), json!({ "error": "forbidden_origin" }));

    // The protected-resource metadata route still works and names the Core URL.
    let metadata = get(
        server.port(),
        &server.host(),
        server.server.core_metadata_url(),
    );
    assert_eq!(metadata.status, 200);
    assert_eq!(metadata.json()["resource"], server.server.core_url());
}

struct EchoHandler;

impl JobHandler for EchoHandler {
    fn execute(&self, _ctx: &JobContext, payload: &[u8]) -> JobCompletion {
        JobCompletion::succeeded(format!("echo:{}", String::from_utf8_lossy(payload)))
    }
}

#[test]
fn job_submission_and_status_are_wired_to_the_job_runtime() {
    let fixture = Fixture::new("jobs");
    let profile = TempProfile::new("jobs");
    let mut handlers = HandlerRegistry::new();
    handlers.register("test.echo", EchoHandler).unwrap();
    let (runtime, report) = JobRuntime::open(
        &profile.0,
        Mode::CreateNew,
        RuntimeConfig::new(1).with_poll_interval_ms(10),
        handlers,
    )
    .expect("job runtime opens");
    assert!(report.is_empty());
    let runtime = Arc::new(runtime);
    let backend =
        NativeCoreBackend::new(Arc::clone(&fixture.roots)).with_jobs(Arc::clone(&runtime));

    let submitted = backend
        .submit_job(
            SubmitRequest::new("key-1", "test.echo", EffectClass::ReadOnly)
                .with_payload(b"hello".to_vec()),
        )
        .expect("submit");
    assert!(submitted.created);
    assert_eq!(submitted.job.id, "job-1");
    assert_eq!(submitted.job.payload, b"hello".to_vec());

    let finished = wait_for_state(&backend, "job-1", JobState::Succeeded);
    assert_eq!(finished.outcome_code.as_deref(), Some("succeeded"));
    assert_eq!(finished.outcome_detail.as_deref(), Some("echo:hello"));
    assert_eq!(finished.payload, b"hello".to_vec());

    // Idempotent duplicate returns the same job; a conflicting payload is refused.
    let duplicate = backend
        .submit_job(
            SubmitRequest::new("key-1", "test.echo", EffectClass::ReadOnly)
                .with_payload(b"hello".to_vec()),
        )
        .expect("duplicate submit");
    assert!(!duplicate.created);
    assert_eq!(duplicate.job.id, "job-1");
    let conflict = backend.submit_job(
        SubmitRequest::new("key-1", "test.echo", EffectClass::ReadOnly)
            .with_payload(b"different".to_vec()),
    );
    assert_eq!(conflict, Err(JobError::Conflict));

    assert_eq!(backend.job_status("job-999"), Ok(None));
    let listed = backend.list_jobs(10).expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "job-1");
    let cancelled = backend.cancel_job("job-1").expect("cancel");
    assert!(matches!(cancelled, CancelOutcome::AlreadyTerminal(_)));

    // The MCP server wired to the same backend still serves read and never
    // invents a job tool.
    let server = TestServer::start(backend.clone(), all_on_live());
    let read = server.call(json!(1), "read", json!({ "paths": ["/project/a.txt"] }));
    let text = read.sse_json()["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text.contains("\n1\talpha"), "{text}");
    let exec = server.call(json!(2), "exec_command", json!({ "cmd": "echo hi" }));
    let rpc = exec.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("TOOL_UNAVAILABLE: exec_command")
    );
    assert_eq!(backend.list_jobs(10).expect("list").len(), 1);

    runtime.shutdown();

    // Without a wired runtime the job API fails closed.
    let no_jobs = NativeCoreBackend::new(Arc::clone(&fixture.roots));
    assert_eq!(no_jobs.job_runtime().err(), Some(JobError::Unavailable));
    assert_eq!(
        no_jobs.submit_job(SubmitRequest::new(
            "key-2",
            "test.echo",
            EffectClass::ReadOnly
        )),
        Err(JobError::Unavailable)
    );
    assert_eq!(no_jobs.job_status("job-1"), Err(JobError::Unavailable));
    assert_eq!(no_jobs.list_jobs(10), Err(JobError::Unavailable));
    assert_eq!(no_jobs.cancel_job("job-1"), Err(JobError::Unavailable));
}
