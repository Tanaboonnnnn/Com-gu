#!/bin/bash
# Candidate only: launch policy under a separately reviewed exact CI mode/approval.
set -euo pipefail
umask 077
fail() { printf '%s\n' "NO_SIX_INDEX_RECEIPT::wrapper::$1" >&2; exit 1; }
mode=--approved-six-packages-index-metadata-only
[[ "$#" == 1 && "$1" == "$mode" && "${COMGU_NOBLE_SIX_APPROVED:-}" == 1 &&
   "${GITHUB_ACTIONS:-}" == true && "${RUNNER_ENVIRONMENT:-}" == github-hosted &&
   "${RUNNER_OS:-}" == Linux && "${RUNNER_ARCH:-}" == X64 && "${ImageOS:-}" == ubuntu24 &&
   "${ImageVersion:-}" == 20261129.29.1 && "${GITHUB_RUN_ATTEMPT:-}" == 1 &&
   "${GITHUB_REPOSITORY:-}" == Tanaboonnnnn/Com-gu &&
   "${GITHUB_EVENT_NAME:-}" == workflow_dispatch && "${GITHUB_JOB:-}" == noble_six_index_metadata_receipt &&
   "${GITHUB_REF:-}" == refs/heads/rewrite/v5-native &&
   ${COMGU_NOBLE_SIX_REVIEWED_COMMIT:-} =~ ^[0-9a-f]{40}$ &&
   "${GITHUB_SHA:-}" == "$COMGU_NOBLE_SIX_REVIEWED_COMMIT" && "$EUID" != 0 &&
   -n "${GITHUB_EVENT_PATH:-}" && "${GITHUB_WORKSPACE:-}" == /home/runner/work/Com-gu/Com-gu &&
   "${RUNNER_TEMP:-}" == /* && -d "$RUNNER_TEMP" && -O "$RUNNER_TEMP" && ! -L "$RUNNER_TEMP" ]] || fail UNREVIEWED_JOB
/usr/bin/grep -Fxq 'ID=ubuntu' /etc/os-release &&
    /usr/bin/grep -Fxq 'VERSION_ID="24.04"' /etc/os-release || fail NOT_NOBLE
canonical=$(/usr/bin/realpath -e -- "$RUNNER_TEMP") || fail RUNNER_TEMP
[[ "$RUNNER_TEMP" == "$canonical" ]] || fail RUNNER_TEMP
src=$(/usr/bin/realpath -e -- "$(/usr/bin/dirname -- "$0")") || fail CHECKOUT_LOCATION
[[ "$src" == "$GITHUB_WORKSPACE/scripts/rewrite/noble-six-index-projection" ]] || fail CHECKOUT_LOCATION
/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/python3 -I -B - "$GITHUB_EVENT_PATH" <<'EVENT' || fail PUBLIC_EVENT
import json,os,stat,sys
fd=os.open(sys.argv[1],os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK)
with os.fdopen(fd,"rb") as f:
    q=os.fstat(f.fileno())
    if not stat.S_ISREG(q.st_mode) or not 0<q.st_size<=1048576: sys.exit(1)
    data=f.read(1048577)
if len(data)!=q.st_size: sys.exit(1)
repo=json.loads(data)["repository"]
if repo["full_name"]!="Tanaboonnnnn/Com-gu" or repo["private"] is not False: sys.exit(1)
EVENT
[[ $(/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/git -C "$GITHUB_WORKSPACE" rev-parse HEAD) == "$COMGU_NOBLE_SIX_REVIEWED_COMMIT" ]] ||
    fail WRONG_CHECKOUT
tmp=$(/usr/bin/mktemp -d "$RUNNER_TEMP/comgu-noble-six.XXXXXXXX") || fail CREATE_PRIVATE_TEMP
cleanup() {
    # Never recursively delete anything. Only remove files we created in our
    # private temp directory; timeout leftovers remain on the disposable runner.
    /usr/bin/unlink "$tmp/ingress.py" 2>/dev/null || :
    /usr/bin/unlink "$tmp/index_receipts.py" 2>/dev/null || :
    /usr/bin/rmdir "$tmp" 2>/dev/null || :
}
trap cleanup EXIT
/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/python3 -I -B - "$src" "$tmp" <<'COPY' || fail UNREVIEWED_CODE
import hashlib,os,pathlib,stat,sys
src, destin=map(pathlib.Path,sys.argv[1:])
reviewed={
  "ingress.py":"07b2c0d08ed46188a124ffdfd2984e98bc76e9efa7ec2a9e402953c697486490",
  "index_receipts.py":"b5889b6c1ce470b221220201376bf29413e91fd17f825974ab9767cf24940dcc",
}
for name,digest in reviewed.items():
    fd=os.open(src/name,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK)
    with os.fdopen(fd,"rb") as f:
        q=os.fstat(f.fileno())
        if not stat.S_ISREG(q.st_mode) or not 0<q.st_size<=32768: sys.exit(1)
        data=f.read(32769)
    if len(data)!=q.st_size or hashlib.sha256(data).hexdigest()!=digest: sys.exit(1)
    with (destin/name).open("xb") as f: f.write(data)
COPY
ulimit -v 393216
ulimit -t 36
ulimit -f 1024
# GNU timeout owns the process group; no detached child. Do not forward env.
set +e
/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C HOME="$tmp" TMPDIR="$tmp" \
  NOBLE_SIX_REVIEWED_COMMIT="$COMGU_NOBLE_SIX_REVIEWED_COMMIT" NOBLE_SIX_REVIEWED_IMAGE="$ImageVersion" \
  /usr/bin/timeout -k 2s 210s /usr/bin/python3 -I -B "$tmp/ingress.py" "$mode"
rc=$?
set -e
[[ "$rc" != 124 && "$rc" != 137 && "$rc" != 152 ]] || fail TIME_OR_RESOURCE_BUDGET
exit "$rc"
