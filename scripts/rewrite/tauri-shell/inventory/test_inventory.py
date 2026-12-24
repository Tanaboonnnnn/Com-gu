import gzip
import io
import os
import shutil
import subprocess
import tempfile
import tarfile
import unittest
from pathlib import Path
from unittest.mock import patch

from inventory import BoundedGzipTar, InputError, PINS, REGISTRY, ROOT, digest, graph, inventory, licenses, verified_cache

HERE = Path(__file__).resolve().parent


def mock_graph():
    def pkg(i, name, version="1.0.0", kind="lib"):
        return {"id": i, "name": name, "version": version, "source": REGISTRY,
                "targets": [{"kind": [kind]}]}
    def dep(i, kind=None):
        return {"pkg": i, "dep_kinds": [{"kind": kind}]}
    p = [
        dict(pkg("root", *ROOT), source=None), pkg("tauri", "tauri", "2.13.1"),
        pkg("build", "tauri-build", "2.8.1"), pkg("macro", "macro", kind="proc-macro"),
        pkg("shared", "shared"), pkg("dev", "dev-only"), pkg("unused", "metadata-only"),
    ]
    links = {
        "root": [dep("tauri"), dep("build", "build"), dep("dev", "dev")],
        "tauri": [dep("macro"), dep("shared")], "build": [dep("shared")], "macro": [dep("shared")],
    }
    metadata = {"version": 1, "workspace_members": ["root"], "packages": p,
                "resolve": {"root": "root", "nodes": [
                    {"id": x["id"], "deps": links.get(x["id"], []), "features": []} for x in p
                ]}}
    expected = {(x["name"], x["version"]): "0"*64 for x in p if x["source"] == REGISTRY}
    return metadata, expected


def package_file(path, ident, entries):
    with tarfile.open(path,"w:gz") as t:
        for name, kind, body in entries:
            item = tarfile.TarInfo(f"{ident[0]}-{ident[1]}/{name}")
            item.type = kind
            if kind == tarfile.REGTYPE:
                item.size = len(body)
                t.addfile(item, io.BytesIO(body))
            else:
                item.linkname = "LICENSE-APACHE"
                t.addfile(item)


class InventoryTests(unittest.TestCase):
    def test_resolve_graph_not_packages_list_and_non_dev_context(self):
        data, lock = mock_graph()
        _, _, c = graph(data, lock)
        self.assertEqual(c, {"tauri":{"normal"}, "build":{"build"}, "macro":{"build"},
                             "shared":{"build","normal"}})

    def test_reject_external_or_unlocked_selected_package(self):
        data, lock = mock_graph()
        package = next(x for x in data["packages"] if x["id"] == "tauri")
        package["source"] = "git+https://unapproved.invalid/test"
        with self.assertRaisesRegex(InputError,"source/checksum"):
            graph(data, lock)
        package["source"] = REGISTRY
        lock.pop(("tauri","2.13.1"))
        with self.assertRaisesRegex(InputError,"source/checksum"):
            graph(data, lock)

    def test_target_archive_missing_is_an_error(self):
        data, lock = mock_graph()
        with self.assertRaisesRegex(InputError,"not in verified"):
            inventory(data, lock, {})

    def test_cache_archive_checksums_and_source_are_enforced(self):
        with tempfile.TemporaryDirectory(dir=HERE) as tmp:
            home = Path(tmp)
            registry = home/"registry/cache/index.crates.io-1949cf8c6b5b557f"
            registry.mkdir(parents=True)
            package = ("demo","1.0.0")
            p = registry/"demo-1.0.0.crate"
            p.write_bytes(b"only a fixture for hash validation")
            expect = {package: digest(p)}
            self.assertEqual(verified_cache(home,expect)[package],(p,p.stat().st_size))
            p.write_bytes(b"tampered fixture")
            with self.assertRaisesRegex(InputError,"mismatch"):
                verified_cache(home,expect)
            (registry.parent/"mirror.invalid-111").mkdir()
            with self.assertRaisesRegex(InputError,"mixed"):
                verified_cache(home,expect)

    def test_license_headers_only_declared_vs_conventional_files(self):
        with tempfile.TemporaryDirectory(dir=HERE) as tmp:
            p = Path(tmp)/"demo-1.0.0.crate"
            ident = ("demo","1.0.0")
            package_file(p,ident,[
                ("LICENSE-APACHE",tarfile.REGTYPE,b"synthetic-private-fixture-text"),
                ("legal/notice.txt",tarfile.REGTYPE,b"not included"),
                ("LICENSE-MIT",tarfile.SYMTYPE,b""),
                ("licenses/custom.txt",tarfile.REGTYPE,b"not included"),
                ("src/LICENSE.txt",tarfile.REGTYPE,b"scope outside the conventional names"),
            ])
            result = licenses(p,ident,{"license":"MIT OR Apache-2.0","license_file":"legal/notice.txt"})
            self.assertEqual(result["declared_license_expression"],"MIT OR Apache-2.0")
            self.assertEqual(result["declared_license_file_status"],"regular_file")
            self.assertEqual(result["conventional_license_notice_files"],["LICENSE-APACHE","licenses/custom.txt"])
            self.assertNotIn("synthetic-private-fixture-text",repr(result))
            link = licenses(p,ident,{"license_file":"LICENSE-MIT"})
            self.assertEqual(link["declared_license_file_status"],"non_regular")
            missing = licenses(p,ident,{"license_file":"missing"})
            self.assertEqual(missing["declared_license_file_status"],"not_found_in_archive")
            unsafe = licenses(p,ident,{"license_file":"../secret","license":"non-standard\npath"})
            self.assertEqual(unsafe["declared_license_file_status"],"unsafe_or_unsupported_reference")
            self.assertEqual(unsafe["license_declaration_status"],"nonstandard_review")
            self.assertIsNone(unsafe["declared_license_file"])

    def test_gzip_reader_counts_tar_padding_and_validates_full_trailer(self):
        with tempfile.TemporaryDirectory(dir=HERE) as tmp:
            p = Path(tmp)/"demo-1.0.0.crate"
            package_file(p,("demo","1.0.0"), [("LICENSE",tarfile.REGTYPE,b"small")])
            with patch("inventory.MAX_EXPANDED", 4096), self.assertRaisesRegex(InputError,"expanded byte ceiling"):
                licenses(p,("demo","1.0.0"), {})
            p.write_bytes(p.read_bytes()[:-6])
            with self.assertRaisesRegex(InputError,"truncated gzip"):
                licenses(p,("demo","1.0.0"), {})

    def test_parser_read_caps_pax_payload_before_decompressing_it(self):
        payload = io.BytesIO()
        with tarfile.open(fileobj=payload, mode="w:", format=tarfile.PAX_FORMAT) as target:
            info = tarfile.TarInfo("demo-1.0.0/LICENSE")
            info.pax_headers = {"comment": "fixture" * 2000}
            target.addfile(info, io.BytesIO())
        capped = BoundedGzipTar(io.BytesIO(gzip.compress(payload.getvalue())),
                               expanded_limit=100_000, parser_read_limit=1024)
        with self.assertRaisesRegex(InputError,"bounded metadata request"):
            tarfile.open(fileobj=capped, mode="r:")
        self.assertEqual(capped.tell(),512) # only the initial tar header reached the parser

    def test_forward_skip_cannot_overrun_budget_or_become_unbounded(self):
        capped = BoundedGzipTar(io.BytesIO(gzip.compress(b'X'*2048)), expanded_limit=1024)
        self.assertEqual(capped.read(512), b'X'*512)
        with self.assertRaisesRegex(InputError,"not forward within expansion budget"):
            capped.seek(1025)
        with self.assertRaisesRegex(InputError,"not forward within expansion budget"):
            capped.seek(0)
        with self.assertRaisesRegex(InputError,"bounded metadata request"):
            capped.read(-1)
        capped.seek(1024)
        self.assertEqual(capped.tell(),1024)
        with self.assertRaisesRegex(InputError,"expanded byte ceiling"):
            capped.finish()
        self.assertEqual(capped.tell(),1024)

    def test_rejects_concatenated_gzip_even_if_first_member_looks_valid(self):
        valid = gzip.compress(b"data")
        capped = BoundedGzipTar(io.BytesIO(valid+gzip.compress(b"extra")), expanded_limit=1024)
        with self.assertRaisesRegex(InputError,"concatenated"):
            capped.finish()

    def test_cargo_guard_blocks_regular_dangling_and_symlink_directory(self):
        guard = HERE/"runner-guards.sh"
        def invoke(dir_):
            return subprocess.run(["bash","-c",'source "$1"; if ! deny_cargo_config_dir "$2"; then exit 19; fi',
                                   "guard", guard, dir_],capture_output=True,check=False)
        with tempfile.TemporaryDirectory(dir=HERE) as tmp:
            top = Path(tmp)
            config = top/".cargo"
            config.mkdir()
            self.assertEqual(invoke(config).returncode,0)
            for name in ("config","config.toml"):
                path = config/name
                path.write_text("[source.crates-io]\n")
                self.assertEqual(invoke(config).returncode,19)
                path.unlink()
                path.symlink_to(top/"nonexistent")
                self.assertEqual(invoke(config).returncode,19)
                path.unlink()
            other = top/"alternate"
            other.symlink_to(top/"missing-directory")
            self.assertEqual(invoke(other).returncode,19)

    @unittest.skipUnless(os.getenv("REAL_PINNED_MANIFEST") and os.getenv("REAL_PINNED_LOCK"),
                         "exact adopted manifest and lock not supplied")
    def test_staged_copy_hashes_are_enforced_before_cargo_guard_can_pass(self):
        def invoke(path, manifest):
            return subprocess.run(["bash","-c",'source "$1"; verify_adopted_inputs "$2" "$3" "$4"',
                                   "guard", HERE/"runner-guards.sh", HERE/"inventory.py", path, manifest],
                                  capture_output=True,check=False)
        with tempfile.TemporaryDirectory(dir=HERE) as tmp:
            root = Path(tmp)
            manifest = root/"Cargo.toml"
            lock = root/"Cargo.lock"
            original_manifest = os.environ["REAL_PINNED_MANIFEST"]
            original_lock = os.environ["REAL_PINNED_LOCK"]
            shutil.copyfile(original_manifest,manifest)
            shutil.copyfile(original_lock,lock)
            self.assertEqual(invoke(lock,manifest).returncode,0)
            for stage_path, source in ((manifest,original_manifest),(lock,original_lock)):
                stage_path.write_bytes(stage_path.read_bytes()+b"\n# changed staged copy\n")
                failure = invoke(lock,manifest)
                self.assertEqual(failure.returncode,1)
                self.assertIn(b"SHA-256 mismatch",failure.stderr)
                shutil.copyfile(source,stage_path)

    def test_exact_selected_finite_inventory_and_extra_fetched_separated(self):
        data, lock = mock_graph()
        with tempfile.TemporaryDirectory(dir=HERE) as tmp:
            archives = {}
            for ident in [*PINS,("macro","1.0.0"),("shared","1.0.0"),("unused","1.0.0")]:
                p = Path(tmp)/(ident[0]+".crate")
                package_file(p,ident,[("LICENSE",tarfile.REGTYPE,b"never printed")])
                archives[ident] = (p,p.stat().st_size)
            out = inventory(data,lock,archives)
            self.assertEqual((6,5,4),(out["locked_registry_count"],out["verified_cached_crate_count"],
                                       out["selected_registry_count"]))
            self.assertEqual(out["fetched_not_selected"],["unused@1.0.0"])
            self.assertEqual(out["native_compile"],"NOT_RUN")
            self.assertEqual(out["redistribution_review"],"NOT_RUN")

if __name__ == "__main__":
    unittest.main()
