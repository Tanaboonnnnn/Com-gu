#!/usr/bin/env bash
# Draft only. Run on a clean, approved, native Linux x64 dependency preparation runner.
set -euo pipefail
umask 077
: "${INPUT_MANIFEST:?}" "${ADOPTED_LOCK:?}" "${RUST_BIN_DIR:?}" "${INVENTORY_OUTPUT:?}"
[[ $(uname -s)/$(uname -m) == Linux/x86_64 ]]
for absolute in "$INPUT_MANIFEST" "$ADOPTED_LOCK" "$RUST_BIN_DIR" "$INVENTORY_OUTPUT"; do
  [[ "$absolute" == /* ]]
done
[[ ! -e "$INVENTORY_OUTPUT" && ! -L "$INVENTORY_OUTPUT" ]]
script_dir=$(cd -- "$(dirname -- "$0")" && pwd -P)
source "$script_dir/runner-guards.sh"
printf '%s  %s\n' f5feea24962b670205ff7e8d9d465e4a2444f8e5b741beb063d3060d09c40f7f "$RUST_BIN_DIR/cargo" | sha256sum --check --status
printf '%s  %s\n' 4b5fa0c9e8728ad557ac46724cfeee63b8e5849dd3c3e93f9f21ff32967730df "$RUST_BIN_DIR/rustc" | sha256sum --check --status
if ! verify_adopted_inputs "$script_dir/inventory.py" "$ADOPTED_LOCK" "$INPUT_MANIFEST"; then exit 1; fi
stage=$(mktemp -d /tmp/comgu-tauri-fetch.XXXXXXXX)
mkdir "$stage"/{cargo-home,home,tmp,src}
cp -- "$INPUT_MANIFEST" "$stage/Cargo.toml"
cp -- "$ADOPTED_LOCK" "$stage/Cargo.lock"
printf 'fn main() {}\n' > "$stage/src/main.rs"
printf 'fn main() {}\n' > "$stage/build.rs"
cd -- "$stage"
case "$(pwd -P)" in /tmp/comgu-tauri-fetch.*) ;; *) echo 'unexpected fixture location' >&2; exit 1 ;; esac
for parent in / /tmp "$stage"; do
  if ! deny_cargo_config_dir "${parent%/}/.cargo"; then exit 1; fi
done
if ! deny_cargo_config_dir "$stage/cargo-home"; then exit 1; fi
# Verify the actual staged copies after copying, not just the source operands.
if ! verify_adopted_inputs "$script_dir/inventory.py" "$stage/Cargo.lock" "$stage/Cargo.toml"; then exit 1; fi
# Per-file ceiling, not a disk quota. The runner must separately bound the entire scratch volume.
if ! ulimit -f 131072; then echo "Unable to apply file ceiling." >&2; exit 1; fi
clean_cargo() (
  local duration=$1
  shift
  # No-build Cargo work still gets a process virtual-memory ceiling (1.5 GiB).
  if ! ulimit -v 1572864; then echo "Unable to apply Cargo process memory ceiling." >&2; return 1; fi
  env -i PATH="$RUST_BIN_DIR:/usr/bin:/bin" HOME="$stage/home" TMPDIR="$stage/tmp" \
    CARGO_HOME="$stage/cargo-home" CARGO_NET_RETRY=1 CARGO_HTTP_TIMEOUT=25 CARGO_HTTP_SSL_VERIFY=true \
    CARGO_REGISTRIES_CRATES_IO_PROTOCOL=sparse \
    CARGO_REGISTRIES_CRATES_IO_INDEX=sparse+https://index.crates.io/ \
    timeout --kill-after=10s "$duration" "$RUST_BIN_DIR/cargo" "$@"
)
# Registry must be official TLS only. Cargo fetch will not run the inert target placeholders.
if ! clean_cargo 420s fetch --locked --target x86_64-unknown-linux-gnu >"$stage/fetch.log" 2>&1; then
  echo 'Dependency fetch blocked; keep private fetch.log on the runner and report a redacted error only.' >&2
  exit 1
fi
# Exact configured target resolution, not a dependency build. No feature overrides or network.
if ! clean_cargo 150s metadata --locked --offline --format-version 1 \
     --filter-platform x86_64-unknown-linux-gnu >"$stage/metadata.json" 2>"$stage/metadata.log"; then
  echo 'Filtered offline metadata unavailable; do not substitute all-target counts.' >&2
  exit 1
fi
(
  # Inventory / tar-parser memory ceiling (KiB virtual address space), not Cargo's own quota.
  if ! ulimit -v 524288; then echo "Unable to apply inventory process memory ceiling." >&2; exit 1; fi
  exec timeout --kill-after=5s 180s python3 -I "$script_dir/inventory.py" \
    --manifest "$stage/Cargo.toml" --lock "$stage/Cargo.lock" \
    --metadata "$stage/metadata.json" --cargo-home "$stage/cargo-home"
) >"$stage/inventory.json"
mkdir -m 0700 -- "$INVENTORY_OUTPUT"
cp -- "$stage/inventory.json" "$INVENTORY_OUTPUT/target-inventory.json"
(cd -- "$INVENTORY_OUTPUT" && sha256sum target-inventory.json > target-inventory.json.sha256)
echo 'PASS no-build inventory only. Native compile/link and redistribution approval remain NOT_RUN.'
