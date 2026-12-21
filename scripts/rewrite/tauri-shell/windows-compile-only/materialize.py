"""Reconstruct the locked source fixture only. Linux stdlib, no tools or runtime."""
import base64
from contextlib import ExitStack
import hashlib
import os
import re
import stat
import sys

MANIFEST_SHA = '1e419402e9f42455b20633957c3adfa59b610cd4f473ae3501b3731575167ffd'
LOGO_SHA = 'f740010871186c47a43c8fa47ffec2044ed393851921c7eb5f6ad9ab6c6a5ec5'
ICO_SHA = 'f1197131639d6435dba0bdbcc26a0cf507faac30e1d155b63db8e410d72eb8b1'
OUTPUT = 'locked-windows-source'
SIZES = {'Cargo.lock': 93171, 'Cargo.toml': 485, 'assets/comgu-logo.jpg': 4666,
         'assets/index.html': 1305, 'assets/styles.css': 33324, 'build.rs': 40,
         'icons/icon.ico': 1150, 'src/launch_lock.rs': 206, 'src/main.rs': 677,
         'tauri.conf.json': 649}
TEXT = {'': {'SOURCE.SHA256', 'Cargo.lock', 'Cargo.toml', 'build.rs', 'tauri.conf.json', 'assets', 'src'},
        'assets': {'index.html', 'styles.css'}, 'src': {'launch_lock.rs', 'main.rs'}}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def require(ok):
    if not ok:
        raise ValueError('rejected')


def parts(path):
    elements = tuple(path.split('/')[1:])
    require(path.startswith('/') and 1 <= len(elements) <= 48 and len(path) <= 4096 and
            all(part not in {'', '.', '..'} and '\x00' not in part for part in elements))
    return elements


def contains(parent, child):
    return child[:len(parent)] == parent


def directory(parent, name):
    return os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=parent)


def observe(directory_fd, name):
    try:
        return os.stat(name, dir_fd=directory_fd, follow_symlinks=False)
    except FileNotFoundError:
        return None


def open_path(stack, elements, forbid_repo=False):
    fd = directory(None, '/')
    stack.callback(os.close, fd)
    for item in elements:
        fd = directory(fd, item)
        stack.callback(os.close, fd)
        if forbid_repo:
            require(observe(fd, '.git') is None)
    return fd


def same(left, right):
    return (left.st_dev, left.st_ino) == (right.st_dev, right.st_ino)


def read_regular(parent, name, size):
    before = observe(parent, name)
    require(before is not None and stat.S_ISREG(before.st_mode) and before.st_nlink == 1 and before.st_size == size)
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK, dir_fd=parent)
    with os.fdopen(fd, 'rb') as stream:
        after = os.fstat(stream.fileno())
        require(stat.S_ISREG(after.st_mode) and after.st_nlink == 1 and after.st_size == size and same(before, after))
        data = stream.read(size + 1)
    require(len(data) == size)
    return data


def exact_names(fd, expected):
    unseen = set(expected)
    with os.scandir(fd) as files:
        for entry in files:
            require(entry.name in unseen)
            unseen.remove(entry.name)
    require(not unseen)


def expected_hashes(ledger):
    require(digest(ledger) == MANIFEST_SHA)
    lines = ledger.decode('ascii').splitlines(keepends=True)
    require(len(lines) == len(SIZES))
    answer = {}
    for name, line in zip(sorted(SIZES), lines):
        match = re.fullmatch(r'([a-f0-9]{64})  \./([^\n]+)\n', line)
        require(match is not None and match[2] == name)
        answer[name] = match[1]
    return answer


def inode_private(fd, kind, mode):
    info = os.fstat(fd)
    require(kind(info.st_mode) and info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == mode)
    return info


def exclusive_file(parent, name, data):
    flags = os.O_WRONLY | os.O_NOFOLLOW | os.O_CREAT | os.O_EXCL | os.O_CLOEXEC
    with os.fdopen(os.open(name, flags, 0o600, dir_fd=parent), 'wb') as stream:
        inode_private(stream.fileno(), stat.S_ISREG, 0o600)
        require(stream.write(data) == len(data))


def reconstruct(src_path, checkout_path, parent_path):
    require(sys.platform == 'linux' and os.geteuid() != 0)
    src, checkout, parent = map(parts, (src_path, checkout_path, parent_path))
    require(not contains(src, checkout + ('artwork',)) and not contains(checkout + ('artwork',), src))
    require(all(not contains(path, parent) and not contains(parent, path) for path in (src, checkout)))
    with ExitStack() as hold:
        text_fd = open_path(hold, src)
        checkout_fd = open_path(hold, checkout)
        parent_fd = open_path(hold, parent, forbid_repo=True)
        parent_info = inode_private(parent_fd, stat.S_ISDIR, 0o700)
        require(not any(same(parent_info, os.fstat(fd)) for fd in (text_fd, checkout_fd)))
        repo_marker = observe(checkout_fd, '.git')
        require(repo_marker is not None and (stat.S_ISREG(repo_marker.st_mode) or stat.S_ISDIR(repo_marker.st_mode)))
        origin = {'': text_fd}
        exact_names(text_fd, TEXT[''])
        for name in ('assets', 'src'):
            origin[name] = directory(text_fd, name)
            hold.callback(os.close, origin[name])
            exact_names(origin[name], TEXT[name])
        ledger = read_regular(text_fd, 'SOURCE.SHA256', 831)
        hashes = expected_hashes(ledger)
        logo_root = directory(checkout_fd, 'artwork')
        hold.callback(os.close, logo_root)
        logo = read_regular(logo_root, 'comgu-logo.jpg', SIZES['assets/comgu-logo.jpg'])
        require(digest(logo) == LOGO_SHA)
        ico = base64.b64decode(ICO_BASE64, validate=True)
        require(len(ico) == SIZES['icons/icon.ico'] and base64.b64encode(ico) == ICO_BASE64 and digest(ico) == ICO_SHA)
        payload = {'assets/comgu-logo.jpg': logo, 'icons/icon.ico': ico}
        for name, size in SIZES.items():
            folder, _, leaf = name.rpartition('/')
            if name not in payload:
                payload[name] = read_regular(origin[folder], leaf, size)
            require(digest(payload[name]) == hashes[name])

        # The first output action is exclusive creation after all inputs are validated.
        os.mkdir(OUTPUT, 0o700, dir_fd=parent_fd)
        root = directory(parent_fd, OUTPUT)
        hold.callback(os.close, root)
        require(inode_private(root, stat.S_ISDIR, 0o700).st_dev == parent_info.st_dev)
        target = {'': root}
        for name in ('assets', 'icons', 'src'):
            os.mkdir(name, 0o700, dir_fd=root)
            target[name] = directory(root, name)
            hold.callback(os.close, target[name])
            require(inode_private(target[name], stat.S_ISDIR, 0o700).st_dev == parent_info.st_dev)
        for name, data in payload.items():
            folder, _, leaf = name.rpartition('/')
            exclusive_file(target[folder], leaf, data)
        for name,size in SIZES.items():
            folder, _, leaf = name.rpartition('/')
            require(digest(read_regular(target[folder], leaf, size)) == hashes[name])
        exclusive_file(root, 'SOURCE.SHA256', ledger)
        require(read_regular(root, 'SOURCE.SHA256', 831) == ledger)
        for name, fd in target.items():
            expected = {path.rpartition('/')[2] for path in SIZES if path.rpartition('/')[0] == name}
            exact_names(fd, expected if name else expected | {'SOURCE.SHA256', 'assets', 'icons', 'src'})


ICO_BASE64 = (
    b"AAABAAEAEBAAAAEAIABoBAAAFgAAACgAAAAQAAAAIAAAAAEAIAAAAAAAAAAAAAAAAAAAAAAAAAAA"
    b"AAAAAABLNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/"
    b"SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9L"
    b"NCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0"
    b"IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg"
    b"/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/"
    b"SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9L"
    b"NCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0"
    b"IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg"
    b"/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/"
    b"SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9L"
    b"NCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0"
    b"IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg"
    b"/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/"
    b"SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9L"
    b"NCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0"
    b"IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg"
    b"/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/"
    b"SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9LNCD/SzQg/0s0IP9L"
    b"NCD/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
    b"AAAAAAAAAAAAAA=="
)

if __name__ == '__main__':
    try:
        require(len(sys.argv) == 4)
        os.umask(0o077)
        reconstruct(*sys.argv[1:])
    except (Exception, KeyboardInterrupt):
        print('MATERIALIZE_SOURCE_NOT_VERIFIED', file=sys.stderr)
        raise SystemExit(3)
    print('MATERIALIZED_SOURCE_ONLY 10')
