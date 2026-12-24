# Cross-platform ARM64 verification

Source-level cross-compilation checks for the native Rust workspace on
`aarch64-unknown-linux-gnu` and `aarch64-pc-windows-msvc`. This is a
compile/type-check record only; no ARM64 binary was linked, installed or run.

Code source checked: `672d95c06e0711a59180273ecff08c77a9ea222c`. The commits
adding this document change only `docs/rewrite/`. Host: Windows x86_64
device, Rust 1.97.1 `x86_64-pc-windows-gnu` toolchain, with
`rustup target add --toolchain 1.97.1-x86_64-pc-windows-gnu
aarch64-unknown-linux-gnu aarch64-pc-windows-msvc`.

## Results

| Target | Check | Result | Notes |
| --- | --- | --- | --- |
| `aarch64-unknown-linux-gnu` | `cargo check --locked --target aarch64-unknown-linux-gnu --workspace --all-targets` | PASS (exit 0, 0 warnings) | `CC_aarch64_unknown_linux_gnu=gcc AR_aarch64_unknown_linux_gnu=ar` for bundled SQLite; no link |
| `aarch64-unknown-linux-gnu` | `cargo clippy --locked --target aarch64-unknown-linux-gnu --workspace --all-targets -- -D warnings` | PASS (exit 0) | same CC/AR |
| `aarch64-pc-windows-msvc` | `cargo check --locked --target aarch64-pc-windows-msvc --workspace --all-targets` | PASS (exit 0, 0 warnings) with local C/AR shims; native MSVC toolchain NOT_RUN | see below |
| `aarch64-pc-windows-msvc` | `cargo clippy --locked --target aarch64-pc-windows-msvc --workspace --all-targets -- -D warnings` | PASS (exit 0) with local C/AR shims | same |
| `aarch64-pc-windows-msvc` | `cargo check --locked --target aarch64-pc-windows-msvc -p comgu-windows-core-entry --features internal-core-entry --all-targets` | PASS (exit 0) | compiles the fail-closed fallback `main` |

### Bundled SQLite and the MSVC target

`comgu-jobs` and `comgu-storage` depend on `rusqlite` with `bundled`, so the
`libsqlite3-sys` build script compiles `sqlite3.c` for the target. `cargo check`
does not link, but the build script still needs a C compiler and archiver:

- On `aarch64-unknown-linux-gnu`, `CC_aarch64_unknown_linux_gnu=gcc` and
  `AR_aarch64_unknown_linux_gnu=ar` (host mingw gcc/ar) satisfy the build
  script. The resulting archive is never linked.
- On `aarch64-pc-windows-msvc`, the default `cl.exe` lookup fails on this
  device (`failed to find tool "cl.exe": program not found`; no Visual Studio
  or MSVC build tools installed). For the type-check only, the check was rerun
  with `CC_aarch64_pc_windows_msvc=gcc` and an `AR` shim translating the
  MSVC-style `-out:<path>` / `-nologo` arguments to `ar rcs`. The archive is
  never linked. A real `aarch64-pc-windows-msvc` build/link with MSVC
  `cl.exe`/`link.exe` and the Windows SDK is **NOT_RUN**.

## Target gates found (no compile fixes required)

No cfg, pointer-width or target-import compile errors were found on either
ARM64 target, and no source changes were needed. Existing gates behave as
follows on ARM64:

- `comgu-confinement` Linux backend (`src/platform/linux.rs`) is compiled for
  both `x86_64` and `aarch64`: `AUDIT_ARCH` is `0xc000_00b7` on aarch64
  (`0xc000_003e` on x86_64), the seccomp `seccomp_data` offsets are the same
  for both 64-bit architectures, and `iopl`/`ioperm` are added to the denied
  syscall list only on x86_64. Runtime enforcement on an aarch64 kernel is
  **NOT_RUN**.
- `comgu-linux-core-entry` builds its real entry only for
  `all(target_os = "linux", target_arch = "x86_64")`. On
  `aarch64-unknown-linux-gnu` it compiles the fallback `main` returning
  `ExitCode::FAILURE` (fail-closed; Linux ARM64 Core is not qualified).
- `comgu-windows-core-entry` builds its real entry only for
  `all(windows, target_arch = "x86_64", target_env = "msvc")`; its `build.rs`
  returns early for any other target. On `aarch64-pc-windows-msvc` it compiles
  the fallback `main` returning `ExitCode::FAILURE` (fail-closed; Windows ARM64
  Core is not qualified).
- `comgu-windows-owner-fs` compiles for `aarch64-pc-windows-msvc`; its
  `core_mcp_activation` binding is `Some` only on `x86_64` + `msvc` and `None`
  on ARM64, so the Core MCP prepare/verify/preview origins are not offered
  there (fail-closed).
- `comgu-cua-driver` Linux (X11/portal/AT-SPI) and Windows backends compile
  for the ARM64 targets; no x86_64-only APIs or pointer-width casts were
  found. Runtime driver behavior on ARM64 is **NOT_RUN**.

## NOT_RUN

- ARM64 runtime execution of any crate, CLI, Core, driver or desktop shell
  (no aarch64 Linux or aarch64 Windows host/runner was used; no emulator).
- Linking an `aarch64-unknown-linux-gnu` binary (no aarch64-linux-gnu
  linker/sysroot; `cargo check` does not link) and linking an
  `aarch64-pc-windows-msvc` binary (no MSVC `link.exe`/Windows SDK).
- Compiling bundled SQLite with a real target C toolchain (host mingw gcc was
  used only to satisfy the build script for `cargo check`).
- Hosted CI: the `verify` and `v5-native-probe` matrices cover Linux x64
  (`ubuntu-24.04`), Windows x64 (`windows-2025`) and macOS arm64
  (`macos-15`) only. No hosted Linux ARM64 or Windows ARM64 runner is
  configured, and this lane did not dispatch any hosted probe.
- Desktop shells (`apps/desktop-*`) are separate Tauri projects outside the
  native workspace; ARM64 desktop builds are **NOT_RUN** (Linux desktop is
  blocked on GTK/WebKit prerequisites; Windows desktop requires MSVC).
- Real ARM64 kernel/OS enforcement (Landlock/seccomp on aarch64 Linux,
  restricted token/Job Object on Windows ARM64), PTY, CUA input/capture and
  installer/package behavior on ARM64 are **NOT_RUN**.
