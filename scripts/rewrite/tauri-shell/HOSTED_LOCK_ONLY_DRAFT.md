# Source-only hosted lock proof (draft; do not dispatch as part of this task)

**Runner:** standard ephemeral Ubuntu 24.04 x86_64, no user/computer profile, no Git checkout or repository write credentials, and only the official TLS crates.io registry permitted for dependency metadata. Stage the reviewed `Cargo.toml` plus a trusted official Rust 1.100.1 GNU Linux x64 toolchain. Work outside a repo; do **not** run an actual build, package fetch, audit scan, installation, release or upload in this command. This runner step has not run; it is not a CI workflow modification.

Inputs supplied by the approved runner: absolute `INPUT_MANIFEST` (one local file), `RUST_BIN_DIR` (the official toolchain's real `bin`, not rustup proxies), and a new absolute `LOCK_OUTPUT` directory path. Verification SHA-256 values below were measured against the isolated candidate manifest and already verified official Cargo/rustc executables on Dot Cloud. The future lock SHA-256 is **unknown** until resolution succeeds.

```bash
set -euo pipefail
umask 077
: "${INPUT_MANIFEST:?}" "${RUST_BIN_DIR:?}" "${LOCK_OUTPUT:?}"
[[ "$INPUT_MANIFEST" = /* && "$RUST_BIN_DIR" = /* && "$LOCK_OUTPUT" = /* ]]
[[ $(uname -s)/$(uname -m) = Linux/x86_64 ]]
test ! -e "$LOCK_OUTPUT"
printf '%s  %s\n' 4ef4b6ddfd2ff1e9e96539616d1a1f3c05b717b64fc28ce5c8b061aeee06ecdc "$INPUT_MANIFEST" | sha256sum --check --status
printf '%s  %s\n' f5feea24962b670205ff7e8d9d465e4a2444f8e5b741beb063d3060d09c40f7f "$RUST_BIN_DIR/cargo" | sha256sum --check --status
printf '%s  %s\n' 4b5fa0c9e8728ad557ac46724cfeee63b8e5849dd3c3e93f9f21ff32967730df "$RUST_BIN_DIR/rustc" | sha256sum --check --status

stage=$(mktemp -d /tmp/comgu-lock-only.XXXXXXXX)
mkdir "$stage"/{home,cargo-home,tmp,src}
cp -- "$INPUT_MANIFEST" "$stage/Cargo.toml"
# Cargo target placeholders preserve the package shape; neither is compiled or run.
printf 'fn main() {}\n' > "$stage/src/main.rs"
printf 'fn main() {}\n' > "$stage/build.rs"
cd -- "$stage"
for parent in / /tmp "$stage"; do
  for candidate in "$parent/.cargo/config" "$parent/.cargo/config.toml"; do
    if [[ -e "$candidate" || -L "$candidate" ]]; then
      echo 'Unexpected ancestor Cargo configuration; lock resolution refused.' >&2
      exit 1
    fi
  done
done
# No inherited authentication, proxy overrides, private registry, or real home.
if ! env -i PATH="$RUST_BIN_DIR:/usr/bin:/bin" HOME="$stage/home" \
    TMPDIR="$stage/tmp" CARGO_HOME="$stage/cargo-home" \
    CARGO_NET_OFFLINE=false CARGO_NET_RETRY=1 CARGO_HTTP_TIMEOUT=20 CARGO_HTTP_SSL_VERIFY=true \
    CARGO_REGISTRIES_CRATES_IO_PROTOCOL=sparse \
    CARGO_REGISTRIES_CRATES_IO_INDEX=sparse+https://index.crates.io/ \
    timeout --kill-after=5s 180s "$RUST_BIN_DIR/cargo" generate-lockfile \
      >"$stage/resolver.log" 2>&1; then
  echo 'Lock resolution blocked. Inspect the private resolver log only on the runner.' >&2
  exit 1
fi
python3 -I - <<'PY'
import re, tomllib
from pathlib import Path
lock = Path("Cargo.lock")
assert 0 < lock.stat().st_size <= 1024*1024
data = tomllib.loads(lock.read_text())
assert data["version"] == 4
packages = data["package"]
roots = [p for p in packages if "source" not in p]
assert [(p["name"], p["version"]) for p in roots] == [("comgu-tauri-shell-proof", "0.1.0")]
index = "registry+https://github.com/rust-lang/crates.io-index"
for p in packages:
    if p in roots:
        continue
    assert p["source"] == index
    assert re.fullmatch(r"[0-9a-f]{64}", p["checksum"])
    assert re.fullmatch(r"[A-Za-z0-9_-]+", p["name"])
for name, expected in [("tauri", "2.13.1"), ("tauri-build", "2.8.1")]:
    assert [p["version"] for p in packages if p["name"] == name] == [expected]
PY
mkdir -m 0700 -- "$LOCK_OUTPUT"
cp -- Cargo.lock "$LOCK_OUTPUT/Cargo.lock"
(cd -- "$LOCK_OUTPUT" && sha256sum Cargo.lock > Cargo.lock.sha256)
```

**Safe output allowlist (only if separately authorized):** upload/return exactly `LOCK_OUTPUT/Cargo.lock` and `LOCK_OUTPUT/Cargo.lock.sha256`; no wildcard upload, checkout, generated Rust placeholders, resolver logs, temp/cache, VM state, environment or tokens. Until approval, keep artifacts on the disposable runner only. On failure, no output bundle; report the exact redacted blocker, then teardown the ephemeral runner. No output should be published to a release, posted as a raw log, or committed automatically. The next independent handoff reviews the exact lock digest, sources, selected feature graph, licenses, RustSec advisory snapshot and proof scope before anyone prepares a native build.
