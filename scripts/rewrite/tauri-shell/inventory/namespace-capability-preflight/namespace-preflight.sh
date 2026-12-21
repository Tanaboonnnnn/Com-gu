#!/bin/bash
# Opt-in namespace diagnostic for an approved disposable Linux runner ONLY.
# No privileged fallback. Do not run on the user device or with a host root UID.
readonly EXPECTED='NAMESPACE_PREFLIGHT_OK_V1'

not_run() {
  printf '%s\n' "status=NOT_RUN reason=$1"
  return 2
}

report_probe() {
  if [[ "$1" != 0 || -z "$2" || "$2" != "$3" || "$4" != "$EXPECTED" ]]; then
    not_run boundary_not_proven
    return 2
  fi
  printf '%s\n' 'status=PASS scope=namespace_capability_probe cap_bytes=2147483648 private_tmpfs=true noexec_nosuid_nodev=true aggregate_enospc=true isolated_net_loopback_only=true ipv4_ipv6_no_external_routes=true inherited_sockets_absent=true same_mount_and_witness=true host_mount_identity_unchanged=true'
}

main() {
  if [[ $# != 1 || "$1" != --probe-disposable ]]; then
    not_run explicit_opt_in_required
    return 2
  fi
  if [[ "$EUID" == 0 ]]; then
    not_run nonroot_runner_required
    return 2
  fi
  local executable prior after user_ns mount_ns net_ns result code
  for executable in /usr/bin/env /usr/bin/readlink /usr/bin/stat /usr/bin/timeout /usr/bin/unshare /usr/bin/python3 /usr/sbin/ip; do
    if [[ ! -x "$executable" ]]; then
      not_run required_stock_tool_unavailable
      return 2
    fi
  done
  if [[ ! -d /mnt || -L /mnt ]]; then
    not_run disposable_mountpoint_unavailable
    return 2
  fi
  prior=$(/usr/bin/stat -Lc '%d:%i' -- /mnt 2>/dev/null) || { not_run boundary_not_proven; return 2; }
  user_ns=$(/usr/bin/readlink /proc/self/ns/user 2>/dev/null) || { not_run boundary_not_proven; return 2; }
  mount_ns=$(/usr/bin/readlink /proc/self/ns/mnt 2>/dev/null) || { not_run boundary_not_proven; return 2; }
  net_ns=$(/usr/bin/readlink /proc/self/ns/net 2>/dev/null) || { not_run boundary_not_proven; return 2; }
  # Using a condition deliberately: child exit and each invariant are explicit, never set -e.
  if result=$(/usr/bin/env -i PATH=/usr/bin:/bin:/usr/sbin LANG=C \
      /usr/bin/timeout --kill-after=2s 15s \
      /usr/bin/unshare --user --map-root-user --mount --propagation private --fork --kill-child=KILL -- \
      /usr/bin/python3 -I -B -S - "$EUID" "$user_ns" "$mount_ns" "$net_ns" 2>/dev/null <<'MOUNT_PROBE_PY'
import ctypes
import errno
import os
from pathlib import Path
import stat
import subprocess
import sys


def need(ok):
    if not ok:
        raise SystemExit(1)


def namespace(kind):
    return os.readlink('/proc/self/ns/' + kind)


def visible_mount(path):
    st = os.stat(path)
    dev = f'{os.major(st.st_dev)}:{os.minor(st.st_dev)}'
    candidates = []
    for line in Path('/proc/self/mountinfo').read_text().splitlines():
        before, after = line.split(' - ', 1)
        items = before.split()
        mountpoint = items[4]
        if items[2] == dev and (path == mountpoint or path.startswith(mountpoint.rstrip('/') + '/')):
            candidates.append((len(mountpoint), items, after.split()[0]))
    need(bool(candidates))
    candidates.sort(key=lambda entry: entry[0], reverse=True)
    need(len(candidates) == 1 or candidates[0][0] != candidates[1][0])
    return candidates[0][1:]


def is_private(row):
    # mountinfo optional tags are the propagation evidence. Reject other modes.
    return not any(tag.startswith(('shared:', 'master:', 'propagate_from:', 'unbindable')) for tag in row[6:])


# The syscall avoids mount helpers and any user mount bookkeeping on the host.
libc = ctypes.CDLL(None, use_errno=True)
libc.mount.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p, ctypes.c_ulong, ctypes.c_char_p]
libc.mount.restype = ctypes.c_int
MS_NOSUID, MS_NODEV, MS_NOEXEC = 2, 4, 8


def scratch_mount(path, cap, inodes):
    need(libc.mount(b'tmpfs', os.fsencode(path), b'tmpfs', MS_NOSUID | MS_NODEV | MS_NOEXEC,
                   f'size={cap},mode=0700,nr_inodes={inodes}'.encode('ascii')) == 0)
    row, kind = visible_mount(path)
    options = set(row[5].split(','))
    fs = os.statvfs(path)
    need(row[4] == path and kind == 'tmpfs' and is_private(row) and {'noexec','nosuid','nodev','rw'} <= options
         and stat.S_IMODE(os.stat(path).st_mode) == 0o700 and fs.f_frsize * fs.f_blocks == cap)


def bounded_write(path, size):
    slab = b'\0' * (64 * 1024)
    with open(path, 'xb', buffering=0) as f:
        while size:
            n = f.write(slab[:min(size, len(slab))])
            need(n is not None and n > 0)
            size -= n


def ident(path):
    s = os.stat(path)
    return f'{s.st_dev}:{s.st_ino}'


_, initial_uid, initial_user, initial_mnt, initial_net = sys.argv
need(initial_uid.isdecimal() and int(initial_uid) > 0 and os.geteuid() == 0)
need(namespace('user') != initial_user and namespace('mnt') != initial_mnt and namespace('net') == initial_net)
need(Path('/proc/self/uid_map').read_text().split() == ['0', initial_uid, '1'])
need(os.path.isdir('/mnt') and os.path.realpath('/mnt') == '/mnt' and is_private(visible_mount('/mnt')[0]))
scratch_mount('/mnt', 2 * 1024**3, 262144)
os.umask(0o077)
# Kernel-backed aggregate regression on only 1 MiB, not a 2 GiB fill.
os.mkdir('/mnt/overflow', 0o700)
scratch_mount('/mnt/overflow', 1024**2, 1024)
first, second = '/mnt/overflow/a', '/mnt/overflow/b'
bounded_write(first, 640 * 1024)
try:
    bounded_write(second, 640 * 1024)
except OSError as exc:
    need(exc.errno == errno.ENOSPC and os.stat(first).st_size == 640 * 1024
         and 0 < os.stat(second).st_size < 640 * 1024)
else:
    raise SystemExit(1)
with open('/mnt/.namespace-witness', 'xb') as witness:
    need(witness.write(b'comgu-local-witness-v1') == 22)

NET_PROBE_PY = r'''
import errno, json, os, stat, subprocess, sys


def need(ok):
    if not ok:
        raise SystemExit(1)


def key(path):
    st = os.stat(path)
    return f'{st.st_dev}:{st.st_ino}'


_, user_ns, mnt_ns, net_ns, mount_key, witness_key = sys.argv
need(os.readlink('/proc/self/ns/user') == user_ns and os.readlink('/proc/self/ns/mnt') == mnt_ns
     and os.readlink('/proc/self/ns/net') != net_ns)
need(key('/mnt') == mount_key and key('/mnt/.namespace-witness') == witness_key)
with open('/mnt/.namespace-witness', 'rb') as f:
    need(f.read(23) == b'comgu-local-witness-v1')
for fd_name in os.listdir('/proc/self/fd'):
    try:
        descriptor = os.fstat(int(fd_name))
    except OSError as exc:
        # os.listdir can enumerate its own now-closed directory fd.
        need(exc.errno == errno.EBADF)
    else:
        need(not stat.S_ISSOCK(descriptor.st_mode))


def ip(*args):
    result = subprocess.run(['/usr/sbin/ip', '-j', *args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, close_fds=True, timeout=3, check=True)
    need(len(result.stdout) < 8192)
    return json.loads(result.stdout)


links = ip('link', 'show')
need(len(links) == 1 and links[0].get('ifname') == 'lo' and links[0].get('link_type') == 'loopback')
for family in ('-4', '-6'):
    for route in ip(family, 'route', 'show', 'table', 'all'):
        need(route.get('dev') == 'lo' and route.get('dst') not in (None, 'default', '0.0.0.0/0', '::/0'))
print('NET_PROBE_OK_V1')
'''
result = subprocess.run(['/usr/bin/unshare', '--net', '--fork', '--kill-child=KILL', '--', '/usr/bin/python3',
                         '-I', '-B', '-S', '-c', NET_PROBE_PY, namespace('user'), namespace('mnt'), namespace('net'),
                         ident('/mnt'), ident('/mnt/.namespace-witness')], stdin=subprocess.DEVNULL,
                        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, close_fds=True, timeout=8, check=False)
need(result.returncode == 0 and result.stdout == b'NET_PROBE_OK_V1\n')
print('NAMESPACE_PREFLIGHT_OK_V1')
MOUNT_PROBE_PY
  ); then
    code=0
  else
    code=$?
  fi
  after=$(/usr/bin/stat -Lc '%d:%i' -- /mnt 2>/dev/null) || { not_run boundary_not_proven; return 2; }
  report_probe "$code" "$prior" "$after" "$result"
}

# Sourcing the draft for controlled receipt tests never launches the probe.
if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi
