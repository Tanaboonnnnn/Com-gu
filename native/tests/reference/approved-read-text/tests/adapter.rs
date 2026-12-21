#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]
use comgu_approved_read::ApprovedRoot;
use comgu_approved_read_text::{BoundTextRoot, DEFAULT_MAX_BYTES, MAX_BYTES, ReadFailure};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct OwnedFixture(PathBuf);
impl OwnedFixture {
    fn create() -> Self {
        for _ in 0..64 {
            let base = std::env::temp_dir().join(format!(
                "comgu-approved-text-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&base) {
                Ok(()) => return Self(base),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("test fixture creation: {}", e.kind()),
            }
        }
        panic!("could not reserve a fresh fixture directory")
    }
    fn put(&self, relative: &str, data: &[u8]) {
        let file = self.0.join(relative);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, data).unwrap();
    }
    fn root(&self) -> ApprovedRoot {
        let owned_directory = fs::File::open(&self.0).unwrap().into();
        ApprovedRoot::from_trusted_directory(owned_directory).expect("test-only descriptor root")
    }
    fn bound(&self) -> BoundTextRoot {
        BoundTextRoot::new(self.root(), "fixture")
            .expect("scope configured by the trusted test owner")
    }
}
impl Drop for OwnedFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn hex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .chunks_exact(2)
        .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
        .collect()
}
#[test]
fn actual_linux_fd_reads_match_all_seven_captured_v4_text_projections() {
    let temp = OwnedFixture::create();
    let gate = temp.bound();
    assert_eq!((DEFAULT_MAX_BYTES, MAX_BYTES), (262144, 524288));
    for row in include_str!("../fixtures/v4-read.tsv").lines() {
        let f: Vec<_> = row.split('\t').collect();
        assert_eq!(f.len(), 11);
        temp.put(f[1], &hex(f[3]));
        let physical = gate.read_full(f[2], None).unwrap();
        assert_eq!(physical.virtual_path, f[4], "{}", f[0]);
        let e: Vec<usize> = f[5..10].iter().map(|n| n.parse().unwrap()).collect();
        assert_eq!(
            [
                physical.file_bytes,
                physical.charged_text_bytes,
                physical.first_line,
                physical.last_line,
                physical.total_lines
            ],
            e.as_slice(),
            "{}",
            f[0]
        );
        assert_eq!(physical.numbered_text.as_bytes(), hex(f[10]), "{}", f[0]);
    }
}
#[test]
fn wrong_alias_native_or_nonliteral_spellings_never_address_a_root() {
    let temp = OwnedFixture::create();
    temp.put("document.txt", b"one");
    let gate = temp.bound();
    assert_eq!(
        gate.read_full("/FIXTURE/document.txt", None)
            .unwrap()
            .virtual_path,
        "/fixture/document.txt"
    );
    let actual = temp.0.join("document.txt");
    for p in [
        "document.txt",
        "/other/document.txt",
        "/fixture",
        "/fixture/",
        "/fixture//document.txt",
        "/fixture/./document.txt",
        "/fixture/tree/../document.txt",
        "/fixture/foo\\name",
        "/fixture/*",
        "/fixture/bad\u{0001}.txt",
        actual.to_str().unwrap(),
    ] {
        assert_eq!(
            gate.read_full(p, None).unwrap_err(),
            ReadFailure::PathDenied
        );
    }
    for alias in ["", "skills", ".bad", "WORKSPACE", "space slash/", "alias\n"] {
        assert!(matches!(
            BoundTextRoot::new(temp.root(), alias),
            Err(ReadFailure::InvalidAlias)
        ));
    }
}
#[test]
fn scope_does_not_broaden_to_directory_or_link_and_errors_stay_path_free() {
    let temp = OwnedFixture::create();
    temp.put("folder/ordinary.txt", b"inert fixture");
    std::os::unix::fs::symlink(Path::new("folder/ordinary.txt"), temp.0.join("linked.txt"))
        .unwrap();
    let gate = temp.bound();
    assert_eq!(
        gate.read_full("/fixture/folder", None).unwrap_err(),
        ReadFailure::NotRegular
    );
    let denied = gate.read_full("/fixture/linked.txt", None).unwrap_err();
    assert_eq!(denied, ReadFailure::AccessDenied);
    let missing = gate
        .read_full("/fixture/not-present-private-marker.txt", None)
        .unwrap_err();
    assert_eq!(missing, ReadFailure::NotFound);
    assert!(!format!("{missing:?}: {missing}").contains("private-marker"));
    let valid = gate
        .read_full("/fixture/folder/ordinary.txt", None)
        .unwrap();
    assert!(!format!("{valid:?}").contains("inert fixture"));
    assert!(!format!("{valid:?}").contains("ordinary.txt"));
}
#[test]
fn unsupported_text_is_rejected_without_returning_any_payload() {
    let temp = OwnedFixture::create();
    for (name, bytes) in [
        ("invalid.txt", &[0xf0, 0x28, 0x8c, 0x28][..]),
        ("utf16.txt", &[0xff, 0xfe, b'a', 0][..]),
        ("nul.txt", b"first\0second"),
        ("control.txt", b"a\x1b"),
        ("double-bom.txt", b"\xef\xbb\xbf\xef\xbb\xbfhello"),
        ("ignored.PNG", b"text-looking bytes"),
    ] {
        temp.put(name, bytes);
        assert_eq!(
            temp.bound()
                .read_full(&format!("/fixture/{name}"), None)
                .unwrap_err(),
            ReadFailure::UnsupportedText
        );
    }
}
#[test]
fn rejects_raw_or_rendered_budget_overflow_no_truncation_or_offset_guessing() {
    let temp = OwnedFixture::create();
    temp.put("line.txt", b"hello");
    temp.put("blank-lines.txt", b"\n\n\n\n");
    let gate = temp.bound();
    assert_eq!(
        gate.read_full("/fixture/line.txt", Some(4)).unwrap_err(),
        ReadFailure::TooLarge
    );
    assert_eq!(
        gate.read_full("/fixture/line.txt", Some(6)).unwrap_err(),
        ReadFailure::TooLarge
    );
    assert_eq!(
        gate.read_full("/fixture/line.txt", Some(7))
            .unwrap()
            .numbered_text,
        "1\thello"
    );
    assert_eq!(
        gate.read_full("/fixture/blank-lines.txt", Some(7))
            .unwrap_err(),
        ReadFailure::TooLarge
    );
    for size in [0, MAX_BYTES + 1] {
        assert_eq!(
            gate.read_full("/fixture/line.txt", Some(size)).unwrap_err(),
            ReadFailure::InvalidLimit
        );
    }
}
