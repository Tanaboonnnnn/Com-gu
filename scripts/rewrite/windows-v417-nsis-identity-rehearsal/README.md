# Non-installable Windows NSIS identity rehearsal

**Status: source review only.** No compiler was acquired, selected, installed
or executed. No NSIS output was built or executed. No installer, MSI evidence,
device/profile/registry access, release or upload changes. This is an
installer-facing build-only plan, not an installable candidate or installer.

The input records the documented v4.1.7 Windows x64 **per-user** NSIS identity.
The [v4 builder configuration][v4-source] pins the legacy GUID. The
app-builder-lib 26.15.7 lock-pinned template puts the unquoted previous
destination in HKCU `Software\<GUID>` `InstallLocation`; it puts `DisplayVersion`
under the separate uninstall GUID key. The [v4 compatibility include][v4-compat]
identifies one competing historical uninstall entry. The keys/version in the
rehearsal are inert PE version metadata strings only: there is no key
discovery, `SetRegView`, registration, path selection, account check, or
assumption that a current installation matches. This does not create or
preserve an installed Windows identity. Its own diagnostic PE version is
0.0.0.1; reference version 4.1.7 is only a separately named metadata field.

Do not copy the [stock Tauri 2.13.1 NSIS template][tauri-template] as-is.
It keys uninstall by product name and performs previous-location selection
before the preinstall hook. A late Tauri hook, forced destination `/D`, or
the old uninstall command is not a substitute for the future independent
per-user ownership, path/handle and receipt binder. The existing side-by-side
WiX rehearsal is a different channel and remains untouched.

## Why this input cannot script an install

`rehearsal.nsi.in` is exact ASCII text for a possible separately approved
build. Its first and only `.onInit` instruction is `Abort`; the sole section
is also abort-only. There are no branches, extra callbacks, includes, macros,
compile-time shell commands, runtime plugins, payload files, install-directory
or updater logic, registry calls, launch, hooks, or uninstall/rollback actions.
The [NSIS callback documentation][on-init] documents abort behavior.
The script contains no side-effecting instructions other than termination.
That static property is not a claim about NSIS engine startup, temporary or
OS activity, or evidence from running the result. **Never run an output,
even for a smoke test or to check that it aborts.** Do not sign, retain,
distribute, upload, or reuse it as a production installer.

## Minimum tool decision (not approved to execute yet)

1. The exact [runner image inventory][stock] lists WiX but does not declare
   MakeNSIS. Missing from the list means **unknown**, not a live negative.
   Dot Cloud had no `makensis` or `cargo-tauri` on its PATH. If useful in a
   separately reviewed changed Windows packaging build, piggyback a
   **read-only** stock observation of the two exact possibilities
   `C:\Program Files (x86)\NSIS\Bin\makensis.exe` and
   `C:\Program Files\NSIS\Bin\makensis.exe`. These replace the earlier
   root-level candidates: the root `makensis.exe` launcher is never a
   compiler candidate. Observe the direct binary without executing it.
   Inspect fixed ancestors for ordinary
   non-reparse directories and the leaf for a bounded regular non-reparse
   file before collecting file-version metadata and SHA-256. Use fixed
   presence/ambiguous/unsupported labels; do not discover tools with PATH
   search, aliases, shell wrappers or execute a version command during
   discovery. An observed version/hash is not itself trust.
2. If no exact already-approved compiler/provenance match is established,
   compile stays **NOT_RUN**. An alternative first needs separate approval
   to receive one portable **official published** NSIS 3.13 archive for
   the [read-only audit](PORTABLE_ARCHIVE_AUDIT.md), with no extraction or
   execution. Any later staging in disposable build scratch is a separate
   decision. [Tauri's public binary release][binary]
   identifies the original source; its [asset metadata][asset] publishes
   the SHA-256 in `compiler-source.json` and displayed 2.25 MB size. These
   are external references, not actual downloaded bytes or a verified
   executable signer. Proposed cap: 4 MiB compressed, 64 MiB total staged.
   Verify exact archive SHA-256 before inspecting members; reject unsafe
   or ambiguous members and inventory the fixed compiler, required stock
   Unicode zlib bootstrap data and notice files. No OS installation, global
   cache or PATH change, plugin invocation, Tauri CLI fallback download,
   mirrors, personal computer, or paid service. A host with no permitted
   quota stays NOT_RUN. Do not execute a staged compiler before exact
   executable, required inputs, packaging dependencies and license review.
3. [NSIS licensing][license]: core and zlib generally use the zlib/libpng
   license; upstream separately identifies bzip2 and LZMA licensing.
   This source chooses zlib only and loads no runtime plugin. Retain and
   inspect actual compiler archive notices if staging is approved. The
   published ZIP checksum does not attest signer, individual compiler hash,
   archive contents at this host, or distribution rights for a future
   product. No compiler collection or binary redistribution is performed.

## Exact later build command shape (design; do not run in this phase)

In a separately approved disposable build, use the independently verified
absolute path to one MakeNSIS executable and an empty owned working directory.
Stage only the exact reviewed input bytes as `rehearsal.nsi`. Use a reviewed clean
environment with fixed tool data and scratch TEMP/TMP, no inherited NSIS
overrides or ambient profile paths. Fixed compiler arguments:
`/NOCONFIG /NOCD /WX /V2 rehearsal.nsi` ([upstream command line][cli]).
No shell, arbitrary arguments, `/D`, `/X`, runtime plugins, elevation, setup
launch or output retention. `/NOCONFIG` disallows reading an ambient
`nsisconf.nsh`. Stage this input only after tool and sandbox prerequisites
pass. Bound stdout/stderr, compiler time, temporary output and child ownership;
fail closed on missing version, digest or file, extra outputs or nonzero exit.
Inspect at most static PE headers and version fields of the private fixed-name
output before scratch cleanup. This would only prove that the identity text
can compile to the expected static metadata. It would not qualify old
registration, migration, installed upgrade, UAC, runtime or release.

`python3 -B -m unittest -v test_identity_rehearsal.py` checks exact source
bytes and text-only scope, minimally altered inert text failing that shape,
and source receipt labels. The tests do not discover NSIS, read a registry
or execute an installer. No workflow calls them. Compilation is **NOT_RUN**
until after tool qualification and separate exact build approval.

[v4-source]: https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/electron-builder.yml#L87-L101
[v4-compat]: https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/scripts/nsis-compat.nsh
[tauri-template]: https://github.com/tauri-apps/tauri/blob/tauri-v2.13.1/crates/tauri-bundler/src/bundle/windows/nsis/installer.nsi
[on-init]: https://nsis.sourceforge.io/Reference/.onInit
[stock]: https://github.com/actions/runner-images/blob/win25-vs2026/20261213.340/images/windows/Windows2025-VS2026-Readme.md
[binary]: https://github.com/tauri-apps/binary-releases/releases/tag/nsis-3.13
[asset]: https://github.com/tauri-apps/binary-releases/releases/expanded_assets/nsis-3.13
[license]: https://nsis.sourceforge.io/License
[cli]: https://nsis.sourceforge.io/Docs/Chapter3.html
