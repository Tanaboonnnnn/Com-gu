# Ubuntu 24.04 amd64 native .deb role and metadata draft

Status: private, provisional source design only. It neither supplies an application nor builds, inspects, installs or retains a package. It adds no validator, workflow, automatic startup or required release gate. Product, package, desktop ID, file and Cargo target names below are proposals, not finalized public contracts.

## What exists today

- The dev baseline is `b75a45d25da2886d6738a6595a43b5a646783332`. `apps/desktop-linux-home/src/main.rs` keeps `configure_home` as a link witness; `main` returns 78 without invoking it. `apps/desktop-linux-home/tauri.conf.json` disables bundling. Its `Cargo.toml` pins Tauri `2.13.1` and tauri-build `2.8.1` for that diagnostic, not for a newly admitted product.
- `native/crates/comgu-cli/src/main.rs` reports version but refuses `start`; it is not the product Core. The `comgu-windows-core-entry` target and Windows MSI's two-PE layout are not Ubuntu targets or installation evidence.
- `docs/rewrite/ARCHITECTURE.md` defines a separate per-profile Core owner and authenticated local IPC. Unix `ProfileLease::try_acquire_from_owned_directory` (`native/crates/comgu-profile/src/lib.rs`) consumes a trusted, already admitted descriptor; it does not select the directory. `StatusHost::start` (`native/crates/comgu-runtime-owner/src/lib.rs`) moves the lease into its scoped worker. Neither primitive supplies a real Ubuntu product entry, permission issuer, client or installed lifecycle by itself.
- The existing [Linux job](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51235317045/job/158258361880) identifies `ubuntu-24.04` image `20261129.29.1` (Ubuntu 24.04.5) and shows all seven checked GTK/GDK/GLib/Cairo/libsoup/JavaScriptCore/WebKit modules absent from its clean pkg-config view. It did not link Home. The earlier signed Noble build-input witness acquired the original 425 packages but the supplemental bounded witness was refused; this draft neither changes the acquisition policy nor treats an APT plan, file inventory, or a native unit run as a product build.

## Admitting real product roles (outside this draft)

| Role | Proposed installed binary | Contract for a later independent source and build review |
| --- | --- | --- |
| Desktop | `/usr/bin/comgu5-desktop` | Real Linux/Tauri GUI target. It can display the result of the fixed authenticated local client, including unavailable, but is not the owner of Core, profile admission or arbitrary commands. No renderer shell, filesystem, provider or tunnel privilege. Merely launching or closing Desktop does not start or stop Core. |
| Core | `/usr/lib/comgu5/comgu5-core` | Separate executable for an explicit, ordinary-user owner start from a separately approved trusted entry; no start from package installation or Desktop launch. Select only the admitted own-v5 state, obtain its per-profile lease before mutable operations, hold it through cutoff, drain and final state handling, and serve only the authenticated local contract. No alternative root, migrated authority, public listener or provider is granted here. |

Admit each role by its independently reviewed actual Linux product target and lifecycle at the same immutable source revision. Later same-job evidence must be tied to that target, a completed frozen trusted build, the actual distinct native amd64 ELF payload (not the diagnostic ELF), and its exact byte extent and SHA-256 through package readback. Generic ELF shape, a filename, a caller's claim, or a successful stdout receipt cannot establish role provenance. No declared roles become available by rendering the templates.

## Fresh separate package projection

The provisional `comgu5` package and `com.comgu.v5.desktop` desktop entry are distinct from the pinned v4 `comgu` package/executable and its `com.comgu.app` app ID. This is side-by-side ownership with fresh application setup, not a migration. This package must not take ownership of old paths, request either version's app or Core to start, import credentials, or read, write or delete any old user profile during installation, removal or upgrade. The approved native app, not the installer, would separately qualify its own dedicated per-user v5 profile at explicit use. Release upgrade/rollback and migration evidence remain separate.

The proposed amd64 package layout is a small fixed allowlist, with 0755 root:root directories, 0755 executable payloads, and 0644 ordinary launcher/legal data. The absolute locations describe installed paths, not absolute archive member names or permission to create files there. `root:root` here describes archive metadata, not elevated application execution. An authorized later static builder can stage in privately owned scratch and use stock Noble `dpkg-deb`'s `--root-owner-group`, without sudo or fakeroot. A future system installation can still need OS package-manager privilege and can cause distro-managed triggers; this draft has no such action. Preserve existing byte/time/custody limits and no-upload policy when scoping any later proof.

Render an exact, plain desktop entry for Desktop only. Its absolute `Exec` and `TryExec` are identical, with no arguments, file/URL codes, shell, handler, alternative executable or D-Bus activation. No Core launcher, service/unit, autostart file, setuid/setgid, file capability, links, device nodes, ambient path override, maintainer scripts, package-authored triggers, conffiles, or `Provides`/`Conflicts`/`Replaces` takeover of v4. Do not embed Electron, Node, third-party runtime libraries or a provider in this metadata unit. The package/control version, public maintainer attribution and distribution-appropriate legal content are still open, not supplied by this draft.

## Two independent dependency closures

1. **Build input closure (not qualified).** A reviewed Noble x64 job needs authorized runner/toolchain, independently verified Ubuntu signed metadata and exact package versions/architectures/archive hashes, an admitted GTK/WebKit development and pkg-config/ABI closure under the existing limits, and the frozen reviewed Cargo source graph. This is evidence for what the compiler sees. Do not amend trust, origin, allowed paths, limits or credentials to make this template usable.
2. **Target runtime closure (not derived).** For the two real final ELFs, derive dependencies by static inspection using stock `dpkg-shlibdeps` with verified symbol/shlibs metadata from the eligible Noble runtime packages. Separately justify any actual runtime-loaded module not expressed in DT_NEEDED; do not run the ELFs or load their libraries for a static proof. Record exact official runtime package identities and required version relationships before emitting a real `Depends`. Do not copy the 425 build archives, the old Electron dependency array, prospective development packages, or a generic guessed GTK package name into `Depends`. A computed static `Depends` would not prove runtime package installation, application startup, or provider availability.

## Fixture matrix (documentation only; every row NOT_RUN)

| Synthetic evidence | Expected interpretation if a later metadata checker is approved |
| --- | --- |
| Same immutable revision and same job, two genuine distinct reviewed roles, valid runtime dependency receipt, fixed files and modes | Eligible for metadata projection only, not install, launch, or release proof. |
| Link diagnostic or version-only CLI supplied under a plausible product filename | Refuse role admission. |
| Role/placement exchanged, duplicate payload, other job/revision, wrong ELF architecture, extent, or hash | Refuse role/byte-equivalence evidence. |
| Build input closure only, unknown runtime ABI, or copied old Electron dependencies | Runtime `Depends` remains unresolved; no completed package projection. |
| Launcher has a shell, argument, placeholder/handler, non-absolute target, D-Bus activation, or extra entry | Refuse launcher metadata. |
| Unexpected member/control entry, link, extra write permission, setuid/capability, script/unit/conffile, or legacy path | Refuse package projection; never open, install or repair it as part of static validation. |
| Stock source or fixture accepted, yet a real product or external runtime has not been inspected | Keep that lane NOT_RUN; never propagate a fixture status into product readiness. |

## References and evidence limits

- The [GitHub runner inventory](https://github.com/actions/runner-images/blob/ubuntu24/20261129.29/images/ubuntu/Ubuntu2404-Readme.md) matches the observed image but is not a complete installed dpkg inventory or package trust proof. The separate failed official [Noble witness](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51074785643) observed APT/libapt 2.8.4ubuntu0.1; this is historical run evidence, not a new test or pin.
- [Ubuntu Noble dpkg-deb documentation](https://manpages.ubuntu.com/manpages/noble/man1/dpkg-deb.1.html), rendered from dpkg `1.22.6ubuntu6.7`, documents the archive ownership option. This says nothing about the actual later runner's tool version. [Debian Policy v4.7.4.1, shared libraries](https://www.debian.org/doc/debian-policy/ch-sharedlibs.html) describes dependency derivation from symbols/shlibs. [Desktop Entry recognized keys](https://specifications.freedesktop.org/desktop-entry/latest/recognized-keys.html) documents `Exec`, `TryExec` and D-Bus activation.
- Reference identity is the immutable [v4 `package.json`](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/package.json) and [v4 `electron-builder.yml`](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/electron-builder.yml), not its packaging workflow or runtime dependency list.
- Future work still needs authenticated build input and target runtime closures, real Linux product targets with admitted lifecycle, independently inspected same-job role/build/digest custody, and an approved static assembler/readback scope. Ubuntu packaging, install, AppImage, product run/IPC, real account/provider, and artifact availability remain NOT_RUN. No release policy or consent is changed.
