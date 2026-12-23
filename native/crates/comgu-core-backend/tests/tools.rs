#![forbid(unsafe_code)]
#[path = "support/mod.rs"]
mod support;

use comgu_core_backend::NativeCoreBackend;
use comgu_files::ApprovedRoots;
use comgu_mcp_server::{EffectiveCapabilities, LiveContext};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use support::*;

struct Fixture {
    scratch: Scratch,
    root: PathBuf,
    backend: NativeCoreBackend,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let scratch = Scratch::new(label);
        let root = scratch.dir("project");
        scratch.file("project/a.txt", b"alpha\nbeta\ngamma\n");
        scratch.file("project/sub/b.txt", b"nested\n");
        scratch.file("project/pic.png", &tiny_png());
        let roots = Arc::new(ApprovedRoots::new());
        roots.add_root("project", &root).unwrap();
        let backend = NativeCoreBackend::new(roots);
        Self {
            scratch,
            root,
            backend,
        }
    }
}

#[test]
fn view_image_returns_an_image_block_and_refuses_bad_inputs() {
    let fixture = Fixture::new("view-image");
    std::fs::write(
        fixture.root.join("broken.png"),
        b"\x89PNG\r\n\x1a\nnot really",
    )
    .unwrap();
    std::fs::write(
        fixture.root.join("huge.png"),
        vec![0u8; 8 * 1024 * 1024 + 1],
    )
    .unwrap();
    let server = TestServer::start(fixture.backend.clone(), read_browse_live());

    let init = server.initialize();
    assert_eq!(init.status, 200);
    let list = server.list(false);
    assert_eq!(tool_names(&list), ["read", "view_image", "find"]);

    let call = server.call(
        json!(11),
        "view_image",
        json!({ "path": "/project/pic.png" }),
    );
    assert_eq!(call.status, 200);
    assert_eq!(call.media(), Some("text/event-stream"));
    let rpc = call.sse_json();
    assert_eq!(rpc["id"], 11);
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let content = rpc["result"]["content"].as_array().unwrap();
    assert_eq!(content.len(), 1);
    assert_eq!(content[0]["type"], "image");
    assert_eq!(content[0]["mimeType"], "image/png");
    assert_eq!(content[0]["data"], tiny_png_base64());
    assert_no_physical_leak(&call.text(), &fixture.root);

    let native_path = native(&fixture.root.join("pic.png"));
    let native_call = server.call(json!(12), "view_image", json!({ "path": native_path }));
    let rpc = native_call.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    assert_eq!(rpc["result"]["content"][0]["data"], tiny_png_base64());
    assert_no_physical_leak(&native_call.text(), &fixture.root);

    let modern = server.modern_call(
        json!("m1"),
        "view_image",
        json!({ "path": "/project/pic.png" }),
    );
    assert_eq!(modern.status, 200);
    assert_eq!(modern.media(), Some("application/json"));
    let rpc = modern.json();
    assert_eq!(rpc["result"]["resultType"], "complete");
    assert_eq!(rpc["result"]["content"][0]["type"], "image");
    assert_eq!(rpc["result"]["content"][0]["mimeType"], "image/png");

    let invalid = server.call(
        json!(13),
        "view_image",
        json!({ "path": "/project/broken.png" }),
    );
    let rpc = invalid.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "unable to process image: invalid or unsupported image data"
    );
    assert_no_physical_leak(&invalid.text(), &fixture.root);

    let huge = server.call(
        json!(14),
        "view_image",
        json!({ "path": "/project/huge.png" }),
    );
    let rpc = huge.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("unable to read image at `/project/huge.png`: image is too large to return (8.0 MB; limit 6.0 MB)"),
        "{text}"
    );
    assert_no_physical_leak(text, &fixture.root);

    let outside = server.call(json!(15), "view_image", json!({ "path": "/etc/passwd" }));
    let rpc = outside.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("unable to locate image at `the requested path`: "),
        "{text}"
    );
    assert!(text.contains("Approved roots: /project"), "{text}");
    assert_no_physical_leak(text, &fixture.root);

    let traversal = server.call(
        json!(16),
        "view_image",
        json!({ "path": "/project/../secret.png" }),
    );
    let rpc = traversal.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("path traversal (\"..\") is not allowed"),
        "{text}"
    );
    assert_no_physical_leak(text, &fixture.root);

    let missing = server.call(
        json!(17),
        "view_image",
        json!({ "path": "/project/missing.png" }),
    );
    let rpc = missing.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("unable to locate image at `/project/missing.png`: "),
        "{text}"
    );
    assert_no_physical_leak(text, &fixture.root);

    let folder = server.call(json!(18), "view_image", json!({ "path": "/project/sub" }));
    let rpc = folder.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "image path `/project/sub` is not a file"
    );

    let missing_arg = server.call(json!(19), "view_image", json!({}));
    assert_eq!(
        missing_arg.sse_json()["result"]["content"][0]["text"],
        "Invalid arguments for view_image: path is required"
    );
    let extra = server.call(
        json!(20),
        "view_image",
        json!({ "path": "/project/pic.png", "detail": "original" }),
    );
    assert_eq!(
        extra.sse_json()["result"]["content"][0]["text"],
        "Invalid arguments for view_image: unexpected property"
    );

    server.set_live(LiveContext::default());
    let refused = server.call(
        json!(21),
        "view_image",
        json!({ "path": "/project/pic.png" }),
    );
    let rpc = refused.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("TOOL_DISABLED: view_image is disabled")
    );
}

#[test]
fn apply_patch_applies_hunks_and_refuses_capability_and_traversal() {
    let fixture = Fixture::new("apply-patch");
    std::fs::write(fixture.root.join("old.txt"), b"old\n").unwrap();
    std::fs::write(fixture.scratch.path.join("secret.txt"), b"secret\n").unwrap();
    let server = TestServer::start(fixture.backend.clone(), mutation_live());

    let init = server.initialize();
    assert_eq!(init.status, 200);

    let add = server.call(
        json!(11),
        "apply_patch",
        json!({ "patch": "*** Begin Patch\n*** Add File: /project/hello.txt\n+hello\n+world\n*** End Patch" }),
    );
    let rpc = add.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("Exit code: 0"), "{text}");
    assert!(
        text.contains("Success. Updated the following files:\nA /project/hello.txt\n"),
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("hello.txt")).unwrap(),
        "hello\nworld\n"
    );
    assert_no_physical_leak(text, &fixture.root);

    let update = server.call(
        json!(12),
        "apply_patch",
        json!({ "patch": "*** Begin Patch\n*** Update File: /project/a.txt\n@@\n alpha\n-beta\n+BETA\n gamma\n*** End Patch" }),
    );
    let rpc = update.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("M /project/a.txt"), "{text}");
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("a.txt")).unwrap(),
        "alpha\nBETA\ngamma\n"
    );

    let delete = server.call(
        json!(13),
        "apply_patch",
        json!({ "patch": "*** Begin Patch\n*** Delete File: /project/hello.txt\n*** End Patch" }),
    );
    let rpc = delete.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("D /project/hello.txt"), "{text}");
    assert!(!fixture.root.join("hello.txt").exists());

    let rename = server.call(
        json!(14),
        "apply_patch",
        json!({ "patch": "*** Begin Patch\n*** Update File: /project/old.txt\n*** Move to: /project/new.txt\n@@\n-old\n+new\n*** End Patch" }),
    );
    let rpc = rename.sse_json();
    assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("M /project/new.txt"), "{text}");
    assert!(!fixture.root.join("old.txt").exists());
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("new.txt")).unwrap(),
        "new\n"
    );

    let modern = server.modern_call(
        json!("m1"),
        "apply_patch",
        json!({ "patch": "*** Begin Patch\n*** Update File: /project/a.txt\n@@\n alpha\n-BETA\n+beta\n gamma\n*** End Patch" }),
    );
    assert_eq!(modern.status, 200);
    assert_eq!(modern.media(), Some("application/json"));
    let rpc = modern.json();
    assert_eq!(rpc["result"]["resultType"], "complete");
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("M /project/a.txt")
    );
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("a.txt")).unwrap(),
        "alpha\nbeta\ngamma\n"
    );

    // Capability refusal: Create off refuses an Add hunk without touching disk.
    server.set_live(LiveContext {
        capabilities: EffectiveCapabilities {
            create: false,
            edit: true,
            move_file: true,
            delete_file: true,
            ..Default::default()
        },
    });
    let refused_add = server.call(
        json!(15),
        "apply_patch",
        json!({ "patch": "*** Begin Patch\n*** Add File: /project/blocked.txt\n+no\n*** End Patch" }),
    );
    let rpc = refused_add.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "TOOL_DISABLED: this patch adds a file but Create files and folders is disabled."
    );
    assert!(!fixture.root.join("blocked.txt").exists());

    // Capability refusal: Edit off refuses an Update hunk.
    server.set_live(LiveContext {
        capabilities: EffectiveCapabilities {
            create: true,
            edit: false,
            move_file: true,
            delete_file: true,
            ..Default::default()
        },
    });
    let refused_update = server.call(
        json!(16),
        "apply_patch",
        json!({ "patch": "*** Begin Patch\n*** Update File: /project/a.txt\n@@\n-alpha\n+ALPHA\n*** End Patch" }),
    );
    let rpc = refused_update.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "TOOL_DISABLED: this patch updates a file but Edit files is disabled."
    );
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("a.txt")).unwrap(),
        "alpha\nbeta\ngamma\n"
    );

    // Traversal refusal: the patch never reaches the file outside the root.
    server.set_live(mutation_live());
    let traversal = server.call(
        json!(17),
        "apply_patch",
        json!({ "patch": "*** Begin Patch\n*** Update File: /project/../secret.txt\n@@\n-secret\n+stolen\n*** End Patch" }),
    );
    let rpc = traversal.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("path traversal (\"..\") is not allowed"),
        "{text}"
    );
    assert_no_physical_leak(text, &fixture.root);
    assert_eq!(
        std::fs::read_to_string(fixture.scratch.path.join("secret.txt")).unwrap(),
        "secret\n"
    );

    let malformed = server.call(
        json!(18),
        "apply_patch",
        json!({ "patch": "just some text" }),
    );
    let rpc = malformed.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "apply_patch verification failed: invalid patch: The first line of the patch must be '*** Begin Patch'"
    );

    let missing_arg = server.call(json!(19), "apply_patch", json!({}));
    assert_eq!(
        missing_arg.sse_json()["result"]["content"][0]["text"],
        "Invalid arguments for apply_patch: patch is required"
    );
    let extra = server.call(
        json!(20),
        "apply_patch",
        json!({ "patch": "*** Begin Patch\n*** End Patch", "workdir": "/project" }),
    );
    assert_eq!(
        extra.sse_json()["result"]["content"][0]["text"],
        "Invalid arguments for apply_patch: unexpected property"
    );

    // Live guard: all mutation capabilities off refuses before dispatch.
    server.set_live(LiveContext::default());
    let guarded = server.call(
        json!(21),
        "apply_patch",
        json!({ "patch": "*** Begin Patch\n*** Add File: /project/blocked.txt\n+no\n*** End Patch" }),
    );
    let rpc = guarded.sse_json();
    assert_eq!(rpc["result"]["isError"], true);
    assert!(
        rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("TOOL_DISABLED: apply_patch is disabled")
    );
    assert!(!fixture.root.join("blocked.txt").exists());
}

#[test]
fn small_image_and_patch_latency_probe() {
    let fixture = Fixture::new("latency");
    let server = TestServer::start(fixture.backend.clone(), all_on_live());
    assert_eq!(server.initialize().status, 200);

    let iterations = 10u32;
    let started = Instant::now();
    for index in 0..iterations {
        let response = server.call(
            json!(index + 1),
            "view_image",
            json!({ "path": "/project/pic.png" }),
        );
        let rpc = response.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    }
    let view_avg_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(iterations);

    let started = Instant::now();
    for index in 0..iterations {
        let (old, new) = if index % 2 == 0 {
            ("beta", "BETA")
        } else {
            ("BETA", "beta")
        };
        let patch = format!(
            "*** Begin Patch\n*** Update File: /project/a.txt\n@@\n alpha\n-{old}\n+{new}\n gamma\n*** End Patch"
        );
        let response = server.call(json!(100 + index), "apply_patch", json!({ "patch": patch }));
        let rpc = response.sse_json();
        assert!(rpc["result"].get("isError").is_none(), "{rpc}");
    }
    let patch_avg_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(iterations);
    eprintln!(
        "latency_probe view_image_avg_ms={view_avg_ms:.2} apply_patch_avg_ms={patch_avg_ms:.2}"
    );
    assert!(
        view_avg_ms < 1000.0,
        "view_image too slow: {view_avg_ms} ms"
    );
    assert!(
        patch_avg_ms < 1000.0,
        "apply_patch too slow: {patch_avg_ms} ms"
    );
}
