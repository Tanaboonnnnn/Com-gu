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
5. Prototype a separate SQLite projection crate (`rusqlite` 0.44.0, bundled
   SQLite, default features off). Use only a v5-named database in a caller-approved,
   exclusively owned profile; distinguish clean creation from existing format and
   persist with an explicit transaction. Keep this out of packaged/runtime builds
   until profile ownership, interruption proofs and platform packaging are verified.
   This isolated storage does not read credentials or import the v4 database.
