# Portable NSIS archive audit and later build decision

**Current status: NOT_RUN for the public ZIP, stock compiler qualification,
compiler import/PE observations, native build and any runtime.** No download,
compiler, installer, workflow or runner action is part of this recipe. It
only audits a caller-supplied, already-open read-only file for the exact
public content pin. This is a provenance input to a review, not permission
to stage or run a compiler.

## A. Stock scenario: not qualified

The pinned Windows [image inventory][stock] doesn't declare NSIS. That is
not a live negative. Dot Cloud PATH has no MakeNSIS; current hosted evidence
does not identify any compiler bytes or a complete toolset. On the next
separately authorized changed packaging run, a useful stock-only observation
would inspect these exact fixed possibilities and no PATH/browser search:

- `C:\Program Files (x86)\NSIS\Bin\makensis.exe`
- `C:\Program Files\NSIS\Bin\makensis.exe`

The NSIS [distribution source][source-layout] treats the root launcher and
`Bin\makensis.exe` as separate files. Looking at a version string or finding
the root executable cannot select a compiler. Observe ordinary non-reparse
ancestors and regular files, then safe fixed version/size/hash labels for
the direct binary and its separately reviewed stock inputs. Do not even
launch a version command. Multiple hits, any ambiguity, another version,
an unknown hash, missing inputs, no exact image/inventory, or unavailable
observation leave compilation **NOT_RUN**. A later stock candidate still
needs independently trusted exact per-file hashes for the compiler, reviewed
DLL closure, bootstrap data and applicable notices. No dynamic choice,
fallback or downloads follow stock observation.

## B. Portable scenario: the archive-only approval comes first

The one [published artifact][asset] at the fixed URI
[nsis-3.13.zip][zip] advertises 2.25 MB and SHA-256
`ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8`.
The compiler is a public no-cost input; any actual selected CI usage must
fit the existing approved quota. No paid host, account, personal profile,
package installation or dynamic metadata is contemplated. The stock route
above must not trigger this route automatically. With separate authorization
to retrieve this single archive, receive it into private scratch and pass a
regular read-only descriptor as stdin. Do not choose any mirror, executable,
nested package, or dependency based on discovered content.

The audit reads no path or URL from a caller and makes no network requests.
It checks the exact pin **before** looking at ZIP structure and again
before returning a result. It holds only the limited archive bytes in
memory; never writes an extracted member or runs a tool from the archive.
It uses one finite ZIP profile: at most 4 MiB archive, 512 KiB central
directory, 1,024 entries, 64 MiB declared uncompressed aggregate and
16 MiB maximum per non-target member. Fixed-offset input reads, bounded
EOCD/record count, and exact central/local CRC fields, size fields and
names precede selected streams. It rejects volumes, aliases, unsafe paths,
links/special files, overlap, unsupported compression/flags and
alternate-name/ZIP64 extras. ZIP data descriptors (flag bit 3) are outside
this fixed profile, including on unselected entries. If the official ZIP
uses them the audit stays `NOT_RUN`; do not relax the recipe.
Only the following exact paths can yield member hashes (nor is this list
proof of a usable compiler closure):

| Artifact-relative path | Maximum streamed | Purpose |
|---|---:|---|
| `nsis-3.13/Bin/makensis.exe` | 2 MiB | Required direct compiler candidate; never the root wrapper |
| `nsis-3.13/Stubs/zlib-x86-unicode` | 256 KiB | Required proposed stock Unicode zlib bootstrap data |
| `nsis-3.13/COPYING` | 128 KiB | Required vendor notice text; not a license judgment |
| `nsis-3.13/Bin/zlib1.dll` | 512 KiB | Optional audit observation only, not selected for staging unless static import evidence and separate review establish it is needed |

Names are emitted only if they are exact constants in this table. Selected
streams are incrementally hashed within their declared/external bounds.
The audit checks returned decoded length, ZIP CRC (via `ZipExtFile`),
SHA-256 and that a final read returns no additional decoded bytes. It does
not prove exact deflate termination or absence of compressed trailer data.
No raw member payload, ZIP names outside the table, environment paths,
compiler stdout, or credentials are emitted.
Review of [NSIS module licenses][license] is separate from collecting the
notice file. In particular, no root launcher, `NSIS.exe`, installer,
Plugins/System DLLs, config, NSIS includes or arbitrary extras are staged.
If actual imports, target variant, notice obligations, or bootstrap data
need anything not in this narrow scope, stop for a new review; do not
grow the allowlist in the runner.

Run only **after** selection of an actual approved cached public archive:

```sh
env -i PATH=/usr/bin:/bin LC_ALL=C LANG=C \
  /usr/bin/python3 -I -B -S audit_portable_zip.py \
  < "$APPROVED_PUBLIC_NSIS_313_ZIP"
```

Use a clean Linux audit slot, reading fd 0. Output is one ASCII JSON line
to a pipe/terminal; the process limit forbids regular-file writes, caps
virtual address space at 256 MiB, CPU at 10/11 seconds and wall clock at
15 seconds. A rejected/missing input returns `NOT_RUN`/exit 2 with a fixed
reason; an externally terminated run (including a hard limit) has no
receipt and is not ready. A successful exact archive/member comparison
returns `READY_FOR_REVIEW`/exit 0 and per-member sizes and hashes. Even it
states compiler platform/imports, signer, license obligations, compiler
closure and staging approval, stock qualification and execution all
`NOT_RUN`. The earlier `compiler-source.json` stays a published-source
record, not a claim that compiler bytes were seen.

## C. A real build is a later separately approved decision

After an independent reviewer receives the exact public archive receipt,
independently checks those exact bytes and notice contents, verifies the
direct program's static PE/imports and bootstrap compatibility, and pins
**each** staged member's SHA and size, a later review can authorize one
build-only CI attempt on the standard already-authorized Windows pool.
The same archive and exact approved per-file receipts would be required
before writes into empty private runner scratch. The optional ZIP member
above is not a staging choice until separately demonstrated necessary.
Never execute the root launcher or discover dependencies by running a
compiler on unproven bytes. Provenance first, then expressly authorized
compiler only. Use the original rehearsed source hash, absolute tool path
and fixed compiler arguments already documented in this directory. Build
with scrubbed environment, empty plugin namespace, no installer invocation,
no output upload or stable run. Verify only the resulting static identity
metadata and discard the private executable. Do not add an always-on
job, a second heartbeat-only run or a release gate; that lane, toolset and
receipt remain unapproved and unimplemented here.

`python3 -B -m unittest -v test_audit_portable_zip.py` only uses small
invented ZIPs (inert text, not a tool or payload) and checks that the public
CLI refuses synthetic archives. It does not read the published ZIP, make
network requests, stage files or run a compiler, on Linux or Windows.

[stock]: https://github.com/actions/runner-images/blob/win25-vs2026/20261213.340/images/windows/Windows2025-VS2026-Readme.md
[source-layout]: https://github.com/nsis-dev/nsis/blob/master/Examples/makensis.nsi
[asset]: https://github.com/tauri-apps/binary-releases/releases/expanded_assets/nsis-3.13
[zip]: https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip
[license]: https://nsis.sourceforge.io/License
