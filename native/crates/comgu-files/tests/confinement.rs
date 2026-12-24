mod common;

use std::fs;
use std::sync::Arc;

use comgu_files::{
    ApprovedRoots, CreateRequest, DeleteRequest, ErrorKind, FileEngine, ListRequest, MoveRequest,
    ReadRequest, RenameRequest, SearchRequest, WriteRequest, normalise_root_name, unique_root_name,
};
use common::{
    FlipAuthority, Scratch, approved_root, assert_no_physical_leak, create_dir_link,
    create_file_link, native,
};

#[test]
fn traversal_and_invalid_segments_are_refused() {
    let scratch = Scratch::new("confinement-traversal");
    let root = scratch.dir("root");
    scratch.file("root/sub/file.txt", b"inside\n");
    scratch.file("outside.txt", b"outside\n");
    let engine = FileEngine::new(approved_root("project", &root));
    let outside_native = native(&scratch.path("outside.txt"));
    for path in [
        "/project/../outside.txt".to_owned(),
        "/project/sub/../../outside.txt".to_owned(),
        "/project/./sub/file.txt".to_owned(),
        "/project//sub/file.txt".to_owned(),
        "/project/sub/".to_owned(),
        "/project/*".to_owned(),
        "/project/a?b".to_owned(),
        "/project/bad\u{0001}.txt".to_owned(),
        "/project/bad\0.txt".to_owned(),
        "relative/file.txt".to_owned(),
        outside_native.clone(),
        format!("{}/../outside.txt", native(&root)),
        format!("{}/sub/../../outside.txt", native(&root)),
    ] {
        let error = engine.read(ReadRequest::new(&path)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PathDenied, "{path:?}");
        assert_no_physical_leak(&error, &root);
    }
    let long_path = format!("/project/{}", "a".repeat(4096));
    assert_eq!(
        engine.read(ReadRequest::new(long_path)).unwrap_err().kind(),
        ErrorKind::PathDenied
    );
    let deep = format!("/project/{}", vec!["a"; 33].join("/"));
    assert_eq!(
        engine.read(ReadRequest::new(deep)).unwrap_err().kind(),
        ErrorKind::PathDenied
    );
    let long_segment = format!("/project/{}", "a".repeat(256));
    assert_eq!(
        engine
            .read(ReadRequest::new(long_segment))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    #[cfg(windows)]
    {
        for path in [
            "/project/con.txt",
            "/project/a:b",
            "/project/trailing.",
            "/project/trailing ",
            "/project/a<b",
            "/project/a|b",
        ] {
            assert_eq!(
                engine.read(ReadRequest::new(path)).unwrap_err().kind(),
                ErrorKind::PathDenied,
                "{path}"
            );
        }
    }
    assert_eq!(
        engine
            .read(ReadRequest::new("/PROJECT/sub/file.txt"))
            .unwrap()
            .virtual_path,
        "/project/sub/file.txt"
    );
}

#[test]
fn native_and_virtual_spellings_are_identical() {
    let scratch = Scratch::new("confinement-native");
    let root = scratch.dir("root");
    scratch.file("root/sub/file.txt", b"alpha\nbeta\n");
    let engine = FileEngine::new(approved_root("project", &root));
    let virtual_result = engine
        .read(ReadRequest::new("/project/sub/file.txt"))
        .unwrap();
    let native_result = engine
        .read(ReadRequest::new(native(&root.join("sub/file.txt"))))
        .unwrap();
    assert_eq!(virtual_result.virtual_path, "/project/sub/file.txt");
    assert_eq!(native_result.virtual_path, virtual_result.virtual_path);
    assert_eq!(native_result.numbered_text, virtual_result.numbered_text);
    assert_eq!(native_result.file_bytes, virtual_result.file_bytes);
    assert_eq!(
        native_result.charged_text_bytes,
        virtual_result.charged_text_bytes
    );
    assert_eq!(native_result.first_line, virtual_result.first_line);
    assert_eq!(native_result.last_line, virtual_result.last_line);
    assert_eq!(native_result.total_lines, virtual_result.total_lines);
    assert_eq!(native_result.metadata.bytes, virtual_result.metadata.bytes);

    let virtual_list = engine.list(ListRequest::new("/project/sub")).unwrap();
    let native_list = engine
        .list(ListRequest::new(native(&root.join("sub"))))
        .unwrap();
    assert_eq!(virtual_list.virtual_path, "/project/sub");
    assert_eq!(native_list.virtual_path, virtual_list.virtual_path);
    assert_eq!(native_list.entries, virtual_list.entries);

    let virtual_search = engine
        .search(SearchRequest {
            path: Some("/project".to_owned()),
            ..SearchRequest::name("file")
        })
        .unwrap();
    let native_search = engine
        .search(SearchRequest {
            path: Some(native(&root)),
            ..SearchRequest::name("file")
        })
        .unwrap();
    assert_eq!(virtual_search.hits, native_search.hits);

    let missing_native = engine
        .read(ReadRequest::new(native(&root.join("missing.txt"))))
        .unwrap_err();
    assert_eq!(missing_native.kind(), ErrorKind::NotFound);
    assert_no_physical_leak(&missing_native, &root);

    let written = engine
        .write(WriteRequest::new(
            native(&root.join("sub/file.txt")),
            "gamma\n",
        ))
        .unwrap();
    assert_eq!(written.virtual_path, "/project/sub/file.txt");
    assert_eq!(
        engine
            .read(ReadRequest::new("/project/sub/file.txt"))
            .unwrap()
            .numbered_text,
        "1\tgamma"
    );
    let created = engine
        .create(CreateRequest::new(
            native(&root.join("sub/created.txt")),
            "created\n",
        ))
        .unwrap();
    assert_eq!(created.virtual_path, "/project/sub/created.txt");
    let renamed = engine
        .rename(RenameRequest::new(
            native(&root.join("sub/created.txt")),
            "renamed.txt",
        ))
        .unwrap();
    assert_eq!(renamed.from_virtual_path, "/project/sub/created.txt");
    assert_eq!(renamed.to_virtual_path, "/project/sub/renamed.txt");
    let deleted = engine
        .delete(DeleteRequest::new(native(&root.join("sub/renamed.txt"))))
        .unwrap();
    assert_eq!(deleted.virtual_path, "/project/sub/renamed.txt");
    assert!(!root.join("sub/renamed.txt").exists());

    #[cfg(windows)]
    {
        let forward = native(&root.join("sub/file.txt")).replace('\\', "/");
        let lower_drive = format!("{}{}", forward[..1].to_ascii_lowercase(), &forward[1..]);
        let result = engine.read(ReadRequest::new(lower_drive)).unwrap();
        assert_eq!(result.virtual_path, "/project/sub/file.txt");
        assert_eq!(result.numbered_text, "1\tgamma");
    }
}

#[test]
fn off_root_disappears_immediately() {
    let scratch = Scratch::new("confinement-off");
    let root = scratch.dir("root");
    scratch.file("root/file.txt", b"alpha\n");
    let roots = approved_root("project", &root);
    let engine = FileEngine::new(roots.clone());
    assert_eq!(
        engine
            .read(ReadRequest::new("/project/file.txt"))
            .unwrap()
            .numbered_text,
        "1\talpha"
    );
    assert!(roots.set_enabled("project", false));
    assert!(!roots.is_enabled("project"));
    assert!(roots.aliases().is_empty());

    let virtual_error = engine
        .read(ReadRequest::new("/project/file.txt"))
        .unwrap_err();
    assert!(matches!(
        virtual_error.kind(),
        ErrorKind::UnknownRoot | ErrorKind::PathDenied
    ));
    assert_no_physical_leak(&virtual_error, &root);
    let native_error = engine
        .read(ReadRequest::new(native(&root.join("file.txt"))))
        .unwrap_err();
    assert_eq!(native_error.kind(), ErrorKind::PathDenied);
    assert_no_physical_leak(&native_error, &root);

    assert!(engine.list(ListRequest::new("/project")).is_err());
    assert!(engine.search(SearchRequest::name("file")).is_err());
    assert!(
        engine
            .write(WriteRequest::new("/project/file.txt", "changed"))
            .is_err()
    );
    assert_eq!(fs::read(root.join("file.txt")).unwrap(), b"alpha\n");
    assert!(
        engine
            .create(CreateRequest::new("/project/new.txt", "new"))
            .is_err()
    );
    assert!(!root.join("new.txt").exists());
    assert!(
        engine
            .rename(RenameRequest::new("/project/file.txt", "renamed.txt"))
            .is_err()
    );
    assert!(root.join("file.txt").exists());
    assert!(
        engine
            .move_path(MoveRequest::new("/project/file.txt", "/project/moved.txt"))
            .is_err()
    );
    assert!(root.join("file.txt").exists());
    assert!(
        engine
            .delete(DeleteRequest::new("/project/file.txt"))
            .is_err()
    );
    assert!(root.join("file.txt").exists());

    assert!(roots.set_enabled("project", true));
    assert_eq!(
        engine
            .read(ReadRequest::new("/project/file.txt"))
            .unwrap()
            .numbered_text,
        "1\talpha"
    );
}

#[test]
fn authority_flip_blocks_delivery_and_mutation() {
    let scratch = Scratch::new("confinement-flip");
    let root = scratch.dir("root");
    scratch.file("root/file.txt", b"alpha\n");

    let roots = approved_root("project", &root);
    let engine = FileEngine::new(FlipAuthority::new(roots.clone(), "project", 2));
    let error = engine
        .read(ReadRequest::new("/project/file.txt"))
        .unwrap_err();
    assert!(matches!(
        error.kind(),
        ErrorKind::UnknownRoot | ErrorKind::RootUnavailable
    ));
    assert_no_physical_leak(&error, &root);
    assert!(roots.set_enabled("project", true));

    let roots = approved_root("project", &root);
    let engine = FileEngine::new(FlipAuthority::new(roots.clone(), "project", 2));
    assert!(engine.list(ListRequest::new("/project")).is_err());
    assert!(roots.set_enabled("project", true));

    let roots = approved_root("project", &root);
    let engine = FileEngine::new(FlipAuthority::new(roots.clone(), "project", 2));
    assert!(
        engine
            .search(SearchRequest {
                path: Some("/project".to_owned()),
                ..SearchRequest::name("file")
            })
            .is_err()
    );
    assert!(roots.set_enabled("project", true));

    let roots = approved_root("project", &root);
    let engine = FileEngine::new(FlipAuthority::new(roots.clone(), "project", 2));
    assert!(
        engine
            .write(WriteRequest::new("/project/file.txt", "changed"))
            .is_err()
    );
    assert_eq!(fs::read(root.join("file.txt")).unwrap(), b"alpha\n");
    assert!(roots.set_enabled("project", true));

    let roots = approved_root("project", &root);
    let engine = FileEngine::new(FlipAuthority::new(roots.clone(), "project", 2));
    assert!(
        engine
            .create(CreateRequest::new("/project/new.txt", "new"))
            .is_err()
    );
    assert!(!root.join("new.txt").exists());
    assert!(roots.set_enabled("project", true));

    let roots = approved_root("project", &root);
    let engine = FileEngine::new(FlipAuthority::new(roots.clone(), "project", 2));
    assert!(
        engine
            .rename(RenameRequest::new("/project/file.txt", "renamed.txt"))
            .is_err()
    );
    assert!(root.join("file.txt").exists());
    assert!(!root.join("renamed.txt").exists());
    assert!(roots.set_enabled("project", true));

    let roots = approved_root("project", &root);
    let engine = FileEngine::new(FlipAuthority::new(roots.clone(), "project", 2));
    assert!(
        engine
            .move_path(MoveRequest::new("/project/file.txt", "/project/moved.txt"))
            .is_err()
    );
    assert!(root.join("file.txt").exists());
    assert!(!root.join("moved.txt").exists());
    assert!(roots.set_enabled("project", true));

    let roots = approved_root("project", &root);
    let engine = FileEngine::new(FlipAuthority::new(roots.clone(), "project", 2));
    assert!(
        engine
            .delete(DeleteRequest::new("/project/file.txt"))
            .is_err()
    );
    assert!(root.join("file.txt").exists());
    assert!(roots.set_enabled("project", true));

    let roots = approved_root("project", &root);
    let engine = FileEngine::new(FlipAuthority::new(roots.clone(), "project", 2));
    assert!(engine.metadata("/project/file.txt").is_err());
    assert!(roots.set_enabled("project", true));
}

#[test]
fn missing_target_deepest_existing_ancestor_validation() {
    let scratch = Scratch::new("confinement-missing");
    let root = scratch.dir("root");
    scratch.file("root/file.txt", b"keep\n");
    let outside = scratch.dir("outside");
    scratch.file("outside/secret.txt", b"outside secret\n");
    let engine = FileEngine::new(approved_root("project", &root));

    let created = engine
        .create(CreateRequest::new("/project/newdir/newfile.txt", "hello"))
        .unwrap();
    assert_eq!(created.virtual_path, "/project/newdir/newfile.txt");
    assert_eq!(fs::read(root.join("newdir/newfile.txt")).unwrap(), b"hello");
    let deep = engine
        .create(CreateRequest::new(
            "/project/missing1/missing2/file.txt",
            "deep",
        ))
        .unwrap();
    assert_eq!(deep.virtual_path, "/project/missing1/missing2/file.txt");
    assert_eq!(
        fs::read(root.join("missing1/missing2/file.txt")).unwrap(),
        b"deep"
    );

    let under_file = engine
        .create(CreateRequest::new("/project/file.txt/child", "nope"))
        .unwrap_err();
    assert!(matches!(
        under_file.kind(),
        ErrorKind::NotDirectory | ErrorKind::PathDenied
    ));
    assert_eq!(fs::read(root.join("file.txt")).unwrap(), b"keep\n");

    assert!(
        create_dir_link(&outside, &root.join("escape")),
        "test link creation failed"
    );
    for path in [
        "/project/escape/new.txt".to_owned(),
        "/project/escape/deep/new.txt".to_owned(),
        native(&root.join("escape/new.txt")),
        native(&root.join("escape/deep/new.txt")),
    ] {
        let error = engine
            .create(CreateRequest::new(&path, "nope"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PathDenied, "{path}");
        assert_no_physical_leak(&error, &root);
    }
    assert!(!outside.join("new.txt").exists());
    assert!(!outside.join("deep").exists());

    let read_error = engine
        .read(ReadRequest::new("/project/escape/secret.txt"))
        .unwrap_err();
    assert_eq!(read_error.kind(), ErrorKind::PathDenied);
    assert_no_physical_leak(&read_error, &root);
    assert!(!format!("{read_error} {read_error:?}").contains("secret"));

    let write_error = engine
        .write(WriteRequest::new("/project/escape/secret.txt", "changed"))
        .unwrap_err();
    assert_eq!(write_error.kind(), ErrorKind::PathDenied);
    assert_eq!(
        fs::read(outside.join("secret.txt")).unwrap(),
        b"outside secret\n"
    );

    let delete_error = engine
        .delete(DeleteRequest::new("/project/escape/secret.txt"))
        .unwrap_err();
    assert_eq!(delete_error.kind(), ErrorKind::PathDenied);
    assert!(outside.join("secret.txt").exists());

    let rename_error = engine
        .rename(RenameRequest::new(
            "/project/escape/secret.txt",
            "renamed.txt",
        ))
        .unwrap_err();
    assert_eq!(rename_error.kind(), ErrorKind::PathDenied);
    assert!(outside.join("secret.txt").exists());

    let move_error = engine
        .move_path(MoveRequest::new(
            "/project/escape/secret.txt",
            "/project/stolen.txt",
        ))
        .unwrap_err();
    assert_eq!(move_error.kind(), ErrorKind::PathDenied);
    assert!(outside.join("secret.txt").exists());
    assert!(!root.join("stolen.txt").exists());

    let list_error = engine
        .list(ListRequest::new("/project/escape"))
        .unwrap_err();
    assert_eq!(list_error.kind(), ErrorKind::PathDenied);
    assert_no_physical_leak(&list_error, &root);
}

#[test]
fn symlink_and_reparse_handling() {
    let scratch = Scratch::new("confinement-links");
    let root = scratch.dir("root");
    scratch.file("root/sub/target.txt", b"target\n");
    let outside = scratch.dir("outside");
    scratch.file("outside/secret.txt", b"outside secret\n");
    let engine = FileEngine::new(approved_root("project", &root));

    assert!(
        create_dir_link(&root.join("sub"), &root.join("linkdir")),
        "test directory link creation failed"
    );
    let via_link = engine
        .read(ReadRequest::new("/project/linkdir/target.txt"))
        .unwrap();
    assert_eq!(via_link.virtual_path, "/project/sub/target.txt");
    assert_eq!(via_link.numbered_text, "1\ttarget");
    let via_native_link = engine
        .read(ReadRequest::new(native(&root.join("linkdir/target.txt"))))
        .unwrap();
    assert_eq!(via_native_link.virtual_path, "/project/sub/target.txt");
    let listed = engine.list(ListRequest::new("/project/linkdir")).unwrap();
    assert_eq!(listed.virtual_path, "/project/sub");
    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.entries[0].name, "target.txt");
    let created = engine
        .create(CreateRequest::new("/project/linkdir/new.txt", "new"))
        .unwrap();
    assert_eq!(created.virtual_path, "/project/sub/new.txt");
    assert_eq!(fs::read(root.join("sub/new.txt")).unwrap(), b"new");

    if create_file_link(&root.join("sub/target.txt"), &root.join("link.txt")) {
        let linked = engine.read(ReadRequest::new("/project/link.txt")).unwrap();
        assert_eq!(linked.virtual_path, "/project/sub/target.txt");
        engine
            .write(WriteRequest::new("/project/link.txt", "changed"))
            .unwrap();
        assert_eq!(fs::read(root.join("sub/target.txt")).unwrap(), b"changed");
    }

    assert!(
        create_dir_link(&outside, &root.join("escape")),
        "test escaping link creation failed"
    );
    for path in [
        "/project/escape/secret.txt".to_owned(),
        native(&root.join("escape/secret.txt")),
    ] {
        let error = engine.read(ReadRequest::new(&path)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PathDenied, "{path}");
        assert_no_physical_leak(&error, &root);
    }
    assert_eq!(
        engine
            .list(ListRequest::new("/project/escape"))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    assert_eq!(
        engine
            .write(WriteRequest::new("/project/escape/secret.txt", "changed"))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    assert_eq!(
        engine
            .delete(DeleteRequest::new("/project/escape/secret.txt"))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    assert_eq!(
        engine
            .rename(RenameRequest::new(
                "/project/escape/secret.txt",
                "renamed.txt"
            ))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    assert_eq!(
        engine
            .move_path(MoveRequest::new(
                "/project/escape/secret.txt",
                "/project/stolen.txt"
            ))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    assert_eq!(
        fs::read(outside.join("secret.txt")).unwrap(),
        b"outside secret\n"
    );
    assert!(!root.join("stolen.txt").exists());

    if create_file_link(&outside.join("secret.txt"), &root.join("escape-file.txt")) {
        let error = engine
            .read(ReadRequest::new("/project/escape-file.txt"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PathDenied);
        assert_eq!(
            engine
                .write(WriteRequest::new("/project/escape-file.txt", "changed"))
                .unwrap_err()
                .kind(),
            ErrorKind::PathDenied
        );
        assert_eq!(
            engine
                .delete(DeleteRequest::new("/project/escape-file.txt"))
                .unwrap_err()
                .kind(),
            ErrorKind::PathDenied
        );
        assert_eq!(
            fs::read(outside.join("secret.txt")).unwrap(),
            b"outside secret\n"
        );
    }
}

#[test]
fn root_liveness_and_replacement() {
    let scratch = Scratch::new("confinement-root-liveness");
    let root = scratch.dir("root");
    scratch.file("root/file.txt", b"alpha\n");
    let engine = FileEngine::new(approved_root("project", &root));

    let moved = scratch.path("root-moved");
    fs::rename(&root, &moved).unwrap();
    let error = engine
        .read(ReadRequest::new("/project/file.txt"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::RootUnavailable);
    assert_no_physical_leak(&error, &root);

    let other = scratch.dir("other");
    scratch.file("other/file.txt", b"replacement\n");
    if create_dir_link(&other, &root) {
        let error = engine
            .read(ReadRequest::new("/project/file.txt"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::RootUnavailable);
        assert_no_physical_leak(&error, &root);
        let _ = fs::remove_file(&root);
        let _ = fs::remove_dir(&root);
    }

    fs::create_dir(&root).unwrap();
    scratch.file("root/file.txt", b"new directory\n");
    let error = engine
        .read(ReadRequest::new("/project/file.txt"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::RootUnavailable);
    assert_no_physical_leak(&error, &root);

    fs::remove_dir_all(&root).unwrap();
    let error = engine
        .read(ReadRequest::new("/project/file.txt"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::RootUnavailable);
    assert_no_physical_leak(&error, &root);
}

#[test]
fn root_registration_rules() {
    let scratch = Scratch::new("confinement-roots");
    let root = scratch.dir("root");
    scratch.dir("root/sub");
    let other = scratch.dir("other");
    scratch.file("file.txt", b"not a directory");

    let roots = ApprovedRoots::new();
    roots.add_root("project", &root).unwrap();
    assert_eq!(
        roots.add_root("project", &other).unwrap_err().kind(),
        ErrorKind::InvalidRoot
    );
    assert_eq!(
        roots
            .add_root("nested", &root.join("sub"))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidRoot
    );
    assert_eq!(
        roots.add_root("parent", &scratch.path).unwrap_err().kind(),
        ErrorKind::InvalidRoot
    );
    assert_eq!(
        roots
            .add_root("file", &scratch.path("file.txt"))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidRoot
    );
    assert_eq!(
        roots
            .add_root("relative", std::path::Path::new("relative/folder"))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidRoot
    );
    let filesystem_root = scratch
        .path
        .ancestors()
        .find(|path| path.parent().is_none())
        .unwrap();
    assert_eq!(
        roots.add_root("whole", filesystem_root).unwrap_err().kind(),
        ErrorKind::InvalidRoot
    );
    roots.add_root("other", &other).unwrap();
    assert_eq!(
        roots.aliases(),
        vec!["project".to_owned(), "other".to_owned()]
    );
    assert!(roots.remove_root("other"));
    assert!(!roots.remove_root("other"));
    assert_eq!(roots.aliases(), vec!["project".to_owned()]);
    #[cfg(windows)]
    {
        let unc = std::path::Path::new(r"\\server\share\folder");
        assert_eq!(
            roots.add_root("unc", unc).unwrap_err().kind(),
            ErrorKind::InvalidRoot
        );
    }
}

#[test]
fn alias_normalisation_helpers_match_v4_shape() {
    assert_eq!(normalise_root_name("My Project!"), "my-project");
    assert_eq!(normalise_root_name("  spaced  name  "), "spaced-name");
    assert_eq!(normalise_root_name("..."), "folder");
    assert_eq!(normalise_root_name(""), "folder");
    assert_eq!(normalise_root_name("A_B.C-D"), "a_b.c-d");
    assert_eq!(normalise_root_name(&"a".repeat(40)).len(), 32);
    let existing = vec!["project".to_owned(), "skills".to_owned()];
    assert_eq!(
        unique_root_name(std::path::Path::new("/tmp/Project"), &existing).unwrap(),
        "project-2"
    );
    assert_eq!(
        unique_root_name(std::path::Path::new("/tmp/skills"), &existing).unwrap(),
        "skills-2"
    );
    assert_eq!(
        unique_root_name(std::path::Path::new("/tmp/other"), &existing).unwrap(),
        "other"
    );
    let long = "a".repeat(32);
    let unique = unique_root_name(
        std::path::Path::new(&format!("/tmp/{long}")),
        std::slice::from_ref(&long),
    )
    .unwrap();
    assert!(unique.len() <= 32);
    assert!(unique.ends_with("-2"));
}

#[test]
fn snapshot_constructor_keeps_physical_paths_out_of_debug() {
    let scratch = Scratch::new("confinement-snapshot");
    let root = scratch.dir("root");
    let snapshot = comgu_files::RootSnapshot::new(1, [("project".to_owned(), root.clone())]);
    let debug = format!("{snapshot:?}");
    assert!(debug.contains("project"));
    assert!(!debug.contains(&root.to_string_lossy().into_owned()));
    assert_eq!(snapshot.generation(), 1);
    assert_eq!(snapshot.aliases(), vec!["project".to_owned()]);
    let engine = FileEngine::new(Arc::new(snapshot));
    assert_eq!(
        engine
            .create(CreateRequest::new("/project/created.txt", "ok"))
            .unwrap()
            .virtual_path,
        "/project/created.txt"
    );

    let link = scratch.path("root-link");
    assert!(
        create_dir_link(&root, &link),
        "test directory link creation failed"
    );
    let linked_snapshot = comgu_files::RootSnapshot::new(1, [("linked".to_owned(), link)]);
    let linked_engine = FileEngine::new(linked_snapshot);
    assert_eq!(
        linked_engine
            .read(ReadRequest::new("/linked/created.txt"))
            .unwrap()
            .virtual_path,
        "/linked/created.txt"
    );
}
