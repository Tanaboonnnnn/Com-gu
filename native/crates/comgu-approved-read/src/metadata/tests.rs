use super::*;
use crate::MAX_READ_BYTES;
use std::{
    fs::{self, DirBuilder, File, FileTimes, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, symlink},
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};

fn fixture() -> PathBuf {
    static ANCHOR: OnceLock<PathBuf> = OnceLock::new();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let anchor = ANCHOR.get_or_init(|| {
        let root = PathBuf::from(
            std::env::var_os("COMGU_FILE_STAT_FIXTURE_ROOT")
                .expect("provide fresh private COMGU_FILE_STAT_FIXTURE_ROOT for metadata I/O"),
        );
        assert!(root.is_absolute());
        let checks = fs::symlink_metadata(&root).unwrap();
        assert!(
            checks.is_dir()
                && checks.mode() & 0o7777 == 0o700
                && checks.uid() == rustix::process::geteuid().as_raw()
        );
        assert_eq!(fs::canonicalize(&root).unwrap(), root);
        assert!(fs::read_dir(&root).unwrap().next().is_none());
        root
    });
    let root = anchor.join(format!(
        "file-stat-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    DirBuilder::new().mode(0o700).create(&root).unwrap();
    root
}
// The disposable outer harness owns cleanup: no unlink in these tests.
fn cap(root: &std::path::Path) -> ApprovedMetadataRoot {
    ApprovedRoot::from_trusted_directory(File::open(root).unwrap().into())
        .unwrap()
        .into_metadata_only()
}
fn put(root: &std::path::Path, name: &str, content: &[u8], modified_ms: u64) -> File {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.join(name))
        .unwrap();
    f.write_all(content).unwrap();
    f.set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_millis(modified_ms)))
        .unwrap();
    f
}
fn hex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[test]
#[ignore = "real descriptor metadata; supply a fresh private COMGU_FILE_STAT_FIXTURE_ROOT and run --ignored"]
fn four_v4_stat_fields_match_real_descriptor_metadata_without_echoing_paths() {
    let root = fixture();
    let scope = cap(&root);
    let rows: Vec<_> = include_str!("../../fixtures/v4-stat.tsv").lines().collect();
    assert_eq!(rows.len(), 4);
    for row in rows {
        let cols: Vec<_> = row.split('\t').collect();
        assert_eq!(cols.len(), 6);
        assert_eq!(cols[1], "file");
        let body = hex(cols[2]);
        let given = cols[3].parse::<u64>().unwrap();
        let _known = put(&root, cols[0], &body, given);
        let result = scope.inspect_regular(cols[0]).unwrap();
        assert_eq!(result.bytes, cols[4].parse::<u64>().unwrap());
        assert_eq!(result.modified_ms, cols[5].parse::<u64>().unwrap());
        let birth = fs::metadata(root.join(cols[0]))
            .unwrap()
            .created()
            .ok()
            .and_then(|created| created.duration_since(UNIX_EPOCH).ok())
            .map(|since| since.as_millis().try_into().unwrap());
        assert_eq!(result.created_ms, birth);
        assert!(!format!("{result:?}").contains(cols[0]));
    }
}

#[test]
#[ignore = "real descriptor metadata; supply a fresh private COMGU_FILE_STAT_FIXTURE_ROOT and run --ignored"]
fn metadata_size_is_available_for_sparse_file_larger_than_content_limit() {
    let root = fixture();
    let f = put(&root, "sparse", b"", 1700000001000);
    let size = MAX_READ_BYTES as u64 + 1;
    f.set_len(size).unwrap();
    let root_file = File::open(&root).unwrap();
    let approved = ApprovedRoot::from_trusted_directory(root_file.into()).unwrap();
    assert_eq!(
        approved.read_bounded("sparse", MAX_READ_BYTES),
        Err(ReadError::TooLarge)
    );
    let metadata = approved
        .into_metadata_only()
        .inspect_regular("sparse")
        .unwrap();
    assert_eq!(metadata.bytes, size);
}

#[test]
#[ignore = "real descriptor metadata; supply a fresh private COMGU_FILE_STAT_FIXTURE_ROOT and run --ignored"]
fn metadata_refuses_hidden_and_nonregular_names_without_link_following() {
    let root = fixture();
    let _visible = put(&root, "target", b"visible", 1700000001000);
    let _hidden = put(&root, ".hidden", b"hidden", 1700000001000);
    DirBuilder::new()
        .mode(0o700)
        .create(root.join(".private"))
        .unwrap();
    let _nested = put(&root, ".private/child", b"private", 1700000001000);
    DirBuilder::new()
        .mode(0o700)
        .create(root.join("nested"))
        .unwrap();
    let _nested_visible = put(&root, "nested/visible", b"scoped", 1700000001000);
    symlink("target", root.join("alias")).unwrap();
    let _linked = put(&root, "linked", b"shared", 1700000001000);
    fs::hard_link(root.join("linked"), root.join("second-instance")).unwrap();

    let scope = cap(&root);
    for hidden in [".hidden", ".private/child", ".not-present"] {
        assert_eq!(scope.inspect_regular(hidden), Err(ReadError::Denied));
    }
    for unsupported in ["nested", "linked", "second-instance"] {
        assert_eq!(
            scope.inspect_regular(unsupported),
            Err(ReadError::NotSingleLinkRegular)
        );
    }
    assert_eq!(scope.inspect_regular("alias"), Err(ReadError::Denied));
    assert_eq!(scope.inspect_regular("missing"), Err(ReadError::NotFound));
    assert_eq!(scope.inspect_regular("nested/visible").unwrap().bytes, 6);
    for unsupported in [
        "",
        "/fixture/target",
        "nested/../target",
        "tar?et",
        "bad\nname",
    ] {
        let e = scope.inspect_regular(unsupported).unwrap_err();
        assert_eq!(e, ReadError::InvalidRelativePath);
        if !unsupported.is_empty() {
            assert!(!format!("{e:?} / {e}").contains(unsupported));
        }
    }
}

#[test]
fn scalar_conversion_matches_v4_pre_epoch_and_submillisecond_rules() {
    assert_eq!(unix_ms(-1, 999_999_999), Some(0));
    assert_eq!(unix_ms(0, 0), Some(0));
    assert_eq!(unix_ms(1, 58_999_999), Some(1058));
    assert_eq!(unix_ms(1, 1_000_000_000), None);
    assert_eq!(unix_ms(i64::MAX, 0), None);
}

#[test]
fn basic_statx_result_without_mount_capability_is_refused_even_with_birth() {
    // The bits alone are synthetic, not produced by a syscall or host change.
    for supplied in [
        StatxFlags::BASIC_STATS,
        StatxFlags::BASIC_STATS | StatxFlags::BTIME,
    ] {
        assert_eq!(
            project_regular(supplied, 0o100600, 1, 7, (10, 12_000_000), (2, 500_000_000)),
            Err(ReadError::Unavailable),
        );
    }
}

#[test]
fn qualifying_statx_keeps_optional_birth_and_never_infers_it_from_unused_fields() {
    let supplied = StatxFlags::BASIC_STATS | StatxFlags::MNT_ID;
    assert_eq!(
        project_regular(
            supplied,
            0o100600,
            1,
            7,
            (10, 12_000_000),
            (0, 1_000_000_000)
        )
        .unwrap(),
        RegularFileMetadata {
            bytes: 7,
            modified_ms: 10_012,
            created_ms: None
        },
    );
    for (birth, expected) in [((2, 500_000_000), 2500), ((-1, 900_000_000), 0)] {
        assert_eq!(
            project_regular(
                supplied | StatxFlags::BTIME,
                0o100600,
                1,
                7,
                (10, 12_000_000),
                birth,
            )
            .unwrap(),
            RegularFileMetadata {
                bytes: 7,
                modified_ms: 10_012,
                created_ms: Some(expected)
            },
        );
    }
    assert_eq!(
        project_regular(
            supplied - StatxFlags::TYPE,
            0o100600,
            1,
            7,
            (10, 12_000_000),
            (2, 0),
        ),
        Err(ReadError::Unavailable),
    );
}
