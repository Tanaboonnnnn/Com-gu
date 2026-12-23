# comgu-bench

Loopback latency harness for the native Core MCP server, `NativeCoreBackend`,
the File engine, the durable job store and the CLI process start.

The binary creates a disposable approved root with ~204 files (a 1 KiB and a
64 KiB text file, a small PNG, a patch target and ten directories of twenty
files), starts the real `McpServer` with `NativeCoreBackend` + `JobRuntime`,
and measures over loopback:

- `initialize`, `tools/list` (legacy + modern), `tools/call` `read` (1 KiB,
  64 KiB), `find` (name and content on the small tree)
- `tools/call` `exec_command`, `view_image`, `apply_patch` — reported as
  `not_wired` when the backend honestly answers `TOOL_UNAVAILABLE`
- direct File engine `metadata`/`read`/`search` breakdown (`engine_*`)
- direct `JobStore` `submit`/`get`/`list` latency (`job_*`)
- CLI process start to first output and exit for `version` and
  `status --profile <dir> --json` against an in-process authenticated control
  endpoint (`cli_*`)

Each scenario runs `--warmup` unrecorded iterations then `--runs` recorded
iterations (default 50) and reports median, nearest-rank p95, min, mean and
max. The client sends `Connection: keep-alive`; when the server answers
`Connection: keep-alive` the connection is reused, otherwise the client
reconnects per request as before. Use `--fresh` to force one connection per
request.

## Usage

Build and run in release for meaningful numbers (keep `CARGO_TARGET_DIR`,
`TMP` and `TEMP` on D:):

```sh
cargo +1.97.1-x86_64-pc-windows-gnu build --manifest-path native/Cargo.toml \
  --locked --release -p comgu-bench -p comgu-cli
target/release/comgu-bench --runs 50 --warmup 3 \
  --tmp D:/comgu_v5/.capy-build/tmp \
  --cli target/release/comgu-v5-cli-foundation.exe
```

Options: `--json` (machine-readable environment + results), `--only NAME`
(substring filter), `--fresh`, `--no-cli`, `--list`.

The harness does not dispatch CI, install anything, touch a live profile or
use the network beyond loopback. Its scratch directory is removed on exit.
