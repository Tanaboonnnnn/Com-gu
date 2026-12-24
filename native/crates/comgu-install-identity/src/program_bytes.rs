//! Detached comparison of an input byte sequence to the Windows v4.1.7 catalog.
//! A match says nothing about the sequence's origin or a held installed object.

use std::io::{ErrorKind, Read};

const CHUNK_BYTES: usize = 64 * 1024;
const INTERRUPT_LIMIT: usize = 4;

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramByteMatch {
    MatchesCatalog,
    Different,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramStreamError {
    WrongLength,
    ReadUnavailable,
    #[cfg(windows)]
    HashUnavailable,
}

/// Compare a caller-admitted stream at its start to the pinned v4.1.7 program.
/// Reads at most the catalog length and one EOF-check byte; does not select a
/// path, open or authenticate a file, or establish held install identity.
/// Call only on a bounded, exclusively owned reader in a non-UI workflow.
/// This byte comparison is not a deadline for the underlying reader.
#[cfg(windows)]
pub fn verify_v417_program_bytes(
    reader: &mut impl Read,
) -> Result<ProgramByteMatch, ProgramStreamError> {
    let (length, digest) = crate::lineage::v417_program_reference();
    windows::compare(reader, length, digest.0)
}

fn read_checked(reader: &mut impl Read, output: &mut [u8]) -> Result<usize, ProgramStreamError> {
    for _ in 0..=INTERRUPT_LIMIT {
        match reader.read(output) {
            Ok(n) if n <= output.len() => return Ok(n),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            _ => return Err(ProgramStreamError::ReadUnavailable),
        }
    }
    Err(ProgramStreamError::ReadUnavailable)
}

fn feed_exact(
    reader: &mut impl Read,
    mut remaining: u64,
    mut feed: impl FnMut(&[u8]) -> Result<(), ProgramStreamError>,
) -> Result<(), ProgramStreamError> {
    let mut chunk = [0; CHUNK_BYTES];
    while remaining != 0 {
        let wanted = remaining.min(CHUNK_BYTES as u64) as usize;
        let n = read_checked(reader, &mut chunk[..wanted])?;
        if n == 0 {
            return Err(ProgramStreamError::WrongLength);
        }
        feed(&chunk[..n])?;
        remaining -= n as u64;
    }
    if read_checked(reader, &mut chunk[..1])? != 0 {
        return Err(ProgramStreamError::WrongLength);
    }
    Ok(())
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows {
    use super::{ProgramByteMatch, ProgramStreamError, Read, feed_exact};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash,
        BCryptFinishHash, BCryptHashData,
    };

    struct Sha256(BCRYPT_HASH_HANDLE);

    impl Sha256 {
        fn new() -> Result<Self, ProgramStreamError> {
            let mut handle = null_mut();
            // SAFETY: the fixed Windows SHA-256 pseudo-handle needs no provider
            // open/close. CNG allocates its own state with a null/zero buffer.
            // The out pointer is valid for one handle; there is no secret input.
            let status = unsafe {
                BCryptCreateHash(
                    BCRYPT_SHA256_ALG_HANDLE,
                    &mut handle,
                    null_mut(),
                    0,
                    null(),
                    0,
                    0,
                )
            };
            if status < 0 || handle.is_null() {
                return Err(ProgramStreamError::HashUnavailable);
            }
            Ok(Self(handle))
        }

        fn update(&mut self, bytes: &[u8]) -> Result<(), ProgramStreamError> {
            let size =
                u32::try_from(bytes.len()).map_err(|_| ProgramStreamError::HashUnavailable)?;
            // SAFETY: this handle is live and uniquely owned, and bytes stays
            // readable for exactly size bytes during this synchronous call.
            if unsafe { BCryptHashData(self.0, bytes.as_ptr(), size, 0) } < 0 {
                return Err(ProgramStreamError::HashUnavailable);
            }
            Ok(())
        }

        fn finish(self) -> Result<[u8; 32], ProgramStreamError> {
            let mut output = [0; 32];
            // SAFETY: the fixed SHA-256 algorithm outputs 32 bytes. The
            // result buffer is writable for all 32 and the handle is live.
            if unsafe { BCryptFinishHash(self.0, output.as_mut_ptr(), 32, 0) } < 0 {
                return Err(ProgramStreamError::HashUnavailable);
            }
            Ok(output)
        }
    }

    impl Drop for Sha256 {
        fn drop(&mut self) {
            // SAFETY: only a successful create constructs this owning wrapper.
            // Finishing a hash does not release the CNG object.
            unsafe { BCryptDestroyHash(self.0) };
        }
    }

    pub(super) fn compare(
        reader: &mut impl Read,
        length: u64,
        expected: [u8; 32],
    ) -> Result<ProgramByteMatch, ProgramStreamError> {
        let mut hash = Sha256::new()?;
        feed_exact(reader, length, |bytes| hash.update(bytes))?;
        Ok(if hash.finish()? == expected {
            ProgramByteMatch::MatchesCatalog
        } else {
            ProgramByteMatch::Different
        })
    }

    #[cfg(test)]
    #[test]
    fn windows_cng_compares_a_known_inert_sha256_value() {
        // SHA-256("abc"), computed independently from this API.
        let expected = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ];
        assert_eq!(
            compare(&mut b"abc".as_slice(), 3, expected),
            Ok(ProgramByteMatch::MatchesCatalog)
        );
        assert_eq!(
            compare(&mut b"abd".as_slice(), 3, expected),
            Ok(ProgramByteMatch::Different)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Cursor};

    struct TinyReads<'a>(&'a [u8]);

    impl Read for TinyReads<'_> {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let cap = output.len().min(2);
            self.0.read(&mut output[..cap])
        }
    }

    #[test]
    fn exact_reader_streams_short_chunks_once_in_order() {
        let mut source = TinyReads(b"abcde");
        let mut seen = Vec::new();
        feed_exact(&mut source, 5, |bytes| {
            seen.extend_from_slice(bytes);
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, b"abcde");
    }

    #[test]
    fn exact_reader_rejects_premature_eof_and_only_reads_one_extra_byte() {
        for input in [b"ab".as_slice(), b"abcde".as_slice()] {
            let mut source = Cursor::new(input);
            let mut fed = 0;
            assert_eq!(
                feed_exact(&mut source, 3, |bytes| {
                    fed += bytes.len();
                    Ok(())
                }),
                Err(ProgramStreamError::WrongLength)
            );
            assert_eq!(fed, input.len().min(3));
            assert_eq!(source.position(), input.len().min(4) as u64);
        }
    }

    struct Interruptions(usize);

    impl Read for Interruptions {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            self.0 += 1;
            Err(io::Error::from(ErrorKind::Interrupted))
        }
    }

    #[test]
    fn exact_reader_bounds_interruptions_instead_of_looping_forever() {
        let mut source = Interruptions(0);
        assert_eq!(
            feed_exact(&mut source, 1, |_| panic!("unexpected bytes")),
            Err(ProgramStreamError::ReadUnavailable)
        );
        assert_eq!(source.0, INTERRUPT_LIMIT + 1);
    }

    struct InvalidCount;

    impl Read for InvalidCount {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            Ok(output.len() + 1)
        }
    }

    #[test]
    fn exact_reader_fails_closed_on_malformed_read_count() {
        assert_eq!(
            feed_exact(&mut InvalidCount, 1, |_| panic!("unexpected bytes")),
            Err(ProgramStreamError::ReadUnavailable)
        );
    }
}
