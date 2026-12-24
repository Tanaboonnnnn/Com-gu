"""Inspect a private Noble build-ABI projection without materializing archive paths."""
from collections import deque
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import tarfile
import tempfile


class Refused(ValueError):
    """Fixed codes only; no archive-provided paths in diagnostics."""


_PAYLOAD_SET = "4ed14baade87e7378e4012d9665191214afe8652c3086b7de0b7d7f011d0740f"
_RAW_TAR_CAP = 384 * 1024 * 1024
_TOTAL_TAR_CAP = 3 * 1024 * 1024 * 1024
_MIN_FREE = 1024 * 1024 * 1024
_MAX_RAW_HEADERS = 200000
_MAX_PER_PACKAGE_HEADERS = 30000
_MAX_PROJECTED = 24000
_MAX_MEMBER_BYTES = 256 * 1024 * 1024
_MAX_TEXT_BYTES = 64 * 1024
_MAX_ALL_TEXT_BYTES = 8 * 1024 * 1024
_ATOM = re.compile(r"[!+#%&()=,@_~a-zA-Z0-9.\-]{1,160}")
_LEAF = re.compile(r"[a-z0-9][a-z0-9A-Z.+%~_-]{0,251}\.deb")
_LIB = re.compile(r"[^/]+\.(?:o|a|so(?:\.[a-zA-Z0-9_.+-]+)?)")
_SHA = re.compile(r"[0-9a-f]{64}")
_ARCH = "x86_64-linux-gnu"
_BASE_ALIASES = {"lib": "usr/lib", "lib64": "usr/lib64"}
_PC_ROOTS = ("usr/lib/pkgconfig", f"usr/lib/{_ARCH}/pkgconfig", "usr/share/pkgconfig")
_PARENT_ROOTS = ("usr", "usr/lib", "usr/share")
_DATA_TYPES = (tarfile.REGTYPE, tarfile.AREGTYPE)
_LINK_TYPES = (tarfile.LNKTYPE, tarfile.SYMTYPE)
_GNU_TYPES = (tarfile.GNUTYPE_LONGNAME, tarfile.GNUTYPE_LONGLINK)
_ZERO_BLOCK = bytes(512)
_RAW_DIR_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
_RAW_FILE_FLAGS = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC
_PKG_VARS = ("gtk+-3.0", "gdk-3.0", "glib-2.0", "cairo", "libsoup-3.0",
             "javascriptcoregtk-4.1", "webkit2gtk-4.1")
_NEEDED_ELF = ("libgtk-3.so", "libwebkit2gtk-4.1.so", "libjavascriptcoregtk-4.1.so",
               "libglib-2.0.so", "libcairo.so", "libsoup-3.0.so", "libgcc_s.so.1")
_STARTUP = ("Scrt1.o", "crti.o", "crtn.o")
_BOUND_SCRIPT = ("libc.so", "libm.so")
_GROUP_TOKEN = re.compile(r"OUTPUT_FORMAT|GROUP|INPUT|AS_NEEDED|[(),]|[A-Za-z0-9_./-]+")
_GROUP_WORDS = {"OUTPUT_FORMAT", "GROUP", "INPUT", "AS_NEEDED"}


def need(ok, code):
    if not ok:
        raise Refused(code)


def identity(st):
    return (st.st_dev, st.st_ino, st.st_mode, st.st_nlink, st.st_uid, st.st_size, st.st_mtime_ns, st.st_ctime_ns)


def candidate_location(name, aliases):
    root, sep, rest = name.partition("/")
    return aliases[root] + sep + rest if root in aliases else name


def projected(name):
    if name in _BASE_ALIASES:
        return True
    # Classification only. Keep the original archive name until assemble()
    # proves signed alias provenance and physical directories in both views.
    p = candidate_location(name, _BASE_ALIASES).split("/")
    direct, _, leaf = "/".join(p).rpartition("/")
    if "/".join(p) in _PARENT_ROOTS + _PC_ROOTS:
        return True
    if p[:2] == ["usr", "include"]:
        return True
    if direct in _PC_ROOTS and leaf.endswith(".pc"):
        return True
    if p[:2] == ["usr", "lib64"]:
        return len(p) == 2 or p == ["usr", "lib64", "ld-linux-x86-64.so.2"]
    if p[:3] != ["usr", "lib", _ARCH]:
        return False
    # Project direct target linker inputs and known multiarch header roots.
    # Deeper unrelated package subtrees are not a trusted build tree.
    if len(p) == 3:
        return True
    if p[3] in ("glib-2.0", "dbus-1.0", "gstreamer-1.0"):
        return len(p) == 4 or p[4] == "include"
    return len(p) == 4 and _LIB.fullmatch(leaf) is not None


def safe_part(word):
    return _ATOM.fullmatch(word) is not None and word not in (".", "..")


def member_name(raw, directory):
    if directory and raw in (".", "./"):
        return None
    need(bool(raw) and not raw.startswith("/"), "TAR_MEMBER_NAME")
    name = raw.removeprefix("./")
    if directory:
        name = name.removesuffix("/")
    need(name and not name.startswith(("/", "./")) and len(name) <= 512, "TAR_MEMBER_NAME")
    if not projected(name):
        return None
    parts = name.split("/")
    need(len(parts) <= 24 and all(map(safe_part, parts)), "PROJECTED_MEMBER_NAME")
    return name


def link_parts(raw):
    need(type(raw) is str and 0 < len(raw) <= 512, "LINK_TARGET_SHAPE")
    absolute = raw.startswith("/")
    parts = raw.removeprefix("/").split("/")
    need(len(parts) <= 24 and all(safe_part(p) or p in (".", "..") for p in parts),
         "LINK_TARGET_SHAPE")
    return absolute, parts


def hard_member(raw):
    name = raw.removeprefix("./")
    absolute, parts = link_parts(name)
    need(not absolute and all(map(safe_part, parts)), "HARDLINK_MEMBER_NAME")
    return name


def field(raw):
    value, sep, tail = raw.partition(b"\0")
    need(not sep or not any(tail), "TAR_HEADER_STRING")
    return value.decode("utf-8", "surrogateescape")


def header(raw, cap, used):
    # Credit every physical header read, including the end blocks, before
    # parsing any type or reading an extension/member body.
    need(used < cap, "TAR_HEADER_COUNT")
    item = raw.read(512)
    need(len(item) == 512, "TAR_HEADER_BLOCK")
    return item, used + 1


def data_tree_entries(raw, records, package, stop, retained, budget):
    # One pass over exactly one GNU tar stream. TarInfo decodes/checks only one
    # 512-byte header; no TarFile logical reader, extraction API, extension
    # recursion, offsets inferred from a second parser, PAX or sparse handling.
    need(stop >= 1024 and stop % 512 == 0, "TAR_STREAM_SIZE")
    cap = min(_MAX_PER_PACKAGE_HEADERS, budget)
    used = 0
    pending = {}
    raw.seek(0)
    while raw.tell() < stop:
        block, used = header(raw, cap, used)
        if block == _ZERO_BLOCK:
            need(not pending and raw.tell() + 512 <= stop, "TAR_TERMINATOR")
            second, used = header(raw, cap, used)
            need(second == _ZERO_BLOCK, "TAR_TERMINATOR")
            while raw.tell() < stop:
                count = min(65536, stop - raw.tell())
                need(raw.read(count) == bytes(count), "TAR_TRAILING_BYTES")
            need(not raw.read(1), "TAR_STREAM_SIZE")
            return used, retained
        need(block[257:265] == tarfile.GNU_MAGIC, "TAR_MAGIC")
        kind = block[156:157]
        need(kind in _DATA_TYPES + _LINK_TYPES + _GNU_TYPES + (tarfile.DIRTYPE,), "TAR_TYPE")
        try:
            item = tarfile.TarInfo.frombuf(block, "utf-8", "surrogateescape")
        except (ValueError, tarfile.HeaderError):
            raise Refused("TAR_HEADER_FORMAT") from None
        need(item.type == kind, "TAR_CANONICAL_TYPE")
        start = raw.tell()
        padded = ((item.size + 511) // 512) * 512
        need(0 <= item.size <= _MAX_MEMBER_BYTES and padded <= stop - start, "TAR_MEMBER_SIZE")
        name, link = field(block[:100]), field(block[157:257])
        if kind in _GNU_TYPES:
            need(name == "././@LongLink" and not link and kind not in pending and
                 101 < item.size <= 513, "TAR_NAME_EXTENSION")
            extension = raw.read(item.size)
            need(len(extension) == item.size and extension.endswith(b"\0") and
                 b"\0" not in extension[:-1], "TAR_NAME_EXTENSION")
            pending[kind] = extension[:-1].decode("utf-8", "surrogateescape")
        else:
            linked = kind in _LINK_TYPES
            directory = kind == tarfile.DIRTYPE
            need(kind in _DATA_TYPES or item.size == 0, "TAR_NONFILE_SIZE")
            need((linked and link) or (not linked and not link and
                 tarfile.GNUTYPE_LONGLINK not in pending), "TAR_MEMBER_LINK")
            name = pending.pop(tarfile.GNUTYPE_LONGNAME, name)
            link = pending.pop(tarfile.GNUTYPE_LONGLINK, link)
            name = member_name(name, directory)
            if name is not None:
                need(len(records) < _MAX_PROJECTED, "PROJECTED_COUNT")
                if directory:
                    records.append((name, "dir", "", 0, package, b""))
                elif linked:
                    if kind == tarfile.LNKTYPE:
                        link = hard_member(link)
                        tag = "hard"
                    else:
                        link_parts(link)
                        tag = "link"
                    records.append((name, tag, link, 0, package, b""))
                else:
                    exact_parent, _, leaf = candidate_location(name, _BASE_ALIASES).rpartition("/")
                    read_text = ((exact_parent == f"usr/lib/{_ARCH}" and leaf in _BOUND_SCRIPT) or
                                 (exact_parent in _PC_ROOTS and leaf.endswith(".pc")))
                    if read_text:
                        need(item.size <= _MAX_TEXT_BYTES and retained + item.size <= _MAX_ALL_TEXT_BYTES,
                             "PROJECTED_TEXT_CAP")
                        retained += item.size
                    digest = hashlib.sha256()
                    prefix = bytearray()
                    left = item.size
                    while left:
                        count = min(left, 1024 * 1024)
                        contents = raw.read(count)
                        need(len(contents) == count, "PROJECTED_MEMBER_DATA")
                        left -= count
                        digest.update(contents)
                        prefix.extend(contents if read_text else contents[:max(0, 64 - len(prefix))])
                    records.append((name, "file", digest.hexdigest(), item.size, package, bytes(prefix)))
        raw.seek(start + item.size)
        pad = padded - item.size
        need(raw.read(pad) == bytes(pad), "TAR_MEMBER_PADDING")
    raise Refused("TAR_TERMINATOR")


def inspect_set(archive, entries, protected, records, budget):
    dpkg = protected(Path("/usr/bin/dpkg-deb"))
    timeout = protected(Path("/usr/bin/timeout"))
    prlimit = protected(Path("/usr/bin/prlimit"))
    need(dpkg == Path("/usr/bin/dpkg-deb") and os.geteuid() != 0, "LAYOUT_STOCK_TOOL")
    free = os.statvfs(archive.parent)
    need(free.f_bavail * free.f_frsize >= _MIN_FREE, "LAYOUT_SCRATCH_SPACE")
    st = archive.lstat()
    owner = os.geteuid()
    need(stat.S_ISDIR(st.st_mode) and st.st_uid == owner and stat.S_IMODE(st.st_mode) == 0o700,
         "LAYOUT_ARCHIVE_ROOT")
    root_fd = os.open(archive, _RAW_DIR_FLAGS)
    total, headers, retained = budget
    clean_env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(archive.parent)}
    try:
        need(identity(os.fstat(root_fd)) == identity(st), "LAYOUT_ARCHIVE_ROOT_DRIFT")
        seen = set()
        for entry in entries:
            name = entry.cache_name
            need(_LEAF.fullmatch(name) is not None and name not in seen and
                 type(entry.size) is int and 0 < entry.size <= 128 * 1024 * 1024 and
                 _SHA.fullmatch(entry.sha256) is not None, "LAYOUT_ARCHIVE_ENTRY")
            seen.add(name)
            fd = os.open(name, _RAW_FILE_FLAGS, dir_fd=root_fd)
            with os.fdopen(fd, "rb") as source:
                current = os.fstat(source.fileno())
                need(stat.S_ISREG(current.st_mode) and current.st_uid == owner and current.st_nlink == 1 and
                     not current.st_mode & 0o022 and current.st_size == entry.size, "LAYOUT_ARCHIVE_PROFILE")
                digest = hashlib.sha256()
                size = 0
                while block := source.read(min(1024 * 1024, entry.size + 1 - size)):
                    size += len(block)
                    need(size <= entry.size, "LAYOUT_ARCHIVE_BYTES")
                    digest.update(block)
                need(size == entry.size and digest.hexdigest() == entry.sha256 and
                     identity(current) == identity(os.fstat(fd)), "LAYOUT_ARCHIVE_BYTES")
                source.seek(0)
                cap = min(_RAW_TAR_CAP, _TOTAL_TAR_CAP - total)
                need(cap >= 1024, "LAYOUT_ARCHIVE_TAR_TOTAL")
                with tempfile.TemporaryFile(dir=archive.parent) as raw:
                    result = subprocess.run(
                        [timeout, "--kill-after=2s", "20s", prlimit, f"--fsize={cap}:{cap}",
                         "--as=805306368:805306368", "--", dpkg, "--fsys-tarfile", "-"],
                        stdin=source, stdout=raw, stderr=subprocess.DEVNULL, env=clean_env, check=False)
                    size_out = raw.tell()
                    need(result.returncode == 0 and 1024 <= size_out <= cap, "DATA_TAR_TOOL_OR_CAP")
                    total += size_out
                    package_headers, retained = data_tree_entries(
                        raw, records, entry.choice.name, size_out, retained, _MAX_RAW_HEADERS - headers)
                    headers += package_headers
                need(identity(current) == identity(os.fstat(fd)) ==
                     identity(os.stat(name, dir_fd=root_fd, follow_symlinks=False)), "LAYOUT_ARCHIVE_DRIFT")
        need(identity(os.fstat(root_fd)) == identity(st) == identity(archive.lstat()), "LAYOUT_ARCHIVE_ROOT_DRIFT")
    finally:
        os.close(root_fd)
    return total, headers, retained


def assemble(records):
    aliases = {}
    physical = {}
    for name, kind, data, size, package, prefix in records:
        raw = (package, name)
        need(raw not in physical, "PROJECTED_ARCHIVE_DUPLICATE")
        physical[raw] = (kind, data, size, package, prefix)
        if name in _BASE_ALIASES:
            # A legacy package's bare root directory is only an archive
            # declaration for its own descendants; it cannot replace an alias.
            if kind == "dir" and package != "base-files":
                continue
            need(kind == "link" and package == "base-files" and data == _BASE_ALIASES[name] and
                 name not in aliases, "USR_MERGE_ALIAS")
            aliases[name] = data
    need(aliases == _BASE_ALIASES, "USR_MERGE_ALIAS_MISSING")
    entries = {}
    adapted = [0, 0]
    for (package, name), (kind, target, size, _, prefix) in physical.items():
        if name in aliases:
            continue
        root = name.split("/", 1)[0]
        if root in aliases:
            origin = name.rsplit("/", 1)[0]
            direct_parent = physical.get((package, origin))
            need(direct_parent is not None and direct_parent[0] == "dir", "USR_MERGE_ARCHIVE_PARENT")
            # Every original intermediate directory is itself checked by
            # this loop, terminating at that package's bare root marker.
            adapted[0 if root == "lib" else 1] += 1
        resolved = candidate_location(name, aliases)
        if kind == "hard":
            original = hard_member(target)
            regular = physical.get((package, original))
            need(original == target and regular is not None and regular[0] == "file",
                 "PROJECTED_HARDLINK_OWNER")
            target = candidate_location(original, aliases)
        prior = entries.get(resolved)
        if prior is not None:
            need(kind == prior[0] == "dir", "PROJECTED_COLLISION")
        else:
            entries[resolved] = (kind, target, size, package, prefix)
    for target in aliases.values():
        need(target in entries and entries[target][0] == "dir", "USR_MERGE_TARGET")
    for path, node in entries.items():
        parent, sep, _ = path.rpartition("/")
        if sep:
            need(parent in entries and entries[parent][0] == "dir", "PROJECTED_PARENT")
        if node[0] == "hard":
            target = entries.get(node[1])
            need(target is not None and target[0] == "file" and target[3] == node[3],
                 "PROJECTED_HARDLINK_OWNER")

    def referent(path, missing="PROJECTED_LINK_TARGET_ABSENT"):
        _, parts = link_parts(path)
        rest = deque(parts)
        current = []
        links = 0
        result = None
        while rest:
            word = rest.popleft()
            if word in (".", ".."):
                if word == "..":
                    need(bool(current), "LINK_TARGET_ESCAPE")
                    current.pop()
                node = entries["/".join(current)] if current else None
                result = ("/".join(current), node)
                continue
            key = "/".join([*current, word])
            if key in aliases or (key in entries and entries[key][0] == "link"):
                links += 1
                need(links <= 32, "PROJECTED_LINK_CHAIN")
                absolute, target = link_parts(aliases[key] if key in aliases else entries[key][1])
                if absolute:
                    current.clear()
                rest.extendleft(reversed(target))
                continue
            need(key in entries, missing)
            node = entries[key]
            if rest:
                need(node[0] == "dir", "PROJECTED_LINK_PARENT")
            if node[0] == "hard":
                key = node[1]
                node = entries[key]
            else:
                current.append(word)
            result = (key, node)
        need(result is not None and result[1] is not None, "LINK_TARGET_ROOT")
        return result

    for path, row in entries.items():
        if row[0] in ("link", "hard"):
            referent(path)
    return aliases, entries, referent, tuple(adapted)


def amd64(prefix, kinds=(1, 3)):
    # Complete fixed ELF64 header only: not section, symbol, runtime or link proof.
    return (len(prefix) >= 64 and prefix[:7] == b"\x7fELF\x02\x01\x01" and
            int.from_bytes(prefix[18:20], "little") == 62 and
            int.from_bytes(prefix[16:18], "little") in kinds and
            prefix[20:24] == b"\x01\x00\x00\x00" and prefix[52:54] == b"\x40\x00")


def pkg_config(entries, follow, name):
    candidates = [root + "/" + name + ".pc" for root in _PC_ROOTS]
    found = [path for path in candidates if path in entries]
    need(len(found) == 1, "EXPECTED_PKG_CONFIG_PATH")
    _, node = follow(found[0])
    need(node[0] == "file" and 0 < node[2] <= _MAX_TEXT_BYTES and
         node[2] == len(node[4]) and re.fullmatch(rb"[\t\r\n -~]+", node[4]) is not None,
         "EXPECTED_PKG_CONFIG_DATA")
    versions = re.findall(rb"^[ \t]*Version[ \t]*:([^\r\n]*)\r?$", node[4], re.MULTILINE)
    need(len(versions) == 1 and bool(versions[0].strip()), "EXPECTED_PKG_CONFIG_VERSION")


def inspect_group_script(content, follow):
    # This verifier handles the contained glibc GROUP/INPUT/AS_NEEDED forms,
    # not arbitrary linker scripts. It never passes archive bytes to a linker.
    need(0 < len(content) <= _MAX_TEXT_BYTES and b"\0" not in content, "LINK_SCRIPT_TEXT")
    try:
        text = content.decode("ascii")
    except UnicodeError:
        raise Refused("LINK_SCRIPT_TEXT") from None
    parts = []
    start = 0
    while (begin := text.find("/*", start)) >= 0:
        end = text.find("*/", begin + 2)
        need(end >= 0, "LINK_SCRIPT_TEXT")
        parts.append(text[start:begin])
        start = end + 2
    parts.append(text[start:])
    body = " ".join(parts)
    tokens = []
    last = 0
    for match in _GROUP_TOKEN.finditer(body):
        need(not body[last:match.start()].strip() and len(tokens) < 128, "LINK_SCRIPT_TOKENS")
        tokens.append(match[0])
        last = match.end()
    need(not body[last:].strip() and bool(tokens), "LINK_SCRIPT_TOKENS")
    i = 0
    found = 0

    def pop():
        nonlocal i
        need(i < len(tokens), "LINK_SCRIPT_STRUCTURE")
        token = tokens[i]
        i += 1
        return token

    while i < len(tokens):
        command = pop()
        need(command in _GROUP_WORDS - {"AS_NEEDED"} and pop() == "(", "LINK_SCRIPT_DIRECTIVE")
        if command == "OUTPUT_FORMAT":
            need(pop() == "elf64-x86-64", "LINK_SCRIPT_ARCH")
            delimiter = pop()
            if delimiter == ",":
                need(pop() == "elf64-x86-64" and pop() == "," and pop() == "elf64-x86-64",
                     "LINK_SCRIPT_ARCH")
                delimiter = pop()
            need(delimiter == ")", "LINK_SCRIPT_STRUCTURE")
            continue
        nested = False
        files = 0
        while True:
            word = pop()
            if word == ")":
                if nested:
                    nested = False
                    continue
                break
            if word == "AS_NEEDED":
                need(not nested and pop() == "(", "LINK_SCRIPT_STRUCTURE")
                nested = True
                continue
            need(word.startswith(("/lib/", "/lib64/", "/usr/lib/")) and
                 all(part not in ("", ".", "..") for part in word[1:].split("/")), "LINK_SCRIPT_MEMBER")
            _, member = follow(word[1:], "LINK_SCRIPT_MEMBER_ABSENT")
            need(member[0] == "file" and (amd64(member[4]) or member[4].startswith(b"!<arch>\n")),
                 "LINK_SCRIPT_MEMBER_TYPE")
            files += 1
        need(files > 0, "LINK_SCRIPT_MEMBER")
        found += files
    need(found > 0, "LINK_SCRIPT_MEMBER")


def audit_layout(root, admitted, verified, protected, extra):
    need(verified == (425, 180552624, _PAYLOAD_SET) and len(admitted.archives) == 425, "LAYOUT_PAYLOAD_RECEIPT")
    primary_owner = sum(a.choice.name == "base-files" for a in admitted.archives)
    need((primary_owner, extra is not None) in ((0, True), (1, False)), "LAYOUT_ROOT_WITNESS_ORIGIN")
    records = []
    try:
        budget = inspect_set(root / "archives", admitted.archives, protected, records, (0, 0, 0))
        if extra is not None:
            need(extra.choice.name == "base-files", "LAYOUT_ROOT_WITNESS_OWNER")
            budget = inspect_set(root / "alias-witness", (extra,), protected, records, budget)
        raw_bytes, headers, _ = budget
    except (tarfile.TarError, OSError, UnicodeError, ValueError) as error:
        if isinstance(error, Refused):
            raise
        raise Refused("LAYOUT_STOCK_DATA_READ") from None
    print(f"NOBLE_BASE_DATA_TARS_READ primary_packages=425 supplemental_root_packages={int(extra is not None)} "
          f"raw_tar_bytes={raw_bytes} header_blocks={headers} projected_members={len(records)} "
          "materialize=NOT_RUN link=NOT_RUN", flush=True)
    # Counts describe raw signed layout only, with no package names or member
    # paths. The graph can still refuse before any readiness result.
    roots = tuple(sum(path.startswith(root + "/") for path, *_ in records) for root in _BASE_ALIASES)
    bindings = set(name for name, kind, data, _, package, _ in records
                   if kind == "link" and package == "base-files" and _BASE_ALIASES.get(name) == data)
    print(f"NOBLE_BASE_ALIAS_INPUT lib_members={roots[0]} lib64_members={roots[1]} "
          f"lib_exact_binding={int('lib' in bindings)} lib64_exact_binding={int('lib64' in bindings)}",
          flush=True)
    aliases, entries, follow, adapted = assemble(records)
    print(f"NOBLE_BASE_ALIAS_MAPPED lib_members={adapted[0]} lib64_members={adapted[1]} "
          "materialize=NOT_RUN link=NOT_RUN", flush=True)
    lib = f"usr/lib/{_ARCH}/"
    for name in _NEEDED_ELF + ("libc.so.6",):
        _, file = follow(lib + name, "EXPECTED_NATIVE_ELF_ABSENT")
        need(file[0] == "file" and amd64(file[4], (3,)), "EXPECTED_NATIVE_ELF")
    for name in _STARTUP:
        _, file = follow(lib + name, "EXPECTED_NATIVE_CRT_ABSENT")
        need(file[0] == "file" and amd64(file[4], (1,)), "EXPECTED_NATIVE_CRT")
    _, nonshared = follow(lib + "libc_nonshared.a", "EXPECTED_NATIVE_CRT_ABSENT")
    need(nonshared[0] == "file" and nonshared[4].startswith(b"!<arch>\n"), "EXPECTED_NATIVE_CRT")
    _, loader = follow("lib64/ld-linux-x86-64.so.2", "EXPECTED_NATIVE_INTERPRETER_ABSENT")
    need(loader[0] == "file" and amd64(loader[4], (3,)), "EXPECTED_NATIVE_INTERPRETER")
    for library in _BOUND_SCRIPT:
        _, item = follow(lib + library, "EXPECTED_LINK_SCRIPT_ABSENT")
        need(item[0] == "file", "EXPECTED_LINK_SCRIPT")
        if not amd64(item[4], (3,)):
            inspect_group_script(item[4], follow)
    for name in _PKG_VARS:
        pkg_config(entries, follow, name)
    stable = [[path, *row[:4]] for path, row in sorted(entries.items())]
    digest = hashlib.sha256()
    for row in (["aliases", sorted(aliases.items())], ["canonical", stable]):
        digest.update(json.dumps(row, separators=(",", ":")).encode("ascii") + b"\n")
    for raw, kind, data, size, package, _ in sorted(records, key=lambda row: (row[4], row[0])):
        mapped = candidate_location(raw, aliases) if raw not in aliases else None
        origin = ["archive", package, raw, kind, data, size, mapped]
        digest.update(json.dumps(origin, separators=(",", ":")).encode("ascii") + b"\n")
    return raw_bytes, headers, len(stable), digest.hexdigest()
