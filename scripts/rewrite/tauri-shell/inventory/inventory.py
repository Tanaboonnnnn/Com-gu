"""Check an adopted lock and describe a target-filtered Cargo graph without build or extraction."""
import argparse
import collections
import hashlib
import json
import re
import sys
import tarfile
import tomllib
import zlib
from pathlib import Path

LOCK_SHA = "0df8eddb54dda88d6b2e5a63125df7c205309c970d70cd37ef1883d5a3fbfd76"
MANIFEST_SHA = "4ef4b6ddfd2ff1e9e96539616d1a1f3c05b717b64fc28ce5c8b061aeee06ecdc"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
TARGET = "x86_64-unknown-linux-gnu"
ROOT = ("comgu-tauri-shell-proof", "0.1.0")
PINS = {("tauri", "2.13.1"), ("tauri-build", "2.8.1")}
MAX_METADATA = 24 * 1024 * 1024
MAX_ARCHIVE = 64 * 1024 * 1024
MAX_CACHE = 640 * 1024 * 1024
MAX_EXPANDED = 512 * 1024 * 1024
MAX_MEMBERS = 150_000
MAX_PARSER_READ = 128 * 1024
STREAM_CHUNK = 32 * 1024

class InputError(ValueError):
    """Fixed strings only: do not copy registry or runner paths to safe output."""

def digest(path):
    if not path.is_file() or path.is_symlink():
        raise InputError("expected a regular local input file")
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()

def lock_data(path, manifest):
    if path.stat().st_size > 1024*1024 or digest(path) != LOCK_SHA or digest(manifest) != MANIFEST_SHA:
        raise InputError("adopted lock or manifest SHA-256 mismatch")
    with path.open("rb") as source:
        lock = tomllib.load(source)
    registry = {}
    roots = []
    if lock.get("version") != 4:
        raise InputError("wrong adopted lock version")
    for pkg in lock["package"]:
        ident = (pkg["name"], pkg["version"])
        if pkg.get("source") is None:
            roots.append(ident)
        else:
            checksum = pkg.get("checksum", "")
            if (pkg["source"] != REGISTRY or not re.fullmatch(r"[a-f0-9]{64}", checksum)
                    or not re.fullmatch(r"[A-Za-z0-9_-]+", ident[0])
                    or not re.fullmatch(r"[0-9][A-Za-z0-9.+-]*", ident[1]) or ident in registry):
                raise InputError("lock contains unknown or repeated registry identity")
            registry[ident] = checksum
    if roots != [ROOT] or len(registry) != 367 or not PINS <= set(registry):
        raise InputError("unexpected adopted registry graph identity/count")
    return registry

def graph(data, locked):
    """Traverse enabled, filtered resolve edges, not the entire packages array.

    Context labels are reachability hints, not exact Rust compiler units or shipped code.
    """
    if data.get("version") != 1 or not data.get("resolve"):
        raise InputError("Cargo metadata resolve graph missing")
    resolve = data["resolve"]
    packages = {p["id"]: p for p in data["packages"]}
    nodes = {n["id"]: n for n in resolve["nodes"]}
    root_id = resolve["root"]
    if (len(packages) != len(data["packages"]) or len(nodes) != len(resolve["nodes"])
            or root_id not in packages or root_id not in nodes
            or data["workspace_members"] != [root_id]):
        raise InputError("ambiguous metadata root or package IDs")
    root = packages[root_id]
    if (root["name"], root["version"]) != ROOT or root["source"] is not None:
        raise InputError("metadata root differs from adopted shell")
    contexts = collections.defaultdict(set)
    todo = [(root_id, "normal")]
    seen = set()
    while todo:
        package_id, where = todo.pop()
        if (package_id, where) in seen:
            continue
        seen.add((package_id, where))
        if package_id not in packages or package_id not in nodes:
            raise InputError("filtered metadata dependency absent from graph")
        pkg = packages[package_id]
        if package_id != root_id:
            ident = (pkg["name"], pkg["version"])
            if pkg["source"] != REGISTRY or ident not in locked:
                raise InputError("selected package source/checksum identity is not in the adopted lock")
            contexts[package_id].add(where)
        for dep in nodes[package_id]["deps"]:
            kinds = {item["kind"] for item in dep["dep_kinds"]}
            if not kinds or not kinds <= {None, "dev", "build"}:
                raise InputError("unknown Cargo dependency kind in filtered graph")
            if kinds == {"dev"}:
                continue
            child_id = dep["pkg"]
            if child_id not in packages:
                raise InputError("filtered dependency metadata absent")
            is_macro = any("proc-macro" in x["kind"] for x in packages[child_id]["targets"])
            if None in kinds:
                todo.append((child_id, "build" if is_macro else where))
            if "build" in kinds:
                todo.append((child_id, "build"))
    if not PINS <= {(packages[k]["name"], packages[k]["version"]) for k in contexts}:
        raise InputError("direct shell pins missing from selected graph")
    return packages, nodes, contexts

def verified_cache(cargo_home, locked):
    cache = cargo_home / "registry" / "cache"
    if not cache.is_dir() or cache.is_symlink():
        raise InputError("official sparse Cargo archive cache missing")
    directories = list(cache.iterdir())
    if (len(directories) != 1 or directories[0].is_symlink() or not directories[0].is_dir()
            or not re.fullmatch(r"index\.crates\.io-[a-f0-9]{16}", directories[0].name)):
        raise InputError("unexpected or mixed Cargo cache registry source")
    expected = {f"{p[0]}-{p[1]}.crate": p for p in locked}
    if len(expected) != len(locked):
        raise InputError("ambiguous Cargo archive file names")
    archives = {}
    total = 0
    for path in directories[0].iterdir():
        ident = expected.get(path.name)
        if not ident or not path.is_file() or path.is_symlink():
            raise InputError("unexpected file in fresh registry cache")
        size = path.stat().st_size
        total += size
        if not 0 < size <= MAX_ARCHIVE or total > MAX_CACHE:
            raise InputError("archive cache byte ceiling exceeded")
        if digest(path) != locked[ident]:
            raise InputError("Cargo archive SHA-256 mismatch")
        archives[ident] = (path, size)
    if not archives:
        raise InputError("official archive cache empty")
    return archives

def safe_archive_name(value):
    return (isinstance(value, str) and 0 < len(value) <= 512
            and all(part not in ("", ".", "..") for part in value.split("/"))
            and not re.search(r"[\x00-\x1f\x7f\\:]", value))

def conventional(relative):
    path = relative.split("/")
    license_name = re.match(
        r"^(licen[cs]e|copying|notice|copyright|third[-_]party[-_]notices)(?:$|[._-]|[0-9])",
        path[-1], re.I,
    ) is not None
    return (len(path) == 1 and license_name) or (
        len(path) <= 3 and path[0].lower() in {"licenses", "licences", "license", "licence"}
    )

class BoundedGzipTar:
    """Sequential, positive-output-limit gzip adapter beneath TarFile's parser.

    Count actual produced bytes, not just declared member sizes. Tar's PAX and
    GNU metadata are handled by the standard parser only after a bounded read.
    """

    def __init__(self, raw, expanded_limit, parser_read_limit=MAX_PARSER_READ):
        self.raw = raw
        self.expanded_limit = expanded_limit
        self.parser_read_limit = parser_read_limit
        self.decoder = zlib.decompressobj(16 + zlib.MAX_WBITS)
        self.pending = b""
        self.pos = 0
        self.eof = False

    def tell(self):
        return self.pos

    def _chunk(self, maximum):
        if self.eof:
            return b""
        maximum = min(maximum, STREAM_CHUNK, self.expanded_limit - self.pos)
        # max_length=0 means *unbounded* to zlib, so never pass zero.
        if maximum <= 0:
            raise InputError("gzip expanded byte ceiling reached before confirmed end")
        while True:
            source = self.pending or self.raw.read(STREAM_CHUNK)
            chunk = self.decoder.decompress(source, maximum)
            self.pending = self.decoder.unconsumed_tail
            self.pos += len(chunk)
            if self.decoder.eof:
                # Cargo crate archives are expected to have one gzip stream.
                if self.decoder.unused_data or self.pending or self.raw.read(1):
                    raise InputError("trailing or concatenated gzip data is unsupported")
                self.eof = True
            if chunk or self.eof:
                return chunk
            if not source:
                raise InputError("truncated gzip stream")

    def read(self, size):
        if not 0 <= size <= self.parser_read_limit:
            raise InputError("tar parser read exceeds bounded metadata request")
        if size > self.expanded_limit - self.pos and not self.eof:
            raise InputError("tar parser request exceeds remaining expansion budget")
        result = bytearray()
        while len(result) < size:
            block = self._chunk(size - len(result))
            if not block:
                break
            result.extend(block)
        return bytes(result)

    def seek(self, offset, whence=0):
        if whence != 0 or not self.pos <= offset <= self.expanded_limit:
            raise InputError("tar seek is not forward within expansion budget")
        while self.pos < offset:
            if not self._chunk(offset - self.pos):
                raise InputError("tar seek reached truncated archive")
        return self.pos

    def finish(self):
        # Tar parsing stops at the first end block; also count/drain all remaining
        # expanded data and verify the gzip trailer before accepting the scan.
        while self._chunk(STREAM_CHUNK):
            pass


def licenses(path, ident, metadata):
    """Only archive member names/types are inspected; no source/license contents read out."""
    declared = metadata.get("license")
    expression = declared if (isinstance(declared, str) and len(declared) <= 512
                              and re.fullmatch(r"[A-Za-z0-9 ._+()/:-]+", declared)) else None
    declared_status = "declared" if expression else ("not_declared" if declared is None else "nonstandard_review")
    file_field = metadata.get("license_file")
    valid_ref = safe_archive_name(file_field)
    records = {}
    prefix = f"{ident[0]}-{ident[1]}/"
    with path.open("rb") as raw:
        bounded = BoundedGzipTar(raw, MAX_EXPANDED)
        # r: bypasses tarfile's gzip/stream adapter: parser reads and forward
        # skips go directly through our capped adapter.
        with tarfile.open(fileobj=bounded, mode="r:") as archive:
            for member_no, member in enumerate(archive, 1):
                if member.size < 0 or member_no > MAX_MEMBERS:
                    raise InputError("archive metadata scan exceeded bounds")
                if not member.name.startswith(prefix):
                    continue
                relative = member.name.removeprefix(prefix)
                if not safe_archive_name(relative) or not (relative == file_field or conventional(relative)):
                    continue
                if member.isdir() and relative != file_field:
                    continue
                if len(records) >= 256 and relative not in records:
                    raise InputError("too many candidate notice members in archive")
                records[relative] = ("ambiguous" if relative in records else
                                     "regular_file" if member.isfile() else "non_regular")
        bounded.finish()
    if file_field is None:
        file_status = "not_declared"
    elif not valid_ref:
        file_status = "unsafe_or_unsupported_reference"
    else:
        file_status = records.get(file_field, "not_found_in_archive")
    names = sorted(n for n, mode in records.items() if conventional(n) and mode == "regular_file")
    return {
        "declared_license_expression": expression,
        "license_declaration_status": declared_status,
        "declared_license_file": file_field if valid_ref else None,
        "declared_license_file_status": file_status,
        "conventional_license_notice_files": names,
    }

def inventory(data, locked, archives):
    packages, nodes, contexts = graph(data, locked)
    rows = []
    for package_id, context in contexts.items():
        pkg = packages[package_id]
        ident = (pkg["name"], pkg["version"])
        if ident not in archives:
            raise InputError("selected target dependency not in verified Cargo fetch cache")
        path, size = archives[ident]
        rows.append({
            "name": ident[0], "version": ident[1], "source": REGISTRY, "archive_sha256": locked[ident],
            "compressed_crate_bytes": size, "resolve_features": sorted(nodes[package_id]["features"]),
            "reachable_contexts": sorted(context), "declared_rust_version": pkg.get("rust_version"),
            "has_custom_build_target": any("custom-build" in t["kind"] for t in pkg["targets"]),
            "has_proc_macro_target": any("proc-macro" in t["kind"] for t in pkg["targets"]),
            **licenses(path, ident, pkg),
        })
    rows.sort(key=lambda r: (r["name"], r["version"]))
    selected = {(row["name"], row["version"]) for row in rows}
    if len(selected) != len(rows):
        raise InputError("duplicate selected official dependency")
    extras = sorted([f"{name}@{ver}" for (name, ver) in archives if (name, ver) not in selected])
    return {
        "schema": "comgu-tauri-shell-lock-inventory-v1",
        "target": TARGET, "scope": "non-dev_root-reachable_platform-filtered_cargo_metadata",
        "lock_sha256": LOCK_SHA, "manifest_sha256": MANIFEST_SHA,
        "locked_registry_count": len(locked), "verified_cached_crate_count": len(archives),
        "verified_cached_compressed_bytes": sum(x[1] for x in archives.values()),
        "selected_registry_count": len(rows), "fetched_not_selected": extras,
        "selected_dependencies": rows,
        "native_compile": "NOT_RUN", "system_libraries": "NOT_A_CARGO_INVENTORY",
        "redistribution_review": "NOT_RUN",
    }

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--lock", type=Path, required=True)
    parser.add_argument("--check-lock", action="store_true")
    parser.add_argument("--metadata", type=Path)
    parser.add_argument("--cargo-home", type=Path)
    args = parser.parse_args()
    try:
        locked = lock_data(args.lock, args.manifest)
        if args.check_lock:
            print(json.dumps({"lock_sha256": LOCK_SHA, "manifest_sha256": MANIFEST_SHA,
                              "locked_registry_count": len(locked), "native_compile": "NOT_RUN"}, indent=2))
            return
        if args.metadata is None or args.cargo_home is None:
            raise InputError("filtered metadata and isolated Cargo home required")
        if (args.metadata.is_symlink() or not args.metadata.is_file()
                or args.metadata.stat().st_size > MAX_METADATA):
            raise InputError("invalid or oversized local metadata input")
        data = json.loads(args.metadata.read_text(encoding="utf-8"))
        archives = verified_cache(args.cargo_home, locked)
        print(json.dumps(inventory(data, locked, archives), indent=2))
    except InputError as exc:
        parser.exit(1, str(exc) + "\n")
    except (OSError, ValueError, KeyError, TypeError, MemoryError, RecursionError,
            tarfile.TarError, zlib.error):
        parser.exit(1, "Could not inventory exact local Cargo sources; inspect runner privately.\n")

if __name__ == "__main__":
    sys.exit(main())
