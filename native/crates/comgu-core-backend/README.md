# ComGu v5 native Core backend (MCP server -> File engine + job runtime)

**Status:** native workspace crate, library only. It implements
`comgu_mcp_server::CoreBackend` and wires the loopback Core MCP server to the
approved-root File engine (`comgu-files`) and the durable job runtime
(`comgu-jobs`). It opens no listener, reads no profile, launches no process and
performs no network I/O. It is not wired to a live Core/profile startup or CLI
yet.

## What is wired

| Core tool | Backend behaviour |
| --- | --- |
| `read` | `FileEngine::metadata` classifies the path, then `FileEngine::read` for text files, `FileEngine::list` (one level) for directories, and metadata-only answers when Read is off. Output matches the v4.1.7 `readOne` shapes: `--- /alias/path — lines X-Y of Z, size, modified ISO ---` header, `N\tline` numbered text, `(more lines follow — continue from line N)` note, `d`/`f`/`?` directory lines, `--- path — ERROR ---` sections. |
| `find` | `FileEngine::search` with the pinned `find` schema: name/content mode, `path`, `include`, `exclude`, `case_sensitive`, `max_results`. Output matches the v4.1.7 `find` text (`path` or `path:line: text` hits, `No matches`, `files_scanned`/`elapsed_ms`/`results_returned` footer, `content_file_limit` for content mode, `truncated:` reason). Regex content search is refused by the engine itself. |
| `view_image` | No image decoding engine exists in this native build. Returns `TOOL_UNAVAILABLE: view_image is not available in this native Core build: no image decoding engine is wired.` (`isError: true`). The server's live guard still answers `TOOL_DISABLED` first when Read is off. |
| `apply_patch` | No patch engine. `TOOL_UNAVAILABLE` (live guard `TOOL_DISABLED` first). |
| `exec_command`, `write_stdin` | No process/PTY engine. `TOOL_UNAVAILABLE` (live guard `TOOL_DISABLED` first). |

The v4.1.7 `session` and `agents` feature tools are not part of the v5 Core
surface: the server never registers them and answers `-32602 Tool <name> not
found`. Desktop tools (`observe`, `computer`) are not handled by this backend;
the server's Desktop seam returns `TOOL_UNAVAILABLE` until the CUA adapter is
wired.

No missing engine is faked: there is no synthetic content, no placeholder
image, no queued job standing in for a command, and no new MCP tool.

## Operation-time authorization

The server checks the coarse live prerequisite before dispatch
(`read` needs read/browse/metadata, `find` needs search, `view_image` needs
read, and so on). The backend re-checks the operation-time permission and
returns the existing v4.1.7 refusal text:

- `read` on a directory without Browse: `TOOL_DISABLED: listing folders needs
  the Browse folders permission.` section (matching v4, not an error result).
- `read` on a file without Read but with Metadata: metadata section plus
  `(file contents need the Read files permission)`; content is withheld.
- `read`/`find` called with the capability off: the server's `TOOL_DISABLED`
  message (defense in depth in the backend too).
- Revoking a permission after a tool was exposed keeps the cached name listed
  and refuses the call; re-granting lets the same exposed tool run again.

## Job runtime wiring

The v4.1.7 Core MCP tool surface has no job tool, so none was invented. The
backend exposes the durable job runtime on its public API for the Core host
(CLI, local control or a future engine):

- `submit_job(SubmitRequest) -> Result<SubmitResult, JobError>`
- `job_status(id) -> Result<Option<JobRecord>, JobError>`
- `list_jobs(limit) -> Result<Vec<JobRecord>, JobError>`
- `cancel_job(id) -> Result<CancelOutcome, JobError>`
- `reconcile_job(id, ReconcileEvidence) -> Result<JobRecord, JobError>`

`NativeCoreBackend::with_jobs(Arc<JobRuntime>)` attaches a runtime opened by
the host on an already-authorized private profile directory. Without a wired
runtime every job method fails closed with `JobError::Unavailable`. The
backend never opens the job store itself and never replays an interrupted job.

## Deliberate differences from v4

- **No glob expansion.** The File engine refuses `*`/`?` path segments
  (`path contains a glob character`) instead of expanding them. The pinned
  descriptor still advertises glob support; a caller using a glob gets an
  explicit refusal, not a silently broadened read.
- **No image/binary decoding.** `read` on an image or binary returns the
  engine's `file is outside the supported UTF-8 text subset` refusal;
  `view_image` returns `TOOL_UNAVAILABLE`.
- **No partial read truncation.** When the selected text exceeds `max_bytes`
  the engine refuses with `full text exceeds read budget` instead of returning
  a partial page. `has_more` only reflects a line range that ends before the
  file's last line.
- **UTF-8 text subset.** One optional leading UTF-8 BOM; UTF-16 and control
  bytes other than `\n`/`\r`/`\t` are refused for `read`.
- **Deterministic directory order.** Directories first, then UTF-8 byte order
  (v4 used locale collation).
- **`created: unknown`** when the platform does not report a creation time.

## Security posture

- No new listener: the only socket is the server's `127.0.0.1:0` loopback
  listener. The backend performs no bind, connect or DNS call.
- Tokenized path admission, loopback Host/Origin checks, body bounds and
  JSON-RPC negotiation remain entirely in `comgu-mcp-server`; the backend does
  not see or weaken them.
- Errors are path-free with respect to physical roots: messages name only
  virtual aliases/paths or static reasons. Tests assert the raw, canonical and
  verbatim-stripped physical root never appears in a response.
- Arguments are validated strictly (`additionalProperties: false`, pinned
  bounds) before any engine call; unknown properties are refused.
- Blocking file work runs on `tokio::task::spawn_blocking`, so a long search
  does not block the server's async workers.

## Verification

Local Windows x64 (gnu toolchain, build output and test temp on `D:`):

```sh
export PATH="/c/Users/teant/mingw64/bin:$PATH"
export CARGO_TARGET_DIR="D:/comgu_v5/.capy-build/COMG-18"
export COMGU_TEST_TMP="D:/comgu_v5/.capy-build/COMG-18/test-tmp"
cargo +1.97.1-x86_64-pc-windows-gnu fmt --manifest-path native/Cargo.toml --all -- --check
cargo +1.97.1-x86_64-pc-windows-gnu test --manifest-path native/Cargo.toml --locked --workspace
cargo +1.97.1-x86_64-pc-windows-gnu clippy --manifest-path native/Cargo.toml --locked --workspace --all-targets -- -D warnings
```

`tests/loopback.rs` (9 tests) drives the real loopback socket with the real
`NativeCoreBackend`, `ApprovedRoots`/`FileEngine` and a disposable
`JobRuntime`:

1. `initialize_list_and_read_real_file_over_tokenized_loopback` — initialize,
   tools/list, `tools/call read` returning real file content (virtual and
   native path spellings), line range, directory listing, empty folder and the
   modern envelope.
2. `live_guard_refusal_after_permission_revoke_and_operation_time_checks` —
   revoke all capabilities, cached names stay listed, `TOOL_DISABLED` refusal
   without content, re-grant works, metadata-only withholds content, Browse-off
   directory section, search-off `find` refusal.
3. `find_tool_searches_approved_roots_and_refuses_unsupported_shapes` —
   content/name hits, explicit file scope, regex refusal, invalid regex mode,
   path-free missing path.
4. `unsupported_tools_return_honest_unavailable_refusals` — every tool without
   an engine returns `TOOL_UNAVAILABLE`; `session` and `agents` are unknown
   tools; live guard `TOOL_DISABLED` still wins when the permission is off.
5. `path_free_errors_never_disclose_physical_roots` — missing path, unknown
   root, traversal, glob, native path outside roots, image and binary refusals;
   raw/canonical physical root never appears.
6. `read_argument_validation_partial_failures_and_budget_refusals` — strict
   schema validation, `max_bytes` refusal, range past end, partial multi-read,
   multi-file range note.
7. `auth_is_not_weakened_with_the_real_backend` — wrong/missing/cross-surface
   tokens get 404, Desktop surface never exposes Core tools, non-loopback Host
   and Origin are refused, protected-resource metadata still works.
8. `job_submission_and_status_are_wired_to_the_job_runtime` — submit, poll
   status to `SUCCEEDED`, idempotent duplicate, conflict, list, cancel on a
   terminal job, MCP server sharing the backend never invents a job tool, and
   the no-runtime backend fails closed with `JobError::Unavailable`.
9. `gemini_combined_path_serves_core_tools_and_desktop_seam` — the Gemini
   combined path lists Core + Desktop tools, `read` reaches the real File
   engine, `observe`/`computer` return `TOOL_UNAVAILABLE`, `session`/`agents`
   stay unknown, and the ChatGPT Core/Desktop paths keep their own tool sets.

## NOT_RUN

- Live Core/profile startup under `ProfileLease`, installed-app restart and
  real connector/provider jobs (the runtime is opened on a disposable profile
  directory with a synthetic handler in tests).
- Image decoding, patch engine and process/PTY engine: not present in this
  native build; the backend refuses them explicitly. Desktop driver/CUA
  adapter: not wired; the server's Desktop seam returns `TOOL_UNAVAILABLE`.
- Real user files, live ChatGPT/Dotmai/Gemini connectors, tunnels, OAuth,
  packaging and release claims.
- macOS/Linux local runs (the hosted native probe runs the workspace tests on
  Linux x64, Windows x64 and macOS arm64).
