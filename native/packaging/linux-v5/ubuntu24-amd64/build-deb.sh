#!/usr/bin/env bash
# Build the provisional Ubuntu 24.04 amd64 comgu5 .deb on a Linux host/CI.
# Never installs, launches, uploads or retains artifacts beyond the requested
# output, optional receipt and optional SBOM. No privilege escalation or network.
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: build-deb.sh --desktop ELF --cua-driver ELF --provider-dir DIR --sysroot DIR --admindir DIR \
                    --out FILE --maintainer "Name <email>" \
                    [--copyright FILE] [--scratch DIR] [--receipt FILE] [--sbom FILE]

Builds the provisional Ubuntu 24.04 amd64 comgu5 package from the statically
qualified desktop role ELF (which hosts the Core runtime in-process), the CUA
driver sidecar ELF and the verified Noble sysroot/admindir.
--sbom requires node and scripts/rewrite/generate-sbom.mjs.
USAGE
}

die() {
  printf 'COMGU5_DEB_REFUSED::%s\n' "$1" >&2
  exit 77
}

for arg in "$@"; do
  if [[ "$arg" == "--help" || "$arg" == "-h" ]]; then
    usage
    exit 0
  fi
done

[[ "$(uname -s)" == Linux ]] || die HOST_NOT_LINUX
[[ "$(uname -m)" == x86_64 ]] || die HOST_NOT_X86_64
[[ "$(id -u)" -ne 0 ]] || die HOST_ROOT_REFUSED

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
repo_root="$(cd -- "$script_dir/../../../.." && pwd -P)"

stock_tool() {
  local tool=$1 target
  if [[ -L "$tool" ]]; then
    [[ "$tool" == /usr/bin/readelf ]] || return 1
    target="$(/usr/bin/readlink -- "$tool")"
    [[ "$target" == x86_64-linux-gnu-readelf || "$target" == /usr/bin/x86_64-linux-gnu-readelf ]] || return 1
    tool=/usr/bin/x86_64-linux-gnu-readelf
  fi
  [[ -f "$tool" && -x "$tool" && ! -L "$tool" ]]
}
for tool in /usr/bin/dpkg-deb /usr/bin/dpkg-shlibdeps /usr/bin/dpkg-query /usr/bin/readelf /usr/bin/timeout; do
  stock_tool "$tool" || die "STOCK_TOOL_MISSING:$tool"
done
python_bin=/usr/bin/python3.12
[[ -f "$python_bin" && -x "$python_bin" && ! -L "$python_bin" ]] || die "STOCK_PYTHON_MISSING:$python_bin"

desktop=
cua_driver=
provider_dir=
sysroot=
admindir=
out=
maintainer=
copyright=
scratch=
receipt=
sbom=
while [[ $# -gt 0 ]]; do
  case "$1" in
    --desktop) [[ $# -ge 2 ]] || die ARGS; desktop=$2; shift 2 ;;
    --cua-driver) [[ $# -ge 2 ]] || die ARGS; cua_driver=$2; shift 2 ;;
    --provider-dir) [[ $# -ge 2 ]] || die ARGS; provider_dir=$2; shift 2 ;;
    --sysroot) [[ $# -ge 2 ]] || die ARGS; sysroot=$2; shift 2 ;;
    --admindir) [[ $# -ge 2 ]] || die ARGS; admindir=$2; shift 2 ;;
    --out) [[ $# -ge 2 ]] || die ARGS; out=$2; shift 2 ;;
    --maintainer) [[ $# -ge 2 ]] || die ARGS; maintainer=$2; shift 2 ;;
    --copyright) [[ $# -ge 2 ]] || die ARGS; copyright=$2; shift 2 ;;
    --scratch) [[ $# -ge 2 ]] || die ARGS; scratch=$2; shift 2 ;;
    --receipt) [[ $# -ge 2 ]] || die ARGS; receipt=$2; shift 2 ;;
    --sbom) [[ $# -ge 2 ]] || die ARGS; sbom=$2; shift 2 ;;
    --help|-h) usage; exit 0 ;;
    *) die ARGS ;;
  esac
done

[[ -n "$desktop" && -n "$cua_driver" && -n "$provider_dir" && -n "$sysroot" && -n "$admindir" && -n "$out" && -n "$maintainer" ]] || die ARGS
[[ ! -e "$out" && ! -L "$out" ]] || die OUTPUT_EXISTS
[[ -d "$(dirname -- "$out")" ]] || die OUTPUT_PARENT

owned_scratch=0
if [[ -n "$scratch" ]]; then
  [[ ! -e "$scratch" && ! -L "$scratch" ]] || die SCRATCH_EXISTS
  mkdir -m 0700 -- "$scratch"
else
  scratch="$(mktemp -d "${TMPDIR:-/tmp}/comgu5-deb.XXXXXX")"
  chmod 0700 -- "$scratch"
  owned_scratch=1
fi
cleanup() {
  if [[ "$owned_scratch" -eq 1 ]]; then
    rm -rf -- "$scratch"
  fi
}
trap cleanup EXIT

receipt_path="${receipt:-$scratch/receipt.json}"
args=(
  --desktop "$desktop"
  --cua-driver "$cua_driver"
  --provider-dir "$provider_dir"
  --sysroot "$sysroot"
  --admindir "$admindir"
  --out "$out"
  --maintainer "$maintainer"
  --scratch "$scratch"
  --receipt "$receipt_path"
)
if [[ -n "$copyright" ]]; then
  args+=(--copyright "$copyright")
fi

"$python_bin" -I -B "$script_dir/build_deb.py" "${args[@]}"

if [[ -n "$sbom" ]]; then
  node_bin="$(command -v node || true)"
  [[ -n "$node_bin" ]] || die NODE_MISSING_FOR_SBOM
  "$node_bin" "$repo_root/scripts/rewrite/generate-sbom.mjs" \
    --out "$sbom" --deb-receipt "$receipt_path"
fi

if [[ -n "$receipt" ]]; then
  printf 'COMGU5_DEB_RECEIPT %s\n' "$receipt" >&2
fi
if [[ -n "$sbom" ]]; then
  printf 'COMGU5_DEB_SBOM %s\n' "$sbom" >&2
fi
