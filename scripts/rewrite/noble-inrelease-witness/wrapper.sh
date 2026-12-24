#!/bin/bash
# Candidate only. Exact approved workflow/commit, explicit dedicated manual dispatch, no fallback.
set -euo pipefail
umask 077
trap 'printf "%s\n" "NO_WITNESS::wrapper::instrumentation_failure" >&2' ERR
fail() { printf '%s\n' "NO_WITNESS::wrapper::$1" >&2; exit 1; }
[[ "$#" == 1 && "$1" == --approved-inrelease-witness-only &&
   "${COMGU_ONE_WITNESS_APPROVED:-}" == 1 && "${GITHUB_ACTIONS:-}" == true &&
   "${RUNNER_ENVIRONMENT:-}" == github-hosted && "${RUNNER_OS:-}" == Linux &&
   "${RUNNER_ARCH:-}" == X64 && "${ImageOS:-}" == ubuntu24 && "${ImageVersion:-}" == 20261129.29.1 &&
   "${GITHUB_REPOSITORY:-}" == Tanaboonnnnn/Com-gu && "${GITHUB_EVENT_NAME:-}" == workflow_dispatch &&
   "${GITHUB_RUN_ATTEMPT:-}" == 1 && "${GITHUB_JOB:-}" == noble_inrelease_witness &&
   "${GITHUB_REF:-}" == refs/heads/rewrite/v5-native && ${COMGU_REVIEWED_COMMIT:-} =~ ^[0-9a-f]{40}$ &&
   "${GITHUB_SHA:-}" == "$COMGU_REVIEWED_COMMIT" && "$EUID" != 0 &&
   -n "${GITHUB_EVENT_PATH:-}" && -n "${GITHUB_WORKSPACE:-}" &&
   "${RUNNER_TEMP:-}" == /* && -d "${RUNNER_TEMP:-}" ]] || fail UNREVIEWED_JOB
/usr/bin/grep -Fxq 'ID=ubuntu' /etc/os-release && /usr/bin/grep -Fxq 'VERSION_ID="24.04"' /etc/os-release ||
    fail NOT_NOBLE
/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/python3 -I -B - "$GITHUB_EVENT_PATH" <<'CHECK' || fail NOT_PUBLIC_EVENT
import json,sys
with open(sys.argv[1],"rb") as r: payload=r.read(1024*1024+1)
assert len(payload)<=1024*1024
repo=json.loads(payload)["repository"]
assert repo["full_name"]=="Tanaboonnnnn/Com-gu" and repo["private"] is False
CHECK
[[ $(/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/git -C "$GITHUB_WORKSPACE" rev-parse HEAD) == "$COMGU_REVIEWED_COMMIT" ]] ||
    fail WRONG_CHECKOUT
tmp=$(/usr/bin/mktemp -d "$RUNNER_TEMP/comgu-noble-witness.XXXXXXXX")
clean() {
    # No recursive or computed deletion: only known copied script; crash leftovers
    # are private, disposable VM files. The witness uses tempfile for its own folder.
    /usr/bin/unlink "$tmp/witness.py" 2>/dev/null || :
    /usr/bin/rmdir "$tmp" 2>/dev/null || :
}
trap clean EXIT
/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/python3 -I -B - \
   "$(/usr/bin/dirname -- "$0")/witness.py" "$tmp/witness.py" <<'COPY' || fail UNREVIEWED_SCRIPT
import hashlib,os,stat,sys
fd=os.open(sys.argv[1],os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK)
with os.fdopen(fd,"rb") as f:
    q=os.fstat(f.fileno())
    assert stat.S_ISREG(q.st_mode) and 0<q.st_size<=32768
    data=f.read(32769)
    assert len(data)==q.st_size
assert hashlib.sha256(data).hexdigest()=="9eb297ebb44c7f7b98b289d8520db9932e092b200823c8c92fb26ad7a30361b3"
with open(sys.argv[2],"xb") as f: f.write(data)
COPY
ulimit -v 262144
ulimit -f 1024
set +e
/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C HOME="$tmp" TMPDIR="$tmp" \
    WITNESS_REVIEWED_IMAGE="$ImageVersion" WITNESS_REVIEWED_COMMIT="$COMGU_REVIEWED_COMMIT" \
    /usr/bin/timeout -k 2s 45s /usr/bin/python3 -I -B "$tmp/witness.py" --approved-inrelease-witness-only
rc=$?
set -e
[[ "$rc" != 124 && "$rc" != 137 ]] || fail TIME_BUDGET
exit "$rc"
