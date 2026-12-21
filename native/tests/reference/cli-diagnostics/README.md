# ComGu developer diagnostics only

This standalone Phase 4/16 contributor prototype is deliberately named `comgu-v5-dev-diagnostics`. It is **not** the installed `comgu` command, Rust Core, a feature-parity claim, installer, or release candidate. It has no product runtime. There are no external crates, configuration/profile reads, sockets, networking, process launch, service calls, desktop/GUI setup, Node or Electron in the executable's code path. Tests launch only this candidate. No integration or repository change is part of this slice.

## Commands

- `help`, `--help`, `-h`, or no arguments: prototype-only usage; exit 0.
- `version`, `--version`, `-v`: `comgu-v5-dev-diagnostics 0.1.0 (prototype)`; exit 0, not the v4/v5 product version.
- `capabilities`, `capabilities --json`: explicitly say prototype, product runtime not present, product capabilities `NOT_RUN`; exit 0 signifies only that the diagnostic output was written.
- All other command/option combinations: diagnostic on stderr, exit 2, no argument echo and no stdout. A rejected path/token is not printed or used. Broken stdout pipe exits cleanly; another stdout error exits 1.

Reference: [v4.1.7 CLI source](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/cli/index.ts), exact commit `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`. The three version aliases and three help aliases match v4. v4's exact usage as read from source is:

```text
Usage: comgu <setup|start|stop|connect|disconnect|status|doctor|logs|roots|permissions|machine|dashboard|service|version> [--profile <path>] [--json]
```

The prototype prints its own smaller usage instead of advertising inaccessible v4 commands. No-argument TTY dashboard behavior and product flags like `--profile` are not implemented. Its new capabilities JSON is for developer inspection, not an MCP or v4/v5 runtime contract.

## Verification and built artifact

- PASS: 5 synthetic subprocess tests, covering usage/version aliases and exact output, capabilities output, unknown options/commands and non-UTF8 arguments; pass from an empty process environment. `cargo fmt --check`, locked/offline build/test and Clippy `-D warnings` passed.
- PASS: manually built the Linux x64 release-profile binary and exercised its version and JSON output. Rust 1.100.1 on Linux 6.18.64; standard dynamic Linux system dependencies `libc.so.6` and `libgcc_s.so.1` plus ELF interpreter. No external Cargo dependencies.
- Exact file: `target/release/comgu-v5-dev-diagnostics`, **284,816 bytes**, SHA-256 `b41f7d77e574d35dd2c9abd4fb99352f73eefe9ab88e1e742bbeed2f74c45034`. This is only the stripped diagnostics ELF; not the full application, installer, installed disk use, startup time, RAM, or a published release.
- NOT_RUN: all product features, older distro/libc compatibility, Windows/macOS/ARM64, packaging/install/upgrade, resource benchmark; no Core built here. Inspect independent changes before integration.

Reproduce using trusted Rust tools on the candidate:

```sh
cargo fmt --check
cargo test --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings
cargo build --locked --offline --release
cargo tree --locked --offline
stat -c '%s bytes' target/release/comgu-v5-dev-diagnostics
sha256sum target/release/comgu-v5-dev-diagnostics
target/release/comgu-v5-dev-diagnostics capabilities --json
```


This reference stays in its own Cargo workspace. The release profile below
does not configure or measure the v5 product. Exit 0 means diagnostic command
handling succeeded; if output was closed early, it does not prove receipt of
the bytes. The standalone binary is not bundled or renamed as ComGu.
