mod common;

use comgu_files::{
    ApprovedRoots, DEFAULT_MAX_BYTES, EntryKind, ErrorKind, FileEngine, MAX_BYTES, ReadRequest,
};
use common::{
    Scratch, approved_root, assert_no_physical_leak, create_dir_link, create_file_link, hex, native,
};

fn from_request(raw: &str) -> Option<usize> {
    (raw != "-").then(|| raw.parse().expect("pinned tested range"))
}

#[test]
fn full_read_matches_all_seven_captured_v4_text_projections() {
    let scratch = Scratch::new("fixture-full");
    let root = scratch.dir("root");
    let engine = FileEngine::new(approved_root("fixture", &root));
    assert_eq!((DEFAULT_MAX_BYTES, MAX_BYTES), (262144, 524288));
    let mut matched = 0;
    for row in
        include_str!("../../../tests/reference/approved-read-text/fixtures/v4-read.tsv").lines()
    {
        let fields: Vec<&str> = row.split('\t').collect();
        assert_eq!(fields.len(), 11, "{}", fields[0]);
        matched += 1;
        scratch.file(&format!("root/{}", fields[1]), &hex(fields[3]));
        let result = engine
            .read(ReadRequest::new(fields[2]))
            .unwrap_or_else(|error| panic!("{}: {error}", fields[0]));
        assert_eq!(result.virtual_path, fields[4], "{}", fields[0]);
        let expected: Vec<usize> = fields[5..10]
            .iter()
            .map(|value| value.parse().unwrap())
            .collect();
        assert_eq!(
            [
                result.file_bytes,
                result.charged_text_bytes,
                result.first_line,
                result.last_line,
                result.total_lines,
            ],
            expected.as_slice(),
            "{}",
            fields[0]
        );
        assert_eq!(
            result.numbered_text.as_bytes(),
            hex(fields[10]),
            "{}",
            fields[0]
        );
        assert_eq!(result.metadata.bytes, result.file_bytes as u64);
        assert_eq!(result.metadata.kind, EntryKind::File);
        assert_eq!(result.metadata.virtual_path, fields[4]);
    }
    assert_eq!(matched, 7);
}

#[test]
fn ranges_match_eleven_observed_v4_cases_and_refuse_three_legacy_limits() {
    let scratch = Scratch::new("fixture-range");
    let root = scratch.dir("root");
    let engine = FileEngine::new(approved_root("fixture", &root));
    let mut exact = 0;
    let mut refused = 0;
    for row in
        include_str!("../../../tests/reference/approved-read-text/fixtures/v4-range.tsv").lines()
    {
        let fields: Vec<&str> = row.split('\t').collect();
        scratch.file(&format!("root/{}", fields[1]), &hex(fields[3]));
        let request = ReadRequest {
            path: fields[2].to_owned(),
            start_line: from_request(fields[4]),
            end_line: from_request(fields[5]),
            max_bytes: from_request(fields[6]),
        };
        match fields[7] {
            "INVERTED" => {
                assert_eq!(fields.len(), 8, "{}", fields[0]);
                assert_eq!(
                    engine.read(request).unwrap_err().kind(),
                    ErrorKind::InvalidRange,
                    "{}",
                    fields[0]
                );
            }
            "EXACT" => {
                assert_eq!(fields.len(), 18, "{}", fields[0]);
                exact += 1;
                let result = engine
                    .read(request)
                    .unwrap_or_else(|error| panic!("range {}: {error}", fields[0]));
                let expected: Vec<usize> = fields[9..14]
                    .iter()
                    .map(|value| value.parse().unwrap())
                    .collect();
                assert_eq!(
                    [
                        result.file_bytes,
                        result.charged_text_bytes,
                        result.first_line,
                        result.last_line,
                        result.total_lines,
                    ],
                    expected.as_slice(),
                    "{}",
                    fields[0]
                );
                assert_eq!(result.virtual_path, fields[8], "{}", fields[0]);
                assert_eq!(
                    result.has_more,
                    fields[14].parse::<bool>().unwrap(),
                    "{}",
                    fields[0]
                );
                assert_eq!(fields[15], "false", "v4 output was not a full selection");
                assert_eq!(
                    result.numbered_text.as_bytes(),
                    hex(fields[16]),
                    "{}",
                    fields[0]
                );
                assert_eq!(
                    result.last_line,
                    fields[17].parse::<usize>().unwrap(),
                    "{}",
                    fields[0]
                );
            }
            "NATIVE_LIMIT" => {
                assert_eq!(fields.len(), 18, "{}", fields[0]);
                refused += 1;
                let error = engine.read(request).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::TooLarge, "{}", fields[0]);
            }
            other => panic!("unexpected disposition {other}"),
        }
    }
    assert_eq!(exact, 11);
    assert_eq!(refused, 3);
}

#[test]
fn wrong_alias_and_nonliteral_spellings_are_refused() {
    let scratch = Scratch::new("fixture-paths");
    let root = scratch.dir("root");
    scratch.file("root/document.txt", b"one");
    let engine = FileEngine::new(approved_root("fixture", &root));
    assert_eq!(
        engine
            .read(ReadRequest::new("/FIXTURE/document.txt"))
            .unwrap()
            .virtual_path,
        "/fixture/document.txt"
    );
    let wrong_alias = engine
        .read(ReadRequest::new("/other/document.txt"))
        .unwrap_err();
    assert!(matches!(
        wrong_alias.kind(),
        ErrorKind::UnknownRoot | ErrorKind::PathDenied
    ));
    assert_no_physical_leak(&wrong_alias, &root);
    for path in [
        "/fixture",
        "/fixture/",
        "/fixture//document.txt",
        "/fixture/./document.txt",
        "/fixture/tree/../document.txt",
        "/fixture/*",
        "/fixture/bad\u{0001}.txt",
    ] {
        let error = engine.read(ReadRequest::new(path)).unwrap_err();
        let expected = if path == "/fixture" {
            ErrorKind::NotRegular
        } else {
            ErrorKind::PathDenied
        };
        assert_eq!(error.kind(), expected, "{path}");
        assert_no_physical_leak(&error, &root);
    }
    let native_path = native(&root.join("document.txt"));
    let via_native = engine.read(ReadRequest::new(&native_path)).unwrap();
    assert_eq!(via_native.virtual_path, "/fixture/document.txt");
    assert_eq!(via_native.numbered_text, "1\tone");
    #[cfg(unix)]
    {
        let error = engine
            .read(ReadRequest::new("/fixture/foo\\name"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PathDenied);
    }
    #[cfg(windows)]
    {
        let error = engine
            .read(ReadRequest::new("/fixture/foo\\name"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound);
    }
    for alias in ["", "skills", ".bad", "WORKSPACE", "space slash/", "alias\n"] {
        let roots = ApprovedRoots::new();
        assert_eq!(
            roots.add_root(alias, &root).unwrap_err().kind(),
            ErrorKind::InvalidRoot,
            "{alias:?}"
        );
    }
    let long_alias = "a".repeat(33);
    assert_eq!(
        ApprovedRoots::new()
            .add_root(&long_alias, &root)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidRoot
    );
}

#[test]
fn scope_does_not_broaden_to_directory_or_link_and_errors_stay_path_free() {
    let scratch = Scratch::new("fixture-scope");
    let root = scratch.dir("root");
    scratch.file("root/folder/ordinary.txt", b"inert fixture");
    let outside = scratch.dir("outside");
    scratch.file("outside/secret.txt", b"outside secret");
    let engine = FileEngine::new(approved_root("fixture", &root));

    let directory = engine
        .read(ReadRequest::new("/fixture/folder"))
        .unwrap_err();
    assert_eq!(directory.kind(), ErrorKind::NotRegular);
    assert_no_physical_leak(&directory, &root);

    if create_file_link(&root.join("folder/ordinary.txt"), &root.join("linked.txt")) {
        let linked = engine
            .read(ReadRequest::new("/fixture/linked.txt"))
            .unwrap();
        assert_eq!(linked.virtual_path, "/fixture/folder/ordinary.txt");
        assert_eq!(linked.numbered_text, "1\tinert fixture");
    }
    if create_dir_link(&outside, &root.join("escape")) {
        let escaped = engine
            .read(ReadRequest::new("/fixture/escape/secret.txt"))
            .unwrap_err();
        assert_eq!(escaped.kind(), ErrorKind::PathDenied);
        assert_no_physical_leak(&escaped, &root);
        assert!(!format!("{escaped} {escaped:?}").contains("secret"));
        let native_escaped = engine
            .read(ReadRequest::new(native(&root.join("escape/secret.txt"))))
            .unwrap_err();
        assert_eq!(native_escaped.kind(), ErrorKind::PathDenied);
        assert_no_physical_leak(&native_escaped, &root);
    }
    if create_dir_link(&root.join("folder"), &root.join("linkdir")) {
        let linked_dir = engine
            .read(ReadRequest::new("/fixture/linkdir/ordinary.txt"))
            .unwrap();
        assert_eq!(linked_dir.virtual_path, "/fixture/folder/ordinary.txt");
    }

    let missing = engine
        .read(ReadRequest::new("/fixture/not-present-private-marker.txt"))
        .unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::NotFound);
    assert!(!format!("{missing:?}: {missing}").contains("private-marker"));
    assert_no_physical_leak(&missing, &root);

    let valid = engine
        .read(ReadRequest::new("/fixture/folder/ordinary.txt"))
        .unwrap();
    assert!(!format!("{valid:?}").contains("inert fixture"));
    assert!(!format!("{valid:?}").contains("ordinary.txt"));
}

#[test]
fn unsupported_text_is_rejected_without_returning_any_payload() {
    let scratch = Scratch::new("fixture-unsupported");
    let root = scratch.dir("root");
    let engine = FileEngine::new(approved_root("fixture", &root));
    for (name, bytes) in [
        ("invalid.txt", &[0xf0, 0x28, 0x8c, 0x28][..]),
        ("utf16.txt", &[0xff, 0xfe, b'a', 0][..]),
        ("nul-bytes.txt", b"first\0second"),
        ("control.txt", b"a\x1b"),
        ("double-bom.txt", b"\xef\xbb\xbf\xef\xbb\xbfhello"),
        ("ignored.PNG", b"text-looking bytes"),
    ] {
        scratch.file(&format!("root/{name}"), bytes);
        let error = engine
            .read(ReadRequest::new(format!("/fixture/{name}")))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnsupportedText, "{name}");
        assert_no_physical_leak(&error, &root);
    }
}

#[test]
fn rejects_raw_or_rendered_budget_overflow_no_truncation_or_offset_guessing() {
    let scratch = Scratch::new("fixture-budget");
    let root = scratch.dir("root");
    scratch.file("root/line.txt", b"hello");
    scratch.file("root/blank-lines.txt", b"\n\n\n\n");
    let engine = FileEngine::new(approved_root("fixture", &root));
    let mut request = ReadRequest::new("/fixture/line.txt");
    request.max_bytes = Some(4);
    assert_eq!(
        engine.read(request).unwrap_err().kind(),
        ErrorKind::TooLarge
    );
    let mut request = ReadRequest::new("/fixture/line.txt");
    request.max_bytes = Some(6);
    assert_eq!(
        engine.read(request).unwrap_err().kind(),
        ErrorKind::TooLarge
    );
    let mut request = ReadRequest::new("/fixture/line.txt");
    request.max_bytes = Some(7);
    assert_eq!(engine.read(request).unwrap().numbered_text, "1\thello");
    let mut request = ReadRequest::new("/fixture/blank-lines.txt");
    request.max_bytes = Some(7);
    assert_eq!(
        engine.read(request).unwrap_err().kind(),
        ErrorKind::TooLarge
    );
    for size in [0, MAX_BYTES + 1] {
        let mut request = ReadRequest::new("/fixture/line.txt");
        request.max_bytes = Some(size);
        assert_eq!(
            engine.read(request).unwrap_err().kind(),
            ErrorKind::InvalidLimit
        );
    }
}

#[test]
fn range_rejects_inversion_and_outside_tagged_mcp_integer_bounds() {
    let scratch = Scratch::new("fixture-range-bounds");
    let root = scratch.dir("root");
    scratch.file("root/small.txt", b"a\nb\nc");
    let engine = FileEngine::new(approved_root("fixture", &root));
    for (start, end) in [
        (Some(3), Some(2)),
        (Some(0), None),
        (None, Some(0)),
        (Some(100_000_001), None),
        (None, Some(100_000_001)),
    ] {
        let request = ReadRequest {
            path: "/fixture/small.txt".to_owned(),
            start_line: start,
            end_line: end,
            max_bytes: None,
        };
        assert_eq!(
            engine.read(request).unwrap_err().kind(),
            ErrorKind::InvalidRange
        );
    }
    let safe = engine
        .read(ReadRequest {
            path: "/fixture/small.txt".to_owned(),
            start_line: Some(100_000_000),
            end_line: None,
            max_bytes: None,
        })
        .unwrap();
    assert_eq!(
        (safe.first_line, safe.last_line, safe.total_lines),
        (100_000_000, 99_999_999, 3)
    );
    assert!(!safe.has_more);
}

#[test]
fn range_does_not_expand_input_trust_or_reveal_contents_in_debug() {
    let scratch = Scratch::new("fixture-range-redaction");
    let root = scratch.dir("root");
    scratch.file("root/ordinary.txt", b"synthetic-sensitive\r\nnext\n");
    scratch.file("root/unsupported.txt", b"first\n\xff");
    let engine = FileEngine::new(approved_root("fixture", &root));
    let native_path = native(&root.join("ordinary.txt"));
    let rejected = "/unexpected/ordinary.txt".to_owned();
    let request = ReadRequest {
        path: rejected.clone(),
        start_line: Some(1),
        end_line: Some(1),
        max_bytes: None,
    };
    let error = engine.read(request).unwrap_err();
    assert!(matches!(
        error.kind(),
        ErrorKind::PathDenied | ErrorKind::UnknownRoot
    ));
    assert!(!format!("{error:?} / {error}").contains(&rejected));
    assert_no_physical_leak(&error, &root);
    let via_native = engine
        .read(ReadRequest {
            path: native_path,
            start_line: Some(1),
            end_line: Some(1),
            max_bytes: None,
        })
        .unwrap();
    assert_eq!(via_native.virtual_path, "/fixture/ordinary.txt");
    assert_eq!(via_native.numbered_text, "1\tsynthetic-sensitive");
    let unsupported = engine
        .read(ReadRequest {
            path: "/fixture/unsupported.txt".to_owned(),
            start_line: Some(1),
            end_line: Some(1),
            max_bytes: None,
        })
        .unwrap_err();
    assert_eq!(unsupported.kind(), ErrorKind::UnsupportedText);
    let approved = engine
        .read(ReadRequest {
            path: "/fixture/ordinary.txt".to_owned(),
            start_line: Some(1),
            end_line: Some(1),
            max_bytes: None,
        })
        .unwrap();
    assert_eq!(approved.numbered_text, "1\tsynthetic-sensitive");
    assert!(approved.has_more);
    assert!(!format!("{approved:?}").contains("synthetic-sensitive"));
    assert!(!format!("{approved:?}").contains("ordinary.txt"));
}

#[cfg(target_os = "linux")]
#[test]
fn matches_approved_read_text_formatter_on_linux() {
    use comgu_approved_read::ApprovedRoot;
    use comgu_approved_read::text::BoundTextRoot;

    let scratch = Scratch::new("fixture-linux-parity");
    let root = scratch.dir("root");
    let engine = FileEngine::new(approved_root("fixture", &root));
    let full_rows: Vec<Vec<String>> =
        include_str!("../../../tests/reference/approved-read-text/fixtures/v4-read.tsv")
            .lines()
            .map(|row| row.split('\t').map(str::to_owned).collect())
            .collect();
    let range_rows: Vec<Vec<String>> =
        include_str!("../../../tests/reference/approved-read-text/fixtures/v4-range.tsv")
            .lines()
            .map(|row| row.split('\t').map(str::to_owned).collect())
            .collect();
    for row in &full_rows {
        scratch.file(&format!("root/{}", row[1]), &hex(&row[3]));
    }
    for row in &range_rows {
        scratch.file(&format!("root/{}", row[1]), &hex(&row[3]));
    }
    let fd = std::fs::File::open(&root).unwrap().into();
    let approved = ApprovedRoot::from_trusted_directory(fd).unwrap();
    let bound = BoundTextRoot::new(approved, "fixture").unwrap();

    for row in &full_rows {
        let expected = bound.read_full(&row[2], None).unwrap();
        let actual = engine.read(ReadRequest::new(&row[2])).unwrap();
        assert_eq!(actual.virtual_path, expected.virtual_path, "{}", row[0]);
        assert_eq!(actual.numbered_text, expected.numbered_text, "{}", row[0]);
        assert_eq!(actual.file_bytes, expected.file_bytes, "{}", row[0]);
        assert_eq!(
            actual.charged_text_bytes, expected.charged_text_bytes,
            "{}",
            row[0]
        );
        assert_eq!(actual.first_line, expected.first_line, "{}", row[0]);
        assert_eq!(actual.last_line, expected.last_line, "{}", row[0]);
        assert_eq!(actual.total_lines, expected.total_lines, "{}", row[0]);
    }
    for row in &range_rows {
        let start = from_request(&row[4]);
        let end = from_request(&row[5]);
        let max = from_request(&row[6]);
        let request = ReadRequest {
            path: row[2].clone(),
            start_line: start,
            end_line: end,
            max_bytes: max,
        };
        if row[7] == "INVERTED" {
            assert_eq!(
                bound.read_range(&row[2], start, end, max).unwrap_err(),
                comgu_approved_read::text::ReadFailure::InvalidRange
            );
            assert_eq!(
                engine.read(request).unwrap_err().kind(),
                ErrorKind::InvalidRange
            );
            continue;
        }
        if row[7] == "NATIVE_LIMIT" {
            assert_eq!(
                bound.read_range(&row[2], start, end, max).unwrap_err(),
                comgu_approved_read::text::ReadFailure::TooLarge
            );
            assert_eq!(
                engine.read(request).unwrap_err().kind(),
                ErrorKind::TooLarge
            );
            continue;
        }
        let expected = bound.read_range(&row[2], start, end, max).unwrap();
        let actual = engine.read(request).unwrap();
        assert_eq!(
            actual.virtual_path, expected.section.virtual_path,
            "{}",
            row[0]
        );
        assert_eq!(
            actual.numbered_text, expected.section.numbered_text,
            "{}",
            row[0]
        );
        assert_eq!(actual.file_bytes, expected.section.file_bytes, "{}", row[0]);
        assert_eq!(
            actual.charged_text_bytes, expected.section.charged_text_bytes,
            "{}",
            row[0]
        );
        assert_eq!(actual.first_line, expected.section.first_line, "{}", row[0]);
        assert_eq!(actual.last_line, expected.section.last_line, "{}", row[0]);
        assert_eq!(
            actual.total_lines, expected.section.total_lines,
            "{}",
            row[0]
        );
        assert_eq!(actual.has_more, expected.has_more, "{}", row[0]);
    }
}
