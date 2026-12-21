# Inactive Windows compile-only source

This folder is not registered in a build, workflow, package, or installed
product. It cannot launch WebView or read a caller's profile. Its reviewed
entry only exits with code 78. The historical parent draft mentioned in
LOCKED_HANDOFF.md is intentionally not included or used.

The [Windows x64 runner receipt](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50770177573)
observed an Evergreen WebView2 registration and SDK 26100; it did not
launch WebView. Its Visual Studio 2022 probe did not match the actual
[Visual Studio 2026 image inventory](https://github.com/actions/runner-images/blob/win25-vs2026/20261213.340/images/windows/Windows2025-VS2026-Readme.md).

1. Materialize on approved private disposable Linux storage using README.md.
   Run the source checks in a disposable assembly with the output named
   `windows-shell` alongside `test_source.py`, `SOURCE.SHA256`, and
   `check-image-inputs.ps1`. Move the verified ledger beside the crate in
   that same disposable assembly. To run the exact materializer fixtures,
   put `materialize.py` and `test_materialize.py` together in
   `materializer-draft/` beside that crate and ledger. If the host presents
   a Git marker on the scratch path, stop rather than remove or ignore it.
   Neither suite runs a Windows executable.
2. A separate Windows compile-only run needs verified stock-image and
   compiler identities, exact pre-existing Windows Cargo/Rustc fingerprints,
   a verified read-only handoff of pinned dependency inputs, and qualified
   process-tree network isolation. These are unverified; do not substitute
   an online build or downscope host protections. No workflow is enabled here.
3. A future launcher is a different reviewed revision. This specimen may
   not be passed off as a Windows app, installation or upgrade.

Windows-native build, artifact/resource verification and smoke: NOT_RUN.
