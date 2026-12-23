#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use comgu_files::{ApprovedRoots, FileEngine};
use comgu_patch::{
    Capabilities, ChangeKind, Hunk, MAX_PATCH_BYTES, PatchResult, apply_patch, parse_patch,
};

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = match std::env::var_os("COMGU_TEST_TMP") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => std::env::temp_dir(),
        };
        fs::create_dir_all(&base).unwrap();
        let path = base.join(format!(
            "comgu-patch-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }

    fn dir(&self, rel: &str) -> PathBuf {
        let path = self.path.join(rel);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn all_caps() -> Capabilities {
    Capabilities {
        create: true,
        edit: true,
        move_file: true,
        delete_file: true,
    }
}

fn engine_for(root: &Path) -> FileEngine<Arc<ApprovedRoots>> {
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", root).unwrap();
    FileEngine::new(roots)
}

fn assert_no_leak(text: &str, root: &Path) {
    let raw = root.to_string_lossy().into_owned();
    assert!(!text.contains(&raw), "leaked physical root {raw:?}: {text}");
    if let Ok(canonical) = fs::canonicalize(root) {
        let canonical = canonical.to_string_lossy().into_owned();
        assert!(
            !text.contains(&canonical),
            "leaked canonical root {canonical:?}: {text}"
        );
        let stripped = canonical.strip_prefix(r"\\?\").unwrap_or(&canonical);
        assert!(
            !text.contains(stripped),
            "leaked canonical root {stripped:?}: {text}"
        );
    }
}

fn apply(engine: &FileEngine<Arc<ApprovedRoots>>, patch: &str) -> PatchResult {
    apply_patch(engine, patch, all_caps())
}

#[test]
fn parser_accepts_environment_id_and_heredoc_wrapper() {
    let parsed = parse_patch(
        "*** Begin Patch\n*** Environment ID: remote-test\n*** Add File: hello.txt\n+hello\n*** End Patch",
    )
    .unwrap();
    assert_eq!(parsed.environment_id.as_deref(), Some("remote-test"));
    assert_eq!(parsed.hunks.len(), 1);
    assert_eq!(
        parsed.hunks[0],
        Hunk::AddFile {
            path: "hello.txt".to_owned(),
            contents: "hello\n".to_owned(),
        }
    );

    let heredoc =
        parse_patch("<<'EOF'\n*** Begin Patch\n*** Add File: a.txt\n+one\n*** End Patch\nEOF")
            .unwrap();
    assert_eq!(heredoc.hunks.len(), 1);
    assert_eq!(heredoc.environment_id, None);

    let error = parse_patch("just some text").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid patch: The first line of the patch must be '*** Begin Patch'"
    );
    let empty_update =
        parse_patch("*** Begin Patch\n*** Update File: /project/a.txt\n*** End Patch").unwrap_err();
    assert_eq!(
        empty_update.message(),
        "invalid hunk at line 2, Update file hunk for path '/project/a.txt' is empty"
    );
}

#[test]
fn add_update_delete_and_move_hunks_apply_on_a_temp_root() {
    let scratch = Scratch::new("basic");
    let root = scratch.dir("project");
    scratch.file("project/a.txt", b"alpha\nbeta\ngamma\n");
    scratch.file("project/old.txt", b"old\n");
    let engine = engine_for(&root);

    let add = apply(
        &engine,
        "*** Begin Patch\n*** Add File: /project/hello.txt\n+hello\n+world\n*** End Patch",
    );
    assert!(!add.is_error, "{}", add.text);
    assert!(add.text.contains("Exit code: 0"), "{}", add.text);
    assert!(
        add.text
            .contains("Success. Updated the following files:\nA /project/hello.txt\n"),
        "{}",
        add.text
    );
    assert_eq!(
        fs::read_to_string(root.join("hello.txt")).unwrap(),
        "hello\nworld\n"
    );
    assert_eq!(
        add.changes,
        vec![comgu_patch::AppliedChange {
            path: "/project/hello.txt".to_owned(),
            kind: ChangeKind::Add,
        }]
    );

    let update = apply(
        &engine,
        "*** Begin Patch\n*** Update File: /project/a.txt\n@@\n alpha\n-beta\n+BETA\n gamma\n*** End Patch",
    );
    assert!(!update.is_error, "{}", update.text);
    assert!(update.text.contains("M /project/a.txt"), "{}", update.text);
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "alpha\nBETA\ngamma\n"
    );

    let delete = apply(
        &engine,
        "*** Begin Patch\n*** Delete File: /project/hello.txt\n*** End Patch",
    );
    assert!(!delete.is_error, "{}", delete.text);
    assert!(
        delete.text.contains("D /project/hello.txt"),
        "{}",
        delete.text
    );
    assert!(!root.join("hello.txt").exists());

    let rename = apply(
        &engine,
        "*** Begin Patch\n*** Update File: /project/old.txt\n*** Move to: /project/new.txt\n@@\n-old\n+new\n*** End Patch",
    );
    assert!(!rename.is_error, "{}", rename.text);
    assert!(
        rename.text.contains("M /project/new.txt"),
        "{}",
        rename.text
    );
    assert!(!root.join("old.txt").exists());
    assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "new\n");
    assert_eq!(
        rename.changes,
        vec![comgu_patch::AppliedChange {
            path: "/project/old.txt".to_owned(),
            kind: ChangeKind::Update {
                move_path: Some("/project/new.txt".to_owned()),
            },
        }]
    );
    assert_no_leak(&add.text, &root);
    assert_no_leak(&update.text, &root);
    assert_no_leak(&delete.text, &root);
    assert_no_leak(&rename.text, &root);
}

#[test]
fn relative_paths_resolve_against_the_single_approved_root() {
    let scratch = Scratch::new("relative");
    let root = scratch.dir("project");
    let engine = engine_for(&root);

    let result = apply(
        &engine,
        "*** Begin Patch\n*** Add File: nested/hello.txt\n+hi\n*** End Patch",
    );
    assert!(!result.is_error, "{}", result.text);
    assert!(
        result.text.contains("A /project/nested/hello.txt"),
        "{}",
        result.text
    );
    assert_eq!(
        fs::read_to_string(root.join("nested/hello.txt")).unwrap(),
        "hi\n"
    );

    let multiple = Arc::new(ApprovedRoots::new());
    let other = scratch.dir("other");
    multiple.add_root("project", &root).unwrap();
    multiple.add_root("other", &other).unwrap();
    let multi_engine = FileEngine::new(multiple);
    let refused = apply(
        &multi_engine,
        "*** Begin Patch\n*** Add File: hello.txt\n+hi\n*** End Patch",
    );
    assert!(refused.is_error);
    assert!(
        refused
            .text
            .starts_with("WORKSPACE_SCOPE_REQUIRED: multiple folders are enabled."),
        "{}",
        refused.text
    );

    let empty_engine = FileEngine::new(Arc::new(ApprovedRoots::new()));
    let no_roots = apply(
        &empty_engine,
        "*** Begin Patch\n*** Add File: /project/hello.txt\n+hi\n*** End Patch",
    );
    assert!(no_roots.is_error);
    assert_eq!(
        no_roots.text,
        "No folder is approved, so there is nowhere to apply the patch."
    );
}

#[test]
fn capability_checks_refuse_each_hunk_kind() {
    let scratch = Scratch::new("caps");
    let root = scratch.dir("project");
    scratch.file("project/a.txt", b"alpha\n");
    scratch.file("project/existing.txt", b"old\n");
    scratch.file("project/source.txt", b"source\n");
    scratch.file("project/dest.txt", b"dest\n");
    let engine = engine_for(&root);

    let add_patch = "*** Begin Patch\n*** Add File: /project/new.txt\n+new\n*** End Patch";
    let delete_patch = "*** Begin Patch\n*** Delete File: /project/a.txt\n*** End Patch";
    let update_patch =
        "*** Begin Patch\n*** Update File: /project/a.txt\n@@\n-alpha\n+ALPHA\n*** End Patch";
    let move_patch = "*** Begin Patch\n*** Update File: /project/source.txt\n*** Move to: /project/moved.txt\n@@\n-source\n+source\n*** End Patch";

    let no_create = Capabilities {
        create: false,
        ..all_caps()
    };
    let result = apply_patch(&engine, add_patch, no_create);
    assert!(result.is_error);
    assert_eq!(
        result.text,
        "TOOL_DISABLED: this patch adds a file but Create files and folders is disabled."
    );

    let no_delete = Capabilities {
        delete_file: false,
        ..all_caps()
    };
    let result = apply_patch(&engine, delete_patch, no_delete);
    assert!(result.is_error);
    assert_eq!(
        result.text,
        "TOOL_DISABLED: this patch deletes a file but Delete files is disabled."
    );

    let no_edit = Capabilities {
        edit: false,
        ..all_caps()
    };
    let result = apply_patch(&engine, update_patch, no_edit);
    assert!(result.is_error);
    assert_eq!(
        result.text,
        "TOOL_DISABLED: this patch updates a file but Edit files is disabled."
    );

    let no_move = Capabilities {
        move_file: false,
        ..all_caps()
    };
    let result = apply_patch(&engine, move_patch, no_move);
    assert!(result.is_error);
    assert_eq!(
        result.text,
        "TOOL_DISABLED: this patch moves a file but Move / rename is disabled."
    );

    let replace_add = "*** Begin Patch\n*** Add File: /project/existing.txt\n+new\n*** End Patch";
    let result = apply_patch(&engine, replace_add, no_edit);
    assert!(result.is_error);
    assert_eq!(
        result.text,
        "TOOL_DISABLED: this patch replaces an existing file but Edit files is disabled."
    );
    assert_eq!(
        fs::read_to_string(root.join("existing.txt")).unwrap(),
        "old\n"
    );

    let replace_move = "*** Begin Patch\n*** Update File: /project/source.txt\n*** Move to: /project/dest.txt\n@@\n source\n*** End Patch";
    let result = apply_patch(&engine, replace_move, no_edit);
    assert!(result.is_error);
    assert_eq!(
        result.text,
        "TOOL_DISABLED: this patch replaces an existing move destination but Edit files is disabled."
    );

    let none = Capabilities::default();
    let result = apply_patch(&engine, add_patch, none);
    assert!(result.is_error);
    assert_eq!(
        result.text,
        "TOOL_DISABLED: apply_patch is disabled by the current ComGu permissions. Ask the user to enable changing files in the app."
    );
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "alpha\n");
}

#[test]
fn traversal_and_outside_root_paths_are_refused_path_free() {
    let scratch = Scratch::new("traversal");
    let root = scratch.dir("project");
    scratch.file("project/a.txt", b"alpha\n");
    scratch.file("secret.txt", b"secret\n");
    let engine = engine_for(&root);

    for patch in [
        "*** Begin Patch\n*** Update File: /project/../secret.txt\n@@\n-secret\n+stolen\n*** End Patch",
        "*** Begin Patch\n*** Update File: ../secret.txt\n@@\n-secret\n+stolen\n*** End Patch",
        "*** Begin Patch\n*** Delete File: /project/../secret.txt\n*** End Patch",
        "*** Begin Patch\n*** Add File: /project/../new.txt\n+new\n*** End Patch",
    ] {
        let result = apply(&engine, patch);
        assert!(result.is_error, "{patch}: {}", result.text);
        assert!(
            result
                .text
                .contains("path traversal (\"..\") is not allowed"),
            "{patch}: {}",
            result.text
        );
        assert_no_leak(&result.text, &root);
    }
    assert_eq!(
        fs::read_to_string(scratch.path.join("secret.txt")).unwrap(),
        "secret\n"
    );
    assert!(!scratch.path.join("new.txt").exists());

    // A leading-slash path whose first segment is not an approved alias is a
    // virtual unknown root on Windows; on Unix the same spelling is a native
    // absolute path outside every approved root, so the engine refuses it as
    // native-outside. Both are fail-closed and path-free.
    let etc_patch = "*** Begin Patch\n*** Update File: /etc/passwd\n@@\n-a\n+b\n*** End Patch";
    let etc = apply(&engine, etc_patch);
    assert!(etc.is_error);
    if cfg!(windows) {
        assert!(etc.text.contains("unknown root \"/etc\""), "{}", etc.text);
    } else {
        assert!(
            etc.text
                .contains("native path is not inside an approved folder"),
            "{}",
            etc.text
        );
    }
    assert_no_leak(&etc.text, &root);

    let native_outside = if cfg!(windows) {
        r"C:\Windows\win.ini"
    } else {
        "/usr/bin/env"
    };
    let outside = apply(
        &engine,
        &format!("*** Begin Patch\n*** Update File: {native_outside}\n@@\n-a\n+b\n*** End Patch"),
    );
    assert!(outside.is_error);
    assert!(
        outside
            .text
            .contains("native path is not inside an approved folder"),
        "{}",
        outside.text
    );
    assert_no_leak(&outside.text, &root);
}

#[test]
fn fuzzy_unicode_punctuation_and_line_endings_match_v4() {
    let scratch = Scratch::new("unicode");
    let root = scratch.dir("project");
    scratch.file(
        "project/unicode.py",
        "import asyncio  # local import – avoids top‑level dep\n".as_bytes(),
    );
    let engine = engine_for(&root);
    let result = apply(
        &engine,
        "*** Begin Patch\n*** Update File: /project/unicode.py\n@@\n-import asyncio  # local import - avoids top-level dep\n+import asyncio  # HELLO\n*** End Patch",
    );
    assert!(!result.is_error, "{}", result.text);
    assert_eq!(
        fs::read_to_string(root.join("unicode.py")).unwrap(),
        "import asyncio  # HELLO\n"
    );

    let mixed = scratch.dir("mixed");
    scratch.file("mixed/mixed.txt", b"a\r\nb\nc\r");
    let mixed_engine = engine_for(&mixed);
    let caps = Capabilities {
        create: false,
        edit: false,
        move_file: true,
        delete_file: false,
    };
    let result = apply_patch(
        &mixed_engine,
        "*** Begin Patch\n*** Update File: /project/mixed.txt\n*** Move to: /project/moved.txt\n@@\n a\n b\n c\n*** End Patch",
        caps,
    );
    assert!(!result.is_error, "{}", result.text);
    assert_eq!(fs::read(mixed.join("moved.txt")).unwrap(), b"a\r\nb\nc\r");
    assert!(!mixed.join("mixed.txt").exists());
}

#[test]
fn eof_insertion_and_repeated_hunks_match_v4() {
    let scratch = Scratch::new("repeat");
    let root = scratch.dir("project");
    scratch.file("project/eof.txt", b"foo\nbar\nbaz\n");
    scratch.file(
        "project/sample.ts",
        b"const a = 1;\nconst b = 2;\nconst c = 3;\nconst z = 4;\n",
    );
    scratch.file("project/ordered.txt", b"alpha\nbeta\ngamma\n");
    scratch.file("project/chained.txt", b"one\ntwo\n");
    scratch.file("project/notes.md", b"old heading\nold body\n");
    let engine = engine_for(&root);

    let eof = apply(
        &engine,
        "*** Begin Patch\n*** Update File: /project/eof.txt\n@@\n+quux\n*** End of File\n*** End Patch",
    );
    assert!(!eof.is_error, "{}", eof.text);
    assert_eq!(
        fs::read_to_string(root.join("eof.txt")).unwrap(),
        "foo\nbar\nbaz\nquux\n"
    );

    let two_headers = apply(
        &engine,
        "*** Begin Patch\n*** Update File: /project/sample.ts\n@@\n const a = 1;\n-const b = 2;\n+const b = 22;\n*** Update File: /project/sample.ts\n@@\n const c = 3;\n-const z = 4;\n+const z = 44;\n*** End Patch",
    );
    assert!(!two_headers.is_error, "{}", two_headers.text);
    assert_eq!(
        fs::read_to_string(root.join("sample.ts")).unwrap(),
        "const a = 1;\nconst b = 22;\nconst c = 3;\nconst z = 44;\n"
    );

    let ordered = apply(
        &engine,
        "*** Begin Patch\n*** Update File: /project/ordered.txt\n@@\n beta\n-gamma\n+gamma-edited\n*** Update File: /project/ordered.txt\n@@\n-alpha\n+alpha-edited\n beta\n*** End Patch",
    );
    assert!(!ordered.is_error, "{}", ordered.text);
    assert_eq!(
        fs::read_to_string(root.join("ordered.txt")).unwrap(),
        "alpha-edited\nbeta\ngamma-edited\n"
    );

    let chained = apply(
        &engine,
        "*** Begin Patch\n*** Update File: /project/chained.txt\n@@\n one\n+inserted\n two\n*** Update File: /project/chained.txt\n@@\n one\n-inserted\n+replaced\n two\n*** End Patch",
    );
    assert!(!chained.is_error, "{}", chained.text);
    assert_eq!(
        fs::read_to_string(root.join("chained.txt")).unwrap(),
        "one\nreplaced\ntwo\n"
    );

    let rewrite = apply(
        &engine,
        "*** Begin Patch\n*** Delete File: /project/notes.md\n*** Add File: /project/notes.md\n+new heading\n+new body\n*** End Patch",
    );
    assert!(!rewrite.is_error, "{}", rewrite.text);
    assert_eq!(
        fs::read_to_string(root.join("notes.md")).unwrap(),
        "new heading\nnew body\n"
    );

    let fresh = apply(
        &engine,
        "*** Begin Patch\n*** Add File: /project/fresh.ts\n+const fresh = 1;\n*** Update File: /project/fresh.ts\n@@\n-const fresh = 1;\n+const fresh = 2;\n*** End Patch",
    );
    assert!(!fresh.is_error, "{}", fresh.text);
    assert_eq!(
        fs::read_to_string(root.join("fresh.ts")).unwrap(),
        "const fresh = 2;\n"
    );
}

#[test]
fn verification_refuses_stale_or_removed_targets_before_writing() {
    let scratch = Scratch::new("verify");
    let root = scratch.dir("project");
    scratch.file("project/sample.ts", b"const a = 1;\n");
    scratch.file("project/first.txt", b"before\n");
    scratch.file("project/source.txt", b"source\n");
    scratch.dir("project/directory-target");
    let engine = engine_for(&root);

    let cases = [
        (
            "update after delete",
            "*** Begin Patch\n*** Delete File: /project/sample.ts\n*** Update File: /project/sample.ts\n@@\n-const a = 1;\n+const a = 2;\n*** End Patch",
            "Failed to read file to update /project/sample.ts: an earlier hunk in this patch removed it",
        ),
        (
            "update after move",
            "*** Begin Patch\n*** Update File: /project/sample.ts\n*** Move to: /project/moved.ts\n@@\n-const a = 1;\n+const a = 2;\n*** Update File: /project/sample.ts\n@@\n-const a = 2;\n+const a = 3;\n*** End Patch",
            "Failed to read file to update /project/sample.ts: an earlier hunk in this patch removed it",
        ),
        (
            "stale second update",
            "*** Begin Patch\n*** Update File: /project/sample.ts\n@@\n-const a = 1;\n+const a = 2;\n*** Update File: /project/sample.ts\n@@\n-const a = 1;\n+const a = 3;\n*** End Patch",
            "Failed to find expected lines in /project/sample.ts:\nconst a = 1;",
        ),
    ];
    for (label, patch, expected) in cases {
        let result = apply(&engine, patch);
        assert!(result.is_error, "{label}: {}", result.text);
        assert!(result.text.contains(expected), "{label}: {}", result.text);
        assert!(
            result.text.starts_with("apply_patch verification failed: "),
            "{label}: {}",
            result.text
        );
        assert_no_leak(&result.text, &root);
    }
    assert_eq!(
        fs::read_to_string(root.join("sample.ts")).unwrap(),
        "const a = 1;\n"
    );

    let same_file = apply(
        &engine,
        "*** Begin Patch\n*** Update File: /project/source.txt\n*** Move to: /project/source.txt\n@@\n-source\n+new\n*** End Patch",
    );
    assert!(same_file.is_error);
    assert!(
        same_file
            .text
            .contains("move source and destination resolve to the same file"),
        "{}",
        same_file.text
    );
    assert_eq!(
        fs::read_to_string(root.join("source.txt")).unwrap(),
        "source\n"
    );

    let preflight = apply(
        &engine,
        "*** Begin Patch\n*** Update File: /project/first.txt\n@@\n-before\n+after\n*** Update File: /project/source.txt\n*** Move to: /project/directory-target\n@@\n-source\n+moved\n*** End Patch",
    );
    assert!(preflight.is_error);
    assert!(
        preflight
            .text
            .contains("apply_patch verification failed: patch target is not a regular file"),
        "{}",
        preflight.text
    );
    assert_eq!(
        fs::read_to_string(root.join("first.txt")).unwrap(),
        "before\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("source.txt")).unwrap(),
        "source\n"
    );

    let missing = apply(
        &engine,
        "*** Begin Patch\n*** Update File: /project/missing.txt\n@@\n-a\n+b\n*** End Patch",
    );
    assert!(missing.is_error);
    assert_eq!(missing.text, "Not found: /project/missing.txt");
}

#[test]
fn malformed_empty_and_oversized_patches_are_refused() {
    let scratch = Scratch::new("malformed");
    let root = scratch.dir("project");
    let engine = engine_for(&root);

    let malformed = apply(&engine, "just some text");
    assert!(malformed.is_error);
    assert_eq!(
        malformed.text,
        "apply_patch verification failed: invalid patch: The first line of the patch must be '*** Begin Patch'"
    );

    let empty = apply(&engine, "*** Begin Patch\n*** End Patch");
    assert!(empty.is_error);
    assert!(empty.text.contains("Exit code: 1"), "{}", empty.text);
    assert!(
        empty.text.contains("No files were modified."),
        "{}",
        empty.text
    );

    let env = apply(
        &engine,
        "*** Begin Patch\n*** Environment ID: other\n*** Add File: /project/env.txt\n+no\n*** End Patch",
    );
    assert!(env.is_error);
    assert_eq!(
        env.text,
        "apply_patch environment selection is unavailable for this turn"
    );
    assert!(!root.join("env.txt").exists());

    let mut huge = String::from("*** Begin Patch\n*** Add File: /project/huge.txt\n+");
    huge.push_str(&"a".repeat(MAX_PATCH_BYTES));
    huge.push_str("\n*** End Patch");
    let oversized = apply(&engine, &huge);
    assert!(oversized.is_error);
    assert!(
        oversized.text.starts_with(
            "apply_patch verification failed: patch is too large (limit is 8388608 bytes)"
        ),
        "{}",
        &oversized.text[..oversized.text.len().min(120)]
    );
    assert!(!root.join("huge.txt").exists());
}
