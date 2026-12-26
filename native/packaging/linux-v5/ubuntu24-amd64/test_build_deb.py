"""Pure and source-level checks for the provisional Ubuntu 24.04 comgu5 .deb recipe.

These tests never build, install or launch a package. The actual Linux build
and dpkg-deb readback remain NOT_RUN on a Windows device.
"""
import hashlib
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[3]
sys.path.insert(0, str(HERE))
import build_deb

QUALIFY = build_deb.load_qualify(REPO)
CONTRACT = json.loads((HERE / "role_contract.json").read_text(encoding="utf-8"))
MERGED = CONTRACT["package"]["depends"]
DESKTOP_DEPENDS = CONTRACT["qualifiedRoles"]["desktop"]["depends"]
MAINTAINER = "ComGu 5 Maintainers <noreply@example.invalid>"
CONTROL_TEMPLATE = (HERE / "control.in").read_text(encoding="utf-8")
DESKTOP_TEMPLATE = (HERE / "comgu5.desktop.in").read_text(encoding="utf-8")


def tar_bytes(entries):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w", format=tarfile.GNU_FORMAT) as archive:
        for name, kind, data, mode, uid, gid in entries:
            info = tarfile.TarInfo(name)
            info.mode = mode
            info.uid = uid
            info.gid = gid
            if kind == "dir":
                info.type = tarfile.DIRTYPE
                archive.addfile(info)
            elif kind == "file":
                info.type = tarfile.REGTYPE
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))
            elif kind == "symlink":
                info.type = tarfile.SYMTYPE
                info.linkname = data
                archive.addfile(info)
            else:
                raise AssertionError(kind)
    return stream.getvalue()


class ControlChecks(unittest.TestCase):
    def test_control_template_renders_with_qualified_depends(self):
        rendered = build_deb.render_control(
            CONTROL_TEMPLATE, "5.0.0", MAINTAINER, MERGED, 5158, QUALIFY
        )
        self.assertIn("Package: comgu5\n", rendered)
        self.assertIn("Version: 5.0.0\n", rendered)
        self.assertIn("Architecture: amd64\n", rendered)
        self.assertIn(f"Maintainer: {MAINTAINER}\n", rendered)
        self.assertIn("Installed-Size: 5158\n", rendered)
        self.assertIn(f"Depends: {MERGED}\n", rendered)
        self.assertIn("libsecret-tools", MERGED.split(", "))
        for placeholder in ("@VERSION@", "@MAINTAINER@", "@INSTALLED_SIZE@"):
            self.assertNotIn(placeholder, rendered)
        self.assertTrue(rendered.endswith("\n"))
        self.assertNotIn("\r", rendered)

    def test_control_refuses_drift_and_forbidden_fields(self):
        with self.assertRaises(build_deb.Refused) as caught:
            build_deb.render_control(
                CONTROL_TEMPLATE, "5.0.0", MAINTAINER, "libc6 (>= 2.38)", 5158, QUALIFY
            )
        self.assertEqual(str(caught.exception), "DEPENDS_DRIFT")
        for bad in (
            CONTROL_TEMPLATE.replace("Section: utils", "Provides: comgu\nSection: utils"),
            CONTROL_TEMPLATE.replace("Section: utils", "Conflicts: comgu\nSection: utils"),
            CONTROL_TEMPLATE.replace("Section: utils", "Replaces: comgu\nSection: utils"),
            CONTROL_TEMPLATE.replace("Section: utils", "Pre-Depends: comgu\nSection: utils"),
            CONTROL_TEMPLATE.replace("Section: utils", "Section: utils\nSection: utils"),
            CONTROL_TEMPLATE.replace("Section: utils", "Section: utils\n\nPriority: optional"),
            CONTROL_TEMPLATE.replace("@VERSION@", "@VERSION@ @EXTRA@"),
            CONTROL_TEMPLATE.replace("Package: comgu5", "Package: comgu"),
            CONTROL_TEMPLATE.replace("Architecture: amd64", "Architecture: arm64"),
        ):
            with self.assertRaises(build_deb.Refused):
                build_deb.render_control(bad, "5.0.0", MAINTAINER, MERGED, 5158, QUALIFY)

    def test_control_refuses_legacy_or_self_depends_and_bad_identity(self):
        for depends in ("comgu", "comgu5", "libc6 (>= 2.34), comgu", "libc6 (>= 2.34) | libc6.1"):
            with self.assertRaises(build_deb.Refused):
                build_deb.render_control(
                    CONTROL_TEMPLATE, "5.0.0", MAINTAINER, depends, 5158, QUALIFY
                )
        for version in ("v5.0.0", "5.0.0\n", "", "5.0.0 5.0.0"):
            with self.assertRaises(build_deb.Refused):
                build_deb.render_control(
                    CONTROL_TEMPLATE, version, MAINTAINER, MERGED, 5158, QUALIFY
                )
        for maintainer in (
            "no-email",
            "Name <a@b>",
            "Name <a@b.c>\nInjected: yes",
            "Name\n <a@b.c>",
            "",
        ):
            with self.assertRaises(build_deb.Refused):
                build_deb.render_control(
                    CONTROL_TEMPLATE, "5.0.0", maintainer, MERGED, 5158, QUALIFY
                )
        for size in (0, -1, "5158"):
            with self.assertRaises(build_deb.Refused):
                build_deb.render_control(
                    CONTROL_TEMPLATE, "5.0.0", MAINTAINER, MERGED, size, QUALIFY
                )

    def test_merge_depends_dedupes_sorts_and_keeps_strongest_minimum(self):
        self.assertEqual(build_deb.merge_depends(QUALIFY, MERGED), MERGED)
        self.assertEqual(
            build_deb.merge_depends(
                QUALIFY,
                "libc6 (>= 2.38), libgtk-3-0t64 (>= 3.24.41)",
                "libc6 (>= 2.38), libgcc-s1 (>= 3.0)",
            ),
            "libc6 (>= 2.38), libgcc-s1 (>= 3.0), libgtk-3-0t64 (>= 3.24.41)",
        )
        self.assertEqual(
            build_deb.merge_depends(QUALIFY, "libc6", "libc6 (>= 2.38)"),
            "libc6 (>= 2.38)",
        )
        self.assertEqual(
            build_deb.merge_depends(QUALIFY, "libc6 (>= 2.38)", "libc6 (>= 2.39)"),
            "libc6 (>= 2.39)",
        )
        self.assertEqual(
            build_deb.merge_depends(QUALIFY, "libc6 (>= 2.39)", "libc6 (>= 2.38)"),
            "libc6 (>= 2.39)",
        )
        self.assertEqual(
            build_deb.merge_depends(QUALIFY, "libc6 (>= 2.39)", "libc6 (>= 2.39)"),
            "libc6 (>= 2.39)",
        )
        self.assertEqual(
            build_deb.merge_depends(QUALIFY, "libc6 (>= 2.39~rc1)", "libc6 (>= 2.39)"),
            "libc6 (>= 2.39)",
        )
        self.assertEqual(
            build_deb.merge_depends(QUALIFY, "libc6 (>= 2.39)", "libc6 (>= 1:2.34)"),
            "libc6 (>= 1:2.34)",
        )
        for left, right in (
            ("libc6 (>= 2.38)", "libc6 (<= 2.39)"),
            ("libc6 (>= 2.38)", "libc6 (= 2.39)"),
            ("libc6 (>= 2.38)", "libc6 (<< 2.39)"),
            ("libc6 (>= 2.38)", "libc6 (>= 2.39:bad)"),
        ):
            with self.assertRaises(build_deb.Refused) as caught:
                build_deb.merge_depends(QUALIFY, left, right)
            self.assertEqual(str(caught.exception), "DEPENDS_CONFLICT")
        for bad in (
            "",
            "libc6 (>= 2.38) | libc6.1",
            "libc6 (>= 2.38), libc6 (>= 2.38)",
            "libc6 (>= )",
            "../libc6",
        ):
            with self.assertRaises(build_deb.Refused):
                build_deb.merge_depends(QUALIFY, bad)

    def test_compare_versions_orders_debian_versions(self):
        for left, right, expected in (
            ("2.34", "2.39", -1),
            ("2.39", "2.34", 1),
            ("2.39", "2.39", 0),
            ("2.39", "2.39-0", 0),
            ("2.39~rc1", "2.39", -1),
            ("2.39+dfsg", "2.39", 1),
            ("2.39-1", "2.39", 1),
            ("1:2.34", "2.39", 1),
            ("2.39", "1:2.34", -1),
            ("1:2.34", "1:2.39", -1),
            ("2.39.0", "2.39", 1),
        ):
            self.assertEqual(build_deb.compare_versions(left, right), expected, (left, right))
        for bad in ("", "v2.39", "2.39:bad", "2.39-", "-2.39"):
            with self.assertRaises(build_deb.Refused) as caught:
                build_deb.compare_versions(bad, "2.39")
            self.assertEqual(str(caught.exception), "DEPENDS_CONFLICT")

    def test_installed_size_is_kib_sum(self):
        self.assertEqual(build_deb.installed_size_kib([1, 1024, 1025]), 4)
        self.assertEqual(build_deb.installed_size_kib([4494832, 782632, 200, 1403]), 5158)
        for bad in ([], [0], [-1], ["1"]):
            with self.assertRaises(build_deb.Refused):
                build_deb.installed_size_kib(bad)

    def test_parse_control_fields_rejects_malformed_control(self):
        good = "Package: comgu5\nDescription: synopsis\n continuation\n"
        fields = build_deb.parse_control_fields(good)
        self.assertEqual(build_deb.field_map(fields), {
            "Package": "comgu5",
            "Description": "synopsis\n continuation",
        })
        for bad in (
            "Package: comgu5\n\nDescription: synopsis\n",
            " continuation\n",
            "Package: comgu5\nPackage: comgu5\n",
            "Package comgu5\n",
            "Package:comgu5\n",
            "Package: comgu5",
        ):
            with self.assertRaises(build_deb.Refused):
                build_deb.parse_control_fields(bad)

    def test_product_version_matches_desktop_manifests(self):
        self.assertEqual(build_deb.product_version(REPO), "5.0.4")


class LayoutChecks(unittest.TestCase):
    def test_desktop_entry_matches_contract_and_refuses_arguments(self):
        self.assertEqual(build_deb.render_desktop_entry(DESKTOP_TEMPLATE), DESKTOP_TEMPLATE)
        for bad in (
            DESKTOP_TEMPLATE.replace("Exec=/usr/bin/comgu5-desktop", "Exec=/usr/bin/comgu5-desktop %U"),
            DESKTOP_TEMPLATE.replace("Exec=/usr/bin/comgu5-desktop", "Exec=/usr/bin/comgu5-desktop --flag"),
            DESKTOP_TEMPLATE.replace("Exec=/usr/bin/comgu5-desktop", "Exec=sh -c /usr/bin/comgu5-desktop"),
            DESKTOP_TEMPLATE.replace("DBusActivatable=false", "DBusActivatable=true"),
            DESKTOP_TEMPLATE.replace("Terminal=false", "Terminal=true"),
            DESKTOP_TEMPLATE.replace("Categories=Utility;", "Categories=Utility;\nPath=/tmp"),
            DESKTOP_TEMPLATE.replace("Exec=/usr/bin/comgu5-desktop", "Exec=/opt/ComGu/comgu"),
            DESKTOP_TEMPLATE.replace("TryExec=/usr/bin/comgu5-desktop", "TryExec=/usr/bin/comgu5-desktop\nTryExec=/usr/bin/comgu5-desktop"),
            DESKTOP_TEMPLATE.replace("Name=ComGu 5", "Name=ComGu"),
        ):
            with self.assertRaises(build_deb.Refused):
                build_deb.render_desktop_entry(bad)

    def test_icon_uses_the_checked_in_artwork(self):
        raw = build_deb.checked_icon(REPO)
        self.assertEqual(build_deb.sha256_bytes(raw), build_deb.ICON_SHA256)
        self.assertIn("Icon=" + build_deb.ICON_NAME, DESKTOP_TEMPLATE)
        self.assertIn(("desktop-icon", build_deb.ICON_PATH, 0o644), build_deb.ROLE_FILES)
        with self.assertRaises(build_deb.Refused):
            build_deb.render_desktop_entry(DESKTOP_TEMPLATE.replace(
                "Icon=" + build_deb.ICON_NAME, "Icon=com.comgu.app"))

    def test_layout_paths_have_no_v4_paths(self):
        paths = [path for _, path, _ in build_deb.ROLE_FILES]
        build_deb.validate_no_v4_paths(paths)
        for bad in (
            "/opt/ComGu/comgu",
            "/usr/bin/comgu",
            "/usr/share/applications/com.comgu.app.desktop",
            "/home/user/comgu/comgu5",
            "/home/user/.config/ComGu/comgu5",
            "usr/bin/comgu5-desktop",
            "/usr/bin/comgu5-desktop/",
            "/usr//bin/comgu5-desktop",
            "/usr/./bin/comgu5-desktop",
            "/usr/../bin/comgu5-desktop",
        ):
            with self.assertRaises(build_deb.Refused):
                build_deb.validate_no_v4_paths([bad])

    def test_role_contract_matches_recipe_layout(self):
        build_deb.validate_role_contract(CONTRACT)
        self.assertEqual(CONTRACT["package"]["depends"], MERGED)
        self.assertEqual(CONTRACT["package"]["controlVersion"], "5.0.4")
        self.assertEqual(CONTRACT["package"]["publicMaintainer"], "REQUIRED_BUILD_INPUT")
        self.assertEqual(CONTRACT["effects"]["packageBuild"], "NOT_RUN")
        self.assertEqual(CONTRACT["effects"]["install"], "NOT_RUN")
        self.assertEqual(CONTRACT["qualifiedRoles"]["state"], "STATIC_QUALIFIED")
        self.assertEqual(
            [role for role, _, _ in build_deb.ROLE_FILES],
            ["desktop", "cua-driver", "desktop-entry", "legal-data", "desktop-icon",
             "openai-client", "openai-cloudflared", "openai-cloudflared-manifest", "openai-provider-notices"],
        )
        self.assertEqual(build_deb.CUA_DRIVER_EXEC, "/usr/bin/comgu-cua-driver")
        self.assertIn(
            ("cua-driver", "/usr/bin/comgu-cua-driver", 0o755),
            build_deb.ROLE_FILES,
        )
        self.assertIs(CONTRACT["desktopEntry"]["mayStartCore"], True)
        self.assertNotIn("core", CONTRACT["qualifiedRoles"])
        self.assertEqual(build_deb.merge_depends(QUALIFY, DESKTOP_DEPENDS), DESKTOP_DEPENDS)
        self.assertIn("libwebkit2gtk-4.1-0", DESKTOP_DEPENDS)
        self.assertIn("libgtk-3-0t64", DESKTOP_DEPENDS)
        self.assertIn("libjavascriptcoregtk-4.1-0", DESKTOP_DEPENDS)
        for old in (
            "libgtk-3-0 |",
            "libnotify4",
            "libnss3",
            "libxss1",
            "libxtst6",
            "xdg-utils",
            "libatspi2.0-0",
            "libuuid1",
            "libsecret-1-0",
        ):
            self.assertNotIn(old, MERGED)

    def test_role_contract_requires_the_cua_driver_sidecar(self):
        contract = json.loads(json.dumps(CONTRACT))
        contract["archive"]["files"] = [
            entry for entry in contract["archive"]["files"] if entry["role"] != "cua-driver"
        ]
        with self.assertRaises(build_deb.Refused) as caught:
            build_deb.validate_role_contract(contract)
        self.assertEqual(str(caught.exception), "CONTRACT_FILES")
        contract = json.loads(json.dumps(CONTRACT))
        for entry in contract["archive"]["files"]:
            if entry["role"] == "cua-driver":
                entry["path"] = "/usr/bin/comgu-cua-driver-other"
        with self.assertRaises(build_deb.Refused) as caught:
            build_deb.validate_role_contract(contract)
        self.assertEqual(str(caught.exception), "CONTRACT_PATH")
        contract = json.loads(json.dumps(CONTRACT))
        for entry in contract["archive"]["files"]:
            if entry["role"] == "cua-driver":
                entry["targetAdmission"] = "UNREVIEWED"
        with self.assertRaises(build_deb.Refused) as caught:
            build_deb.validate_role_contract(contract)
        self.assertEqual(str(caught.exception), "CONTRACT_ADMISSION")

    def test_desktop_source_admits_v5_location_before_tauri(self):
        rust = (REPO / "apps/desktop-linux-v5/src/main.rs").read_text(encoding="utf-8")
        self.assertLess(rust.index("admit_data_home()"), rust.index("tauri::Builder::default()"))
        self.assertIn("ExitCode::from(78)", rust)
        self.assertIn(".data_directory(data_directory.clone())", rust)
        for item in (
            ".incognito(true)",
            "user_data_directory",
            "std::fs",
            "Command::new",
            "std::net",
            "WebviewUrl::External",
        ):
            self.assertNotIn(item, rust)
        location = (REPO / "native/crates/comgu-linux-location/src/lib.rs").read_text(encoding="utf-8")
        production = location.split("#[cfg(test)]", 1)[0]
        for item in (
            'DATA_HOME_ENV: &str = "COMGU_V5_DATA_HOME"',
            "std::env::var_os(DATA_HOME_ENV).ok_or(LocationError::Missing)?",
            'XDG_DATA_HOME_ENV: &str = "XDG_DATA_HOME"',
            'HOME_ENV: &str = "HOME"',
            'V5_DIR_NAME: &str = "comgu5"',
            'NATIVE_STATE_DIR: &str = "native-state-v5"',
            'SETTINGS_FILE: &str = "settings.json"',
            "pub fn admit_data_home",
            "pub fn default_data_home",
            "pub fn admit_profile_or_create",
            "pub fn create_fresh_profile_state",
            "LegacyV4",
            "NotV5",
            "WrongMode",
            "Symlink",
            "NonCanonical",
        ):
            self.assertIn(item, production)
        self.assertIn('join_component(&join_component(&home, ".local"), "share")', production)
        for item in ("dirs::", ".config", "std::env::var(\"HOME\")"):
            self.assertNotIn(item, production)
        for _, path, _ in build_deb.ROLE_FILES:
            for forbidden in ("/home/", "/.local/", "/.cache/", "/.config/", "/var/", "/etc/", "/tmp/"):
                self.assertNotIn(forbidden, path)
        self.assertNotIn("Path=", DESKTOP_TEMPLATE)
        self.assertNotIn("Env=", DESKTOP_TEMPLATE)
        self.assertNotIn("Actions=", DESKTOP_TEMPLATE)
        self.assertNotIn("%", DESKTOP_TEMPLATE)

    def test_core_entry_bootstraps_fresh_state_and_keeps_strict_refusals(self):
        rust = (REPO / "native/crates/comgu-linux-core-entry/src/main.rs").read_text(encoding="utf-8")
        for item in (
            "admit_profile_or_create(profile)",
            "create_fresh_profile_state(profile)",
            "open_existing_native_state",
            "Settings::load(admitted.path())",
            "ExitCode::from(78)",
        ):
            self.assertIn(item, rust)
        self.assertLess(
            rust.index("admit_profile_or_create(profile)"),
            rust.index("ProfileLease::try_acquire(admitted.path())"),
        )
        self.assertLess(
            rust.index("Settings::load(admitted.path())"),
            rust.index("state_admitted(&lease, admitted.path())"),
        )
        self.assertLess(
            rust.index("state_admitted(&lease, admitted.path())"),
            rust.index("CoreRuntime::start("),
        )

    def test_package_documents_default_v5_location_and_authors_no_maintainer_scripts(self):
        readme = (HERE / "README.md").read_text(encoding="utf-8")
        for item in (
            "$XDG_DATA_HOME/comgu5",
            "$HOME/.local/share/comgu5",
            "COMGU_V5_DATA_HOME",
            "native-state-v5",
            "settings.json",
        ):
            self.assertIn(item, readme)
        self.assertIn("$XDG_DATA_HOME/comgu5", CONTROL_TEMPLATE)
        self.assertIn("~/.local/share/comgu5", CONTROL_TEMPLATE)
        self.assertEqual(CONTRACT["archive"]["packageAuthoredMaintainerScripts"], [])
        self.assertEqual(CONTRACT["archive"]["packageAuthoredTriggers"], [])
        self.assertFalse((HERE / "postinst").exists())


class ScriptChecks(unittest.TestCase):
    def test_build_script_is_linux_only_and_uses_stock_tools(self):
        script = (HERE / "build-deb.sh").read_text(encoding="utf-8")
        for item in (
            "set -euo pipefail",
            "uname -s",
            "uname -m",
            "id -u",
            "/usr/bin/dpkg-deb",
            "/usr/bin/dpkg-shlibdeps",
            "/usr/bin/dpkg-query",
            "/usr/bin/readelf",
            "/usr/bin/python3.12",
            "stock_tool()",
            "STOCK_TOOL_MISSING:$tool",
            "STOCK_PYTHON_MISSING:$python_bin",
            "x86_64-linux-gnu-readelf",
            "/usr/bin/readlink",
            "generate-sbom.mjs",
            "--deb-receipt",
            "--cua-driver",
            "mktemp -d",
            "trap cleanup EXIT",
        ):
            self.assertIn(item, script)
        for item in (
            "sudo",
            "fakeroot",
            "curl",
            "wget",
            "apt-get",
            "dpkg -i",
            "systemctl",
            "git clone",
            "http://",
            "https://",
            "/opt/ComGu",
            "com.comgu.app",
        ):
            self.assertNotIn(item, script)
        bash = shutil.which("bash")
        if bash:
            result = subprocess.run(
                [bash, "-n", str(HERE / "build-deb.sh")],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr.decode("utf-8", "replace"))

    def test_build_script_accepts_only_the_stock_readelf_symlink(self):
        script = (HERE / "build-deb.sh").read_text(encoding="utf-8")
        self.assertIn("stock_tool() {", script)
        self.assertIn('[[ "$tool" == /usr/bin/readelf ]] || return 1', script)
        self.assertIn(
            '[[ "$target" == x86_64-linux-gnu-readelf || "$target" == /usr/bin/x86_64-linux-gnu-readelf ]] || return 1',
            script,
        )
        self.assertIn("tool=/usr/bin/x86_64-linux-gnu-readelf", script)
        self.assertIn('[[ -f "$tool" && -x "$tool" && ! -L "$tool" ]]', script)
        self.assertIn('die "STOCK_TOOL_MISSING:$tool"', script)
        self.assertIn('die "STOCK_PYTHON_MISSING:$python_bin"', script)

    def test_build_deb_py_uses_qualify_and_dpkg_deb(self):
        source = (HERE / "build_deb.py").read_text(encoding="utf-8")
        for item in (
            "qualify.inspect_elf",
            "qualify.derive",
            "qualify.package_names",
            "qualify.GUI_LIBRARIES",
            "--cua-driver",
            "CUA_DRIVER_EXEC",
            "--root-owner-group",
            "--ctrl-tarfile",
            "--fsys-tarfile",
            "SOURCE_DATE_EPOCH",
            "COMGU5_DEB_REFUSED::",
            "DEPENDS_DRIFT",
        ):
            self.assertIn(item, source)
        for item in ("sudo", "fakeroot", "curl", "wget", "http://", "https://", "/opt/ComGu"):
            self.assertNotIn(item, source)

    def test_cli_help_is_available_on_any_host(self):
        result = subprocess.run(
            [sys.executable, "-I", "-B", str(HERE / "build_deb.py"), "--help"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr.decode("utf-8", "replace"))
        self.assertIn("--maintainer", result.stdout.decode("utf-8", "replace"))
        bash = shutil.which("bash")
        if bash:
            result = subprocess.run(
                [bash, str(HERE / "build-deb.sh"), "--help"],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr.decode("utf-8", "replace"))
            self.assertIn("Usage:", result.stdout.decode("utf-8", "replace"))

    @unittest.skipIf(sys.platform == "linux", "Linux host runs the real input validation")
    def test_build_deb_refuses_non_linux_host(self):
        with tempfile.TemporaryDirectory() as scratch:
            out = Path(scratch) / "comgu5_5.0.0_amd64.deb"
            result = subprocess.run(
                [
                    sys.executable,
                    "-I",
                    "-B",
                    str(HERE / "build_deb.py"),
                    "--desktop",
                    str(Path(scratch) / "desktop"),
                    "--provider-dir", str(Path(scratch) / "provider"),
                    "--cua-driver",
                    str(Path(scratch) / "comgu-cua-driver"),
                    "--sysroot",
                    str(Path(scratch) / "sysroot"),
                    "--admindir",
                    str(Path(scratch) / "admindir"),
                    "--out",
                    str(out),
                    "--maintainer",
                    MAINTAINER,
                ],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                check=False,
            )
            self.assertEqual(result.returncode, 77)
            self.assertIn(
                "COMGU5_DEB_REFUSED::HOST_NOT_LINUX_X86_64",
                result.stderr.decode("utf-8", "replace"),
            )
            self.assertFalse(out.exists())

    def test_templates_are_lf_only_and_copyright_has_mit(self):
        for name in ("control.in", "comgu5.desktop.in", "copyright", "build-deb.sh", "build_deb.py"):
            raw = (HERE / name).read_bytes()
            self.assertNotIn(b"\r", raw, name)
            self.assertFalse(raw.startswith(b"\xef\xbb\xbf"), name)
        copyright_text = (HERE / "copyright").read_text(encoding="utf-8")
        self.assertIn("MIT License", copyright_text)
        self.assertIn("Permission is hereby granted", copyright_text)
        self.assertNotIn("/opt/ComGu", copyright_text)
        self.assertNotIn("com.comgu.app", copyright_text)


class ReadbackChecks(unittest.TestCase):
    CONTROL = "Package: comgu5\nVersion: 5.0.0\n"

    def test_control_tar_accepts_root_directory_member(self):
        control = self.CONTROL.encode("utf-8")
        for root in (".", "./"):
            build_deb.verify_control_tar(
                tar_bytes(
                    [
                        (root, "dir", b"", 0o755, 0, 0),
                        ("./control", "file", control, 0o644, 0, 0),
                    ]
                ),
                self.CONTROL,
            )
        build_deb.verify_control_tar(
            tar_bytes([("./control", "file", control, 0o644, 0, 0)]),
            self.CONTROL,
        )

    def test_control_tar_refuses_extra_or_bad_members(self):
        control = self.CONTROL.encode("utf-8")
        cases = (
            (
                [
                    (".", "dir", b"", 0o755, 0, 0),
                    ("./control", "file", control, 0o644, 0, 0),
                    ("./postinst", "file", b"#!/bin/sh\n", 0o755, 0, 0),
                ],
                "READBACK_CONTROL_MEMBER",
            ),
            (
                [
                    (".", "dir", b"", 0o755, 0, 0),
                    ("./control", "file", control, 0o644, 0, 0),
                    ("./sub", "dir", b"", 0o755, 0, 0),
                ],
                "READBACK_CONTROL_MEMBER",
            ),
            (
                [
                    (".", "file", control, 0o644, 0, 0),
                    ("./control", "file", control, 0o644, 0, 0),
                ],
                "READBACK_CONTROL_MEMBER",
            ),
            (
                [
                    (".", "dir", b"", 0o755, 0, 0),
                    ("./control", "file", control, 0o644, 0, 0),
                    ("./control", "file", control, 0o644, 0, 0),
                ],
                "READBACK_CONTROL_MEMBERS",
            ),
            (
                [
                    (".", "dir", b"", 0o755, 0, 0),
                    ("./control", "file", control, 0o600, 0, 0),
                ],
                "READBACK_CONTROL_MODE",
            ),
            (
                [
                    (".", "dir", b"", 0o755, 0, 0),
                    ("./control", "file", control, 0o644, 1000, 0),
                ],
                "READBACK_CONTROL_MODE",
            ),
            (
                [
                    (".", "dir", b"", 0o755, 0, 0),
                    ("./control", "file", b"Package: other\n", 0o644, 0, 0),
                ],
                "READBACK_CONTROL_BYTES",
            ),
            (
                [
                    (".", "dir", b"", 0o755, 0, 0),
                    ("./control", "symlink", "other", 0o777, 0, 0),
                ],
                "READBACK_CONTROL_MEMBER",
            ),
        )
        for entries, code in cases:
            with self.assertRaises(build_deb.Refused) as caught:
                build_deb.verify_control_tar(tar_bytes(entries), self.CONTROL)
            self.assertEqual(str(caught.exception), code, entries)

    def test_data_tar_accepts_root_directory_and_refuses_extras(self):
        files = {
            "usr/bin/comgu5-desktop": (
                0o755,
                hashlib.sha256(b"desktop").hexdigest(),
                len(b"desktop"),
            ),
        }
        entries = [
            ("./", "dir", b"", 0o755, 0, 0),
            ("./usr/", "dir", b"", 0o755, 0, 0),
            ("./usr/bin/", "dir", b"", 0o755, 0, 0),
            ("./usr/bin/comgu5-desktop", "file", b"desktop", 0o755, 0, 0),
        ]
        build_deb.verify_data_tar(tar_bytes(entries), files)
        build_deb.verify_data_tar(
            tar_bytes([(".", "dir", b"", 0o755, 0, 0)] + entries[1:]), files
        )
        for extra, code in (
            ([("./usr/bin/extra", "file", b"x", 0o755, 0, 0)], "READBACK_EXTRA_MEMBER"),
            ([("./usr/lib/", "dir", b"", 0o755, 0, 0)], "READBACK_EXTRA_DIRECTORY"),
            ([("./usr/bin/link", "symlink", "comgu5-desktop", 0o777, 0, 0)], "READBACK_NONREGULAR_MEMBER"),
        ):
            with self.assertRaises(build_deb.Refused) as caught:
                build_deb.verify_data_tar(tar_bytes(entries + extra), files)
            self.assertEqual(str(caught.exception), code, extra)


class UpgradeChecks(unittest.TestCase):
    def test_upgrade_over_previous_comgu5_is_same_package_newer_version(self):
        # dpkg replaces an installed comgu5 in place when the package name is unchanged and the
        # candidate version is newer; no Replaces/Breaks/Conflicts or postinst is needed.
        self.assertEqual(build_deb.PACKAGE, "comgu5")
        self.assertEqual(build_deb.ARCHITECTURE, "amd64")
        self.assertGreater(build_deb.compare_versions("5.0.1", "5.0.0"), 0)
        self.assertEqual(build_deb.compare_versions("5.0.0", "5.0.1"), -1)
        self.assertGreater(build_deb.compare_versions("5.0.4", "5.0.1"), 0)
        self.assertEqual(build_deb.compare_versions("5.0.1", "5.0.4"), -1)
        for field in ("Replaces", "Breaks", "Conflicts", "Provides", "Pre-Depends"):
            self.assertNotIn(field + ":", CONTROL_TEMPLATE)
        paths = [path for _, path, _ in build_deb.ROLE_FILES]
        self.assertIn("/usr/bin/comgu5-desktop", paths)
        self.assertIn("/usr/share/applications/com.comgu.v5.desktop", paths)
        self.assertIn("/usr/share/doc/comgu5/copyright", paths)
        self.assertNotIn("/usr/lib/comgu5/comgu5-core", paths)
        self.assertFalse((HERE / "postinst").exists())
        self.assertFalse((HERE / "prerm").exists())


if __name__ == "__main__":
    unittest.main()
