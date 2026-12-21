# Cua Driver source review

## Pinned scope

Reviewed Cua Driver `cua-driver-rs-v0.82.1` at
`9daf84643781286443a1fcb949c0e76abfa9bd75` on 2026-12-21. This tag is marked
pre-release on GitHub; upstream explains the monorepo release-label convention
and separately labels Linux artifacts preview in its
[release notes](https://github.com/trycua/cua/releases/tag/cua-driver-rs-v0.82.1).
This is a research pin, not a ComGu dependency or support commitment. No
artifact was installed or executed, no permission was granted and no asset
signature or checksum was verified against downloaded bytes.

## What ships in each option

| Option | Source evidence | Decision for v5 |
| --- | --- | --- |
| TypeScript SDK | The [npm manifest](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/typescript/package.json) ships native bindings through the Node adapter; Electron is a dev dependency, not by itself a production import. The [default entry](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/typescript/src/index.ts) branches between an installed macOS app daemon and in-process SDK. | Reference for typed inputs and errors only. The package lists `@ubjs/node` at runtime; even its explicit private-worker API is a Node client, not a Tauri WebView binding. Do not add a Node sidecar just to use it. The monorepo's separately tagged `cua-sdk` release is not a replacement pin for the driver manifest. |
| Published CLI / sidecar | The [driver manifest](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/cua-driver/Cargo.toml) includes networking, update/version, telemetry and agent-setup dependencies. The [core manifest](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/cua-driver-core/Cargo.toml) has default features beyond GUI. | Do not expose upstream's complete tool registry, HTTP service, permissions UI automation, updater, auto-start, installer or discovery surfaces. A private-IPC CLI prototype must prove a narrow operation allowlist, no implicit service/spawn and no unapproved traffic; if the artifact cannot meet those constraints, leave it unbundled. Do not use upstream shell install scripts. |
| Rust SDK in an owned sidecar | The [SDK manifest](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/cua-driver-sdk/Cargo.toml) has a typed Rust and UniFFI surface, is not independently published as a Rust package, and has platform, overlay and Linux portal feature edges. A local dependency setting default-features off does not prove the resolved feature graph keeps them off. | Compare a tiny owned adapter executable with the restricted published-sidecar path. Pin source, minimize compiled features and audit the resolved per-target graph before packaging. Keep driver code and its faults out of Core; frame buffers, capture and input start only for an authorized GUI request. |

Do not adopt Cloud, Spaces, Lume, VM tooling, model/perception extensions, or
agent orchestration for this integration. Keep user approval and OS prompts
in the existing trusted paths. Do not automate or suppress a permission prompt
or inspect unauthorized apps. Keep ordinary intentional repeated clicks,
while avoiding automatic retry when action delivery is unknown.

## Source capability matrix, not a test result

- [Windows code](https://github.com/trycua/cua/tree/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/platform-windows/src)
  contains Windows Graphics Capture, DXGI, UI Automation and MSAA modules.
  Upstream lists x64 and ARM64 releases. Test actual Windows 10/11 interactive
  capture, mixed-DPI windows, accessibility-backed input and foreground input
  separately; the modules alone do not establish either build's behavior.
- [macOS code](https://github.com/trycua/cua/tree/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/platform-macos/src)
  contains AX and ScreenCaptureKit paths. Intel and Apple Silicon assets
  exist, but signing, bundle identity, permissions, normal shutdown and
  foreground/background semantics need real tests. A raw unsigned binary is
  not a substitute for an OS-recognized permission owner.
- [Linux manifest](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/platform-linux/Cargo.toml)
  separates X11/XWayland and AT-SPI from compositor-specific Wayland routes
  and portal features. Portal input and PipeWire capture are different
  features. Artifact presence cannot prove an active compositor advertises
  the required protocol, that the user granted access, or that an XWayland
  route covers native applications. Test Ubuntu 24.04 GNOME Wayland/X11,
  KDE and XFCE and representative wlroots separately, each with native
  and browser apps and separate geometry/input/capture evidence.
- Multi-monitor, background reliability, browser interactions, capture p95
  and quit/recovery remain NOT_RUN on all target platforms.

## First Windows preview: narrow the capture source before launch

The pinned Windows [`get_window_state` path](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/platform-windows/src/tools/get_window_state.rs#L345-L455)
attempts an exact PID/window lookup. On a miss, it may enumerate desktop-wide
top-level window metadata using Win32; see the [fallback call](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/platform-windows/src/win32/windows.rs#L184-L208)
and [top-level enumeration](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/platform-windows/src/win32/windows.rs#L73-L119).
The [`display_only` contract](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/cua-driver-core/src/window_state_view.rs#L108-L146)
requires no accessibility tree and suppresses snapshot changes and action
capture registration. This is a preview, not an action frame, a guarantee of
approved-window-only capture, or a general no-side-effects switch.

Two differences matter before adopting the published worker:

- The [stock Windows capture cascade](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/platform-windows/src/capture.rs#L544-L638)
  can use a composited desktop-region crop after exact-window methods fail.
  It rejects an occlusion detected by its heuristic, but a remaining crop is
  reported as `screenshot_composited:true` [after capture](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/platform-windows/src/tools/get_window_state.rs#L888-L905).
  Discarding such an image at receipt is necessary defense in depth but does
  not prevent broader pixels from already being captured by the child.
- The [same read path](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/crates/platform-windows/src/tools/get_window_state.rs#L521-L561)
  allows a file output, which can force capture even when the screenshot flag
  is off. The size knob is applied after capturing and encoding an initial
  frame. It does not bound the initial allocation or permission scope.

First candidate: a small owned Rust capture-only sidecar with one typed,
explicitly granted target, not upstream's full stock preview/registry. Require the
reviewed platform primitive to enforce window-only scope **before** doing any capture
and avoid global lookup, composited crop, focus/permission changes and disk
output entirely in this lane. If exact identity or the narrow source cannot
be established, report unavailable; do not substitute desktop, another
window, or a prompt. The host checks the owned generation and live grant both
before the request and before accepting its bounded result, with exact target
identity and source from the owned capture path. Reject composited, unknown,
mismatched, oversized or malformed replies without returning raw metadata or
bytes and never turn preview pixels into an input handle. A stock result flag
alone is not a source attestation. The installed legacy engine is unchanged;
this first lane is not yet eligible for execution or support claims.

For the first like-for-like comparison, use the existing
[v4.1.7 Windows capture adapter](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/desktop/windows.ts#L82-L93)
and the owned preview on the same eligible disposable Windows host, with one
local synthetic window and separately controlled output size. Measure
capture/decode/encode and IPC separately, bound native pixels as well as
encoded bytes, and measure **peak memory of the owner plus worker** including
raw frame, PNG and base64/serialization overlap. Then record bytes, idle/peak
memory and cold/warm latencies; a small delivered image alone is not evidence
of a lighter process. No GUI capture, test host, runtime support or benchmark
has been verified by this source review.

## Packaging and measurements

The source workspace declares MIT; upstream has
[third-party notices](https://github.com/trycua/cua/blob/9daf84643781286443a1fcb949c0e76abfa9bd75/libs/cua-driver/rust/THIRD_PARTY_NOTICES.md)
beyond that license. Determine exact components, redistribution terms and
notices from the selected per-platform build or asset manifest, not the
top-level declaration. No packaging clearance or transitive audit is claimed.

Measure the restricted stand-alone driver and smallest SDK worker on
the same disposable GUI sessions. Record download size, installed bytes,
cold start, process-group idle/peak memory, screenshot capture and encode
latency separately, observed input latency, decay after the 120-second idle
shutdown and cleanup after crash. Prove exact version/digest and diagnostic
absence of network calls before running sanctioned GUI operations. Record
host/application/capability, samples, median and p95; unsupported or untested
paths do not count as PASS. Bundled and optional locally installed drivers
are separate size/startup choices. There is no measured winner yet.

## Static download sizes, not installed footprint

The [official 0.82.1 release API](https://api.github.com/repos/trycua/cua/releases/tags/cua-driver-rs-v0.82.1) reports these compressed asset sizes in bytes; the tail names refer only to upstream packaging variants. No archive was downloaded, inspected, signature-verified or executed for this comparison.

| Target | `-cli` archive | `-binary` archive |
| --- | ---: | ---: |
| Windows x64 | 22,949,055 | 33,695,472 |
| Windows ARM64 | 21,358,423 | 31,409,731 |
| Linux x64 preview | 17,548,711 | 31,241,096 |
| Linux ARM64 preview | 16,487,885 | 29,265,233 |
| macOS Apple Silicon | 13,573,322 | 21,998,870 |
| macOS Intel | 15,076,200 | 24,492,310 |

The macOS universal `-binary` archive alone is 46,489,047 bytes. Keeping the driver optional is worth measuring: a lazy child avoids idle process cost but does not reduce initial download when its archive is bundled. Do not infer that the smaller CLI archive meets macOS permission identity, offline runtime, dependencies, product security or distribution requirements. Measure actual disk/CPU/RAM separately after choosing an approved build.
