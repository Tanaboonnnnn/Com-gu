"""Invented dependency identities and edges; no Cargo or license inputs."""

import json
from pathlib import Path
import runpy
import unittest


ROOT = "comgu-native-home@0.1.0"
NORMAL = "normal@1.2.3"
BUILD = "build@1.2.3"
DEV = "dev@1.2.3"
LONE = "metadata@1.2.3"


def fixture():
    names = (ROOT, NORMAL, BUILD, DEV, LONE)
    labels = ("MIT", "Unknown-Simple", "MIT OR Apache-2.0",
              "LicenseRef-Invented", "Invented-Do-Not-Trust")
    rows = [{"package": name, "lock_checksum": None if i == 0 else str(i) * 64,
             "license": labels[i]} for i, name in enumerate(names)]
    lock = [{"name": name.split("@")[0], "version": name.split("@")[1],
             **({} if i == 0 else {"source": T["REGISTRY"], "checksum": str(i) * 64})}
            for i, name in enumerate(names)]
    graph = {"root": ROOT, "target": T["TARGET"], "lock_sha256": T["LOCK_SHA"],
             "packages": rows, "package_ct": len(names)}
    graph["edges"] = [{"from": a, "to": b, "kind": k} for a, b, k in (
        (ROOT, NORMAL, "normal"), (ROOT, BUILD, "build"), (ROOT, DEV, "dev"),
        (BUILD, NORMAL, "normal"), (DEV, NORMAL, "normal"), (NORMAL, BUILD, "normal"),
    )]
    return graph, {"package": lock}


class UnresolvedAttributionTests(unittest.TestCase):
    def test_only_unresolved_cargo_and_vendor_records(self):
        packet = T["unresolved_plan"](*fixture())
        view = json.loads(packet)
        for label in (b"Unknown-Simple", b"MIT OR Apache-2.0", b"LicenseRef-Invented"):
            self.assertNotIn(label, packet)
        self.assertEqual(view.get("release_clearance"), "NOT_RUN")
        self.assertEqual(view["vendor"][0]["status"], "VENDOR_BYTES_NOT_BOUND")
        self.assertEqual(view["vendor"][0]["upstream_candidate"], "Microsoft.Web.WebView2@1.0.3800.47")
        self.assertEqual(len(view["packages"]), 4)
        self.assertEqual([row["package"] for row in view["packages"]], sorted((NORMAL, BUILD, DEV, LONE)))
        for row in view["packages"]:
            self.assertEqual(row["license_declaration"], "NOT_OBSERVED")
            self.assertEqual(row["notice_bytes"], "NOT_RUN")
            self.assertEqual(row["decision"], "UNRESOLVED")

    def test_reachable_roles_conservative_with_cycles(self):
        view = json.loads(T["unresolved_plan"](*fixture()))
        roles = {row["package"]: row["resolver_roles"] for row in view["packages"]}
        self.assertEqual(roles[NORMAL], ["build", "dev", "normal"])
        self.assertEqual(roles[LONE], ["metadata_only"])
        self.assertEqual(roles[DEV], ["dev"])

    def test_digest_join_checks_lock_and_declared_source(self):
        for failure in ("checksum", "source"):
            graph, lock = fixture()
            lock["package"][1][failure] = "0" * 64
            with self.subTest(failure=failure), self.assertRaises(T["Refused"]):
                T["unresolved_plan"](graph, lock)

    def test_duplicate_or_unknown_identity_refused(self):
        for failure in ("duplicate", "unknown"):
            graph, lock = fixture()
            if failure == "duplicate":
                graph["packages"].append(graph["packages"][1])
                graph["package_ct"] += 1
            else:
                graph["edges"][0]["to"] = "not-in-graph@1.2.3"
            with self.subTest(failure=failure), self.assertRaises(T["Refused"]):
                T["unresolved_plan"](graph, lock)

    def test_output_is_stable_across_ordering(self):
        graph, lock = fixture()
        before = T["unresolved_plan"](graph, lock)
        for items in (graph["packages"], graph["edges"], lock["package"]):
            items.reverse()
        self.assertEqual(before, T["unresolved_plan"](graph, lock))

    def test_public_entry_rejects_any_unreviewed_graph_or_lock(self):
        with self.assertRaisesRegex(T["Refused"], "reviewed-inputs"):
            T["windows_home_attribution_manifest"](b"{}", b"[package]")


if __name__ == "__main__":
    T = runpy.run_path(str(Path(__file__).with_name("windows_home_attribution_manifest.py")))
    unittest.main()
