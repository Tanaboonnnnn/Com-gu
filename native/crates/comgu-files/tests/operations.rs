mod common;

use std::fs;

use comgu_files::{
    CreateRequest, DeleteRequest, EntryKind, ErrorKind, FileEngine, GlobTruncation, ListRequest,
    MAX_CONTENT_FILE_BYTES, MAX_GLOB_MATCHES, MAX_LIST_ENTRIES, MAX_READ_BYTES, MAX_WRITE_BYTES,
    MoveRequest, ReadBytesRequest, ReadRequest, RenameRequest, SearchMode, SearchRequest,
    SearchStop, WriteRequest,
};
use common::{Scratch, approved_root, assert_no_physical_leak, create_dir_link, native};

#[test]
fn write_overwrites_and_preserves_utf8_bom() {
    let scratch = Scratch::new("ops-write");
    let root = scratch.dir("root");
    scratch.file("root/bom.txt", b"\xef\xbb\xbfold\n");
    scratch.file("root/plain.txt", b"old\n");
    scratch.file("root/utf16.txt", &[0xff, 0xfe, b'a', 0]);
    let engine = FileEngine::new(approved_root("project", &root));

    let result = engine
        .write(WriteRequest::new("/project/bom.txt", "new\n"))
        .unwrap();
    assert_eq!(result.virtual_path, "/project/bom.txt");
    assert_eq!(result.bytes, 7);
    assert_eq!(
        fs::read(root.join("bom.txt")).unwrap(),
        b"\xef\xbb\xbfnew\n"
    );
    assert_eq!(
        engine
            .read(ReadRequest::new("/project/bom.txt"))
            .unwrap()
            .numbered_text,
        "1\tnew"
    );

    let result = engine
        .write(WriteRequest::new("/project/plain.txt", "plain"))
        .unwrap();
    assert_eq!(result.bytes, 5);
    assert_eq!(fs::read(root.join("plain.txt")).unwrap(), b"plain");

    assert_eq!(
        engine
            .write(WriteRequest::new("/project/utf16.txt", "text"))
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedText
    );
    assert_eq!(
        engine
            .write(WriteRequest::new("/project", "text"))
            .unwrap_err()
            .kind(),
        ErrorKind::NotRegular
    );
    assert_eq!(
        engine
            .write(WriteRequest::new("/project/missing.txt", "text"))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        engine
            .write(WriteRequest::new("/project/plain.txt", "bad\u{0001}"))
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedText
    );
    assert_eq!(
        engine
            .write(WriteRequest::new("/project/plain.txt", "\u{feff}text"))
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedText
    );
    let big = "a".repeat(MAX_WRITE_BYTES + 1);
    assert_eq!(
        engine
            .write(WriteRequest::new("/project/plain.txt", big.clone()))
            .unwrap_err()
            .kind(),
        ErrorKind::TooLarge
    );
    assert_eq!(
        engine
            .create(CreateRequest::new("/project/big.txt", big))
            .unwrap_err()
            .kind(),
        ErrorKind::TooLarge
    );
    assert!(!root.join("big.txt").exists());
    assert_eq!(fs::read(root.join("plain.txt")).unwrap(), b"plain");
}

#[test]
fn write_rejects_oversized_existing_file() {
    let scratch = Scratch::new("ops-write-big");
    let root = scratch.dir("root");
    let big = vec![b'a'; MAX_WRITE_BYTES + 1];
    scratch.file("root/big.txt", &big);
    let engine = FileEngine::new(approved_root("project", &root));
    let error = engine
        .write(WriteRequest::new("/project/big.txt", "small"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TooLarge);
    assert_no_physical_leak(&error, &root);
    assert_eq!(fs::read(root.join("big.txt")).unwrap().len(), big.len());
}

#[test]
fn create_creates_file_and_missing_parents() {
    let scratch = Scratch::new("ops-create");
    let root = scratch.dir("root");
    scratch.file("root/existing.txt", b"old");
    scratch.dir("root/existing-dir");
    let engine = FileEngine::new(approved_root("project", &root));

    let created = engine
        .create(CreateRequest::new("/project/a/b/c.txt", "hello"))
        .unwrap();
    assert_eq!(created.virtual_path, "/project/a/b/c.txt");
    assert_eq!(created.bytes, 5);
    assert_eq!(fs::read(root.join("a/b/c.txt")).unwrap(), b"hello");
    assert_eq!(
        engine
            .read(ReadRequest::new("/project/a/b/c.txt"))
            .unwrap()
            .numbered_text,
        "1\thello"
    );

    assert_eq!(
        engine
            .create(CreateRequest::new("/project/existing.txt", "new"))
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(
        engine
            .create(CreateRequest::new("/project/existing-dir", "new"))
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(
        engine
            .create(CreateRequest::new("/project", "new"))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    assert_eq!(
        engine
            .create(CreateRequest::new("/project/../escape.txt", "new"))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    assert_eq!(
        engine
            .create(CreateRequest::new("/project/bad.txt", "bad\u{0001}"))
            .unwrap_err()
            .kind(),
        ErrorKind::UnsupportedText
    );
    assert!(!root.join("bad.txt").exists());
    assert_eq!(
        engine
            .create(CreateRequest::new("/project/existing.txt/child", "new"))
            .unwrap_err()
            .kind(),
        ErrorKind::NotDirectory
    );
    assert_eq!(fs::read(root.join("existing.txt")).unwrap(), b"old");
}

#[test]
fn rename_and_move_semantics() {
    let scratch = Scratch::new("ops-rename-move");
    let root = scratch.dir("root");
    scratch.file("root/dir/file.txt", b"content\n");
    scratch.file("root/dir/taken.txt", b"taken\n");
    scratch.file("root/existing.txt", b"existing\n");
    scratch.dir("root/empty");
    let other = scratch.dir("other");
    let roots = approved_root("project", &root);
    roots.add_root("other", &other).unwrap();
    let engine = FileEngine::new(roots);

    let renamed = engine
        .rename(RenameRequest::new("/project/dir/file.txt", "renamed.txt"))
        .unwrap();
    assert_eq!(renamed.from_virtual_path, "/project/dir/file.txt");
    assert_eq!(renamed.to_virtual_path, "/project/dir/renamed.txt");
    assert!(!root.join("dir/file.txt").exists());
    assert_eq!(
        fs::read(root.join("dir/renamed.txt")).unwrap(),
        b"content\n"
    );

    for new_name in ["", ".", "..", "a/b", "a\\b", "*", "a?b"] {
        assert_eq!(
            engine
                .rename(RenameRequest::new("/project/dir/renamed.txt", new_name))
                .unwrap_err()
                .kind(),
            ErrorKind::PathDenied,
            "{new_name:?}"
        );
    }
    #[cfg(windows)]
    {
        assert_eq!(
            engine
                .rename(RenameRequest::new("/project/dir/renamed.txt", "con"))
                .unwrap_err()
                .kind(),
            ErrorKind::PathDenied
        );
    }
    assert_eq!(
        engine
            .rename(RenameRequest::new("/project/dir/renamed.txt", "taken.txt"))
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(
        engine
            .rename(RenameRequest::new("/project", "renamed-root"))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    assert_eq!(
        engine
            .rename(RenameRequest::new("/project/missing.txt", "x.txt"))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );

    let moved = engine
        .move_path(MoveRequest::new(
            "/project/dir/renamed.txt",
            "/project/newdir/moved.txt",
        ))
        .unwrap();
    assert_eq!(moved.from_virtual_path, "/project/dir/renamed.txt");
    assert_eq!(moved.to_virtual_path, "/project/newdir/moved.txt");
    assert_eq!(
        fs::read(root.join("newdir/moved.txt")).unwrap(),
        b"content\n"
    );
    assert!(!root.join("dir/renamed.txt").exists());

    let cross_root = engine
        .move_path(MoveRequest::new(
            "/project/newdir/moved.txt",
            "/other/from-project.txt",
        ))
        .unwrap();
    assert_eq!(cross_root.to_virtual_path, "/other/from-project.txt");
    assert_eq!(
        fs::read(other.join("from-project.txt")).unwrap(),
        b"content\n"
    );

    let moved_dir = engine
        .move_path(MoveRequest::new("/project/empty", "/project/empty-moved"))
        .unwrap();
    assert_eq!(moved_dir.to_virtual_path, "/project/empty-moved");
    assert!(root.join("empty-moved").is_dir());

    assert_eq!(
        engine
            .move_path(MoveRequest::new(
                "/project/empty-moved",
                "/project/empty-moved/inside"
            ))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    assert_eq!(
        engine
            .move_path(MoveRequest::new(
                "/project/existing.txt",
                "/project/empty-moved"
            ))
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(
        engine
            .move_path(MoveRequest::new("/project", "/project/root-moved"))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    assert_eq!(
        engine
            .move_path(MoveRequest::new("/project/missing.txt", "/project/x.txt"))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    let native_move = engine
        .move_path(MoveRequest::new(
            native(&root.join("existing.txt")),
            "/project/existing-moved.txt",
        ))
        .unwrap();
    assert_eq!(native_move.to_virtual_path, "/project/existing-moved.txt");
    assert!(root.join("existing-moved.txt").exists());
}

#[test]
fn delete_semantics() {
    let scratch = Scratch::new("ops-delete");
    let root = scratch.dir("root");
    scratch.file("root/file.txt", b"content\n");
    scratch.dir("root/empty");
    scratch.file("root/nonempty/child.txt", b"child\n");
    let engine = FileEngine::new(approved_root("project", &root));

    let deleted = engine
        .delete(DeleteRequest::new("/project/file.txt"))
        .unwrap();
    assert_eq!(deleted.virtual_path, "/project/file.txt");
    assert_eq!(deleted.kind, EntryKind::File);
    assert!(!root.join("file.txt").exists());

    let deleted_dir = engine.delete(DeleteRequest::new("/project/empty")).unwrap();
    assert_eq!(deleted_dir.kind, EntryKind::Directory);
    assert!(!root.join("empty").exists());

    assert_eq!(
        engine
            .delete(DeleteRequest::new("/project/nonempty"))
            .unwrap_err()
            .kind(),
        ErrorKind::DirectoryNotEmpty
    );
    assert!(root.join("nonempty/child.txt").exists());
    assert_eq!(
        engine
            .delete(DeleteRequest::new("/project"))
            .unwrap_err()
            .kind(),
        ErrorKind::PathDenied
    );
    assert_eq!(
        engine
            .delete(DeleteRequest::new("/project/missing.txt"))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    let native_delete = engine
        .delete(DeleteRequest::new(native(&root.join("nonempty/child.txt"))))
        .unwrap();
    assert_eq!(native_delete.virtual_path, "/project/nonempty/child.txt");
    assert!(!root.join("nonempty/child.txt").exists());
}

#[test]
fn list_semantics_and_bounds() {
    let scratch = Scratch::new("ops-list");
    let root = scratch.dir("root");
    scratch.dir("root/adir");
    scratch.dir("root/bdir");
    scratch.file("root/sub/nested.txt", b"nested");
    scratch.file("root/a.txt", b"a");
    scratch.file("root/z.txt", b"zz");
    scratch.file("root/node_modules/pkg.js", b"pkg");
    assert!(
        create_dir_link(&root.join("sub"), &root.join("linkdir")),
        "test directory link creation failed"
    );
    let engine = FileEngine::new(approved_root("project", &root));

    let listing = engine.list(ListRequest::new("/project")).unwrap();
    assert_eq!(listing.virtual_path, "/project");
    assert!(!listing.truncated);
    let summary: Vec<(&str, EntryKind, Option<u64>)> = listing
        .entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.kind, entry.bytes))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("adir", EntryKind::Directory, None),
            ("bdir", EntryKind::Directory, None),
            ("node_modules", EntryKind::Directory, None),
            ("sub", EntryKind::Directory, None),
            ("a.txt", EntryKind::File, Some(1)),
            ("linkdir", EntryKind::Other, None),
            ("z.txt", EntryKind::File, Some(2)),
        ]
    );
    assert_eq!(listing.entries[0].virtual_path, "/project/adir");

    let mut request = ListRequest::new("/project");
    request.recursive = true;
    request.exclude = vec!["node_modules".to_owned()];
    let recursive = engine.list(request).unwrap();
    let names: Vec<&str> = recursive
        .entries
        .iter()
        .map(|entry| entry.virtual_path.as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "/project/adir",
            "/project/bdir",
            "/project/node_modules",
            "/project/sub",
            "/project/sub/nested.txt",
            "/project/a.txt",
            "/project/linkdir",
            "/project/z.txt",
        ]
    );

    let mut request = ListRequest::new("/project");
    request.max_entries = Some(2);
    let bounded = engine.list(request).unwrap();
    assert!(bounded.truncated);
    assert_eq!(bounded.entries.len(), 2);

    let mut request = ListRequest::new("/project");
    request.max_entries = Some(0);
    let empty = engine.list(request).unwrap();
    assert!(empty.truncated);
    assert!(empty.entries.is_empty());

    let mut request = ListRequest::new("/project");
    request.max_entries = Some(MAX_LIST_ENTRIES + 1);
    assert_eq!(
        engine.list(request).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        engine
            .list(ListRequest::new("/project/a.txt"))
            .unwrap_err()
            .kind(),
        ErrorKind::NotDirectory
    );
    assert_eq!(
        engine
            .list(ListRequest::new("/project/missing"))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    let native_list = engine
        .list(ListRequest::new(native(&root.join("sub"))))
        .unwrap();
    assert_eq!(native_list.virtual_path, "/project/sub");
    assert_eq!(native_list.entries.len(), 1);
    assert_eq!(native_list.entries[0].name, "nested.txt");
}

#[test]
fn search_semantics_and_bounds() {
    let scratch = Scratch::new("ops-search");
    let root = scratch.dir("root");
    scratch.file(
        "root/src/main.rs",
        b"fn main() {\n    println!(\"hello\");\n}\n",
    );
    scratch.file("root/src/lib.rs", b"pub fn helper() {}\n");
    scratch.file("root/docs/readme.md", b"Hello world\nsecond hello line\n");
    scratch.file("root/node_modules/pkg.js", b"hello from node_modules\n");
    scratch.file("root/binary.bin", &[0, 1, 2, 3, 0, 0]);
    scratch.file("root/big.txt", &vec![b'a'; MAX_CONTENT_FILE_BYTES + 1]);
    let mut utf16 = vec![0xff, 0xfe];
    for unit in "hello\n".encode_utf16() {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    scratch.file("root/utf16.txt", &utf16);
    let long_line = format!("{}hello{}", "x".repeat(400), "y".repeat(400));
    scratch.file("root/long.txt", long_line.as_bytes());
    let engine = FileEngine::new(approved_root("project", &root));

    let name_hits = engine.search(SearchRequest::name("main")).unwrap();
    assert_eq!(name_hits.hits.len(), 1);
    assert_eq!(name_hits.hits[0].path, "/project/src/main.rs");
    assert_eq!(name_hits.hits[0].line, None);
    assert!(!name_hits.truncated);

    let case_insensitive = engine.search(SearchRequest::name("MAIN")).unwrap();
    assert_eq!(case_insensitive.hits, name_hits.hits);
    let case_sensitive = engine
        .search(SearchRequest {
            case_sensitive: true,
            ..SearchRequest::name("MAIN")
        })
        .unwrap();
    assert!(case_sensitive.hits.is_empty());

    let content = engine.search(SearchRequest::content("hello")).unwrap();
    let mut hits: Vec<(String, usize, String)> = content
        .hits
        .iter()
        .map(|hit| {
            (
                hit.path.clone(),
                hit.line.unwrap(),
                hit.text.clone().unwrap(),
            )
        })
        .collect();
    hits.sort();
    assert_eq!(
        hits,
        vec![
            (
                "/project/docs/readme.md".to_owned(),
                1,
                "Hello world".to_owned()
            ),
            (
                "/project/docs/readme.md".to_owned(),
                2,
                "second hello line".to_owned()
            ),
            (
                "/project/long.txt".to_owned(),
                1,
                format!("{}…", "x".repeat(300))
            ),
            (
                "/project/src/main.rs".to_owned(),
                2,
                "println!(\"hello\");".to_owned()
            ),
            ("/project/utf16.txt".to_owned(), 1, "hello".to_owned()),
        ]
    );
    assert!(!content.truncated);
    assert_eq!(content.stopped_because, None);

    let everywhere = engine
        .search(SearchRequest {
            exclude: Some(Vec::new()),
            ..SearchRequest::content("hello")
        })
        .unwrap();
    assert!(
        everywhere
            .hits
            .iter()
            .any(|hit| hit.path == "/project/node_modules/pkg.js")
    );

    let rs_only = engine
        .search(SearchRequest {
            include: Some("**/*.rs".to_owned()),
            ..SearchRequest::content("hello")
        })
        .unwrap();
    assert_eq!(rs_only.hits.len(), 1);
    assert_eq!(rs_only.hits[0].path, "/project/src/main.rs");

    let md_only = engine
        .search(SearchRequest {
            include: Some("*.md".to_owned()),
            ..SearchRequest::content("hello")
        })
        .unwrap();
    assert_eq!(md_only.hits.len(), 2);
    assert!(
        md_only
            .hits
            .iter()
            .all(|hit| hit.path == "/project/docs/readme.md")
    );

    let limited = engine
        .search(SearchRequest {
            max_results: Some(1),
            ..SearchRequest::content("hello")
        })
        .unwrap();
    assert_eq!(limited.hits.len(), 1);
    assert!(limited.truncated);
    assert_eq!(limited.stopped_because, Some(SearchStop::Limit));

    let explicit = engine
        .search(SearchRequest {
            path: Some("/project/docs/readme.md".to_owned()),
            ..SearchRequest::content("second")
        })
        .unwrap();
    assert_eq!(explicit.hits.len(), 1);
    assert_eq!(explicit.hits[0].line, Some(2));
    assert_eq!(explicit.hits[0].text.as_deref(), Some("second hello line"));
    let explicit_name = engine
        .search(SearchRequest {
            path: Some("/project/docs/readme.md".to_owned()),
            ..SearchRequest::name("readme")
        })
        .unwrap();
    assert_eq!(explicit_name.hits.len(), 1);
    assert_eq!(explicit_name.hits[0].path, "/project/docs/readme.md");

    let oversized = engine
        .search(SearchRequest {
            path: Some("/project/big.txt".to_owned()),
            ..SearchRequest::content("a")
        })
        .unwrap();
    assert!(oversized.hits.is_empty());
    assert!(oversized.truncated);
    assert_eq!(oversized.stopped_because, Some(SearchStop::Size));

    let regex = engine
        .search(SearchRequest {
            regex: true,
            ..SearchRequest::content("h.llo")
        })
        .unwrap();
    let mut regex_hits: Vec<(String, usize, String)> = regex
        .hits
        .iter()
        .map(|hit| {
            (
                hit.path.clone(),
                hit.line.unwrap(),
                hit.text.clone().unwrap(),
            )
        })
        .collect();
    regex_hits.sort();
    assert_eq!(regex_hits, hits);
    assert!(!regex.truncated);

    let regex_case_sensitive = engine
        .search(SearchRequest {
            regex: true,
            case_sensitive: true,
            ..SearchRequest::content("H.llo")
        })
        .unwrap();
    assert_eq!(regex_case_sensitive.hits.len(), 1);
    assert_eq!(regex_case_sensitive.hits[0].path, "/project/docs/readme.md");
    assert_eq!(regex_case_sensitive.hits[0].line, Some(1));

    let regex_anchored = engine
        .search(SearchRequest {
            regex: true,
            ..SearchRequest::content("^pub fn ")
        })
        .unwrap();
    assert_eq!(regex_anchored.hits.len(), 1);
    assert_eq!(regex_anchored.hits[0].path, "/project/src/lib.rs");

    let invalid_regex = engine
        .search(SearchRequest {
            regex: true,
            ..SearchRequest::content("hello(")
        })
        .unwrap_err();
    assert_eq!(invalid_regex.kind(), ErrorKind::InvalidArgument);
    assert!(
        invalid_regex
            .message()
            .starts_with("Invalid search regex: "),
        "{}",
        invalid_regex.message()
    );
    assert_no_physical_leak(&invalid_regex, &root);

    // Regex is a content-mode option; name mode keeps literal matching.
    let name_with_regex = engine
        .search(SearchRequest {
            regex: true,
            ..SearchRequest::name("main")
        })
        .unwrap();
    assert_eq!(name_with_regex.hits, name_hits.hits);

    for query in ["", "   ", &"a".repeat(1001)] {
        assert_eq!(
            engine
                .search(SearchRequest::name(query))
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidArgument
        );
    }
    assert_eq!(
        engine
            .search(SearchRequest {
                include: Some("a".repeat(201)),
                ..SearchRequest::name("main")
            })
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        engine
            .search(SearchRequest {
                exclude: Some(vec!["x".to_owned(); 51]),
                ..SearchRequest::name("main")
            })
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        engine
            .search(SearchRequest {
                path: Some("/project/missing".to_owned()),
                ..SearchRequest::name("main")
            })
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );

    let other = scratch.dir("other");
    scratch.file("other/other.txt", b"hello other\n");
    let roots = approved_root("project", &root);
    roots.add_root("other", &other).unwrap();
    let multi = FileEngine::new(roots);
    let across = multi.search(SearchRequest::content("hello other")).unwrap();
    assert_eq!(across.hits.len(), 1);
    assert_eq!(across.hits[0].path, "/other/other.txt");
    let all_roots = multi.search(SearchRequest::name("other")).unwrap();
    assert!(
        all_roots
            .hits
            .iter()
            .any(|hit| hit.path == "/other/other.txt")
    );
}

#[test]
fn glob_expansion_matches_v4_bounds_and_containment() {
    let scratch = Scratch::new("ops-glob");
    let root = scratch.dir("root");
    scratch.file("root/src/main.rs", b"fn main() {}\n");
    scratch.file("root/src/lib.rs", b"pub fn helper() {}\n");
    scratch.file("root/src/deep/nested.ts", b"export const n = 1;\n");
    scratch.file("root/docs/readme.md", b"# readme\n");
    scratch.file("root/node_modules/pkg/index.ts", b"export const pkg = 1;\n");
    scratch.file("root/top.ts", b"export const top = 1;\n");
    let engine = FileEngine::new(approved_root("project", &root));

    let top = engine.expand_glob("/project/*.ts").unwrap();
    assert_eq!(top.matches, ["/project/top.ts"]);
    assert_eq!(top.truncated, None);

    let mut recursive = engine.expand_glob("/project/**/*.ts").unwrap();
    recursive.matches.sort();
    assert_eq!(
        recursive.matches,
        ["/project/src/deep/nested.ts", "/project/top.ts"]
    );
    assert_eq!(recursive.truncated, None);

    let upper = engine.expand_glob("/project/*.TS").unwrap();
    assert_eq!(upper.matches, ["/project/top.ts"]);

    let single = engine.expand_glob("/project/???.ts").unwrap();
    assert_eq!(single.matches, ["/project/top.ts"]);

    // Without `**`, only the base folder's own files are candidates (v4 contract).
    let one_level = engine.expand_glob("/project/*/*.rs").unwrap();
    assert!(one_level.matches.is_empty());
    let scoped = engine.expand_glob("/project/src/*.rs").unwrap();
    assert_eq!(
        scoped.matches,
        ["/project/src/lib.rs", "/project/src/main.rs"]
    );

    let native_pattern = format!("{}/**/*.ts", native(&root.join("src")));
    let native_matches = engine.expand_glob(&native_pattern).unwrap();
    assert_eq!(native_matches.matches, ["/project/src/deep/nested.ts"]);

    let none = engine.expand_glob("/project/**/*.nothing").unwrap();
    assert!(none.matches.is_empty());
    assert_eq!(none.truncated, None);

    for pattern in [
        "/project/../*.ts",
        "/project/*/../*.ts",
        "/project/**/../*.ts",
        "/project/../secret/*.ts",
        "/etc/*.ts",
    ] {
        let error = engine.expand_glob(pattern).unwrap_err();
        assert!(
            matches!(error.kind(), ErrorKind::PathDenied | ErrorKind::UnknownRoot),
            "{pattern}: {error:?}"
        );
        assert_no_physical_leak(&error, &root);
    }

    let file_base = engine.expand_glob("/project/top.ts/*.ts").unwrap_err();
    assert_eq!(
        file_base.message(),
        "/project/top.ts is not a folder, so it cannot be globbed"
    );

    // Exactly MAX_GLOB_MATCHES matches are complete; a 21st marks the expansion truncated.
    for index in 0..MAX_GLOB_MATCHES {
        scratch.file(&format!("root/many/match-{index:02}.txt"), b"x");
    }
    let exact = engine.expand_glob("/project/many/*.txt").unwrap();
    assert_eq!(exact.matches.len(), MAX_GLOB_MATCHES);
    assert_eq!(exact.truncated, None);
    scratch.file("root/many/match-20.txt", b"x");
    let overflow = engine.expand_glob("/project/many/*.txt").unwrap();
    assert_eq!(overflow.matches.len(), MAX_GLOB_MATCHES);
    assert_eq!(overflow.truncated, Some(GlobTruncation::Matches));
}

#[test]
fn metadata_reports_kind_bytes_and_times() {
    let scratch = Scratch::new("ops-metadata");
    let root = scratch.dir("root");
    scratch.file("root/file.txt", b"12345");
    scratch.dir("root/dir");
    let engine = FileEngine::new(approved_root("project", &root));

    let file = engine.metadata("/project/file.txt").unwrap();
    assert_eq!(file.virtual_path, "/project/file.txt");
    assert_eq!(file.kind, EntryKind::File);
    assert_eq!(file.bytes, 5);
    assert!(file.modified_ms > 0);
    let debug = format!("{file:?}");
    assert!(!debug.contains("file.txt"));

    let dir = engine.metadata("/project/dir").unwrap();
    assert_eq!(dir.kind, EntryKind::Directory);
    let native_meta = engine.metadata(&native(&root.join("file.txt"))).unwrap();
    assert_eq!(native_meta.virtual_path, "/project/file.txt");
    assert_eq!(native_meta.bytes, 5);
    assert_eq!(
        engine.metadata("/project/missing").unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn bounded_output_limits() {
    let scratch = Scratch::new("ops-bounds");
    let root = scratch.dir("root");
    scratch.file("root/exact.txt", &vec![b'a'; 512 * 1024 - 10]);
    scratch.file("root/over.txt", &vec![b'a'; 512 * 1024 - 1]);
    let engine = FileEngine::new(approved_root("project", &root));
    let exact = engine
        .read(ReadRequest {
            path: "/project/exact.txt".to_owned(),
            start_line: None,
            end_line: None,
            max_bytes: Some(512 * 1024),
        })
        .unwrap();
    assert_eq!(exact.file_bytes, 512 * 1024 - 10);
    assert_eq!(exact.numbered_text.len(), 2 + 512 * 1024 - 10);
    let over = engine
        .read(ReadRequest {
            path: "/project/over.txt".to_owned(),
            start_line: None,
            end_line: None,
            max_bytes: Some(512 * 1024),
        })
        .unwrap_err();
    assert_eq!(over.kind(), ErrorKind::TooLarge);
    assert_no_physical_leak(&over, &root);
    assert_eq!(
        engine
            .search(SearchRequest {
                mode: SearchMode::Name,
                ..SearchRequest::name("exact")
            })
            .unwrap()
            .hits
            .len(),
        1
    );
}

#[test]
fn read_bytes_returns_raw_content_under_a_caller_budget() {
    let scratch = Scratch::new("ops-read-bytes");
    let root = scratch.dir("root");
    let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\xff\xfe";
    scratch.file("root/pic.png", png);
    scratch.file("root/big.bin", &vec![b'x'; 4096]);
    scratch.dir("root/dir");
    let engine = FileEngine::new(approved_root("project", &root));

    let result = engine
        .read_bytes(ReadBytesRequest::new("/project/pic.png", 1024))
        .unwrap();
    assert_eq!(result.virtual_path, "/project/pic.png");
    assert_eq!(result.bytes, png);
    assert_eq!(result.metadata.kind, EntryKind::File);
    assert_eq!(result.metadata.bytes, png.len() as u64);
    let debug = format!("{result:?}");
    assert!(!debug.contains("pic.png"));

    let native_result = engine
        .read_bytes(ReadBytesRequest::new(native(&root.join("pic.png")), 1024))
        .unwrap();
    assert_eq!(native_result.virtual_path, "/project/pic.png");
    assert_eq!(native_result.bytes, png);

    let too_large = engine
        .read_bytes(ReadBytesRequest::new("/project/big.bin", 1024))
        .unwrap_err();
    assert_eq!(too_large.kind(), ErrorKind::TooLarge);
    assert_eq!(too_large.message(), "file exceeds read budget");
    assert_no_physical_leak(&too_large, &root);

    let exact = engine
        .read_bytes(ReadBytesRequest::new("/project/big.bin", 4096))
        .unwrap();
    assert_eq!(exact.bytes.len(), 4096);

    assert_eq!(
        engine
            .read_bytes(ReadBytesRequest::new("/project/big.bin", 0))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidLimit
    );
    assert_eq!(
        engine
            .read_bytes(ReadBytesRequest::new(
                "/project/big.bin",
                MAX_READ_BYTES + 1
            ))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidLimit
    );
    assert_eq!(
        engine
            .read_bytes(ReadBytesRequest::new("/project/missing.png", 1024))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        engine
            .read_bytes(ReadBytesRequest::new("/project/dir", 1024))
            .unwrap_err()
            .kind(),
        ErrorKind::NotRegular
    );
    let traversal = engine
        .read_bytes(ReadBytesRequest::new("/project/../secret.png", 1024))
        .unwrap_err();
    assert_eq!(traversal.kind(), ErrorKind::PathDenied);
    assert_no_physical_leak(&traversal, &root);
}

#[test]
fn resolve_path_reports_virtual_identity_and_presence() {
    let scratch = Scratch::new("ops-resolve");
    let root = scratch.dir("root");
    scratch.file("root/file.txt", b"hello");
    scratch.dir("root/dir");
    let engine = FileEngine::new(approved_root("project", &root));

    let file = engine.resolve_path("/project/file.txt", false).unwrap();
    assert_eq!(file.virtual_path, "/project/file.txt");
    assert!(file.exists);
    assert_eq!(file.kind, Some(EntryKind::File));

    let dir = engine.resolve_path("/project/dir", false).unwrap();
    assert_eq!(dir.kind, Some(EntryKind::Directory));

    let missing = engine
        .resolve_path("/project/new/sub/file.txt", true)
        .unwrap();
    assert_eq!(missing.virtual_path, "/project/new/sub/file.txt");
    assert!(!missing.exists);
    assert_eq!(missing.kind, None);

    assert_eq!(
        engine
            .resolve_path("/project/new/sub/file.txt", false)
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );

    let native_file = engine
        .resolve_path(&native(&root.join("file.txt")), false)
        .unwrap();
    assert_eq!(native_file.virtual_path, "/project/file.txt");

    let traversal = engine
        .resolve_path("/project/../secret.txt", true)
        .unwrap_err();
    assert_eq!(traversal.kind(), ErrorKind::PathDenied);
    assert_no_physical_leak(&traversal, &root);

    let outside = if cfg!(windows) {
        r"C:\Windows\win.ini"
    } else {
        "/etc/passwd"
    };
    let outside_error = engine.resolve_path(outside, true).unwrap_err();
    assert_eq!(outside_error.kind(), ErrorKind::PathDenied);
    assert_no_physical_leak(&outside_error, &root);
}
