# ComGu Native Linux Home: build-only development entry

This is not an app to run, install or ship. It does not replace the separate
synthetic Tauri shell proof, change the Windows Home or legacy Electron app,
or connect to Core. It reuses the pinned Home stylesheet and ComGu artwork.
The one static document identifies the material as a build preview and has
no actions or invented connection, account, migration or runtime status.

The Linux-only binary source retains a typed Tauri builder and its generated
context as a function pointer across an optimization barrier. The sole
entry point returns 78; it does not invoke the pointer, check flags, use
environment variables or start an event loop. There is no tauri::Builder::run
or executable-app route. No app JS, command, plugin, custom IPC handler,
capability, remote source, telemetry, profile read, launch, installer,
bundle or public asset. Do not execute the resulting binary: the exit
path is a source invariant, not an audit of OS loader or linked libraries.

Only the packaged tauri://localhost/ and tauri://localhost/index.html
documents pass the Linux navigation predicate. JavaScript and developer
tools are disabled in the selected settings. The registered new-window,
permission-request and download handlers return denial for requests they
receive. This is not proof that WebKit routes every such request through
those handlers, or of policy in a running native environment.

## Inert source checks

Run the following from a clean, reviewed checkout. It checks the staged
inputs/manifest, allowed asset references and no-launch entry:

    python3 -B -m unittest discover -s apps/desktop-linux-home/tests -v

The stage.py helper copies only fixed inputs to a newly created private
directory under the build host's authorized temporary directory. It performs
no build, install, network access, or app launch. The pinned source snapshot
lock is reused by renaming its single root package, with dependency entries
otherwise byte-identical. It is not a newly resolved graph or the Windows
lock. The compile icon is the previous proof icon, not shipped artwork.

## Future native link validation (not run)

Use a separately reviewed Linux x64 Ubuntu 24.04 development runner with the
pinned compatible Rust toolchain, authenticated required development packages
visible to pkg-config, reviewed Cargo dependency bytes already staged, and
an isolated build directory. There is no package install step in this
milestone. Use a clean controlled build environment without TAURI_CONFIG
or developer/runtime overrides; no browser, old profile, data, or credentials.
No bundle flag or installer command. This is only a future build and
digest recipe, not a linkage validator. Run only on the authorized host:

    (
        set -eu
        export LC_ALL=C
        stage="$(python3 -B apps/desktop-linux-home/stage.py)"
        cd -- "$stage"
        printf '%s  Cargo.lock\n' 9edfea5e104d43d343ec160a83149fc8c0e62e1c407d5eb1d5445b773165dc17 | sha256sum -c -
        CARGO_NET_OFFLINE=true CARGO_TARGET_DIR="$PWD/target" cargo +1.100.1 build --release --locked --offline
        elf=target/release/comgu-linux-home-link-dev
        test -f "$elf" && test ! -L "$elf" || exit 1
        bytes="$(stat -c '%s' "$elf")"
        test "$bytes" -gt 0 && test "$bytes" -le 134217728 || exit 1
        sha256sum Cargo.lock "$elf"
        printf 'diagnostic_elf_bytes=%s\n' "$bytes"
    )

A later, independently reviewed **separate verification** must inspect that
same freshly linked ELF by full digest without executing it. Accept link
evidence only if all of the following are verified:

- The file is a bounded regular ELF, not a symlink, at most 128 MiB. Its
  header is ELF64, little-endian, machine EM_X86_64, executable ET_EXEC or
  ET_DYN identified as a PIE executable, not a shared object.
- The parsed dynamic table contains actual DT_NEEDED entries with exact
  values libgtk-3.so.0 and libwebkit2gtk-4.1.so.0. Matches in other tags
  or string tables do not count.
- The symbol table includes a defined STT_FUNC in a real executable code
  section with the **exact** demangled name
  comgu_linux_home_link_dev::configure_home. No unresolved reference,
  closure, similarly named symbol, or data symbol qualifies.
- Inspect only complete results from trusted offline tooling; bound each
  diagnostic report to 32 MiB, with a finite check deadline. If a bound is
  exceeded, output is truncated, exact attribution is unavailable, or any
  evidence is missing, do not report a link pass.

A successful compilation, SHA, or the optimization barrier does not prove
native linkage. These bounds govern this internal diagnostic only, not a
new release gate. The unstripped ELF is not representative of shipped
installed size and is never uploaded.

## Separate launch prerequisite

Pinned Tauri runtime creates a Wry context before Wry creates its ephemeral
preview context. Incognito and CSP do **not** prove no disk access or process
egress. A future, separately reviewed launch must have a verified outer
OS-managed no-egress runtime (including helper processes), a newly approved
private disposable home, XDG/runtime and WebKit cache with no ambient real
profile or credentials, and an isolated display session without user desktop
or remote-control authority. Environment flags and a path alone are not an
authority witness. Keep OS/WebKit sandboxing enabled. Today native linkage,
runtime launch, display/accessibility, performance, packaging, install and
migration are all **NOT_RUN** for this Linux entry.
