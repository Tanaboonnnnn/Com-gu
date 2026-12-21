# Private Linux x64 native CLI archive

Build-only packaging proof for the native **version-only** foundation. The
distinct `comgu-v5-cli-foundation-linux-x64.internal.tar.gz` name is not an
input to the v4 installer/update channel and must not be published, installed,
or described as a ComGu release candidate. No legacy CLI, Core, desktop,
profile migration, tunnel, sandbox runtime or service is included.

Requires Linux x64, the project's pinned Rust 1.100.1, a pre-existing Cargo
cache and Python 3.11+ standard library. Use a trusted source checkout on a
disposable machine with no real profiles or credentials mounted. Build only
the reviewed workspace target. In particular, do not download or build
against a random binary that merely has the preview filename.

```sh
set -eu
umask 077
# Set this beforehand to the independently reviewed source commit.
test "$(git rev-parse HEAD)" = "$APPROVED_COMGU_SOURCE_SHA"
work="$(mktemp -d)"
mkdir -m 700 "$work/out"
export CARGO_TARGET_DIR="$work/target"
CARGO_PROFILE_RELEASE_STRIP=true cargo +1.100.1 build \
  --manifest-path native/Cargo.toml --locked --offline --release \
  -p comgu-cli --bin comgu-v5-cli-foundation
binary="$CARGO_TARGET_DIR/release/comgu-v5-cli-foundation"
# Capture this only from the exact trusted build above; this is not validation
# if replaced with a digest calculated from an arbitrary binary input.
built_sha="$(sha256sum "$binary" | cut -d' ' -f1)"
python3 -IB -S scripts/rewrite/native-cli-preview/preview_archive.py \
  --binary "$binary" --binary-sha256 "$built_sha" \
  --source-commit "$APPROVED_COMGU_SOURCE_SHA" --output-dir "$work/out" \
  > "$work/receipt.json"
(cd scripts/rewrite/native-cli-preview && python3 -IB -S -m unittest discover -v)
```

The caller vouches for the source and ELF digest; the source SHA in the JSON
receipt is a label, not independently derived attestation. The binary and
checked-out project MIT notice are bounded regular files opened without
following final symlinks. The ELF header, x64 machine, entry point and GNU
dynamic interpreter are checked without executing the input. The output
directory is pre-created, caller-controlled and mode `0700`; do not share it
with another process running as the same user. The verified archive is
placed there at mode `0600` without replacing an existing name.

Exactly four regular USTAR members may appear, in order: the native preview
binary (0755), intact project `LICENSE`, static `README.txt`, and relative
`SHA256SUMS` for the preceding three (all 0644). Tar and gzip times are zero,
ownership metadata fixed, and there are no installer scripts, paths to an
existing app or profile, embedded Node/Rust toolchains or foreign targets.
The tool checks the completed member headers, data hashes and bounded
padding directly from the archive stream, never extracting files to disk.
Identical pinned ELF/notice bytes and the same packaging implementation
and compression tooling produced identical archive and receipt bytes across
two private directories. This is not a claim that rebuilt Rust binaries or
gzip implementations on other hosts produce the same bytes.

Measured from exact source `5066e2510f76e33c402042225676e6512f8124ab` on
Debian Linux x64: stripped version-only ELF **338,968 B**, private archive
**167,181 B** (SHA-256
`e8819b4e97cb900869ece7c4ec25469ffbb1b2f8f2fcfb4558969c15a136b167`).
The ELF dynamically links system libc/libgcc_s and the GNU ELF loader.
These are only preview payload/download measurements, not installed size,
runtime RAM, latency, ABI compatibility or notice/SBOM clearance for any
future distribution. No release policy or CI gate changes.
