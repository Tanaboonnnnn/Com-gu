"""Qualification only: solve a private Noble base archive plan without fetching payloads."""
import hashlib
import importlib.machinery
import importlib.util
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys


class Refused(Exception):
    pass


MODULE = Path("/usr/lib/python3/dist-packages/apt_pkg.cpython-312-x86_64-linux-gnu.so")
MODULE_SHA = "47ff56f60f35dd926a52324c2bfecd2d85dca4cebbe2f7c0260996bd7811a25a"
LIBAPT = Path("/usr/lib/x86_64-linux-gnu/libapt-pkg.so.6.0")
MANIFEST_SHA = "eee29dfbc175d74a888884239ce7766f19e264fbfc236ce0173089957fc9ed51"
ACQUISITION_SHA = "cc341f80eee192d3df5943470ffa69de807c1e731453c1b78bf1f786d86aaf8d"
LAYOUT_SHA = "c4374b5b210d5c8c0c427a327b2250fe13c471220f77e05c0ebe4430c79ab0fd"
SEEDS = ("libwebkit2gtk-4.1-dev", "libjavascriptcoregtk-4.1-dev", "libgtk-3-dev",
         "libcairo2-dev", "libglib2.0-dev", "libsoup-3.0-dev")
HOOK = re.compile(r"(?:Pre-Invoke|Post-Invoke|Pre-Install-Pkgs|Solver::|Planner::|AptCli::Hooks\b)", re.I)
HASH = re.compile(r"[0-9a-f]{64}")
SOURCE = re.compile(r"[a-z0-9][a-z0-9.+-]{1,63}")
SIZE = re.compile(r"[1-9][0-9]{0,8}")
INRELEASE = "archive.ubuntu.com_ubuntu_dists_noble_InRelease"
# Ubuntu Noble base SHA256 manifest; admit this raw Universe file only, not a wider index allowance.
NOBLE_BASE_INRELEASE_SHA = "cdb2f31d809f589719a53c6ad15f255b27569c4059542ada282aaa21b8e164b0"
UNIVERSE_RAW = "archive.ubuntu.com_ubuntu_dists_noble_universe_binary-amd64_Packages"
UNIVERSE_RAW_BYTES = 73379142
UNIVERSE_RAW_SHA = "687ffc969e7700137677b9cfe2f614ee2d638052a91a7c9bf31f3f6a3040a99a"
INDEX = re.compile(r"archive\.ubuntu\.com_ubuntu_dists_noble_(main|universe)_binary-amd64_Packages(?:\.lz4|\.xz|\.gz|\.zst)?")


def need(ok, reason):
    if not ok:
        raise Refused(reason)


def stamp(path, cap, capture=False, *, exact_size=None):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK), "rb") as file:
        st = os.fstat(file.fileno())
        need(stat.S_ISREG(st.st_mode) and 0 <= st.st_size <= cap, "FROZEN_FILE_SHAPE")
        need(exact_size is None or st.st_size == exact_size, "FROZEN_UNIVERSE_RAW_LENGTH")
        digest = hashlib.sha256()
        contents = bytearray()
        total = 0
        while chunk := file.read(min(1024 * 1024, cap + 1 - total)):
            total += len(chunk)
            need(total <= cap, "FROZEN_FILE_CAP")
            digest.update(chunk)
            if capture:
                contents.extend(chunk)
        after = os.fstat(file.fileno())
    def identity(value):
        return [value.st_dev, value.st_ino, value.st_mode, value.st_size,
                value.st_uid, value.st_mtime_ns, value.st_ctime_ns]
    need(total == st.st_size and identity(st) == identity(after) == identity(path.lstat()), "FROZEN_FILE_DRIFT")
    return [digest.hexdigest(), identity(st)], bytes(contents)


def children(directory, limit):
    st = directory.lstat()
    need(stat.S_ISDIR(st.st_mode) and st.st_uid == os.geteuid() and
         not st.st_mode & 0o022, "PRIVATE_DIR_SHAPE")
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        here = os.fstat(fd)
        need((here.st_dev, here.st_ino, here.st_mode, here.st_uid) ==
             (st.st_dev, st.st_ino, st.st_mode, st.st_uid), "PRIVATE_DIR_DRIFT")
        result = {}
        with os.scandir(fd) as entries:
            for number, item in enumerate(entries, 1):
                need(number <= limit, "PRIVATE_DIR_CAP")
                result[item.name] = item.stat(follow_symlinks=False)
        return result
    finally:
        os.close(fd)


def clean_bookkeeping(directory, names, expected_aux=False):
    need(set(names) <= ({"lock", "partial", "auxfiles"} if expected_aux else {"lock", "partial"}),
         "PRIVATE_BOOKKEEPING_SET")
    for name, st in names.items():
        mode = stat.S_IMODE(st.st_mode)
        need(st.st_uid == os.geteuid(), "PRIVATE_BOOKKEEPING_OWNER")
        if name == "lock":
            need(stat.S_ISREG(st.st_mode) and st.st_nlink == 1 and st.st_size == 0 and
                 mode in (0o600, 0o640), "PRIVATE_BOOKKEEPING_LOCK")
        else:
            need(stat.S_ISDIR(st.st_mode) and mode == (0o755 if name == "auxfiles" else 0o700) and
                 not children(directory / name, 0), "PRIVATE_BOOKKEEPING_DIR")


def overlay_identity(root):
    # This leaf controls all five APT overlay namespaces. No overlay entries are admitted.
    def root_id(st):
        return [st.st_dev, st.st_ino, st.st_mode, st.st_uid, st.st_gid]

    def leaf_id(st):
        return root_id(st) + [st.st_nlink, st.st_mtime_ns, st.st_ctime_ns]

    def owned(st):
        return stat.S_ISDIR(st.st_mode) and stat.S_IMODE(st.st_mode) == 0o700 and st.st_uid == os.geteuid()

    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
    top = root.lstat()
    need(owned(top), "APT_OVERLAY_ROOT")
    parent = os.open(root, flags)
    try:
        need(root_id(top) == root_id(os.fstat(parent)), "APT_OVERLAY_ROOT")
        leaf = os.stat("empty", dir_fd=parent, follow_symlinks=False)
        need(owned(leaf), "APT_OVERLAY_SHAPE")
        child = os.open("empty", flags, dir_fd=parent)
        try:
            need(leaf_id(leaf) == leaf_id(os.fstat(child)), "APT_OVERLAY_DRIFT")
            with os.scandir(child) as entries:
                need(next(entries, None) is None, "APT_OVERLAY_NOT_EMPTY")
            need(leaf_id(leaf) == leaf_id(os.fstat(child)) ==
                 leaf_id(os.stat("empty", dir_fd=parent, follow_symlinks=False)) and
                 root_id(top) == root_id(os.fstat(parent)) == root_id(root.lstat()), "APT_OVERLAY_DRIFT")
        finally:
            os.close(child)
    finally:
        os.close(parent)
    return [root_id(top), leaf_id(leaf)]


def freeze(root):
    overlay = overlay_identity(root)
    fixed = ("apt.conf", "official.sources", "archive-2018.asc", "empty.conf", "status", "extended_states")
    names = children(root / "lists", 6)
    book = {key: value for key, value in names.items() if key in ("partial", "auxfiles", "lock")}
    need(set(book) == {"partial", "auxfiles", "lock"}, "PRIVATE_LIST_BOOKKEEPING")
    clean_bookkeeping(root / "lists", book, True)
    lists = sorted(names.keys() - book.keys())
    need(len(lists) == 3 and INRELEASE in lists, "BASE_METADATA_SET")
    indices = {}
    for name in lists:
        if name == INRELEASE:
            continue
        match = INDEX.fullmatch(name)
        need(match is not None and match[1] not in indices, "BASE_METADATA_INDEX")
        indices[match[1]] = name
    need(set(indices) == {"main", "universe"}, "BASE_METADATA_COMPONENTS")
    signed = {INRELEASE: stamp(root / "lists" / INRELEASE, 64 * 1024 * 1024)[0]}
    for name in indices.values():
        path = root / "lists" / name
        if name == UNIVERSE_RAW:
            need(signed[INRELEASE][0] == NOBLE_BASE_INRELEASE_SHA, "FROZEN_UNIVERSE_RAW_RELEASE")
            item, _ = stamp(path, UNIVERSE_RAW_BYTES, exact_size=UNIVERSE_RAW_BYTES)
            need(item[0] == UNIVERSE_RAW_SHA, "FROZEN_UNIVERSE_RAW_DIGEST")
        else:
            item, _ = stamp(path, 64 * 1024 * 1024)
        signed[name] = item
    settings = {name: stamp(root / name, 8192)[0] for name in fixed}
    need(settings["status"][1][3] == 0 and settings["extended_states"][1][3] == 0,
         "PRIVATE_DPKG_BASELINE")
    need(overlay_identity(root) == overlay, "APT_OVERLAY_DRIFT")
    return {"schema": "comgu-noble-base-private-closure-v1", "overlay": overlay,
            "lists": signed, "settings": settings, "indices": indices}


def protected(path):
    real = path.resolve(strict=True)
    need(path.lstat().st_uid == 0 and all(item.lstat().st_uid == 0 and
         not item.lstat().st_mode & 0o022 for item in (*path.parents, real, *real.parents))
         and stat.S_ISREG(real.lstat().st_mode), "STOCK_PATH")
    return real


def load_binding(root):
    preload = Path("/etc/ld.so.preload")
    need(not preload.exists() and not preload.is_symlink() and "apt_pkg" not in sys.modules,
         "STOCK_LOADER_PRELOAD")
    loader_cache = Path("/etc/ld.so.cache")
    if loader_cache.exists() or loader_cache.is_symlink():
        need(protected(loader_cache) == loader_cache, "STOCK_LOADER_CACHE")
    module = protected(MODULE)
    lib = protected(LIBAPT)
    before, _ = stamp(module, 8 * 1024 * 1024)
    need(module == MODULE and lib.parent == LIBAPT.parent and before[0] == MODULE_SHA,
         "STOCK_BINDING_DIGEST")
    env = {"APT_CONFIG": str(root / "apt.conf"), "HOME": str(root),
           "PATH": "/usr/bin:/bin", "LC_ALL": "C"}
    os.environ.update(env)
    spec = importlib.util.spec_from_file_location("apt_pkg", module)
    need(spec is not None and type(spec.loader) is importlib.machinery.ExtensionFileLoader and
         spec.origin == str(module), "STOCK_BINDING_LOADER")
    api = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(api)
    with open("/proc/self/maps", "rb") as maps:
        observed = maps.read(512 * 1024 + 1)
    need(len(observed) <= 512 * 1024, "BINDING_LOADER_MAP_BOUND")
    mapped = {row.split(None, 5)[5] for row in observed.splitlines() if len(row.split(None, 5)) == 6}
    need(os.fsencode(module) in mapped and {p for p in mapped if b"/libapt-pkg.so." in p} == {os.fsencode(lib)} and
         stamp(module, 8 * 1024 * 1024)[0] == before, "BINDING_LOADED_PATH")
    api.init_config()
    need(all(HOOK.search(key) is None for key in api.config.keys()), "APT_UNREVIEWED_HOOKS")
    overlay_keys = ("parts", "sourceparts", "preferencesparts", "trustedparts", "netrcparts")
    need(all(api.config.find_dir("Dir::Etc::" + key).rstrip("/") == str(root / "empty")
             for key in overlay_keys), "BINDING_FROZEN_OVERLAYS")
    need(api.config.find_file("Dir::Etc::sourcelist") == str(root / "official.sources") and
         api.config.find_file("Dir::State::status") == str(root / "status") and
         api.config.find_dir("Dir::State::lists").rstrip("/") == str(root / "lists") and
         api.config.find_dir("Dir::Cache::archives").rstrip("/") == str(root / "archives") and
         api.config.find("APT::Architecture") == "amd64" and
         not api.config.find_b("APT::Install-Recommends", True) and
         not api.config.find_b("APT::Install-Suggests", True), "BINDING_FROZEN_CONFIG")
    api.init_system()
    return api, env


def load_reviewed_helper(name, digest):
    # Separate reviewed source extent from external Apt/archive bounds. The
    # pinned acquisition helper is exactly 16,559 bytes; the old generic
    # 16 KiB cap refused those verified source bytes before acquisition.
    caps = {"sysroot_manifest": 16 * 1024, "sysroot_acquisition": 16559,
            "sysroot_layout": 24 * 1024}
    need(name in caps, "REVIEWED_HELPER_NAME")
    path = Path(__file__).parent / (name + ".py")
    cap = caps[name]
    receipt, source = stamp(path, cap, True)
    need(receipt[0] == digest, "REVIEWED_HELPER_BYTES")
    # Source is the exact independently reviewed checked-out helper, not Apt input.
    from types import ModuleType
    module = ModuleType(name)
    sys.modules[name] = module
    exec(compile(source, str(path), "exec"), module.__dict__)
    return module


def field_values(raw):
    required = {"package", "version", "architecture", "filename", "size", "sha256"}
    need(type(raw) is str and 0 < len(raw) <= 64 * 1024, "APT_RECORD_BOUND")
    result = {}
    for row in raw.splitlines():
        name, separator, value = row.partition(":")
        key = name.lower()
        if separator and key in required | {"source"}:
            need(key not in result and value.startswith(" "), "APT_RECORD_FIELD_SHAPE")
            result[key] = value[1:]
    need(required <= result.keys(), "APT_RECORD_FIELDS")
    return result


def base_files_witness(cache, sources, records, root, receipt, manifest):
    package = cache["base-files"]
    need(package.name == "base-files" and package.current_ver is None, "ROOT_WITNESS_PACKAGE")
    matching = [v for v in package.version_list if v.arch == "amd64" and v.ver_str == "13ubuntu10"]
    need(len(matching) == 1 and matching[0].parent_pkg.name == "base-files", "ROOT_WITNESS_VERSION")
    locations = matching[0].file_list
    need(len(locations) == 1, "ROOT_WITNESS_INDEX_COUNT")
    source_file, _ = locations[0]
    expected = str(root / "lists" / receipt["indices"]["main"])
    need((source_file.filename, source_file.archive, source_file.component, source_file.origin, source_file.site) ==
         (expected, "noble", "main", "Ubuntu", "archive.ubuntu.com"), "ROOT_WITNESS_INDEX")
    index = sources.find_index(source_file)
    need(index is not None and index.is_trusted and records.lookup(locations[0]), "ROOT_WITNESS_TRUST")
    fields = field_values(records.record)
    cache_name = "base-files_13ubuntu10_amd64.deb"
    filename = "pool/main/b/base-files/" + cache_name
    uri = "https://archive.ubuntu.com/ubuntu/" + filename
    need((fields["package"], fields["version"], fields["architecture"], fields["filename"]) ==
         ("base-files", "13ubuntu10", "amd64", filename) and
         fields.get("source", "base-files") in ("base-files", "base-files (13ubuntu10)") and
         records.source_pkg in ("", "base-files") and index.archive_uri(filename) == uri and
         SIZE.fullmatch(fields["size"]) is not None and HASH.fullmatch(fields["sha256"]) is not None,
         "ROOT_WITNESS_SIGNED_FIELDS")
    size = int(fields["size"])
    need(0 < size <= 128 * 1024, "ROOT_WITNESS_SIZE")
    return manifest.Archive(manifest.Choice("base-files", "13ubuntu10", "amd64", "noble", "main"),
                            uri, cache_name, size, fields["sha256"])


def solved(api, root, receipt, manifest, *, layout=False):
    cache = api.Cache()
    package_count = cache.package_count
    need(type(package_count) is int and 0 < package_count <= 250000, "APT_PACKAGE_CACHE_CAP")
    need(all(p.current_ver is None for p in cache.packages), "PRIVATE_SOLVER_NONEMPTY_STATE")
    dep = api.DepCache(cache)
    roots = [cache[name] for name in SEEDS]
    candidates = [dep.get_candidate_ver(target) for target in roots]
    need(all(version is not None for version in candidates), "HOME_SEED_NOT_AVAILABLE")
    resolver = api.ProblemResolver(dep)
    # Stock apt-get first protects/marks explicit versions in command order, then visits
    # the same queued explicit roots in order with auto-install enabled.
    for target, version in zip(roots, candidates, strict=True):
        need(dep.set_candidate_ver(target, version), "PRIVATE_SOLVER_SEED_CANDIDATE")
        resolver.clear(target)
        resolver.protect(target)
        dep.mark_install(target, False, True)
    for target in roots:
        dep.mark_install(target, True, True)

    # Match the scored stock Resolve(true) phase; any nonempty old state has already
    # been refused and this API only manipulates the bounded private in-memory cache.
    try:
        result = resolver.resolve(True)
    except SystemError:
        result = None
    usage = (dep.broken_count, dep.del_count, dep.inst_count)
    need(all(type(value) is int and 0 <= value <= package_count for value in usage), "PRIVATE_SOLVER_COUNTS")
    broken, deleted, installed = usage
    selected = sum(1 for target in roots if dep.marked_install(target))
    need(result is None or type(result) is bool, "PRIVATE_SOLVER_RESULT_TYPE")
    state = "error" if result is None else ("true" if result else "false")
    print(f"NOBLE_BASE_CLOSURE_SOLVER_STATE result={state} broken={broken} deleted={deleted} "
          f"installs={installed} explicit_seeds={selected}/{len(SEEDS)} payload=NOT_RUN", flush=True)
    need(result is not None, "PRIVATE_SOLVER_NATIVE_ERROR")
    need(result, "PRIVATE_SOLVER_RETURNED_FALSE")
    need(broken == 0, "PRIVATE_SOLVER_BROKEN")
    need(deleted == 0, "PRIVATE_SOLVER_DELETIONS")
    need(installed > 0, "PRIVATE_SOLVER_EMPTY")
    need(installed <= manifest.NOBLE_BASE_PROBE_MAX_RECORDS, "PRIVATE_SOLVER_INSTALL_CAP")
    need(selected == len(SEEDS), "PRIVATE_SOLVER_SEED_NOT_MARKED")
    src = api.SourceList()
    need(src.read_main_list(), "APT_SOURCE_LIST")
    rec = api.PackageRecords(cache)
    loci = {str(root / "lists" / name): component for component, name in receipt["indices"].items()}
    choices, signed = [], []
    for pkg in cache.packages:
        # No current version in the verified empty dpkg state means no upgrade
        # or downgrade; APT's C++ Upgrade predicate can also include new installs.
        need(pkg.current_ver is None and not dep.marked_delete(pkg) and not dep.marked_reinstall(pkg),
             "PRIVATE_SOLVER_STATUS_ACTION")
        if not dep.marked_install(pkg):
            continue
        version = dep.get_candidate_ver(pkg)
        need(version is not None and version.parent_pkg.name == pkg.name and
             version.arch in ("amd64", "all"), "PRIVATE_SOLVER_CANDIDATE")
        alternatives = version.file_list
        need(len(alternatives) == 1, "CANDIDATE_INDEX_AMBIGUOUS")
        file, _ = alternatives[0]
        component = loci.get(file.filename)
        need(component is not None and file.archive == "noble" and file.component == component and
             file.origin == "Ubuntu" and file.site == "archive.ubuntu.com", "CANDIDATE_INDEX_IDENTITY")
        index = src.find_index(file)
        need(index is not None and index.is_trusted and rec.lookup(alternatives[0]), "CANDIDATE_INDEX_TRUST")
        fields = field_values(rec.record)
        if "source" in fields:
            field = re.fullmatch(r"([a-z0-9][a-z0-9.+-]{1,63})(?: \([0-9][0-9A-Za-z.+:~-]{0,127}\))?",
                                 fields["source"])
            need(field is not None and rec.source_pkg == field[1], "CANDIDATE_SIGNED_SOURCE")
            source = field[1]
        else:
            # Debian control permits omission only when source and binary agree.
            source = fields["package"]
            need(SOURCE.fullmatch(source) is not None and rec.source_pkg in ("", source),
                 "CANDIDATE_SIGNED_SOURCE")
        need(fields["package"] == pkg.name and fields["version"] == version.ver_str and
             fields["architecture"] == version.arch and SIZE.fullmatch(fields["size"]) is not None and
             HASH.fullmatch(fields["sha256"]) is not None, "CANDIDATE_SIGNED_FIELDS")
        # Proven authenticated locator from this one native index entry; no selection from a printed URL.
        literal = "https://archive.ubuntu.com/ubuntu/" + fields["filename"]
        encoded = literal.replace("+", "%2b").replace("~", "%7e")
        need(index.archive_uri(fields["filename"]) in (literal, encoded), "CANDIDATE_INDEX_URI")
        choice = manifest.Choice(pkg.name, version.ver_str, version.arch, "noble", component)
        choices.append(choice)
        signed.append(manifest.SignedRecord(choice, file.origin, source, fields["filename"],
                                            int(fields["size"]), fields["sha256"]))
    need(len(choices) == installed == dep.inst_count <= manifest.NOBLE_BASE_PROBE_MAX_RECORDS,
         "PRIVATE_SOLVER_COUNT")
    print(f"NOBLE_BASE_CLOSURE_SIGNED_CANDIDATE count={len(signed)} "
          f"total_advertised_bytes={sum(record.size for record in signed)} closure=PENDING payload=NOT_RUN",
          flush=True)
    roots_in_plan = [record.choice for record in signed if record.choice.name == "base-files"]
    extra = base_files_witness(cache, src, rec, root, receipt, manifest) if layout and not roots_in_plan else None
    if layout:
        need(len(roots_in_plan) <= 1, "ROOT_WITNESS_MULTIPLE_PRIMARY")
        if roots_in_plan:
            value = roots_in_plan[0]
            need((value.version, value.architecture, value.suite, value.component) ==
                 ("13ubuntu10", "amd64", "noble", "main"), "ROOT_WITNESS_PRIMARY_IDENTITY")
        print(f"NOBLE_BASE_FILES_SELECTION source={'primary' if roots_in_plan else 'supplemental'} "
              "version=13ubuntu10 architecture=amd64 suite=noble component=main", flush=True)
    return tuple(choices), tuple(signed), extra


def stock_uris(env, manifest):
    apt = protected(Path("/usr/bin/apt-get"))
    args = [apt, "--print-uris", "--download-only", "--no-remove", "--no-install-recommends",
            "--assume-yes", "install", *SEEDS]
    with subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as proc:
        data = proc.stdout.read(192 * 1024 + 1)
        if len(data) > 192 * 1024:
            proc.kill()
            raise Refused("PRINT_URI_CAP")
        try:
            need(proc.wait(timeout=4) == 0, "PRINT_URI_STOCK_COMMAND")
        except subprocess.TimeoutExpired:
            proc.kill()
            raise Refused("PRINT_URI_STOCK_COMMAND") from None
    rows = []
    for line in data.decode("ascii", "strict").splitlines():
        if line.lstrip().startswith("'"):
            need(len(rows) < manifest.NOBLE_BASE_PROBE_MAX_RECORDS, "PRINT_URI_ROW_COUNT")
            need(line.startswith("'https://") and len(line) <= manifest.PRINT_URI_ROW_MAX_CHARS, "PRINT_URI_ROW")
            rows.append(line)
        else:
            need(not any(token in line for token in ("://", "MD5Sum:", "SHA256:", "SHA512:")) and
                 not line.startswith(("Get:", "Fetched", "Inst ", "Conf ", "Remv ", "Purg ")), "PRINT_URI_WRAPPER")
    return tuple(rows)


def layout_receipt(admitted, extra, manifest_digest, payload_set, layout_view, tar_bytes, headers, projected):
    archives = [{
        "package": archive.choice.name,
        "version": archive.choice.version,
        "architecture": archive.choice.architecture,
        "component": archive.choice.component,
        "cache_name": archive.cache_name,
        "size": archive.size,
        "sha256": archive.sha256,
        "location": "archives",
    } for archive in admitted.archives]
    if extra is not None:
        archives.append({
            "package": extra.choice.name,
            "version": extra.choice.version,
            "architecture": extra.choice.architecture,
            "component": extra.choice.component,
            "cache_name": extra.cache_name,
            "size": extra.size,
            "sha256": extra.sha256,
            "location": "alias-witness",
        })
    return {
        "schema": "comgu-noble-layout-receipt-v1",
        "layout_sha256": layout_view,
        "raw_tar_bytes": tar_bytes,
        "header_blocks": headers,
        "projected": projected,
        "primary_packages": len(admitted.archives),
        "supplemental_root_packages": int(extra is not None),
        "payload_set_sha256": payload_set,
        "manifest_sha256": manifest_digest,
        "archives": archives,
    }


def write_layout_receipt(scratch, payload):
    path = scratch / "comgu-noble-layout-receipt.json"
    data = json.dumps(payload, sort_keys=True, separators=(",", ":")).encode("ascii") + b"\n"
    need(len(data) <= 512 * 1024, "LAYOUT_RECEIPT_SIZE")
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
    try:
        st = os.fstat(fd)
        need(stat.S_ISREG(st.st_mode) and st.st_uid == os.geteuid() and st.st_nlink == 1,
             "LAYOUT_RECEIPT_SHAPE")
        total = 0
        while total < len(data):
            total += os.write(fd, data[total:])
        need(os.fstat(fd).st_size == len(data), "LAYOUT_RECEIPT_BYTES")
    finally:
        os.close(fd)
    return path


def main():
    flags = sys.argv[1:]
    need(flags in ([], ["--acquire-only"], ["--layout-only"]), "PRIVATE_CLOSURE_MODE")
    scratch = Path("/home/runner/work/_temp")
    need(os.geteuid() != 0 and sys.executable == "/usr/bin/python3.12" and
         os.environ.get("RUNNER_TEMP") == str(scratch) and scratch.resolve(strict=True) == scratch,
         "PRIVATE_RUNNER")
    root = scratch / "comgu-noble-private-closure"
    need(root.resolve(strict=True) == root and stat.S_IMODE(root.lstat().st_mode) == 0o700,
         "PRIVATE_ROOT")
    children(root, 16)
    wanted = os.environ.get("NOBLE_CLOSURE_RECEIPT_SHA", "")
    info, raw = stamp(root / "receipt.json", 64 * 1024, True)
    need(HASH.fullmatch(wanted) is not None and info[0] == wanted, "AUTHENTICATED_RECEIPT_SHA")
    receipt = json.loads(raw)
    need(receipt == freeze(root) and not children(root / "archives", 0), "PRIVATE_FREEZE_BEFORE_SOLVE")
    manifest_api = load_reviewed_helper("sysroot_manifest", MANIFEST_SHA)
    need(overlay_identity(root) == receipt["overlay"], "APT_OVERLAY_BEFORE_BINDING")
    api, env = load_binding(root)
    need(overlay_identity(root) == receipt["overlay"], "APT_OVERLAY_BEFORE_SOLVER")
    choices, records, extra = solved(api, root, receipt, manifest_api, layout=flags == ["--layout-only"])
    need(not children(root / "archives", 0) and receipt == freeze(root), "PRIVATE_FREEZE_BEFORE_PRINT")
    uri_rows = stock_uris(env, manifest_api)
    frozen = freeze(root)
    need(receipt == frozen, "PRIVATE_FREEZE_AFTER_PRINT")
    clean_bookkeeping(root / "archives", children(root / "archives", 2))
    def list_digest(data):
        return hashlib.sha256(json.dumps(data["lists"], sort_keys=True, separators=(",", ":"))
                              .encode("ascii")).hexdigest()
    admitted = manifest_api.reconcile(authenticated_lists_sha256=list_digest(receipt),
                                      resolved_lists_sha256=list_digest(receipt),
                                      records_lists_sha256=list_digest(frozen),
                                      choices=choices, signed_records=records, print_uri_rows=uri_rows,
                                      noble_base_probe=True)
    summary = [[a.choice.name, a.choice.version, a.choice.architecture, a.choice.component, a.uri,
                a.size, a.sha256] for a in admitted.archives]
    digest = hashlib.sha256(json.dumps(summary, separators=(",", ":")).encode("ascii")).hexdigest()
    print(f"NOBLE_BASE_CLOSURE_PLAN count={len(summary)} total_advertised_bytes="
          f"{sum(a.size for a in admitted.archives)} list_set_sha256={admitted.lists_sha256} "
          f"manifest_sha256={digest} scope=base-main-universe-amd64 "
          "updates=NOT_RUN security=NOT_RUN payload=NOT_RUN link=NOT_RUN", flush=True)
    if flags:
        acquisition = load_reviewed_helper("sysroot_acquisition", ACQUISITION_SHA)
        os.umask(0o077)

        def fresh_archive(path):
            clean_bookkeeping(path, children(path, 2))

        try:
            count, total, payload_set = acquisition.acquire(
                root, env, admitted, digest, freeze, receipt, fresh_archive, protected)
        except acquisition.Refused as error:
            raise Refused(str(error)) from None
        print(f"NOBLE_BASE_ACQUISITION_VERIFIED count={count} compressed_bytes={total} "
              f"manifest_sha256={digest} payload_set_sha256={payload_set} "
              "extract=NOT_RUN link=NOT_RUN deploy=NOT_RUN", flush=True)
        if flags == ["--layout-only"]:
            layout = load_reviewed_helper("sysroot_layout", LAYOUT_SHA)
            try:
                if extra is not None:
                    acquisition.acquire_base_files(root, env, extra, freeze, receipt, protected)
                tar_bytes, headers, projected, view = layout.audit_layout(
                    root, admitted, (count, total, payload_set), protected, extra)
            except (layout.Refused, acquisition.Refused) as error:
                raise Refused(str(error)) from None
            need(freeze(root) == receipt, "LAYOUT_METADATA_DRIFT")
            receipt_path = write_layout_receipt(scratch, layout_receipt(
                admitted, extra, digest, payload_set, view, tar_bytes, headers, projected))
            print(f"NOBLE_BASE_LAYOUT_VERIFIED scope=canonical-build-input-projection primary_packages=425 "
                  f"supplemental_root_packages={int(extra is not None)} raw_tar_bytes={tar_bytes} "
                  f"header_blocks={headers} projected={projected} layout_sha256={view} "
                  "materialize=NOT_RUN link=NOT_RUN deploy=NOT_RUN", flush=True)
            print(f"NOBLE_BASE_LAYOUT_RECEIPT name={receipt_path.name} "
                  f"bytes={receipt_path.stat().st_size} "
                  f"sha256={stamp(receipt_path, 512 * 1024)[0]}", flush=True)


try:
    main()
except Refused as error:
    print(f"NOBLE_BASE_CLOSURE_UNQUALIFIED::{error}")
    raise SystemExit(77) from None
except (OSError, ImportError, AttributeError, KeyError, RuntimeError, SystemError, TypeError, ValueError):
    # The manifest helper's refusals contain only fixed codes and no raw input.
    error = sys.exc_info()[1]
    if type(error).__module__ == "sysroot_manifest" and type(error).__name__ == "Refused" and \
            re.fullmatch(r"[A-Z_]{1,64}", str(error)):
        print(f"NOBLE_BASE_CLOSURE_UNQUALIFIED::MANIFEST_{error}")
    else:
        print("NOBLE_BASE_CLOSURE_UNQUALIFIED::STOCK_API_OR_LOCAL_INPUT")
    raise SystemExit(77) from None
