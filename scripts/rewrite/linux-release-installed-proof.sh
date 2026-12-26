#!/usr/bin/env bash
# Optional evidence on the existing disposable release job, strictly after
# package readback and before upload. No package build/staging inputs changed.
set -euo pipefail
phase=qualification
owned=0
scratch=''
cleanup() {
  local rc=$?
  if [[ "$owned" == 1 ]]; then
    sudo -n /usr/bin/dpkg --remove comgu5 >/dev/null 2>&1 || true
  fi
  if [[ -n "$scratch" && "$scratch" == /tmp/comgu5-release-proof-* ]]; then
    rm -rf -- "$scratch"
  fi
  if [[ "$rc" != 0 ]]; then
    printf 'LINUX_RELEASE_INSTALL_PROOF FAIL phase=%s\n' "$phase"
  fi
}
trap cleanup EXIT
not_run() { printf 'LINUX_RELEASE_INSTALL_PROOF NOT_RUN reason=%s\n' "$1"; exit 0; }
[[ "${GITHUB_ACTIONS:-}" == true && "${RUNNER_ENVIRONMENT:-}" == github-hosted &&
   "${RUNNER_OS:-}" == Linux && "${RUNNER_ARCH:-}" == X64 && "${ImageOS:-}" == ubuntu24 &&
   "${GITHUB_REPOSITORY:-}" == Tanaboonnnnn/Com-gu &&
   "${GITHUB_REF:-}" == refs/heads/rewrite/v5-native &&
   "${GITHUB_EVENT_NAME:-}" == workflow_dispatch && "${GITHUB_RUN_ATTEMPT:-}" == 1 &&
   "${GITHUB_JOB:-}" == linux-x64 && "${GITHUB_SHA:-}" =~ ^[a-f0-9]{40}$ &&
   "${GITHUB_WORKFLOW_SHA:-}" == "$GITHUB_SHA" && "$(id -u)" != 0 ]] ||
  not_run hosted_release_context_not_qualified
sudo -n /usr/bin/true || not_run hosted_package_privilege_unavailable
# Never remove/update an already installed package on an unknown host.
[[ "$(dpkg-query -W -f='${db:Status-Status}' comgu5 2>/dev/null || true)" != installed ]] ||
  not_run existing_comgu5_package
candidate="$RUNNER_TEMP/comgu5-release/linux-x64/comgu5_5.0.2_amd64.deb"
cli="$RUNNER_TEMP/comgu-linux-roles-build/target/release/comgu-v5-cli-foundation"
receipt="$candidate.sha256"
[[ -f "$candidate" && ! -L "$candidate" && -f "$receipt" && ! -L "$receipt" &&
   -f "$cli" && ! -L "$cli" && -x "$cli" ]] || not_run exact_same_job_artifact_unavailable
phase=artifact_identity
(cd "$(dirname "$candidate")" && sha256sum --check --strict "$(basename "$receipt")")
[[ "$(dpkg-deb -f "$candidate" Package)" == comgu5 &&
   "$(dpkg-deb -f "$candidate" Version)" == 5.0.2 &&
   "$(dpkg-deb -f "$candidate" Architecture)" == amd64 ]]
candidate_hash="$(sha256sum "$candidate" | cut -d' ' -f1)"
scratch="$(mktemp -d /tmp/comgu5-release-proof-XXXXXXXX)"
chmod 0700 "$scratch"
old="$scratch/comgu5_5.0.1_amd64.deb"
phase=prior_artifact_download
# Public immutable published asset, release notes record the expected size
# and SHA-256. Never use a moving latest URL or unauthenticated bytes.
url='https://github.com/Tanaboonnnnn/Com-gu/releases/download/comgu5-5.0.1/comgu5_5.0.1_amd64.deb'
curl --proto '=https' --proto-redir '=https' --location --fail --silent --show-error \
  --max-redirs 5 --max-time 90 --max-filesize 5766144 --output "$old" "$url" ||
  not_run pinned_prior_artifact_unavailable
[[ "$(stat -c '%s' "$old")" == 5766144 ]]
printf '%s  %s\n' 'c35cbb2bc0b70c62e2259cf01b20227a4720d4c38fe3bb9bab67e80c9028d6ad' "$old" | sha256sum --check --strict --status
[[ "$(dpkg-deb -f "$old" Package)" == comgu5 &&
   "$(dpkg-deb -f "$old" Version)" == 5.0.1 &&
   "$(dpkg-deb -f "$old" Architecture)" == amd64 ]]
phase=hosted_test_dependencies
# Existing PR GUI smoke dependencies; after artifact qualification, install
# only on the disposable GitHub runner. Never weaken OS/GUI sandbox policy.
sudo -n apt-get update -qq
sudo -n apt-get install -y --no-install-recommends \
  xvfb xauth x11-utils xdotool openbox dbus-x11 at-spi2-core \
  python3-pyatspi python3-pil imagemagick
phase=fresh_install
owned=1
sudo -n apt-get install -y --no-install-recommends --no-remove "$candidate"
[[ "$(dpkg-query -W -f='${Version}' comgu5)" == 5.0.2 &&
   -x /usr/bin/comgu5-desktop && -x /usr/bin/comgu-cua-driver &&
   ! -e /usr/lib/comgu5/comgu5-core ]]
# Read back exact installed role bytes against the actual qualified archive.
dpkg-deb -x "$candidate" "$scratch/exact"
cmp -s /usr/bin/comgu5-desktop "$scratch/exact/usr/bin/comgu5-desktop"
cmp -s /usr/bin/comgu-cua-driver "$scratch/exact/usr/bin/comgu-cua-driver"
for role in tunnel-client cloudflared cloudflared-manifest.json openai-provider-notices.txt; do
  path="/usr/lib/comgu5/provider/$role"
  [[ -f "$path" && ! -L "$path" ]]
  mode=644; if [[ "$role" == tunnel-client || "$role" == cloudflared ]]; then mode=755; fi
  [[ "$(stat -c '%u:%g:%a:%h' -- "$path")" == "0:0:$mode:1" ]]
  cmp -s "$path" "$scratch/exact$path"
done
phase=fresh_app
/usr/bin/python3 -B apps/desktop-linux-v5/tests/gui_smoke.py \
  /usr/bin/comgu5-desktop "$cli" "$scratch/fresh-gui"
printf 'LINUX_RELEASE_INSTALL_PROOF fresh=PASS deb_sha256=%s\n' "$candidate_hash"
phase=remove_owned_fresh
sudo -n dpkg --remove comgu5
[[ "$(dpkg-query -W -f='${db:Status-Status}' comgu5 2>/dev/null || true)" != installed ]]
phase=prior_install
sudo -n apt-get install -y --no-install-recommends --no-remove "$old"
[[ "$(dpkg-query -W -f='${Version}' comgu5)" == 5.0.1 &&
   -x /usr/bin/comgu5-desktop && ! -e /usr/lib/comgu5/comgu5-core ]]
phase=prior_runtime
/usr/bin/python3 -B scripts/rewrite/linux-release-installed-proof.py old-init "$scratch" "$cli"
phase=package_upgrade
sudo -n apt-get install -y --no-install-recommends --no-remove "$candidate"
[[ "$(dpkg-query -W -f='${Version}' comgu5)" == 5.0.2 &&
   ! -e /usr/lib/comgu5/comgu5-core ]]
cmp -s /usr/bin/comgu5-desktop "$scratch/exact/usr/bin/comgu5-desktop"
cmp -s /usr/bin/comgu-cua-driver "$scratch/exact/usr/bin/comgu-cua-driver"
for role in tunnel-client cloudflared cloudflared-manifest.json openai-provider-notices.txt; do
  path="/usr/lib/comgu5/provider/$role"
  [[ -f "$path" && ! -L "$path" ]]
  mode=644; if [[ "$role" == tunnel-client || "$role" == cloudflared ]]; then mode=755; fi
  [[ "$(stat -c '%u:%g:%a:%h' -- "$path")" == "0:0:$mode:1" ]]
  cmp -s "$path" "$scratch/exact$path"
done
phase=upgraded_app
/usr/bin/python3 -B scripts/rewrite/linux-release-installed-proof.py upgrade "$scratch" "$cli"
printf 'LINUX_RELEASE_INSTALL_PROOF PASS fresh=PASS upgrade=PASS deb_sha256=%s prior_sha256=%s\n' \
  "$candidate_hash" 'c35cbb2bc0b70c62e2259cf01b20227a4720d4c38fe3bb9bab67e80c9028d6ad'
