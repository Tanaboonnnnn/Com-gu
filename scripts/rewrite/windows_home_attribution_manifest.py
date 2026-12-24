"""Reconciliation inputs only for Windows x64 Home attribution.

This purposefully has no archive parser, cache reader, or notice payload.
The pinned resolver graph is not a linked-binary inventory or current
source attestation. All license decisions remain unresolved.
"""

from collections import deque
from hashlib import sha256
import json
import re
import tomllib


GRAPH_SHA = "273b9b72b76ba5289465ded7b09232c9373899947a17468665aeaf9d5ee8d881"
LOCK_SHA = "52334d4d3b36b8c636a76a08672b4d7d70e8d0aa6df85116ef10466443cdbd8b"
ROOT = "comgu-native-home@0.1.0"
TARGET = "x86_64-pc-windows-msvc"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
KEY = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,127}@\d+\.\d+\.\d+(?:[-+][A-Za-z0-9.+-]{1,128})?")
HEX = re.compile(r"[a-f0-9]{64}")
GRAPH_LIMIT = 2 * 1024 * 1024
LOCK_LIMIT = 256 * 1024


class Refused(ValueError):
    pass


def need(ok, reason):
    if not ok:
        raise Refused(reason)


def resolver_roles(root, packages, edges):
    labels = {"normal": 0, "build": 1, "dev": 2}
    need(len(edges) <= 10_000 and root in packages, "graph-edges")
    neighbors = {key: [] for key in packages}
    for edge in edges:
        start, target, kind = edge["from"], edge["to"], edge["kind"]
        need(start in packages and target in packages and kind in labels, "graph-edge")
        neighbors[start].append((target, labels[kind]))
    flags = {key: set() for key in packages}
    flags[root].add(0)
    pending = deque([(root, 0)])
    while pending:
        current, prior = pending.popleft()
        for child, kind in neighbors[current]:
            combined = prior | kind
            if combined not in flags[child]:
                flags[child].add(combined)
                pending.append((child, combined))
    def roles(paths):
        assigned = [kind for kind in ("build", "dev")
                    if any(path & labels[kind] for path in paths)]
        if 0 in paths:
            assigned.append("normal")
        return assigned or ["metadata_only"]
    return {key: roles(paths) for key, paths in flags.items()}


def unresolved_plan(graph, lock):
    """Reconcile schemas only; callers use the digest-pinned entry below."""
    need(graph["root"] == ROOT and graph["target"] == TARGET and graph["lock_sha256"] == LOCK_SHA,
         "graph-identity")
    locked = {}
    need(0 < len(lock["package"]) <= 400, "lock-count")
    for row in lock["package"]:
        key = f'{row["name"]}@{row["version"]}'
        source, checksum = row.get("source"), row.get("checksum")
        need(key not in locked and KEY.fullmatch(key), "lock-identity")
        if key == ROOT:
            need(source is None and checksum is None, "lock-root")
        else:
            need(source == REGISTRY and isinstance(checksum, str) and HEX.fullmatch(checksum),
                 "lock-source")
        locked[key] = checksum
    graph_rows = graph["packages"]
    need(0 < len(graph_rows) == graph["package_ct"] <= 400, "graph-count")
    packages = {}
    for row in graph_rows:
        key, checksum = row["package"], row["lock_checksum"]
        need(key not in packages and key in locked and locked[key] == checksum, "graph-lock-join")
        packages[key] = checksum
    roles = resolver_roles(ROOT, packages, graph["edges"])
    rows = [{"package": key, "locked_archive_sha256": packages[key], "resolver_roles": roles[key],
             "license_declaration": "NOT_OBSERVED", "notice_bytes": "NOT_RUN", "decision": "UNRESOLVED"}
            for key in sorted(packages) if key != ROOT]
    document = {
        "schema": "comgu.windows-home.unresolved-attribution.v1",
        "scope": "cargo_resolver_roles_not_linked_members",
        "target": TARGET, "local_root": ROOT,
        "graph_sha256": GRAPH_SHA, "lock_sha256": LOCK_SHA,
        "release_clearance": "NOT_RUN", "packages": rows,
        "vendor": [{
            "component": "webview2-com-sys@0.39.1", "member": "x64/WebView2LoaderStatic.lib",
            "upstream_candidate": "Microsoft.Web.WebView2@1.0.3800.47",
            "status": "VENDOR_BYTES_NOT_BOUND",
        }],
    }
    return (json.dumps(document, sort_keys=True, separators=(",", ":"), ensure_ascii=True) + "\n").encode("ascii")


def windows_home_attribution_manifest(graph_raw, lock_raw):
    """Return a bounded manifest of gaps using only the exact reviewed inputs."""
    need(type(graph_raw) is bytes and type(lock_raw) is bytes
         and 0 < len(graph_raw) <= GRAPH_LIMIT and 0 < len(lock_raw) <= LOCK_LIMIT
         and sha256(graph_raw).hexdigest() == GRAPH_SHA and sha256(lock_raw).hexdigest() == LOCK_SHA,
         "reviewed-inputs")
    graph, lock = json.loads(graph_raw), tomllib.loads(lock_raw.decode("utf-8"))
    need(len(graph["packages"]) == 218 and len(lock["package"]) == 368, "reviewed-counts")
    return unresolved_plan(graph, lock)
