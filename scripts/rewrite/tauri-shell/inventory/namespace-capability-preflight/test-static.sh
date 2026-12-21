#!/bin/bash
# Offline tests only. No invocation with --probe-disposable, no mounts or sockets.
set -u
cd -- "$(dirname -- "$0")" || exit 1
/bin/bash -n namespace-preflight.sh || exit 1
/usr/bin/python3 -I -B -S - <<'PY' || exit 1
import ast
from pathlib import Path
s=Path('namespace-preflight.sh').read_text()
outer=s.split("<<'MOUNT_PROBE_PY'\n",1)[1].split('\nMOUNT_PROBE_PY\n',1)[0]
module=ast.parse(outer)
inner=next(ast.literal_eval(n.value) for n in module.body if isinstance(n,ast.Assign) and isinstance(n.targets[0],ast.Name) and n.targets[0].id=='NET_PROBE_PY')
ast.parse(inner)
f=next(n for n in module.body if isinstance(n,ast.FunctionDef) and n.name=='is_private')
context={}
exec(compile(ast.Module(body=[f],type_ignores=[]),'<pure-propagation-guard>','exec'),context)
guard=context['is_private']
row='73 70 0:5 / /mnt rw,noexec,nosuid,nodev'.split()
assert guard(row)
for tag in ('shared:104','master:13','propagate_from:42','unbindable'):
    assert not guard(row+[tag])
assert len(b'comgu-local-witness-v1')==22
PY
# Bash functions only. Even a mocked success receipt below does not call main.
source ./namespace-preflight.sh || exit 1
expect_not_run() {
  local out rc
  if out=$(report_probe "$@"); then
    return 1
  else
    rc=$?
  fi
  [[ "$rc" == 2 && "$out" == 'status=NOT_RUN reason=boundary_not_proven' ]]
}
expect_not_run 1 'a' 'a' "$EXPECTED" || exit 1
expect_not_run 124 'a' 'a' "$EXPECTED" || exit 1
expect_not_run 0 'a' 'b' "$EXPECTED" || exit 1
expect_not_run 0 '' '' "$EXPECTED" || exit 1
expect_not_run 0 'a' 'a' '' || exit 1
expect_not_run 0 'a' 'a' $'NAMESPACE_PREFLIGHT_OK_V1\nsynthetic-private-output' || exit 1
out=$(report_probe 0 'fixture' 'fixture' "$EXPECTED") || exit 1
[[ "$out" == 'status=PASS scope=namespace_capability_probe cap_bytes=2147483648 '* && "$out" != *fixture* ]] || exit 1
out=$(/bin/bash --noprofile --norc ./namespace-preflight.sh --wrong-argument 2>&1)
rc=$?
[[ "$rc" == 2 && "$out" == 'status=NOT_RUN reason=explicit_opt_in_required' ]] || exit 1
printf '%s\n' 'STATIC_AND_OFFLINE_NEGATIVES_PASS actual_namespace=NOT_RUN actual_mount=NOT_RUN stock_runner_capability=NOT_RUN'
