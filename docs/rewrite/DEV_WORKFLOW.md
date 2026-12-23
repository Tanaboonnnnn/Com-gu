# ComGu v5 developer workflow (dev-loop tooling)

Scope: local-first developer tooling for the `rewrite/v5-native` branch. This
document covers the source-digest pin inventory, the one-command pin refresh
tool, rustfmt/editor configuration, Git hooks and the local-versus-hosted
verification split. It does not change product logic, security checks or
`.github/workflows/ci.yml`; the CI fast-lane split is **NOT done** (see
[Local versus hosted checks](#5-local-versus-hosted-checks)).

Line numbers below are from commit `f3f87d2` (2026-12-23). `ci.yml` is being
edited by other lanes, so line numbers shift; pin sites are identified by
symbol/block as well as line so they remain findable after edits.

## 1. Local-first verification

The device has Rust `1.97.1` (`x86_64-pc-windows-gnu` and
`x86_64-pc-windows-msvc`); CI pins Rust `1.100.1`. Use the gnu toolchain on the
device (no MSVC `link.exe` was found) and keep build output on `D:`:

```sh
export PATH="/c/Users/teant/mingw64/bin:$PATH"
export CARGO_TARGET_DIR="D:/comgu_v5/.capy-build/COMG-13"
cd /d/comgu_v5/.lanes/COMG-13
```

Run from the lane clone:

```sh
# Format check (matches the CI command; native/rustfmt.toml sets edition 2024)
cargo +1.97.1-x86_64-pc-windows-gnu fmt --manifest-path native/Cargo.toml --all -- --check

# Clippy
cargo +1.97.1-x86_64-pc-windows-gnu clippy --manifest-path native/Cargo.toml --locked --workspace --all-targets -- -D warnings

# Workspace tests
cargo +1.97.1-x86_64-pc-windows-gnu test --manifest-path native/Cargo.toml --locked --workspace
```

- The CI format command is
  `cargo +1.100.1 fmt --manifest-path native/Cargo.toml --all -- --check`.
  Install the CI toolchain with
  `rustup toolchain install 1.100.1 --profile minimal --component rustfmt --component clippy`
  when available; `1.97.1` is the local fallback.
- `native/rustfmt.toml` contains only `edition = "2024"` and
  `newline_style = "Unix"`. `cargo +1.97.1 fmt --manifest-path native/Cargo.toml --all -- --check`
  is clean at head (no reformat of existing code).
- `.editorconfig` at the repository root sets UTF-8, LF, final newline and
  trailing-whitespace trimming (except Markdown), with 4-space indentation for
  Rust/Python/PowerShell/C# and 2-space indentation for
  TypeScript/JavaScript/MJS/JSON/YAML/HTML/CSS/TOML/WXS/shell.
- If a check cannot run in the approved environment, record it as **NOT_RUN**
  with the reason; never call it PASS or FAIL.

## 2. Source-digest pins: refresh and check

One command refreshes the deterministic source-pin graph; `--check` verifies it
without writing:

```sh
node scripts/rewrite/refresh-source-pins.mjs --check   # exit 0 clean, 1 on drift
node scripts/rewrite/refresh-source-pins.mjs           # rewrite only drifted pin values
```

Behaviour:

- Parses every pin site strictly. Missing, duplicated or ambiguous pin sites,
  missing or non-regular target files, CRLF line endings, UTF-8 BOMs and
  non-UTF-8 site files are refused before anything is written.
- Computes SHA-256 (and byte size where the site pins a size) from the working
  tree, cascades through the pin graph to a fixpoint, and rewrites only the
  captured pin values. Everything else in each file is preserved byte-for-byte;
  output is LF-only.
- In refresh mode, writes only site files whose text changed, then re-reads from
  disk and verifies every pin. A refusal writes nothing.
- Exit codes: `0` clean/refreshed, `1` drift (in `--check`) or refusal, `2`
  unknown argument.
- `--check` is suitable as a local pre-push check. It is not wired into
  `.githooks/pre-push` in this change; run it manually before pushing (or add it
  to your own wrapper).

Typical workflow when editing a pinned source file:

1. Edit the source file.
2. `node scripts/rewrite/refresh-source-pins.mjs --check` shows the drift.
3. `node scripts/rewrite/refresh-source-pins.mjs` updates the direct pin and
   every downstream pin in the chain.
4. `node scripts/rewrite/refresh-source-pins.mjs --check` passes.
5. Review `git diff` (only pin values should change), run local checks, commit.

Example: editing
`native/crates/comgu-windows-owner-fs/src/windows/workspace_preview.rs` updates
its size/SHA-256 entry in
`scripts/rewrite/windows-product-desktop-link-only.ps1`, then that helper's
digest in `scripts/rewrite/windows-product-msi-prototype.ps1` and in
`.github/workflows/ci.yml` (helper pins around lines 2415/2430), then the MSI
prototype's digest in `ci.yml`.

Current known drift at `95252d5`: `native/Cargo.lock` changed in `95252d5`
(9950 bytes, `c47bd037...`) without refreshing the `windows-core-link-only.ps1`
pin (still 9675 bytes, `24600dc8...`). `--check` reports exactly that one
drift; running the refresh updates 4 pins in 3 files
(`windows-core-link-only.ps1`, `windows-product-msi-prototype.ps1` and the
`ci.yml` helper pins). That refresh touches `ci.yml`, so it is left to the lane
that owns the lock change or the Captain.

## 3. Pin inventory

### 3.1 Refreshable source-pin graph (covered by `refresh-source-pins.mjs`)

147 pins across 22 sites at head (at `95252d5`, one of them — `native/Cargo.lock`
in `windows-core-link-only.ps1` — is drifted; see the note in section 2).

| Pin site | Pin key / target | What it pins | Enforced by |
| --- | --- | --- | --- |
| `scripts/rewrite/windows-product-desktop-link-only.ps1:299-333` | `$inputFiles` table (33 entries, `@(size, sha256)`) | `apps/desktop-windows-v5/{Cargo.toml, Cargo.lock, build.rs, ComGu5Desktop.exe.manifest, tauri.conf.json, src/main.rs, assets/index.html, src/home_bootstrap.rs}`; `apps/desktop-windows-home/{src/origin.rs, src/windows_cache.rs, assets/styles.css, icons/icon.ico.b64}`; `artwork/comgu-logo.jpg`; `native/crates/comgu-local-control/src/status_client/reply.rs`; `native/crates/comgu-windows-owner-fs/{Cargo.toml, src/lib.rs, src/policy.rs, src/windows.rs, src/windows/foreground_evidence.rs, src/windows/fresh_setup.rs, src/windows/reopen.rs, src/windows/reopen/restart_state.rs, .../local_activation.rs, .../first_run.rs, .../home_child.rs, .../home_intent.rs, .../status_pipe.rs, .../workspace_ui.rs, .../placement.rs, src/windows/setup_state.rs, .../prepare_core_mcp.rs, .../dormant_birth.rs, src/windows/workspace_preview.rs}` | `v5-windows-core-link-only` (Product Desktop link with `home:` selector; product MSI with `product-msi:` selector via the MSI prototype) |
| `scripts/rewrite/windows-product-msi-prototype.ps1:196-206` | `$pin` table (9 entries, sha256) | `scripts/rewrite/windows-core-link-only.ps1`; `scripts/rewrite/windows-product-desktop-link-only.ps1`; `native/packaging/windows-v5/{stage_product_payloads.psm1, ProductCabinetMember.cs, ReadProductMsiEvidence.cs, verify_product_msi_readback.mjs, ProductMsiPrototypeTools.cs, ComGu5.wxs, verify_static_evidence.mjs}` | `v5-windows-core-link-only` (`product-msi:` selector) |
| `.github/workflows/ci.yml:2400,2415,2430,2446` | `Get-FileHash ... -cne '<sha>'` helper pins | `scripts/rewrite/windows-core-link-only.ps1`; `scripts/rewrite/windows-product-desktop-link-only.ps1`; `scripts/rewrite/windows-product-msi-prototype.ps1`; `scripts/rewrite/windows-product-setup-proof.ps1` | `v5-windows-core-link-only` (steps "Link reviewed Core...", "Link reviewed Product Desktop...", "Co-build and inspect...", "Ordinary-user fresh Setup...") |
| `scripts/rewrite/windows-core-link-only.ps1:110-113` | `$lockItem.Length` + `Get-Sha256 $Lock`; `$xmlItem.Length` + `Get-Sha256 $Manifest` | `native/Cargo.lock` (9675 bytes); `native/packaging/windows-v5/ComGu5Core.exe.manifest` (481 bytes) | `v5-windows-core-link-only` (Core link step) and `windows-product-msi-prototype.ps1` |
| `apps/desktop-windows-home/SOURCE.SHA256` | 11 manifest lines | `apps/desktop-windows-home/{Cargo.toml, Cargo.lock, build.rs, tauri.conf.json, src/main.rs, src/origin.rs, src/windows_cache.rs, assets/index.html, assets/styles.css}`; `assets/comgu-logo.jpg` maps to `artwork/comgu-logo.jpg`; `icons/icon.ico` maps to the decoded bytes of `apps/desktop-windows-home/icons/icon.ico.b64` | `v5-windows-desktop-graph` (manifest hash pinned by `windows-native-home-graph.ps1` `$manifestHash`; entries verified while staging) |
| `scripts/rewrite/windows-native-home-graph.ps1:6,7,129,133,134,158,166,271` | `$lock`, `$manifestHash`, `$packagerPin`, `$previewHelperPin`, `$previewTestsPin`, projector hash, icon transport hash, publicSourceCollector hash | `apps/desktop-windows-home/Cargo.lock`; `apps/desktop-windows-home/SOURCE.SHA256`; `apps/desktop-windows-home/packaging-rehearsal/{build_rehearsal.ps1, portable_preview.py, test_portable_preview.py}`; `scripts/rewrite/windows_home_graph.py`; `apps/desktop-windows-home/icons/icon.ico.b64`; `scripts/rewrite/windows_home_hook_provenance.py` | `v5-windows-desktop-graph` (graph, link and package-rehearsal steps) |
| `scripts/rewrite/windows_home_graph.py:15` | `LOCK_SHA` | `apps/desktop-windows-home/Cargo.lock` | `v5-windows-desktop-graph` (projector invoked by `windows-native-home-graph.ps1`) |
| `scripts/rewrite/windows_home_attribution_manifest.py:16` | `LOCK_SHA` | `apps/desktop-windows-home/Cargo.lock` | No current `ci.yml` job; local helper tested by `scripts/rewrite/test_windows_home_attribution_manifest.py` |
| `scripts/rewrite/windows_home_hook_provenance.py:91,93` | `LOCK_SHA`, `LOCAL_BUILD` | `apps/desktop-windows-home/Cargo.lock`; `apps/desktop-windows-home/build.rs` | `v5-windows-desktop-graph` (public provenance collector step) |
| `.github/workflows/ci.yml:577` | `Get-FileHash ... -cne '<sha>'` | `scripts/rewrite/windows-native-home-graph.ps1` | `v5-windows-desktop-graph` |
| `.github/workflows/ci.yml:414` | `printf ... lock-only.sh \| sha256sum --check` | `scripts/rewrite/tauri-shell/lock-only.sh` | `v5-tauri-lock-probe` |
| `.github/workflows/ci.yml:457` | `printf ... namespace-preflight.sh \| sha256sum --check` | `scripts/rewrite/tauri-shell/inventory/namespace-capability-preflight/namespace-preflight.sh` | `v5-namespace-probe` |
| `.github/workflows/ci.yml:493` | `printf ... "$launcher" \| sha256sum --check` | `scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/run-candidate.py` | `v5-tauri-candidate-probe` |
| `.github/workflows/ci.yml:540` | `$hash -cne '<sha>'` | `scripts/rewrite/tauri-shell/inventory/windows-readonly-preflight.ps1` | `v5-windows-desktop-presence` |
| `.github/workflows/ci.yml:672-676` | `REVIEWED` heredoc (3 lines) | `scripts/rewrite/noble-inrelease-witness/{README.md, wrapper.sh, witness.py}` | `noble_inrelease_witness` |
| `.github/workflows/ci.yml:744-748` | `REVIEWED` heredoc (3 lines) | `scripts/rewrite/noble-base-updates-projection/{caller.py, caller_wrapper.sh, policy.py}` | `noble_base_updates_metadata_witness` |
| `.github/workflows/ci.yml:816-820` | `REVIEWED` heredoc (3 lines) | `scripts/rewrite/noble-six-index-projection/{ingress.py, ingress_wrapper.sh, index_receipts.py}` | `noble_six_index_metadata_receipt` |
| `.github/workflows/ci.yml:1683-1695` | `CLOSURE_REVIEWED_SOURCE` heredoc (11 lines) | `apps/desktop-linux-home/{sysroot_manifest.py, tests/test_sysroot_manifest.py, sysroot_closure.py, sysroot_acquisition.py, tests/test_sysroot_acquisition.py, sysroot_layout.py, tests/test_sysroot_layout.py, sysroot_materialize.py, tests/test_sysroot_materialize.py}`; `scripts/rewrite/linux-roles/{qualify.py, test_qualify.py}` | `v5-ubuntu-home-link` |
| `.github/workflows/ci.yml:1732-1755` | `ROLE_REVIEWED_SOURCE` heredoc (22 lines) | `apps/desktop-linux-home/{sysroot_materialize.py, tests/test_sysroot_materialize.py, src/origin.rs}`; `scripts/rewrite/linux-roles/{qualify.py, test_qualify.py}`; `apps/desktop-linux-v5/{Cargo.toml, Cargo.lock, build.rs, tauri.conf.json, src/main.rs, src/status.rs, assets/index.html, tests/test_source.py}`; `native/crates/comgu-linux-location/{Cargo.toml, src/lib.rs}`; `native/crates/comgu-linux-core-entry/{Cargo.toml, src/main.rs}`; `native/{Cargo.toml, Cargo.lock}`; `native/crates/comgu-local-control/src/status_client/reply.rs`; `apps/desktop-windows-home/assets/styles.css`; `artwork/comgu-logo.jpg` | `v5-ubuntu-home-link` (step "Build and qualify the real Linux Desktop and Core roles against the verified private sysroot", line 1717) |
| `.github/workflows/ci.yml:2297` | `printf ... Cargo.lock \| sha256sum --check` | Derived staged `Cargo.lock` (`scripts/rewrite/tauri-shell/Cargo.lock` with package name `comgu-tauri-shell-proof` replaced by `comgu-linux-home-link-dev`) | `v5-ubuntu-home-link` |
| `scripts/rewrite/noble-inrelease-witness/wrapper.sh:45` | `assert hashlib.sha256(data).hexdigest()==...` | `scripts/rewrite/noble-inrelease-witness/witness.py` | `noble_inrelease_witness` |
| `scripts/rewrite/noble-base-updates-projection/caller_wrapper.sh:50-51` | `reviewed` dict | `scripts/rewrite/noble-base-updates-projection/{caller.py, policy.py}` | `noble_base_updates_metadata_witness` |
| `scripts/rewrite/noble-six-index-projection/ingress_wrapper.sh:50-51` | `reviewed` dict | `scripts/rewrite/noble-six-index-projection/{ingress.py, index_receipts.py}` | `noble_six_index_metadata_receipt` |
| `scripts/rewrite/noble-six-index-projection/ingress.py:18` | `MODULE_SHA` | `scripts/rewrite/noble-six-index-projection/index_receipts.py` | `noble_six_index_metadata_receipt` |
| `apps/desktop-linux-home/sysroot_closure.py:21-23` | `MANIFEST_SHA`, `ACQUISITION_SHA`, `LAYOUT_SHA` | `apps/desktop-linux-home/{sysroot_manifest.py, sysroot_acquisition.py, sysroot_layout.py}` | `v5-ubuntu-home-link` (closure heredoc and closure tests) |
| `apps/desktop-linux-home/stage.py:19-28` | `UPSTREAM` dict (4 entries) | `scripts/rewrite/tauri-shell/Cargo.lock`; `apps/desktop-windows-home/assets/styles.css`; `artwork/comgu-logo.jpg`; `scripts/rewrite/tauri-shell/icons/icon.png.b64` | `v5-ubuntu-home-link` (stage step) |
| `apps/desktop-linux-home/tests/test_source.py:66-67` | logo SHA assertion | `artwork/comgu-logo.jpg` | No current `ci.yml` job; local test |
| `scripts/rewrite/tauri-shell/Cargo.lock.sha256` | `Cargo.lock` checksum line | `scripts/rewrite/tauri-shell/Cargo.lock` | No current `ci.yml` job; checked-in reference checksum documented in `scripts/rewrite/tauri-shell/README.md` and `DEPENDENCY_AUDIT.md` |
| `scripts/rewrite/tauri-shell/lock-only.sh:9,16` | `$INPUT_MANIFEST` and `$stage/Cargo.toml` | `scripts/rewrite/tauri-shell/Cargo.toml` | `v5-tauri-lock-probe` (`lock-only.sh` pinned at `ci.yml:414`) |
| `scripts/rewrite/tauri-shell/inventory/inventory.py:13-14` | `LOCK_SHA`, `MANIFEST_SHA` | `scripts/rewrite/tauri-shell/{Cargo.lock, Cargo.toml}` | `v5-tauri-candidate-probe` (via `candidate.py`/`run-candidate.py`) |
| `scripts/rewrite/tauri-shell/inventory/fixed-origin-proof/fixed_origin.py:20` | `LOCK_SHA` | `scripts/rewrite/tauri-shell/Cargo.lock` | `v5-tauri-candidate-probe` |
| `scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/candidate.py:16-20` | `VERIFIER`, `PARSER`, `MANIFEST` | `scripts/rewrite/tauri-shell/inventory/fixed-origin-proof/fixed_origin.py`; `scripts/rewrite/tauri-shell/inventory/inventory.py`; `scripts/rewrite/tauri-shell/Cargo.toml` | `v5-tauri-candidate-probe` |
| `scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/run-candidate.py:18-28` | `LOCK`, `MANIFEST`, `CANDIDATE`, `SOURCE_PINS` inline verifier/parser | `scripts/rewrite/tauri-shell/{Cargo.lock, Cargo.toml}`; `scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/candidate.py`; `scripts/rewrite/tauri-shell/inventory/fixed-origin-proof/fixed_origin.py`; `scripts/rewrite/tauri-shell/inventory/inventory.py` | `v5-tauri-candidate-probe` (launcher pinned at `ci.yml:493`) |

### 3.2 Non-refreshable pins (external artifacts, generated outputs, historical constants, frozen specimens)

These are intentionally outside `refresh-source-pins.mjs`. They pin external
downloads/tool binaries, generated outputs, historical constants or frozen
specimens and cannot be recomputed from the working tree alone.

| Pin site | What it pins | Why not refreshed / enforced by |
| --- | --- | --- |
| `.github/workflows/ci.yml` (`v5-ubuntu-home-link`) | `MODULE_SHA` (stock `apt_pkg` `.so`), `KEY_SHA` (Ubuntu archive key), `NOBLE_BASE_INRELEASE_SHA`, `UNIVERSE_RAW_SHA`, `deb_sha256` (ubuntu-keyring `.deb`), `expected = "80a36b..."` (public keyring bytes), `expected=d3872b...` (staged source manifest output) | External Ubuntu archive artifacts or generated outputs; `v5-ubuntu-home-link` |
| `.github/workflows/gemini-native-qa.yml` (`zrok-windows-x64`) | `.ci/comgu-zrok-windows-x64/device-activity-native-qa.ts` (`6fff0a...`), `test/device-activity.test.ts` base (`cbbe50...`), `packages/tailscale-localapi/{go.mod, go.sum}` (`e3768d...`, `a34e53...`), packaged LocalAPI helper baseline (`a0fcb4...`) and ASAR pin baseline (`6d153e...`) | v4 Gemini QA workflow pins on a candidate branch; not part of the v5 native rewrite refresh graph |
| `scripts/rewrite/windows-product-msi-prototype.ps1:186-187` | Stock WiX `candle.exe` (`a46467...`) and `light.exe` (`8ee3d7...`) | External tool binaries; `v5-windows-core-link-only` (`product-msi:` selector) |
| `scripts/rewrite/windows-native-home-graph.ps1:329,381` | Generated graph output (`273b9b...`) and public provenance output (`724112...`) | Generated outputs; require running the Windows graph/provenance jobs |
| `scripts/rewrite/windows_home_attribution_manifest.py:15` | `GRAPH_SHA` (`273b9b...`) | Generated graph output |
| `scripts/rewrite/windows_home_hook_provenance.py:90` | `GRAPH_SHA` (`273b9b...`) | Generated graph output |
| `scripts/rewrite/windows_home_graph.py:16` | `SOURCE_SHA` (`ee98be...`) | Historical `SOURCE.SHA256` hash embedded in the generated graph (from commit `0770136`); not verified against the working tree, and changing it changes the generated graph hash `273b9b...`. Do not auto-refresh. |
| `scripts/rewrite/tauri-shell/lock-only.sh:10-11` | Stock `cargo`/`rustc` binary hashes | External tool binaries |
| `scripts/rewrite/tauri-shell/inventory/runner-fetch-inventory.sh:13-14` | Stock `cargo`/`rustc` binary hashes | External tool binaries |
| `scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/candidate.py:18-19`, `run-candidate.py:27-28` | `CARGO`, `RUSTC` hashes | External tool binaries |
| `scripts/rewrite/tauri-shell/windows-compile-only/materialize.py:10-12` | `MANIFEST_SHA` (`text-inputs/SOURCE.SHA256`), `LOGO_SHA` (`artwork/comgu-logo.jpg`), `ICO_SHA` (decoded `ICO_BASE64` literal) | Frozen locked compile-v2 specimen; not run by CI |
| `scripts/rewrite/tauri-shell/windows-compile-only/text-inputs/SOURCE.SHA256` | 10 entries (8 text inputs plus 2 binary entries supplied from `artwork/` and `ICO_BASE64`) | Frozen specimen; not run by CI |
| `scripts/rewrite/tauri-shell/windows-compile-only/test_source.py:13-19` | `PINS` dict for the `windows-shell` fixture (not checked in) | Frozen specimen |
| `scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/test_candidate.py:205` | Synthetic fixture digest | Test fixture |
| `scripts/rewrite/tauri-shell/inventory/retained-candidate-proof/fixture-result.json` | Fixture output hashes | Test fixture |
| `scripts/rewrite/terminal-owner-settlement/SHA256SUMS` | 7 entries for the standalone settlement crate | Local fixture manifest; not pinned by CI |
| `scripts/rewrite/cli-readiness/cli_readiness.py:26-27` | `V4_RELEASE_SHA256`, `V4_ENTRY_SHA256` | v4 release artifacts |
| `scripts/rewrite/windows-v417-payload-catalog/catalog_v417.py:21,23`, `catalog-receipt.json` | v4.1.7 installer/decoder/artifact hashes | v4 release artifacts |
| `scripts/rewrite/windows-v417-nsis-identity-rehearsal/audit_portable_zip.py:23`, `compiler-source.json` | v4.1.7 portable ZIP / compiler source hashes | v4 release artifacts |
| `scripts/rewrite/noble-six-index-projection/ingress.py:23-28` | `WANTED` (6 Ubuntu `Packages.xz` sizes/hashes) | External Ubuntu archive artifacts |
| `scripts/rewrite/noble-six-index-projection/index_receipts.py:17-19,60-65` | Ubuntu InRelease/index pins | External Ubuntu archive artifacts |
| `scripts/rewrite/windows-product-setup-proof.ps1` | No static source pins; runtime hashes of generated MSI/installed executables only | Pinned by `ci.yml:2446`; `v5-windows-core-link-only` |

### 3.3 Pin chains (cascade examples)

- **Windows Product Desktop/MSI:** `workspace_preview.rs` ->
  `windows-product-desktop-link-only.ps1` `$inputFiles` ->
  `windows-product-msi-prototype.ps1` `$pin` + `ci.yml:2415` ->
  `ci.yml:2430`.
- **Windows Home graph:** `apps/desktop-windows-home/src/origin.rs` ->
  `windows-product-desktop-link-only.ps1` `$inputFiles` +
  `apps/desktop-windows-home/SOURCE.SHA256` ->
  `windows-product-msi-prototype.ps1` + `ci.yml:2415` +
  `windows-native-home-graph.ps1` `$manifestHash` -> `ci.yml:2430` +
  `ci.yml:577`.
- **Noble witness:** `witness.py` -> `wrapper.sh` internal digest +
  `ci.yml:673-675` -> `ci.yml:674` (wrapper digest).
- **Noble six-index:** `index_receipts.py` -> `ingress.py` `MODULE_SHA` +
  `ingress_wrapper.sh` + `ci.yml:817-819` -> `ci.yml:817` (`ingress.py`) and
  `ci.yml:818` (`ingress_wrapper.sh`).
- **Linux Home closure:** `sysroot_manifest.py` -> `sysroot_closure.py`
  `MANIFEST_SHA` + `ci.yml:1683-1695` -> `ci.yml:1686`
  (`sysroot_closure.py`).
- **Linux Desktop/Core roles:** `apps/desktop-linux-v5/src/status.rs` ->
  `ci.yml:1732-1755` (`ROLE_REVIEWED_SOURCE`).
- **Tauri-shell lock/candidate:** `scripts/rewrite/tauri-shell/Cargo.lock` ->
  `stage.py` + `inventory.py` + `fixed_origin.py` + `run-candidate.py` +
  `Cargo.lock.sha256` + `ci.yml:2297` -> `candidate.py` +
  `run-candidate.py` -> `ci.yml:493`.

## 4. Git hooks

Install the versioned hooks with either command:

```sh
git config core.hooksPath .githooks
# or
npm run hooks:install
```

Hooks:

- `.githooks/commit-msg`: `node scripts/verify-public-history.mjs --message "$1"`
  (unchanged).
- `.githooks/pre-commit`: runs
  `node scripts/rewrite/check-staged-rustfmt.mjs` first, then
  `node scripts/verify-public-history.mjs --staged` (unchanged public-history
  check).
- `.githooks/pre-push`: `node scripts/verify-public-history.mjs` (unchanged).

Staged rustfmt check (`scripts/rewrite/check-staged-rustfmt.mjs`):

- Lists staged `.rs` files with
  `git diff --cached --name-only -z --diff-filter=ACMR` and filters `.rs`.
  With no staged `.rs` files it exits `0` silently.
- Checks the staged blob (`git show :<path>`) with
  `rustfmt --edition 2024 --emit stdout --config-path native/rustfmt.toml` and
  compares the output bytes to the staged bytes. It never modifies files and
  does not depend on the working-tree content.
- On failure it lists the files and prints the exact fix command:
  `cargo fmt --manifest-path native/Cargo.toml --all` for `native/` files and
  `rustfmt --edition 2024 <path>` for other `.rs` files, followed by
  "Then re-stage the formatted file(s)."
- Tested in a throwaway repository with a synthetic identity: an unformatted
  staged `.rs` edit was rejected with the fix command; a clean `.rs` commit
  passed (~2.3 s); a non-`.rs` commit passed with the rustfmt check skipped
  (~1.5 s).

Identity note: the pre-existing `verify-public-history.mjs --staged` rejects a
commit whose current Git author is a maintainer name/email with a non-noreply
address. On this device the global Git identity uses a non-noreply address, so
with `core.hooksPath` enabled, `git commit` is blocked by that pre-existing
privacy check (not by the rustfmt check). To use the hooks, configure your Git
author email to your GitHub noreply address
(`<id>+<login>@users.noreply.github.com`) or keep hooks disabled for local
commits. Do not weaken the privacy check.

Local pre-push pin check (not wired into `.githooks/pre-push` in this change):

```sh
node scripts/rewrite/refresh-source-pins.mjs --check
```

## 5. Local versus hosted checks

| Check | Where | Command / job |
| --- | --- | --- |
| Rustfmt | Local (`1.97.1` gnu) and hosted (`1.100.1`) | `cargo +1.97.1-x86_64-pc-windows-gnu fmt --manifest-path native/Cargo.toml --all -- --check`; hosted `verify` job runs `cargo +1.100.1 fmt ...` |
| Clippy | Local (gnu) and hosted | `cargo +1.97.1-x86_64-pc-windows-gnu clippy --manifest-path native/Cargo.toml --locked --workspace --all-targets -- -D warnings`; hosted `verify` job |
| Workspace tests | Local (gnu) and hosted (Windows x64, Ubuntu x64, macOS arm64) | `cargo +1.97.1-x86_64-pc-windows-gnu test --manifest-path native/Cargo.toml --locked --workspace`; hosted `verify` job |
| Source-pin check | Local | `node scripts/rewrite/refresh-source-pins.mjs --check` |
| Staged rustfmt hook | Local | `.githooks/pre-commit` via `core.hooksPath .githooks` |
| Public-history privacy | Local hooks and hosted publish | `.githooks/*`; `publish.yml` |
| Windows Product Desktop/MSI link, Windows Home graph, Windows presence, Tauri lock/namespace/candidate probes | Hosted only (Windows/Linux runners, opt-in `workflow_dispatch`) | `v5-windows-core-link-only`, `v5-windows-desktop-graph`, `v5-windows-desktop-presence`, `v5-tauri-lock-probe`, `v5-namespace-probe`, `v5-tauri-candidate-probe` |
| Ubuntu Noble witness/closure/link jobs | Hosted only (`ubuntu-24.04`) | `noble_inrelease_witness`, `noble_base_updates_metadata_witness`, `noble_six_index_metadata_receipt`, `v5-ubuntu-home-link` |
| macOS arm64 | Hosted only | `verify` matrix |
| Ordinary-user Windows Setup/Core/Home proof, live MCP/provider readiness | Hosted/owner environment; **NOT_RUN** locally | `v5-windows-core-link-only` product-msi setup proof; live provider checks **NOT_RUN** |

**Deferred:** the CI fast-lane split is **NOT done** in this change.
`.github/workflows/ci.yml` is being edited by COMG-10/COMG-11; this lane did not
touch it. The local-first commands above are the fast lane until that split
lands. No new CI jobs, pins or release gates were added.

## 6. Files added or changed by this lane

- `scripts/rewrite/refresh-source-pins.mjs` — deterministic pin refresh/check
  tool covering 147 pins across 22 sites, including the `CLOSURE_REVIEWED_SOURCE`
  and `ROLE_REVIEWED_SOURCE` heredocs added by `95252d5`.
- `scripts/rewrite/check-staged-rustfmt.mjs` — staged rustfmt check used by
  `pre-commit`.
- `.githooks/pre-commit` — runs the staged rustfmt check, then the existing
  public-history check.
- `native/rustfmt.toml` — edition 2024, Unix newlines.
- `.editorconfig` — UTF-8/LF/indent rules.
- `docs/rewrite/DEV_WORKFLOW.md` — this document.
