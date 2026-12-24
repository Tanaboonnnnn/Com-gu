# Static public v4.1.7 Windows x64 payload catalog

This is read-only release provenance evidence, **not** an install or an
application run, a trusted current binder, a shipping program manifest, a
loader for installed apps, or a new release gate. Nothing calls this script
from the v5 product. It does not run an installer, read a profile or
registry, fetch over the network, install tools, extract payload files, or
upload anything. The receipt is small JSON with public artifact facts only.

The reference is the exact [published v4.1.7 x64 setup][release] pinned to
[source 11bcbf23][source]. Its size is 158,675,697 bytes and its SHA-256
`7e0f1bf95ea6b35314cc9c2cbebe9af7c5b9d88e23d37a029065545c26454188`.
The prior [static inventory][baseline] records the public setup digest
and byte count; it does not document the NSIS record layout. This exact
reader verifies the layout directly on the retained setup bytes.
The bounded private scan produces two
different, per-member SHA-256 values in `catalog-receipt.json`:
`ComGu.exe` and opaque `resources/app.asar`. No archive data is written
to a separate file. PE inspection uses a bounded prefix only. The setup
is an x86 PE32 NSIS bootstrap; the embedded program is AMD64 PE32+.
Both PE security-directory slots are zero (no embedded certificate table).
Publisher trust, external signing/catalogs, ASAR metadata/version,
installed file bytes/equality, current binding, installation, actual
runtime and upgrade remain **NOT_RUN**. A matching public checksum is
content integrity relative to the vetted release—not publisher
authentication.

## Bounds and scope

- A caller with the already independently verified, approved public asset
  passes a regular, exact-sized read-only file as fd 0. No path argument
  or filename search, new download or substitute binary is part of the
  recipe. The reader does not open an input path or attest how the host
  selected/opened fd 0. Fixed-offset reads fill one owned, fixed-size
  memory buffer, refusing shorter or longer input. Close the source
  fd, then verify SHA-256, parse and decode the same retained bytes.
  No file mapping or second full-size copy is used; rehash that retained
  buffer before a receipt. The decoder accepts only the known NSIS record with exact index,
  offset and sizes; validates the two 7-Zip header CRCs; and refuses
  unknown bootstrap/format. CRC checks are format checks, not signing.
- Uses the fixed trusted Linux x64 host libarchive 3.7.4 and exact existing
  binary SHA-256 in the receipt. The loaded handle refers to the
  checksum-verified opened host library, never an installer-supplied DLL
  or an operator-supplied executable. Use a trusted host/namespace and a
  clean process environment; the receipt does not certify transitive
  host libraries or general untrusted-archive handling.
- The stored application archive is exactly 157,825,228 bytes and the
  selected-record parser will not exceed that boundary. At most 276
  headers, declared regular file bytes 528,981,524, individual file
  ceiling 235,649,536. Check EOF, reject linked/special/encrypted entries,
  duplicate and case-aliased names, parent/type collisions and ambiguous
  lexical components. Keep raw names unchanged. Libarchive emits a single
  terminal slash marker for directory entries in this input; it is accepted
  only as directory grammar for structural checks and is never a normalized
  file target. Only the two exact literal filenames are selected.
- Requested member decompression is a 64 KiB bounded stream for precisely
  253,259,278 bytes total, with an EOF probe for each member. The declared
  metadata bound is not a count of decoder-internal decompression for
  non-target solid records. The private process enforces 1 GiB virtual
  address space, 30/31 CPU seconds, 45 seconds wall clock, no core dump
  and no regular-file writes by the reader. The launcher below also
  sets an outer timeout. The receipt is emitted only on completion.

## Reproduce in a trusted private scratch scope

With that exact approved copy already cached, have the trusted host
provide it on stdin and compare the JSON, without writing any program bytes:

```sh
set -o pipefail
env -i PATH=/usr/bin:/bin LC_ALL=C LANG=C \
  /usr/bin/timeout -k 2 47 /usr/bin/python3 -I -B -S catalog_v417.py \
  < "$VERIFIED_PUBLIC_SETUP_COPY" | cmp - catalog-receipt.json
```

`python3 -B -m unittest -v test_catalog_v417.py` uses only synthetic
headers, names, small synthetic input streams and a private sparse
zero-filled wrong-input fixture. It checks literal name grammar and
refusals, bounded program headers/certificate labels, owned fixed-offset
reads and short/overlong refusal, direct setup checksum failure and lack
of path arguments. The exact public scan was also repeated
under the frozen script and produced byte-identical JSON. No workflow or
product path calls these tests. Record the check as static release
evidence only; a separate trusted Windows collection and actual installed
verification are still required before a transition could be qualified.

[release]: https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.7
[source]: https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6
[baseline]: ../../../docs/rewrite/packaging-migration/STATIC_EVIDENCE.json
