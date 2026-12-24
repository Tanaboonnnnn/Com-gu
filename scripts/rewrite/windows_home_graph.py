"""Review envelope for native Windows Cargo metadata v1; never execute a crate."""
from __future__ import annotations

from hashlib import sha256
import json
from pathlib import Path, PureWindowsPath
import re
import stat
import sys
import tomllib

TARGET = "x86_64-pc-windows-msvc"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
LOCAL = "comgu-native-home@0.1.0"
LOCK_SHA = "52334d4d3b36b8c636a76a08672b4d7d70e8d0aa6df85116ef10466443cdbd8b"
SOURCE_SHA = "ee98bef5885f2592b513c9c2d4a2b1afd96b49a6926c467c44eb96c5d10b5af8"
MAX_PACKAGES = 400
MAX_EDGES = 10_000
MAX_TARGETS = 4000
MAX_DOC = 16 * 1024 * 1024
MAX_RECEIPT = 2 * 1024 * 1024
NAME = r"[A-Za-z0-9][A-Za-z0-9_-]{0,127}"
VERSION = r"\d+\.\d+\.\d+(?:[-+][a-zA-Z0-9.+-]{1,128})?"
HEX = r"[0-9a-f]{64}"
TNAME = r"[A-Za-z0-9_.+-]{1,160}"
FEATURE = r"[A-Za-z0-9_.+?/-]{1,160}"
CFG = r'[-\w\s="(),.!+/:]{1,384}'

class Refused(ValueError):
    # Exit codes classify fixed stages only, never include input values.
    def __init__(self, code: int):
        super().__init__("unsupported graph shape")
        self.code = code

def require(ok: bool, code: int = 30):
    if not ok:
        raise Refused(code)

def windows_relative(path, anchor):
    try:
        return path.relative_to(anchor)
    except ValueError:
        raise Refused(24) from None

def string(value, pattern):
    require(isinstance(value, str) and re.fullmatch(pattern, value, flags=re.ASCII) is not None)
    return value

def pairs_no_duplicates(pairs):
    result = {}
    for k, v in pairs:
        require(k not in result, 22)
        result[k] = v
    return result

def values(obj, key, cap):
    out = obj[key]
    require(isinstance(out, list) and len(out) <= cap)
    return out

def identifiers(seq, pattern):
    out = [string(s, pattern) for s in seq]
    require(len(out) == len(set(out)))
    return sorted(out)

def package_key(pkg):
    return string(pkg["name"], NAME) + "@" + string(pkg["version"], VERSION)

def targets_for(pkg, manifest, is_root):
    out = []
    for target in values(pkg, "targets", MAX_TARGETS):
        rel = windows_relative(PureWindowsPath(target["src_path"]), manifest.parent)
        require(bool(rel.parts) and all(p not in (".", "..") and re.fullmatch(TNAME, p) for p in rel.parts), 24)
        kinds = identifiers(values(target, "kind", 12), TNAME)
        crate_types = identifiers(values(target, "crate_types", 12), TNAME)
        required = identifiers(values(target, "required-features", 128), FEATURE) if "required-features" in target else []
        require(isinstance(target["name"], str) and re.fullmatch(TNAME, target["name"], flags=re.ASCII) is not None, 27)
        out.append({"target_name": target["name"], "kind": kinds, "crate_types": crate_types,
                    "required_features": required, "src": rel.as_posix(), "is_local": is_root})
    return sorted(out, key=canonical)

def canonical(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=True)

def projection(metadata, lock, manifest_root, cargo_src_root):
    require(lock["version"] == 4 and metadata["version"] == 1, 22)
    expected = {}
    for row in values(lock, "package", MAX_PACKAGES):
        key = package_key(row)
        require(key not in expected, 23)
        if key == LOCAL:
            require("source" not in row and "checksum" not in row)
            expected[key] = None
        else:
            require(row["source"] == REGISTRY, 23)
            expected[key] = string(row["checksum"], HEX)
    require(LOCAL in expected, 23)

    # Cargo metadata preserves an opaque ID; never publish or parse its paths.
    packages = {}
    seen = set()
    for pkg in values(metadata, "packages", MAX_PACKAGES):
        pid, key = pkg["id"], package_key(pkg)
        require(isinstance(pid, str) and 0 < len(pid) <= 1024 and pid not in packages)
        require(key in expected and key not in seen, 23)
        seen.add(key)
        is_root = key == LOCAL
        require(pkg["source"] == (None if is_root else REGISTRY), 23)
        manifest = PureWindowsPath(pkg["manifest_path"])
        require(manifest.is_absolute() and manifest.name == "Cargo.toml", 24)
        if is_root:
            require(manifest.parent == manifest_root, 24)
        else:
            rel = windows_relative(manifest, cargo_src_root)
            require(len(rel.parts) == 3 and re.fullmatch(r"index\.crates\.io-[0-9a-f]{16}", rel.parts[0]) is not None, 24)
            require(rel.parts[1] == key.replace("@", "-", 1), 24)
        packages[pid] = (key, pkg, manifest)

    resolve = metadata["resolve"]
    root = resolve["root"]
    require(root in packages and packages[root][0] == LOCAL, 25)
    require(metadata["workspace_members"] == [root], 25)
    nodes = {}
    for row in values(resolve, "nodes", MAX_PACKAGES):
        node_id = row["id"]
        require(node_id in packages and node_id not in nodes, 25)
        nodes[node_id] = row
    require(root in nodes, 25)

    # Record aliases and all target-filtered resolved edges, including dev, so
    # a build review can err on the conservative side rather than omit hooks.
    rows, edges, hooks = [], [], []
    total_targets = 0
    seen_edges = set()
    for node_id, node in nodes.items():
        key, pkg, path = packages[node_id]
        targets = targets_for(pkg, path, key == LOCAL)
        total_targets += len(targets)
        require(total_targets <= MAX_TARGETS, 27)
        for target in targets:
            if "custom-build" in target["kind"] or "proc-macro" in target["kind"] + target["crate_types"]:
                hooks.append({"package": key, **target})
        enabled = identifiers(values(node, "features", 600), FEATURE)
        rows.append({"package": key, "lock_checksum": expected[key], "features": enabled, "targets": targets})
        edge_ids = set()
        for dep in values(node, "deps", MAX_EDGES):
            to = dep["pkg"]
            require(to in nodes and to in packages, 26)
            edge_ids.add(to)
            alias = string(dep["name"], NAME)
            kinds = values(dep, "dep_kinds", 50)
            require(bool(kinds), 26)
            for item in kinds:
                kind = item["kind"]
                require(kind in (None, "dev", "build"), 26)
                spec = item["target"]
                if spec is not None:
                    spec = string(spec, CFG)
                packed = (key, packages[to][0], alias, kind or "normal", spec)
                require(len(edges) < MAX_EDGES and packed not in seen_edges, 26)
                seen_edges.add(packed)
                edges.append(dict(zip(("from", "to", "alias", "kind", "target"), packed)))
        require(len(values(node, "dependencies", MAX_PACKAGES)) == len(edge_ids)
                and set(node["dependencies"]) == edge_ids, 26)

    graph = {
        "target": TARGET, "host": TARGET, "cargo_toolchain": "1.100.1",
        "lock_sha256": LOCK_SHA, "source_manifest_sha256": SOURCE_SHA,
        "package_ct": len(rows), "edge_ct": len(edges), "potential_hook_ct": len(hooks),
        "root": LOCAL, "packages": sorted(rows, key=canonical), "edges": sorted(edges, key=canonical),
        "conservative_hook_envelope": sorted(hooks, key=canonical),
        "scope": "cargo_metadata_v1_target_filtered_all_resolve_nodes_including_dev_not_unit_graph",
        "compile_link_launch": "NOT_RUN",
    }
    receipt = (canonical(graph) + "\n").encode("ascii")
    require(len(receipt) <= MAX_RECEIPT, 28)
    return receipt

def read_regular(path, limit):
    with path.open("rb") as f:
        st = path.lstat()
        require(stat.S_ISREG(st.st_mode) and not getattr(st, "st_file_attributes", 0) & 0x400)
        require(st.st_size <= limit)
        out = f.read(limit + 1)
        require(len(out) == st.st_size)
    return out

def main(argv):
    require(sys.version_info >= (3, 11) and len(argv) == 5 and sys.platform == "win32", 20)
    raw, lock, manifest_root, cargo_src_root, output = list(map(Path, argv))
    lock_raw = read_regular(lock, 128 * 1024)
    require(sha256(lock_raw).hexdigest() == LOCK_SHA, 21)
    try:
        metadata = json.loads(read_regular(raw, MAX_DOC), object_pairs_hook=pairs_no_duplicates)
    except (ValueError, OSError, RecursionError):
        raise Refused(22) from None
    document = projection(metadata, tomllib.loads(lock_raw.decode("utf-8")),
                          PureWindowsPath(manifest_root), PureWindowsPath(cargo_src_root))
    try:
        output.mkdir()
        with (output / "windows-home-graph.json").open("xb") as f:
            f.write(document)
        with (output / "windows-home-graph.json.sha256").open("xb") as f:
            f.write((sha256(document).hexdigest() + "  windows-home-graph.json\n").encode("ascii"))
    except OSError:
        raise Refused(28) from None

if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except Refused as exc:
        sys.exit(exc.code)
    except Exception:
        sys.exit(30)
