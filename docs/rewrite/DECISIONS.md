# Initial decisions

1. Coexist with the untouched v4 runtime on an isolated branch; Rust domain core
   first, then authenticated headless service and Tauri thin UI.
2. Preserve provider-specific identities and authorization, not just parity of
   the happy path. Synthetic differential tests come before provider integrations.
3. Candidate GUI backend starts as single owned CLI child using private stdio on
   an authorized request, with sidecar cleanup and evidence fencing. Keep
   package installation separate from lazy startup. Benchmark an SDK worker
   only off Electron/Tauri UI threads and only if it has a material advantage.
4. Tokio, database and WebView dependencies enter with a demonstrated need and
   target audit, not a blank scaffold. The first Rust crate is dependency-free.
