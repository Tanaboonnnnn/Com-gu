//! The single source-reviewed reference. No caller selects this expected data.

use super::{AsarDigest, PayloadObservation, ProgramDigest, SetupDigest, V417_SETUP, V417_SOURCE};

struct Reference {
    source: [u8; 40],
    setup: SetupDigest,
    program: ProgramDigest,
    asar: AsarDigest,
}

// The author replayed the public setup receipt using the frozen recipe;
// independent review checked the evidence without rerunning the decoder.
// Reference members are not observations of installed file bytes.
// The production code does not open or parse the receipt at runtime.
const PUBLISHED: Reference = Reference {
    source: V417_SOURCE,
    setup: V417_SETUP,
    program: ProgramDigest(hex(
        b"a069f8f49ab73bb417832909e5aa471614bdb91509b1d906a77443f2c05b7a0d",
    )),
    asar: AsarDigest(hex(
        b"29a81e0f637dc0cecba58651255ae568ae6006352ff1555e001a061cf030288d",
    )),
};

const fn hex(value: &[u8; 64]) -> [u8; 32] {
    const fn nybble(byte: u8) -> u8 {
        match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            _ => panic!("invalid source-reviewed digest literal"),
        }
    }
    let mut out = [0; 32];
    let mut i = 0;
    while i < 32 {
        out[i] = (nybble(value[i * 2]) << 4) | nybble(value[i * 2 + 1]);
        i += 1;
    }
    out
}

impl Reference {
    fn matches(&self, payload: &PayloadObservation) -> bool {
        self.source == V417_SOURCE
            && self.setup == V417_SETUP
            && self.program.0 != [0; 32]
            && self.asar.0 != [0; 32]
            && self.program.0 != self.asar.0
            && self.program.0 != V417_SETUP.0
            && self.asar.0 != V417_SETUP.0
            && self.program == payload.program
            && self.asar == payload.asar
    }
}

#[cfg(windows)]
pub(super) fn v417_program_reference() -> (u64, ProgramDigest) {
    // Byte count for ComGu.exe in the same pinned public payload catalog.
    (235_649_536, PUBLISHED.program)
}

pub(super) fn matches_published(payload: &PayloadObservation) -> bool {
    PUBLISHED.matches(payload)
}

/// A false reference is constructible only inside the test build.
#[cfg(test)]
pub(super) struct TestCatalog {
    pub(super) source: [u8; 40],
    pub(super) setup: SetupDigest,
    pub(super) program: ProgramDigest,
    pub(super) asar: AsarDigest,
}

#[cfg(test)]
pub(super) fn matches_test_catalog(catalog: &TestCatalog, payload: &PayloadObservation) -> bool {
    Reference {
        source: catalog.source,
        setup: catalog.setup,
        program: catalog.program,
        asar: catalog.asar,
    }
    .matches(payload)
}

#[cfg(test)]
pub(super) fn published_digests_for_test() -> (ProgramDigest, AsarDigest) {
    (PUBLISHED.program, PUBLISHED.asar)
}

#[cfg(test)]
#[test]
fn compiled_reference_matches_exact_public_receipt_without_upgrading_evidence() {
    fn printable_hex(value: [u8; 32]) -> String {
        use std::fmt::Write;
        let mut s = String::with_capacity(64);
        for byte in value {
            write!(&mut s, "{byte:02x}").unwrap();
        }
        s
    }
    const RECEIPT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../scripts/rewrite/windows-v417-payload-catalog/catalog-receipt.json"
    ));
    // Compare the whole stable receipt rather than search for hashes as
    // substrings; reproducing the NOT_RUN labels is part of the contract.
    let expected = r#"{
  "decoder": {
    "sha256": "9b8d5d966c7544aeaef792c4a3568ee9ae58f807b9d71922754d024a59ff37b9",
    "version": "libarchive 3.7.4"
  },
  "format": "comgu-v417-public-windows-x64-payload-static-v1",
  "limitations": {
    "asar_metadata_version": "NOT_RUN",
    "current_binding_or_install_authority": "NOT_RUN",
    "installed_payload": "NOT_RUN",
    "installer_execution": "NOT_RUN",
    "publisher_authentication": "NOT_RUN"
  },
  "payload": {
    "ComGu.exe": {
      "bytes": 235649536,
      "embedded_certificate_state": "no_embedded_certificate_table",
      "format": "AMD64 PE32+",
      "sha256": "@PROGRAM@"
    },
    "resources/app.asar": {
      "bytes": 17609742,
      "sha256": "@ASAR@"
    }
  },
  "public_setup": {
    "bytes": 158675697,
    "embedded_certificate_state": "no_embedded_certificate_table",
    "file": "ComGu-Setup-x64.exe",
    "format": "x86 PE32 NSIS bootstrap",
    "sha256": "@SETUP@"
  },
  "release": "v4.1.7",
  "source_commit": "@SOURCE@",
  "stored_application_archive": {
    "bytes": 157825228,
    "declared_directory_count": 45,
    "declared_regular_file_count": 231,
    "declared_uncompressed_file_bytes": 528981524,
    "offset": 317405,
    "record_index": 7
  }
}
"#
    .replace("@PROGRAM@", &printable_hex(PUBLISHED.program.0))
    .replace("@ASAR@", &printable_hex(PUBLISHED.asar.0))
    .replace("@SETUP@", &printable_hex(PUBLISHED.setup.0))
    .replace("@SOURCE@", std::str::from_utf8(&PUBLISHED.source).unwrap());
    assert_eq!(RECEIPT, expected);
}
