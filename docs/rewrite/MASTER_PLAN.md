# ComGu 5.0 native rewrite

Development branch: `rewrite/v5-native`, forked from v4.1.7 at
`11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`. The shipped 4.1.7 application stays
intact while native slices are built alongside it. The target is a headless Rust/Tokio
Core, native CLI and thin Tauri 2 desktop using the system WebView. Neither Electron
nor a bundled Node.js runtime is allowed in v5 production Core. Node project work
is a separate optional execution capability with its original confinement.

1. Record pinned tooling, released-asset hashes, inventory, acceptance contracts
   and baseline. Static inspection is distinct from native install or runtime tests.
2. Port pure domain state (including durable reconciliation) and then add transactional
   storage, a per-profile owner lease, authenticated local IPC and bounded shutdown.
3. Port MCP projections using v4.1.7 loopback contract fixtures. Keep all existing
   connector identities and tunnel provider paths; this is not a public contract redesign.
4. Port root/file authorization and native processes only with parity and OS confinement
   evidence. Add native Gemini jobs separately from general Durable Run and PTY handles.
5. Add offline profile migration, idempotent backup/rollback and installer qualification.
   Add migration tests before any installed-directory takeover.
6. Connect existing UI behavior through restricted Tauri commands/events; add CUA only
   as a lazy, capability-guarded adapter. Keep optional packaged components separable.
7. Run release-equivalent parity, migration, integrity, resource and native packaging
   checks. Build a candidate and have independent review before publishing. Do not
   bless a subset as 5.0 or replace the stable branch to make a workflow run.

See the linked rewrite documents for ownership, current coverage and exact next steps.
