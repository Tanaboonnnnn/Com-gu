"""Verification-only HTTPS fetch for one adopted public Cargo.lock. No extracts/builds."""
import argparse
import contextlib
import json
import os
from pathlib import Path
import re
import resource
import signal
import stat
import subprocess
import sys
import tempfile
import time
import tomllib
from dataclasses import dataclass

HOST = 'static.crates.io'
REGISTRY = 'registry+https://github.com/rust-lang/crates.io-index'
LOCK_SHA = '0df8eddb54dda88d6b2e5a63125df7c205309c970d70cd37ef1883d5a3fbfd76'
ROOT = ('comgu-tauri-shell-proof', '0.1.0')
MAX_LOCK = 1024**2
MAX_ARCHIVE = 64 * 1024**2
MAX_TOTAL = 640 * 1024**2
MAX_PACKAGES = 367
MAX_RECEIPT = 192 * 1024
CHUNK = 64 * 1024
JOB_SECONDS = 420.0
REQUEST_SECONDS = 20.0
SOCKET_SECONDS = 8.0
WATCHDOG_SECONDS = 425.0
NAME = re.compile(r'[A-Za-z0-9][A-Za-z0-9_-]{0,63}', re.ASCII)
VERSION = re.compile(r'[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?(?:\+[A-Za-z0-9.-]+)?', re.ASCII)
SHA = re.compile(r'[0-9a-f]{64}', re.ASCII)
NO_ENV = {'http_proxy', 'https_proxy', 'all_proxy', 'no_proxy', 'ftp_proxy', 'cargo_http_proxy',
          'cargo_http_cainfo', 'cargo_http_proxy_cainfo', 'sslkeylogfile', 'ssl_cert_file',
          'ssl_cert_dir', 'curl_ca_bundle', 'requests_ca_bundle', 'netrc',
          'cargo_registry_token', 'cargo_registries_crates_io_token', 'ld_preload', 'ld_library_path', 'ld_audit'}

WORKER_REASONS = {'archive verification failed', 'official TLS, network, local resource or pinned input error'}
_PRIVATE_BOOTSTRAP = '''
import importlib.util
import sys
spec = importlib.util.spec_from_file_location('_fixed_origin_private', sys.argv[1])
module = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = module
spec.loader.exec_module(module)
raise SystemExit(module._private_worker(sys.argv[2], int(sys.argv[3])))
'''


class Failure(Exception):
    """Only fixed, non-sensitive messages may leave the worker."""


def need(ok, message):
    if not ok:
        raise Failure(message)


@dataclass(frozen=True, order=True)
class Crate:
    name: str
    version: str
    digest: str

    def path(self):
        need(bool(NAME.fullmatch(self.name) and len(self.version) <= 80 and VERSION.fullmatch(self.version)
                  and SHA.fullmatch(self.digest)), 'invalid public crate identity')
        return f'/crates/{self.name}/{self.name}-{self.version}.crate'


def digest(data):
    import hashlib
    return hashlib.sha256(data).hexdigest()


def read_lock(path):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), 'rb') as file:
        need(stat.S_ISREG(os.fstat(file.fileno()).st_mode), 'input lock must be a regular file')
        raw = file.read(MAX_LOCK + 1)
    need(len(raw) <= MAX_LOCK, 'adopted lock exceeds byte ceiling')
    return raw


def identities(raw, expected_sha=LOCK_SHA, expected_count=MAX_PACKAGES):
    need(len(raw) <= MAX_LOCK and digest(raw) == expected_sha,
         'adopted lock SHA-256 mismatch')
    lock = tomllib.loads(raw.decode('utf-8'))
    need(lock.get('version') == 4, 'unexpected Cargo lock format')
    pkgs, roots, used = [], [], set()
    for pkg in lock['package']:
        name, version = pkg['name'], pkg['version']
        if pkg.get('source') is None:
            roots.append((name, version))
            continue
        need(pkg['source'] == REGISTRY and (name, version) not in used, 'unexpected or duplicate registry source')
        package = Crate(name, version, pkg.get('checksum', ''))
        package.path()  # prevalidate the complete lock before any connection
        used.add((name, version))
        pkgs.append(package)
        need(len(pkgs) <= expected_count <= MAX_PACKAGES, 'locked crate count exceeds ceiling')
    need(roots == [ROOT] and len(pkgs) == expected_count, 'unexpected root or locked crate count')
    return sorted(pkgs)


def reject_environment(environment):
    need(not any(v and (k.lower() in NO_ENV or k.lower().startswith('openssl_')
                        or k.lower().endswith('_proxy') or '_proxy_' in k.lower())
                 for k, v in environment.items()),
         'proxy, registry credential or custom TLS settings present; direct approved runner required')


def isolated():
    return bool(sys.flags.isolated and sys.flags.dont_write_bytecode and sys.flags.no_site)


def left(deadline):
    remaining = deadline - time.monotonic()
    need(remaining > 0, 'worker or request deadline reached')
    return remaining


@contextlib.contextmanager
def official_get(crate, deadline):
    path = crate.path()
    reject_environment(os.environ)
    import http.client
    import ssl
    ctx = ssl.create_default_context(purpose=ssl.Purpose.SERVER_AUTH)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    need(ctx.check_hostname and ctx.verify_mode == ssl.CERT_REQUIRED, 'verified TLS context required')
    connection = http.client.HTTPSConnection(HOST, 443, timeout=min(SOCKET_SECONDS, left(deadline)), context=ctx)
    try:
        # http.client does not consume proxy env or automatically follow redirects.
        # Origin form and no application credentials. Never use set_tunnel.
        connection.request('GET', path, headers={'Accept-Encoding': 'identity', 'Connection': 'close'})
        with connection.getresponse() as response:
            yield response
    finally:
        connection.close()


def headers(response, byte_limit):
    need(response.status == 200, 'official archive endpoint returned non-200')
    for bad in ('Location', 'Content-Range', 'WWW-Authenticate', 'Proxy-Authenticate'):
        need(not response.headers.get_all(bad), 'unexpected redirect, range or authentication header')
    enc = response.headers.get_all('Content-Encoding') or []
    te = response.headers.get_all('Transfer-Encoding') or []
    length = response.headers.get_all('Content-Length') or []
    need(enc in ([], ['identity']) and te in ([], ['chunked']) and not (te and length),
         'unsupported or conflicting HTTP encoding')
    need(not length or (len(length) == 1 and re.fullmatch(r'[0-9]{1,19}', length[0])),
         'invalid or repeated HTTP length')
    declared = int(length[0]) if length else None
    need(declared is None or 0 < declared <= byte_limit, 'HTTP length exceeds stream or aggregate byte ceiling')
    return declared


def verify_all(packages, scratch, per_archive=MAX_ARCHIVE, total_limit=MAX_TOTAL, end=None):
    """One temporary archive at a time; no archive parser or transport override."""
    import hashlib
    need(0 < len(packages) <= MAX_PACKAGES and 0 < per_archive <= MAX_ARCHIVE
         and 0 < total_limit <= MAX_TOTAL, 'archive count or byte limits out of bounds')
    deadline = time.monotonic() + JOB_SECONDS if end is None else end
    rows, cumulative = [], 0
    for crate in packages:
        byte_limit = min(per_archive, total_limit - cumulative)
        need(byte_limit > 0, 'aggregate compressed byte ceiling reached')
        stream_end = min(time.monotonic() + REQUEST_SECONDS, deadline)
        left(stream_end)
        with official_get(crate, stream_end) as response:
            left(stream_end)
            declared = headers(response, byte_limit)
            hashed = hashlib.sha256()
            size = 0
            # OS-owned private parent, unlinked temp inode (or tempfile fallback).
            with tempfile.TemporaryFile(mode='w+b', dir=scratch) as archive:
                while True:
                    left(stream_end)
                    # One sentinel byte is inspected only in memory if the limit is met.
                    block = response.read1(min(CHUNK, byte_limit - size + 1))
                    left(stream_end)
                    if not block:
                        break
                    need(size + len(block) <= byte_limit, 'archive exceeds stream or aggregate byte ceiling')
                    archive.write(block)
                    hashed.update(block)
                    size += len(block)
                need(size > 0 and (declared is None or size == declared), 'archive is empty or HTTP length mismatch')
                need(hashed.hexdigest() == crate.digest, 'archive SHA-256 mismatch')
        cumulative += size
        rows.append({'name': crate.name, 'version': crate.version, 'sha256': crate.digest, 'bytes': size})
    return {'result': 'PASS', 'scope': 'official-lock-archive-verification-only', 'origin': 'https://' + HOST,
            'lock_sha256': LOCK_SHA, 'verified_count': len(rows), 'verified_archive_bytes': cumulative, 'packages': rows,
            'target_graph': 'NOT_RUN', 'archive_inspection': 'NOT_RUN', 'compile': 'NOT_RUN'}


def receipt(result):
    body = (json.dumps(result, sort_keys=True, separators=(',', ':')) + '\n').encode('ascii')
    need(len(body) <= MAX_RECEIPT, 'receipt exceeds safe output cap')
    return body


def _private_worker(path, supervisor_pid):
    try:
        reject_environment(os.environ)
        scratch = Path.cwd()
        info = scratch.stat()
        need(isolated() and os.getppid() == supervisor_pid and os.getsid(0) == os.getpid()
             and info.st_uid == os.getuid() and not info.st_mode & 0o077
             and Path(path) == scratch / 'Cargo.lock', 'worker requires owned private supervisor scratch')
        # Kernel-delivered worker timer also bounds the worker if the supervisor is lost.
        signal.signal(signal.SIGALRM, signal.SIG_DFL)
        signal.setitimer(signal.ITIMER_REAL, WATCHDOG_SECONDS)
        resource.setrlimit(resource.RLIMIT_AS, (384 * 1024**2,) * 2)
        resource.setrlimit(resource.RLIMIT_FSIZE, (MAX_ARCHIVE,) * 2)
        result = verify_all(identities(read_lock(path)), scratch)
    except Failure:
        result = {'result': 'FAIL', 'reason': 'archive verification failed'}
    except Exception:
        result = {'result': 'FAIL', 'reason': 'official TLS, network, local resource or pinned input error'}
    sys.stdout.buffer.write(receipt(result))
    return 0 if result['result'] == 'PASS' else 1


def _wait_process(argv, root, environment, output, wall):
    worker = subprocess.Popen(argv, cwd=root, env=environment, stdin=subprocess.DEVNULL,
                              stdout=output, stderr=subprocess.DEVNULL, start_new_session=True, close_fds=True)
    try:
        return worker.wait(timeout=wall)
    except BaseException:
        # start_new_session establishes this exact child-owned group before Popen returns.
        # Signal before reaping the PID; never target a caller-owned process group.
        with contextlib.suppress(ProcessLookupError):
            os.killpg(worker.pid, signal.SIGKILL)
        worker.wait()
        raise


def unique_fields(pairs):
    fields = dict(pairs)
    need(len(fields) == len(pairs), 'duplicate worker evidence field')
    return fields


def validate_receipt(body, code, expected):
    need(0 < len(body) <= MAX_RECEIPT and code in (0, 1), 'worker did not return bounded evidence')
    try:
        data = json.loads(body.decode('ascii'), object_pairs_hook=unique_fields)
    except (ValueError, RecursionError) as error:
        raise Failure('invalid or unrecognized worker evidence') from error
    need(isinstance(data, dict), 'invalid or unrecognized worker evidence')
    if code == 1:
        need(set(data) == {'result', 'reason'} and data['result'] == 'FAIL'
             and isinstance(data['reason'], str) and data['reason'] in WORKER_REASONS,
             'invalid or unrecognized worker failure')
        return data
    fields = {'result': 'PASS', 'scope': 'official-lock-archive-verification-only', 'origin': 'https://' + HOST,
              'lock_sha256': LOCK_SHA, 'target_graph': 'NOT_RUN', 'archive_inspection': 'NOT_RUN', 'compile': 'NOT_RUN'}
    need(set(data) == set(fields) | {'verified_count', 'verified_archive_bytes', 'packages'}
         and all(data[key] == value for key, value in fields.items())
         and type(data['verified_count']) is int and data['verified_count'] == len(expected)
         and isinstance(data['packages'], list) and len(data['packages']) == len(expected)
         and type(data['verified_archive_bytes']) is int, 'invalid or inconsistent worker evidence')
    total = 0
    for row, crate in zip(data['packages'], expected, strict=True):
        need(isinstance(row, dict) and set(row) == {'name', 'version', 'sha256', 'bytes'}
             and row['name'] == crate.name and row['version'] == crate.version and row['sha256'] == crate.digest
             and type(row['bytes']) is int and 0 < row['bytes'] <= MAX_ARCHIVE,
             'worker evidence differs from locked identities or bounds')
        total += row['bytes']
    need(0 < total == data['verified_archive_bytes'] <= MAX_TOTAL, 'inconsistent worker archive byte total')
    return data


def supervise(raw, scratch_parent, expected):
    need(len(raw) <= MAX_LOCK, 'adopted lock exceeds byte ceiling')
    with tempfile.TemporaryDirectory(prefix='comgu-crates-verification-', dir=scratch_parent.resolve()) as scratch:
        root = Path(scratch)
        lock = root / 'Cargo.lock'
        with lock.open('xb') as file:
            file.write(raw)
        environment = {'HOME': scratch, 'TMPDIR': scratch, 'LANG': 'C'}
        # There is no worker CLI. Only this fixed private isolated bootstrap is spawned.
        argv = [sys.executable, '-I', '-B', '-S', '-c', _PRIVATE_BOOTSTRAP,
                str(Path(__file__).resolve()), str(lock), str(os.getpid())]
        try:
            with (root / 'receipt.json').open('x+b') as output:
                code = _wait_process(argv, root, environment, output, WATCHDOG_SECONDS)
                output.seek(0)
                body = output.read(MAX_RECEIPT + 1)
            return validate_receipt(body, code, expected)
        except subprocess.TimeoutExpired as error:
            raise Failure('worker exceeded hard wall-clock deadline') from error


class PublicParser(argparse.ArgumentParser):
    def error(self, message):
        # argparse's default text repeats unknown argument values (potential secrets).
        raise Failure('unsupported request arguments')


@contextlib.contextmanager
def termination():
    def cancel(signum, frame):
        raise Failure('verification interrupted')

    previous = {signum: signal.signal(signum, cancel) for signum in (signal.SIGTERM, signal.SIGHUP)}
    try:
        yield
    finally:
        for signum, handler in previous.items():
            signal.signal(signum, handler)


def cli(args):
    parser = PublicParser(description=__doc__, allow_abbrev=False)
    parser.add_argument('--lock', type=Path, required=True)
    parser.add_argument('--scratch-parent', type=Path, required=True,
                        help='existing authorized disposable runner scratch')
    try:
        parsed = parser.parse_args(args)
        reject_environment(os.environ)
        need(isolated(), 'isolated Python invocation -I -B -S is required')
        need(parsed.scratch_parent.is_dir() and not parsed.scratch_parent.is_symlink(),
             'scratch parent must be an existing approved directory')
        raw = read_lock(parsed.lock)
        expected = identities(raw)
        with termination():
            result = supervise(raw, parsed.scratch_parent, expected)
    except Failure as error:
        result = {'result': 'FAIL', 'reason': str(error)}
    except KeyboardInterrupt:
        result = {'result': 'FAIL', 'reason': 'verification interrupted'}
    except Exception:
        result = {'result': 'FAIL', 'reason': 'pinned input or worker evidence error'}
    sys.stdout.buffer.write(receipt(result))
    return 0 if result['result'] == 'PASS' else 1


if __name__ == '__main__':
    raise SystemExit(cli(sys.argv[1:]))
