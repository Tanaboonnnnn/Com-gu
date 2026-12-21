# Tauri 2 shell-only source proof (Linux x64)

Isolated preparation for ComGu phases 11 (thin desktop/UI), 12 (resource separation), and 16 (packaging). See the project rewrite plan and architecture notes. The v4.1.7 reference commit is `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`. **This is not ComGu Desktop, the recent read-port runtime, an installer, or a release candidate.** It does not modify legacy scripts, Core or any release process.

## Observed on Dot Cloud

| Check | Status | Evidence |
|---|---|---|
| Host prereqs | NOT_RUN for native build | Debian 13.7 x86_64, kernel 6.18.64, official pinned Rust 1.100.1, cc/ld and pkg-config available. Preflight exits 77: GTK 3/GDK 3, GLib, Cairo, libsoup3, JavaScriptCoreGTK 4.1 and WebKitGTK 4.1 pkg-config development modules unavailable. |
| Headless GUI environment | NOT_RUN | Xvfb/xvfb-run absent; no DISPLAY or WAYLAND_DISPLAY. |
| Cargo manifest and source policy | PASS (static only) | `cargo metadata --no-deps --offline`, `cargo fmt --check`, `bash -n runner-proof.sh`, and stdlib static checks passed; exact pins, limited configuration, strict CSP, one passive local page and minimal icon. `metadata --no-deps` does not resolve or compile the crate graph. |
| Registry graph and native binary | NOT_RUN | Cloud cache does not provide Tauri dependencies. No closure/lock, approved library setup, compilation/link, runtime launch, or browser measurement done. One bounded official registry index attempt failed before downloading any crate; no system package changes attempted. See DEPENDENCY_AUDIT.md. |
| Tauri IPC, full desktop integration, migration, package and release | NOT_RUN | No implementation, tests, or distribution in this slice. |

`proof-output/cloud-preflight.txt` is ignored local evidence, available in the working copy; exit status 77 is expected, not a successful native smoke. Native candidate source/manifest checked against official tagged sources. There is no `Cargo.lock`: DNS failed on the approved official registry attempt. The proof is a reproducible staging recipe, not a bit-for-bit reproducible build claim; native CI remains unrequested pending independent review.

## Narrow features and security posture

Exact top-level crates are [Tauri 2.13.1](https://github.com/tauri-apps/tauri/releases/tag/tauri-v2.13.1) and [tauri-build 2.8.1](https://github.com/tauri-apps/tauri/releases/tag/tauri-build-v2.8.1), Apache-2.0 OR MIT per the tag's workspace metadata, MSRV 1.92 per [tagged manifest](https://github.com/tauri-apps/tauri/blob/tauri-v2.13.1/Cargo.toml). This is not a dependency or license signoff for the unresolved transitive graph. Disabling default crate features strips the default optional dynamic ACL/DBus/compression/common-controls feature set from our direct selection; requested flags only `wry`, `custom-protocol`, `x11` (for this isolated Xvfb/X11 proof). The resolved graph still needs checking for unified features. Do not infer from those flags that the system WebKit/GTK does not load transitive libraries or use its own subprocesses.

Tauri can include capability files automatically even when its configured list is empty ([capability docs](https://v2.tauri.app/security/capabilities/)); this proof contains **no capabilities directory or permissions**, and the static check fails if one is added. No custom invoke handler, plugins, JS APIs, autostart, tray or updater, embedded/sidecar binaries, shell commands or profile credentials. Bundling and broad asset-protocol access are disabled; the built-in Tauri **app** protocol embeds the sole local HTML document. No dev server, CDN, web scripts, external links or remote URLs. Explicit deny-first CSP, exact local URL navigation, deny popups/downloads/browser permission requests, no ambient renderer global and no debug inspector request. The app confines the WebView to incognito + a supplied disposable directory on the proof runner. The proof does not claim that source/config inspection verified native enforcement or that WebKit itself cannot use networking; the runtime recipe requires an outer egress-blocked environment and refuses any visible uplink.

## Standard-runner procedure (not dispatched)

1. Choose an already provisioned ephemeral unprivileged Linux x86_64 runner, Ubuntu 24.04 as the first target in the plan. Provide the official [Tauri Linux prerequisites](https://v2.tauri.app/start/prerequisites/) for GTK/WebKitGTK 4.1, JavaScriptCoreGTK, pkg-config and C toolchain, plus Xvfb/xauth/timeout for headless smoke. This shell does **not** need an app-indicator feature or a desktop login. The recipe installs nothing and adds no release gate.
2. From this directory, prepare an isolated Rust/Cargo toolchain/cache. With dependency-fetch privileges on that **build preparation** runner only, generate a lockfile once from this manifest (review and retain dependency versions, sources/checksums and advisories); only then prefetch that exact closure. The later build is locked and offline. Do not run `tauri init`, Node tooling, package/installer commands or a publish workflow.
3. After setup, explicitly execute the no-publish build command. Retain `Cargo.lock`, artifact digest/size, build stdout and dependency link info; all apply only to this shell.
4. Run smoke only in a separate disposable runtime slot with no ambient user profile or credentials mounted, **no outbound network**, and only loopback visible. If the infrastructure cannot provide this, report NOT_RUN for smoke. Do not disable WebKit or OS sandboxing. The smoke wrapper itself creates new HOME/XDG/scratch and a private Xvfb instance without TCP, under a clean environment. It blocks mismatched binary digests, unexpected host connectivity, root execution, and times out cleanly. Success means exact expected embedded document title, finished local navigation, and exit 0; it is not a pixel/screenshot assertion, startup benchmark, compatibility endorsement or IPC authorization test. Running under X11 only is not proof of Wayland.

```sh
bash runner-proof.sh preflight
# Build preparation on an authorized runner only; still no system installation or publish.
export CARGO_HOME="$PWD/.cargo-local"
cargo generate-lockfile               # first resolution only; review and preserve this exact lock
cargo fetch --locked --target x86_64-unknown-linux-gnu
cargo tree --locked --offline -e features --target x86_64-unknown-linux-gnu
bash runner-proof.sh build
# Under the runner's separate unprivileged, offline boundary:
COMGU_TAURI_RUNNER_ISOLATED=1 COMGU_TAURI_PROOF_EXPECTED_SHA256="$APPROVED_BUILT_DIGEST" \
  bash runner-proof.sh smoke
```

## Size comparison: keep like quantities separate

| Scope | What is known |
|---|---|
| **v4.1.7 full Linux x64 distribution** | Existing static verification: 146,128,528-byte compressed installer; 472,834,970 logical regular payload bytes. Actual installed directory/disk allocation and runtime occupancy NOT_RUN; neither static number is post-install occupancy. |
| **v4.1.7 full Windows x64 distribution** | Existing static verification: 158,675,697-byte installer; 528,981,524 logical regular bytes in the main application archive, excluding installer-generated files. Actual installed footprint NOT_RUN. |
| **Tauri proof source assets only** | 259 HTML bytes + 82 PNG bytes in the synthetic fixture; not a binary or bundle-size estimate. The planned runner reports the exact linked ELF and system library dependencies. That measurement is currently NOT_RUN. |
| **v5 full installed footprint** | NOT_RUN; not comparable to a shell-only program, and no reduction ratio or target attainment can be inferred. Include Core/CLI, tunnel providers, sandbox/native pieces, CUA delivery policy, desktop resources, and separate already-present vs added system WebView dependencies in the real Phase 12/16 comparison. |

One can later run A/B release profiles for the same full state/feature scopes and measure performance as requested by the master plan. No install, upgrade, offline package, signed artifact or cross-platform claim is made here.

## Fixture staging from the repository

The reviewed synthetic icon is stored as base64 in the source-only fixture. In a
private disposable copy of this directory, decode it before source checks or any
future independently approved native build:

```sh
base64 --decode icons/icon.png.b64 > icons/icon.png
python3 -I -B tests/check_source.py
```

The lock-only metadata probe needs only the manifest and does not decode or
execute this fixture. See [the recipe](HOSTED_LOCK_ONLY_DRAFT.md).
