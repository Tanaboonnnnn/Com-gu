# comgu-image: bounded `view_image` validation and transport encoding

**Status:** native workspace crate, library only. It implements the image
engine behind the Core `view_image` tool and is wired into
`comgu-core-backend`. It opens no listener, reads no profile and performs no
network I/O.

## What it does

`view_image(engine, path)` resolves the model path through the approved-root
`comgu_files::FileEngine` (virtual `/alias/...` or native absolute paths inside
an approved root), reads the file under the transport ceiling, proves the bytes
decode to pixels, and returns the base64 payload plus concrete MIME type for an
MCP `image` content block.

Accepted formats and decoders (all pure Rust, no C dependencies):

| Format | MIME | Decoder | Proof |
| --- | --- | --- | --- |
| PNG | `image/png` | `png` 0.18 | full decode of the first frame (chunk CRC checks on critical chunks, inflate, unfilter) |
| JPEG | `image/jpeg` | `zune-jpeg` 0.5 (strict mode) | headers plus full scan decode to RGB |
| GIF | `image/gif` | `gif` 0.14 (indexed output) | logical screen plus first frame LZW decode |
| WebP | `image/webp` | `image-webp` 0.2 | first frame (VP8/VP8L, or first ANMF frame) decode |

A file whose signature matches but whose bitstream cannot be decoded is refused
with the single model-facing message
`unable to process image: invalid or unsupported image data`. This matches the
v4.1.7 `view_image` contract: an `image` content block the consumer cannot
decode breaks the whole message stream, so anything short of proof is a
rejection.

## Limits

- **Wire envelope:** 8 MiB (`MAX_VIEW_IMAGE_WIRE_BYTES`), with 64 KiB reserved
  for JSON framing and result metadata (`MAX_VIEW_IMAGE_WIRE_OVERHEAD`).
- **Raw image ceiling:** `MAX_VIEW_IMAGE_BYTES` = 6,242,304 bytes, so the base64
  expansion plus metadata fits the 8 MiB envelope. A larger file is refused
  before reading with `image is too large to return ({size}; limit {limit})`.
- **Decoded pixels:** 16,777,216 (`MAX_DECODED_IMAGE_PIXELS`). Geometry is
  checked from headers before allocating the output buffer.
- **Decoded bytes:** 64 MiB (`MAX_DECODED_IMAGE_BYTES`). PNG's decoder limits,
  GIF's per-frame memory limit, WebP's memory limit and the JPEG output buffer
  size are all bounded by this value.
- **Animated images:** only the first frame is decoded (matching the v4
  `sharp` default `pages=1`); the full file is still bounded by the raw ceiling.
- **JPEG DNL images** (SOF height 0, height supplied by a later DNL marker) are
  refused because geometry cannot be checked before decoding.

## Path-free errors

Errors name only the virtual path or a static reason. A native path or unknown
root is never echoed: the `unable to locate image at ...` prefix uses the
virtual path when the input is a virtual path under an approved alias, and
`the requested path` otherwise. The physical approved-root path never appears
in a result or error.

## Verification

Local Windows x64 (gnu toolchain, build output and test temp on `D:`):

```sh
export PATH="/c/Users/teant/mingw64/bin:$PATH"
export CARGO_TARGET_DIR="D:/comgu_v5/.capy-build/COMG-23"
export COMGU_TEST_TMP="D:/comgu_v5/.capy-build/COMG-23/test-tmp"
cargo +1.97.1-x86_64-pc-windows-gnu fmt --manifest-path native/Cargo.toml --all -- --check
cargo +1.97.1-x86_64-pc-windows-gnu test --manifest-path native/Cargo.toml --locked -p comgu-image
cargo +1.97.1-x86_64-pc-windows-gnu clippy --manifest-path native/Cargo.toml --locked -p comgu-image --all-targets -- -D warnings
```

`tests/validation.rs` covers valid PNG/JPEG/GIF/WebP fixtures, the v4
structurally-plausible-but-undecodable fixtures (PNG missing IDAT, corrupt
deflate with valid chunk CRC, valid zlib header over garbage, truncated pixel
data, oversized geometry; JPEG without scan data or entropy data; GIF without a
frame or LZW data; WebP VP8X-only, empty VP8, garbage VP8, plausible VP8 prefix
without a bitstream), approved-root resolution (virtual and native spellings),
the transport ceiling, missing/invalid/outside-root/traversal refusals and the
no-physical-leak assertion.

## NOT_RUN

- macOS/Linux local runs (the hosted native probe runs the workspace tests on
  Linux x64, Windows x64 and macOS arm64).
- Live Core/profile startup and real connector image delivery.
- Real user images beyond the synthetic fixtures.
