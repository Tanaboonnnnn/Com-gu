#!/usr/bin/env bash
# Run only in a disposable, approved Linux x86_64 runner. Does not install anything.
set -euo pipefail
cd -- "$(dirname -- "$0")"
mode=${1:-preflight}
if [[ $# -gt 1 || ! "$mode" =~ ^(preflight|build|smoke)$ ]]; then
  echo 'usage: bash runner-proof.sh {preflight|build|smoke}' >&2
  exit 2
fi
if [[ $(uname -s) != Linux || $(uname -m) != x86_64 ]]; then
  echo 'NOT_RUN: this staged recipe requires native Linux x86_64'
  exit 77
fi
missing=0
for tool in cargo rustc pkg-config cc ld python3 readelf sha256sum; do
  if ! command -v "$tool" >/dev/null; then
    printf 'NOT_RUN prerequisite: %s not found\n' "$tool"
    missing=1
  fi
done
if command -v rustc >/dev/null; then
  version=$(rustc --version)
  echo "$version"
  if [[ ! "$version" =~ ^rustc[[:space:]]+([0-9]+)\.([0-9]+)\.[0-9]+[[:space:]] ]] ||
     (( 10#${BASH_REMATCH[1]} < 1 || (10#${BASH_REMATCH[1]} == 1 && 10#${BASH_REMATCH[2]} < 92) )); then
    echo 'NOT_RUN prerequisite: stable Rust 1.92 or later required for the selected upstream tag'
    missing=1
  fi
fi
if command -v pkg-config >/dev/null; then
  for spec in 'gtk+-3.0 >= 3.24' 'gdk-3.0 >= 3.24' 'glib-2.0' 'cairo' 'libsoup-3.0' 'javascriptcoregtk-4.1 >= 2.40' 'webkit2gtk-4.1 >= 2.40'; do
    module=${spec%% *}
    if pkg-config --exists "$spec"; then
      printf '%s %s\n' "$module" "$(pkg-config --modversion "$module")"
    else
      printf 'NOT_RUN prerequisite: pkg-config module unavailable: %s\n' "$spec"
      missing=1
    fi
  done
fi
if [[ "$mode" == preflight || "$mode" == smoke ]]; then
  for tool in Xvfb xvfb-run xauth timeout; do
    if ! command -v "$tool" >/dev/null; then
      printf 'NOT_RUN headless smoke prerequisite: %s not found\n' "$tool"
      if [[ "$mode" == smoke ]]; then missing=1; fi
    fi
  done
fi
if [[ "$missing" != 0 ]]; then
  echo 'NOT_RUN: no Tauri binary was built or launched by this invocation'
  exit 77
fi
if [[ "$mode" == preflight ]]; then exit 0; fi
python3 -B tests/check_source.py
if [[ ! -f Cargo.lock ]]; then
  echo 'NOT_RUN: review and stage the resolved Cargo.lock on the build host first'
  exit 77
fi
umask 077
mkdir -p "$PWD/proof-output"
binary="$PWD/target/release/comgu-tauri-shell-proof"
if [[ "$mode" == build ]]; then
  # Trusted dependency staging is separate. Build cannot use a remote frontend or download crates.
  unset TAURI_CONFIG
  CARGO_NET_OFFLINE=true CARGO_TARGET_DIR="$PWD/target" cargo build --locked --offline --release
  echo 'PASS shell binary build only'
  rustc --version
  stat -c 'shell_elf_bytes=%s' "$binary"
  sha256sum Cargo.lock "$binary"
  readelf -d "$binary"
  exit 0
fi

if [[ ! -x "$binary" ]]; then
  echo 'NOT_RUN: build the reviewed shell binary first'
  exit 77
fi
expected=${COMGU_TAURI_PROOF_EXPECTED_SHA256:-}
if [[ ! "$expected" =~ ^[0-9a-f]{64}$ ]]; then
  echo 'NOT_RUN: provide the verified shell binary digest from the approved build'
  exit 77
fi
read -r actual _ < <(sha256sum "$binary")
if [[ "$actual" != "$expected" ]]; then
  echo 'FAIL: shell digest mismatch; not launching' >&2
  exit 1
fi
if [[ $(id -u) == 0 || ${COMGU_TAURI_RUNNER_ISOLATED:-} != 1 ]]; then
  echo 'NOT_RUN: approved disposable unprivileged offline runner required'
  exit 77
fi
# The outer runner must enforce isolation; this additionally rejects any visible uplink.
if [[ ! -d /sys/class/net || "$(ls -A /sys/class/net)" != lo ]]; then
  echo 'NOT_RUN: only loopback must be visible to the proof process'
  exit 77
fi
sandbox=$(mktemp -d "$PWD/proof-output/smoke.XXXXXX")
mkdir "$sandbox"/{home,config,cache,state,share,run,tmp,webview}
stdout="$sandbox/fixture.stdout"
stderr="$sandbox/fixture.stderr"
# Fresh Xvfb only; no physical desktop, inherited auth, proxy, WebKit sandbox overrides or profiles.
if env -i PATH=/usr/bin:/bin LC_ALL=C.UTF-8 HOME="$sandbox/home" \
    XDG_CONFIG_HOME="$sandbox/config" XDG_CACHE_HOME="$sandbox/cache" XDG_DATA_HOME="$sandbox/share" \
    XDG_STATE_HOME="$sandbox/state" XDG_RUNTIME_DIR="$sandbox/run" TMPDIR="$sandbox/tmp" \
    GDK_BACKEND=x11 COMGU_TAURI_PROOF_DATA="$sandbox/webview" COMGU_TAURI_PROOF_OFFLINE=1 \
    timeout --kill-after=3s 25s xvfb-run -a -s '-screen 0 800x600x24 -nolisten tcp' \
    "$binary" --smoke >"$stdout" 2>"$stderr"; then
  if [[ $(grep -Fxc 'COMGU_TAURI_SHELL_LOCAL_ASSET_FINISHED' "$stdout") == 1 ]]; then
    echo 'PASS shell-only local document title, local navigation finished, and clean exit'
    exit 0
  fi
fi
echo 'FAIL shell-only smoke; inspect fixture logs locally and redact before sharing' >&2
exit 1
