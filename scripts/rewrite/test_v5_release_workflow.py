#!/usr/bin/env python3
"""Static checks for .github/workflows/v5-release.yml and its release notes.

Pure source-level checks: YAML parse, step parity with the reviewed ci.yml
Linux steps, source pins, bash syntax, the generated-path worktree filter and
the no-publish boundary. No network, no hosted run and no artifact build.
"""
import hashlib
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = ROOT / ".github/workflows/v5-release.yml"
CI = ROOT / ".github/workflows/ci.yml"
NOTES = ROOT / "docs/rewrite/RELEASE_NOTES_V5.md"
PROTOTYPE = ROOT / "scripts/rewrite/windows-product-msi-prototype.ps1"
BUNDLE = ROOT / "scripts/rewrite/v5-release-bundle.mjs"
MSI_READBACK = ROOT / "native/packaging/windows-v5/verify_product_msi_readback.mjs"
MSI_PROTOTYPE_TOOLS = ROOT / "native/packaging/windows-v5/ProductMsiPrototypeTools.cs"

LINUX_STEPS = (
    "Authenticate and freeze Noble base main and universe metadata; no package payload",
    "Verify Noble base plan, payloads or read-only ABI layout in the reviewed mode",
    "Build and qualify the real Linux Desktop role against the verified private sysroot",
)


def load(path):
    return yaml.safe_load(path.read_text(encoding="utf-8"))


def triggers(doc):
    value = doc.get("on")
    if value is None:
        value = doc.get(True)
    return value


def steps_by_name(job):
    return {step.get("name"): step for step in job["steps"] if step.get("name")}


def sha256_file(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def heredoc_pins(script, marker):
    pattern = re.compile(
        r"sha256sum --check --strict --status <<'" + re.escape(marker) + r"'\n"
        r"((?:[a-f0-9]{64}  [A-Za-z0-9_./-]+\n)+)" + re.escape(marker) + r"\n"
    )
    match = pattern.search(script)
    if not match:
        raise AssertionError(f"missing {marker} heredoc")
    pins = {}
    for line in match.group(1).splitlines():
        digest, name = line.split("  ", 1)
        pins[name] = digest
    return pins


class ReleaseWorkflowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.doc = load(WORKFLOW)
        cls.ci = load(CI)
        cls.jobs = cls.doc["jobs"]
        cls.ci_linux = steps_by_name(cls.ci["jobs"]["v5-ubuntu-home-link"])
        cls.windows = cls.jobs["v5-windows-core-link-only"]
        cls.linux = cls.jobs["linux-x64"]
        cls.macos = cls.jobs["macos-arm64-not-run"]
        cls.draft = cls.jobs["draft-release"]
        cls.linux_steps = steps_by_name(cls.linux)

    def test_yaml_and_triggers(self):
        self.assertEqual(self.doc["name"], "v5 release (draft)")
        self.assertIn("v5 release ·", self.doc["run-name"])
        self.assertNotIn("draft", self.doc["run-name"])
        on = triggers(self.doc)
        self.assertIn("workflow_dispatch", on)
        inputs = on["workflow_dispatch"]["inputs"]
        self.assertEqual(set(inputs), {"release_tag", "create_draft_release", "deb_maintainer"})
        self.assertEqual(inputs["release_tag"]["default"], "comgu5-5.0.1")
        self.assertFalse(inputs["release_tag"]["default"].startswith("v"))
        self.assertIs(inputs["create_draft_release"]["default"], True)
        self.assertEqual(
            inputs["deb_maintainer"]["default"],
            "ComGu 5 Maintainers <noreply@example.invalid>",
        )
        self.assertIn("push", on)
        self.assertEqual(on["push"]["branches"], ["rewrite/v5-native"])
        self.assertEqual(on["push"]["paths"], [".github/workflows/v5-release.yml"])
        self.assertNotIn("tags", on["push"])
        self.assertNotIn("schedule", on)
        self.assertNotIn("pull_request", on)

    def test_permissions_and_concurrency(self):
        self.assertEqual(self.doc["permissions"], {"contents": "read"})
        self.assertEqual(self.doc["concurrency"]["cancel-in-progress"], False)
        writers = [
            name
            for name, job in self.jobs.items()
            if job.get("permissions", {}).get("contents") == "write"
        ]
        self.assertEqual(writers, ["draft-release"])
        for name, job in self.jobs.items():
            if name != "draft-release":
                self.assertEqual(job.get("permissions"), {"contents": "read"}, name)

    def test_windows_job_envelope(self):
        self.assertEqual(self.windows["name"], "Windows x64 — ComGu 5 MSI")
        self.assertEqual(self.windows["runs-on"], "windows-2025")
        condition = self.windows["if"]
        for token in (
            "github.repository == 'Tanaboonnnnn/Com-gu'",
            "toJSON(github.event.repository.private) == 'false'",
            "github.ref == 'refs/heads/rewrite/v5-native'",
            "github.event_name == 'workflow_dispatch'",
            "github.run_attempt == '1'",
            "github.workflow_sha == github.sha",
        ):
            self.assertIn(token, condition)
        steps = self.windows["steps"]
        prototype = next(step for step in steps if step.get("id") == "msi")
        self.assertEqual(
            prototype["env"]["COMGU_WINDOWS_PRODUCT_MSI_SELECTOR"],
            "product-msi:${{ github.sha }}",
        )
        self.assertIn(sha256_file(PROTOTYPE), prototype["run"])
        self.assertIn("windows-product-msi-prototype.ps1", prototype["run"])
        self.assertIn("PRODUCT_MSI_STATIC_PASS", steps[2]["run"])
        self.assertIn("role_count=2", steps[2]["run"])
        self.assertIn("generate-sbom.mjs", steps[2]["run"])
        self.assertIn("--msi-sha256", steps[2]["run"])
        self.assertIn("--msi-bytes", steps[2]["run"])
        upload = steps[-1]
        self.assertTrue(upload["uses"].startswith("actions/upload-artifact@"))
        self.assertEqual(upload["with"]["name"], "comgu5-windows-x64-msi")
        self.assertEqual(upload["with"]["if-no-files-found"], "error")

    def test_windows_msi_role_count_matches_the_emitter(self):
        def role_counts(text):
            return set(re.findall(r"role_count=(\d+)", text))

        emitted = role_counts(MSI_READBACK.read_text(encoding="utf-8"))
        self.assertEqual(len(emitted), 1, "verify_product_msi_readback.mjs role_count")
        self.assertEqual(
            role_counts(MSI_PROTOTYPE_TOOLS.read_text(encoding="utf-8")),
            emitted,
            "ProductMsiPrototypeTools.cs role_count",
        )
        self.assertEqual(
            role_counts(BUNDLE.read_text(encoding="utf-8")),
            emitted,
            "v5-release-bundle.mjs role_count",
        )
        steps = self.windows["steps"]
        self.assertEqual(
            role_counts(steps[2]["run"]),
            emitted,
            "v5-release.yml collect step role_count must match the MSI prototype emitter",
        )

    def test_linux_job_envelope_and_step_parity(self):
        self.assertEqual(self.linux["name"], "Linux x64 — Ubuntu 24.04 amd64 .deb")
        self.assertEqual(self.linux["runs-on"], "ubuntu-24.04")
        condition = self.linux["if"]
        for token in (
            "github.repository == 'Tanaboonnnnn/Com-gu'",
            "github.ref == 'refs/heads/rewrite/v5-native'",
            "github.event_name == 'workflow_dispatch'",
            "github.run_attempt == '1'",
            "github.workflow_sha == github.sha",
        ):
            self.assertIn(token, condition)
        names = [step.get("name") for step in self.linux["steps"]]
        self.assertEqual(names[0], LINUX_STEPS[0])
        self.assertEqual(names[1], "Check out the reviewed source")
        self.assertEqual(names[2], LINUX_STEPS[1])
        self.assertEqual(names[3], LINUX_STEPS[2])
        self.assertEqual(names[4], "Build the Ubuntu 24.04 amd64 .deb, receipt and SBOM")
        for name in LINUX_STEPS:
            self.assertEqual(
                self.linux_steps[name]["run"],
                self.ci_linux[name]["run"],
                f"{name} drifted from the reviewed ci.yml step",
            )
        closure = self.linux_steps[LINUX_STEPS[1]]
        self.assertEqual(closure["env"]["NOBLE_ACQUIRE_ONLY"], "true")
        self.assertEqual(closure["env"]["NOBLE_LAYOUT_ONLY"], "true")
        self.assertEqual(
            closure["env"]["NOBLE_CLOSURE_RECEIPT_SHA"],
            "${{ steps.noble_closure_inputs.outputs.receipt_sha256 }}",
        )
        self.assertEqual(
            self.linux_steps[LINUX_STEPS[0]]["id"], "noble_closure_inputs"
        )
        deb = self.linux_steps["Build the Ubuntu 24.04 amd64 .deb, receipt and SBOM"]
        self.assertEqual(deb["env"]["DEB_MAINTAINER"], "${{ inputs.deb_maintainer }}")
        for token in (
            "native/packaging/linux-v5/ubuntu24-amd64/build-deb.sh",
            "--desktop \"$RUNNER_TEMP/comgu-linux-roles-build/target/release/comgu5-desktop\"",
            "--cua-driver \"$RUNNER_TEMP/comgu-linux-roles-build/target/release/comgu-cua-driver\"",
            "--sysroot \"$RUNNER_TEMP/comgu-noble-sysroot\"",
            "--admindir \"$RUNNER_TEMP/comgu-noble-dpkg\"",
            "--out \"$out/comgu5_5.0.1_amd64.deb\"",
            "--sbom \"$out/comgu5-linux-x64.cdx.json\"",
            "DEB_RECEIPT_CHECK",
            "SHA256SUMS.linux-x64",
        ):
            self.assertIn(token, deb["run"])
        qualify = self.linux_steps[LINUX_STEPS[2]]["run"]
        for token in (
            "-p comgu-cua-driver --bin comgu-cua-driver",
            "--cua-driver \"$scratch/target/release/comgu-cua-driver\"",
        ):
            self.assertIn(token, qualify)
        self.assertNotIn('test -z "$(git status', deb["run"])
        for token in (
            "LINUX_DEB_REFUSED::",
            "LINUX_DEB_GENERATED_IGNORED",
            "apps/desktop-linux-v5/gen",
            "WORKTREE_DIRTY",
            "BUILD_DEB_FAILED",
        ):
            self.assertIn(token, deb["run"])
        upload = self.linux["steps"][-1]
        self.assertTrue(upload["uses"].startswith("actions/upload-artifact@"))
        self.assertEqual(upload["with"]["name"], "comgu5-linux-x64-deb")

    def test_linux_deb_worktree_filter_ignores_only_generated_schemas(self):
        deb = self.linux_steps["Build the Ubuntu 24.04 amd64 .deb, receipt and SBOM"]["run"]
        match = re.search(r"grep -v -E '([^']+)'", deb)
        self.assertIsNotNone(match, "missing generated-path filter in the .deb step")
        pattern = re.compile(match.group(1))
        for ignored in (
            "?? apps/desktop-linux-v5/gen/",
            "?? apps/desktop-linux-v5/gen",
            "?? apps/desktop-linux-v5/gen/schemas/acl-manifests.json",
            "?? apps/desktop-linux-v5/gen/schemas/capabilities.json",
            "?? apps/desktop-linux-v5/gen/schemas/desktop-schema.json",
        ):
            self.assertTrue(pattern.search(ignored), ignored)
        for refused in (
            " M apps/desktop-linux-v5/src/main.rs",
            " M apps/desktop-linux-v5/gen/schemas/acl-manifests.json",
            "?? apps/desktop-linux-v5/gen-other/file",
            "?? apps/desktop-linux-v5/genx",
            "?? apps/desktop-linux-v5/src/other.rs",
        ):
            self.assertFalse(pattern.search(refused), refused)

    def test_linux_deb_worktree_check_behavior(self):
        bash = shutil.which("bash")
        if bash is None:
            self.skipTest("bash is not available on this host")
        deb = self.linux_steps["Build the Ubuntu 24.04 amd64 .deb, receipt and SBOM"]["run"]
        match = re.search(
            r'status="\$\(git status --porcelain --untracked-files=all\)".*?\nfi\n',
            deb,
            re.S,
        )
        self.assertIsNotNone(match, "missing worktree check in the .deb step")
        script = (
            "set -euo pipefail\n"
            "fail() { printf 'LINUX_DEB_REFUSED::%s\\n' \"$1\" >&2; exit 1; }\n"
            "git() { printf '%s\\n' \"$FAKE_GIT_STATUS\"; }\n"
            + match.group(0)
        )
        cases = (
            ("", 0, "", ""),
            (
                "?? apps/desktop-linux-v5/gen/schemas/acl-manifests.json\n"
                "?? apps/desktop-linux-v5/gen/schemas/capabilities.json",
                0,
                "LINUX_DEB_GENERATED_IGNORED",
                "",
            ),
            (
                " M apps/desktop-linux-v5/src/main.rs",
                1,
                "",
                "LINUX_DEB_REFUSED::WORKTREE_DIRTY",
            ),
            (
                "?? apps/desktop-linux-v5/gen-other/file",
                1,
                "",
                "LINUX_DEB_REFUSED::WORKTREE_DIRTY",
            ),
            (
                "?? apps/desktop-linux-v5/gen/schemas/acl-manifests.json\n"
                " M apps/desktop-linux-v5/src/main.rs",
                1,
                "",
                "LINUX_DEB_REFUSED::WORKTREE_DIRTY",
            ),
        )
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "worktree-check.sh"
            path.write_text(script, encoding="utf-8", newline="\n")
            for status, code, stdout_token, stderr_token in cases:
                env = dict(os.environ, FAKE_GIT_STATUS=status)
                result = subprocess.run(
                    [bash, str(path)],
                    capture_output=True,
                    text=True,
                    env=env,
                    check=False,
                )
                self.assertEqual(result.returncode, code, (status, result.stderr))
                if stdout_token:
                    self.assertIn(stdout_token, result.stdout, status)
                if stderr_token:
                    self.assertIn(stderr_token, result.stderr, status)
                    self.assertIn(status, result.stderr, status)
                if code == 0:
                    self.assertEqual(result.stderr, "", status)
                else:
                    self.assertEqual(result.stdout, "", status)

    def test_linux_deb_prints_stock_tool_diagnostics(self):
        deb = self.linux_steps["Build the Ubuntu 24.04 amd64 .deb, receipt and SBOM"]["run"]
        for tool in (
            "/usr/bin/dpkg-deb",
            "/usr/bin/dpkg-shlibdeps",
            "/usr/bin/dpkg-query",
            "/usr/bin/readelf",
            "/usr/bin/timeout",
        ):
            self.assertIn(tool, deb)
        self.assertIn("LINUX_DEB_STOCK_TOOL", deb)
        self.assertIn('/usr/bin/ls -l -- "$tool" || true', deb)
        self.assertLess(deb.index("LINUX_DEB_STOCK_TOOL"), deb.index("build-deb.sh"))

    def test_linux_deb_failure_markers_are_self_describing(self):
        deb = self.linux_steps["Build the Ubuntu 24.04 amd64 .deb, receipt and SBOM"]["run"]
        for marker in (
            "RUNNER_ENVIRONMENT",
            "RUNNER_OS_ARCH",
            "RUNNER_IMAGE:",
            "RUNNER_ROOT",
            "CHECKOUT_SHA:",
            "GIT_STATUS_FAILED",
            "WORKTREE_DIRTY",
            "OUTPUT_EXISTS",
            "SCRATCH_EXISTS",
            "BUILD_DEB_FAILED",
        ):
            self.assertIn(marker, deb)
        self.assertIn(
            "printf 'LINUX_DEB_REFUSED::WORKTREE_DIRTY\\n%s\\n' \"$status\" >&2", deb
        )
        self.assertIn("printf 'LINUX_DEB_GENERATED_IGNORED\\n%s\\n' \"$status\"", deb)

    def test_linux_heredoc_pins_match_files(self):
        for marker, expected_count in (("CLOSURE_REVIEWED_SOURCE", 11), ("ROLE_REVIEWED_SOURCE", 28)):
            script = "\n".join(step["run"] for step in self.linux["steps"] if "run" in step)
            pins = heredoc_pins(script, marker)
            self.assertEqual(len(pins), expected_count, marker)
            for relative, digest in pins.items():
                path = ROOT / relative
                self.assertTrue(path.is_file(), relative)
                self.assertEqual(sha256_file(path), digest, relative)

    def test_linux_inline_python_compiles(self):
        freeze = self.linux_steps[LINUX_STEPS[0]]["run"]
        match = re.search(
            r"<<'APT_CLOSURE_INPUTS_REVIEWED'\n(.*?)\nAPT_CLOSURE_INPUTS_REVIEWED\n",
            freeze,
            re.S,
        )
        self.assertIsNotNone(match)
        compile(match.group(1), "APT_CLOSURE_INPUTS_REVIEWED", "exec")
        deb = self.linux_steps["Build the Ubuntu 24.04 amd64 .deb, receipt and SBOM"]["run"]
        match = re.search(r"<<'DEB_RECEIPT_CHECK'\n(.*?)\nDEB_RECEIPT_CHECK\n", deb, re.S)
        self.assertIsNotNone(match)
        compile(match.group(1), "DEB_RECEIPT_CHECK", "exec")

    def test_macos_job_records_not_run_only(self):
        self.assertEqual(self.macos["runs-on"], "macos-15")
        scripts = "\n".join(step.get("run", "") for step in self.macos["steps"])
        for forbidden in ("cargo", "node ", "build-deb", "ComGu5.wxs", "tauri", "generate-sbom"):
            self.assertNotIn(forbidden, scripts)
        self.assertIn("NOT_RUN-macos-arm64.txt", scripts)
        self.assertIn("NOT_RUN: macOS arm64 packaging", scripts)
        upload = self.macos["steps"][-1]
        self.assertEqual(upload["with"]["name"], "comgu5-macos-arm64-not-run")

    def test_draft_release_job_is_draft_only(self):
        self.assertEqual(
            self.draft["needs"],
            ["v5-windows-core-link-only", "linux-x64", "macos-arm64-not-run"],
        )
        self.assertEqual(self.draft["permissions"], {"contents": "write"})
        scripts = "\n".join(step.get("run", "") for step in self.draft["steps"])
        self.assertIn("v5-release-bundle.mjs", scripts)
        self.assertIn("docs/rewrite/RELEASE_NOTES_V5.md", scripts)
        self.assertIn("sha256sum --check --strict SHA256SUMS.txt", scripts)
        for line in scripts.splitlines():
            if "gh release create" in line:
                self.assertIn("--draft", line)
            if "gh release edit" in line:
                self.assertIn("--draft", line)
        for forbidden in (
            "--latest",
            "--draft=false",
            "git push",
            "git tag",
            "gh workflow run",
            "gh api",
            "gh pr ",
        ):
            self.assertNotIn(forbidden, scripts)
        self.assertIn("DRAFT_RELEASE_NOT_CREATED", scripts)
        self.assertIn("DRAFT_RELEASE_SKIPPED", scripts)
        self.assertIn("DRAFT_RELEASE_READY", scripts)
        self.assertIn(
            "title='ComGu 5.0.1 — Windows x64 MSI, Ubuntu 24.04 amd64 .deb'",
            scripts,
        )
        self.assertNotIn("(draft —", scripts)
        self.assertNotIn('test -z "$(git status', scripts)
        self.assertIn("DRAFT_RELEASE_REFUSED::WORKTREE_DIRTY", scripts)
        self.assertIn("DRAFT_RELEASE_REFUSED::NOT_DRAFT", scripts)
        self.assertIn(
            "printf 'DRAFT_RELEASE_REFUSED::WORKTREE_DIRTY\\n%s\\n' \"$status\" >&2",
            scripts,
        )
        draft_step = next(
            step for step in self.draft["steps"] if step.get("name", "").startswith("Create or update")
        )
        self.assertEqual(draft_step["if"], "${{ inputs.create_draft_release }}")
        self.assertEqual(draft_step["env"]["GH_TOKEN"], "${{ github.token }}")
        self.assertEqual(draft_step["env"]["RELEASE_TAG"], "${{ inputs.release_tag }}")

    def test_no_input_interpolation_in_run_scripts(self):
        for name, job in self.jobs.items():
            for step in job["steps"]:
                script = step.get("run", "")
                self.assertNotIn("${{ inputs.", script, f"{name}: {step.get('name')}")

    def test_actions_are_commit_pinned(self):
        for name, job in self.jobs.items():
            for step in job["steps"]:
                uses = step.get("uses")
                if uses is None:
                    continue
                self.assertRegex(uses, r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+@[a-f0-9]{40}$", f"{name}: {uses}")

    def test_bash_steps_parse(self):
        bash = shutil.which("bash")
        if bash is None:
            self.skipTest("bash is not available on this host")
        checked = 0
        with tempfile.TemporaryDirectory() as temp:
            for name, job in self.jobs.items():
                for index, step in enumerate(job["steps"]):
                    script = step.get("run")
                    if script is None:
                        continue
                    shell = step.get("shell", "")
                    if shell.startswith("pwsh"):
                        continue
                    path = Path(temp) / f"{name}-{index}.sh"
                    path.write_text(script, encoding="utf-8", newline="\n")
                    result = subprocess.run(
                        [bash, "-n", str(path)],
                        capture_output=True,
                        text=True,
                        check=False,
                    )
                    self.assertEqual(
                        result.returncode,
                        0,
                        f"{name}: {step.get('name')}: {result.stderr}",
                    )
                    checked += 1
        self.assertGreaterEqual(checked, 8)

    def test_release_notes_public(self):
        self.assertTrue(NOTES.is_file())
        raw = NOTES.read_bytes()
        self.assertNotIn(b"\r", raw)
        self.assertFalse(raw.startswith(b"\xef\xbb\xbf"))
        text = raw.decode("utf-8")
        for token in (
            "# ComGu 5.0.1 — Windows x64 MSI, Ubuntu 24.04 amd64 .deb",
            "ComGu5.msi",
            "comgu5_5.0.1_amd64.deb",
            "SHA256SUMS.txt",
            "NOT_RUN",
            "macOS",
            "unsigned",
            "v4.1.7",
            "sudo apt install ./comgu5_5.0.1_amd64.deb",
        ):
            self.assertIn(token, text)
        self.assertNotIn("draft", text.lower())
        self.assertTrue(BUNDLE.is_file())


if __name__ == "__main__":
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ReleaseWorkflowTests)
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    if result.wasSuccessful():
        print(f"V5_RELEASE_WORKFLOW_TESTS_PASS {result.testsRun} cases")
    raise SystemExit(0 if result.wasSuccessful() else 1)
