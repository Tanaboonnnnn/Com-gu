#!/usr/bin/env python3
"""Build the provisional Ubuntu 24.04 amd64 comgu5 .deb from the qualified desktop ELFs.

Linux x86_64 only, non-root, stock dpkg-deb/dpkg-shlibdeps/readelf. It never
installs, launches, uploads or retains anything beyond the requested output
and optional receipt. The desktop ELF (which hosts the Core runtime
in-process) and the CUA driver sidecar ELF are statically re-qualified and
their merged derived Depends must match the qualified Depends recorded in
control.in.
"""
import argparse
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import tomllib

PACKAGE = "comgu5"
ARCHITECTURE = "amd64"
LEGACY_PACKAGE = "comgu"
LEGACY_APP_ID = "com.comgu.app"
DESKTOP_EXEC = "/usr/bin/comgu5-desktop"
CUA_DRIVER_EXEC = "/usr/bin/comgu-cua-driver"
DESKTOP_PATH = "/usr/share/applications/com.comgu.v5.desktop"
ICON_NAME = "com.comgu.v5.desktop"
ICON_PATH = f"/usr/share/icons/hicolor/256x256/apps/{ICON_NAME}.png"
ICON_SOURCE = "apps/desktop-linux-v5/icons/icon.png"
ICON_SHA256 = "0f83df33d1c0c56b6c5315663b9c931adeb7208f37e442e0d4d6ef542811c391"
COPYRIGHT_PATH = "/usr/share/doc/comgu5/copyright"
PROVIDER_ROOT = "/usr/lib/comgu5/provider"
PROVIDER_ROLES = (
    ("openai-client", "tunnel-client", 0o755),
    ("openai-cloudflared", "cloudflared", 0o755),
    ("openai-cloudflared-manifest", "cloudflared-manifest.json", 0o644),
    ("openai-provider-notices", "openai-provider-notices.txt", 0o644),
)
ROLE_FILES = (
    ("desktop", DESKTOP_EXEC, 0o755),
    ("cua-driver", CUA_DRIVER_EXEC, 0o755),
    ("desktop-entry", DESKTOP_PATH, 0o644),
    ("legal-data", COPYRIGHT_PATH, 0o644),
    ("desktop-icon", ICON_PATH, 0o644),
    *((role, f"{PROVIDER_ROOT}/{name}", mode) for role, name, mode in PROVIDER_ROLES),
)
ALLOWED_CONTROL_FIELDS = (
    "Package",
    "Version",
    "Architecture",
    "Maintainer",
    "Installed-Size",
    "Depends",
    "Section",
    "Priority",
    "Description",
)
FORBIDDEN_CONTROL_FIELDS = (
    "Provides",
    "Conflicts",
    "Replaces",
    "Breaks",
    "Pre-Depends",
    "Recommends",
    "Suggests",
    "Enhances",
    "Built-Using",
    "Static-Built-Using",
)
DESKTOP_KEYS = {
    "Type": "Application",
    "Name": "ComGu 5",
    "Comment": "ComGu 5 native desktop",
    "Exec": DESKTOP_EXEC,
    "TryExec": DESKTOP_EXEC,
    "Icon": ICON_NAME,
    "Terminal": "false",
    "DBusActivatable": "false",
    "Categories": "Utility;",
}
FIXED_MTIME = 1704067200
MAX_ELF = 128 * 1024 * 1024
MAX_TOOL_OUTPUT = 1024 * 1024
MAX_STATUS = 8 * 1024 * 1024
VERSION_RE = re.compile(r"^[0-9][0-9A-Za-z.+~:-]{0,63}$")
MAINTAINER_RE = re.compile(
    r"^[A-Za-z0-9][A-Za-z0-9 .'+-]{0,63} <[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}>$"
)
PLACEHOLDER_RE = re.compile(r"@[A-Z_]+@")


class Refused(Exception):
    pass


def need(ok, code):
    if not ok:
        raise Refused(code)


def repo_root():
    return Path(__file__).resolve().parents[4]


def load_qualify(root):
    path = root / "scripts/rewrite/linux-roles/qualify.py"
    need(path.is_file() and not path.is_symlink(), "QUALIFY_SOURCE_MISSING")
    spec = importlib.util.spec_from_file_location("comgu_linux_role_qualify", path)
    need(spec is not None and spec.loader is not None, "QUALIFY_SOURCE_MISSING")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def read_text_lf(path, code):
    raw = path.read_bytes()
    need(not raw.startswith(b"\xef\xbb\xbf") and b"\r" not in raw, code)
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError:
        raise Refused(code) from None


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def parse_depends_items(value, qualify):
    need(isinstance(value, str) and value != "" and value.strip() == value, "DEPENDS_SHAPE")
    items = []
    for raw in value.split(", "):
        need(qualify.DEP.fullmatch(raw) is not None, "DEPENDS_SHAPE")
        if " (" in raw:
            name, rest = raw.split(" (", 1)
            need(rest.endswith(")"), "DEPENDS_SHAPE")
            op, version = rest[:-1].split(" ", 1)
        else:
            name, op, version = raw, None, None
        need(name not in (LEGACY_PACKAGE, PACKAGE), "DEPENDS_LEGACY_OR_SELF")
        items.append((name, op, version))
    need(len({item[0] for item in items}) == len(items), "DEPENDS_DUPLICATE")
    return items


def format_depends_item(name, op, version):
    return name if op is None else f"{name} ({op} {version})"


DEB_VERSION_RE = re.compile(r"^(?:[0-9]+:)?[0-9][0-9A-Za-z.+~:-]*$")


def _version_order(char):
    if char == "~":
        return -1
    if char == "":
        return 0
    if "0" <= char <= "9":
        return 0
    if ("a" <= char <= "z") or ("A" <= char <= "Z"):
        return ord(char)
    return ord(char) + 256


def _verrevcmp(left, right):
    i = j = 0
    while i < len(left) or j < len(right):
        first_diff = 0
        while (i < len(left) and not ("0" <= left[i] <= "9")) or (
            j < len(right) and not ("0" <= right[j] <= "9")
        ):
            ac = _version_order(left[i]) if i < len(left) else 0
            bc = _version_order(right[j]) if j < len(right) else 0
            if ac != bc:
                return ac - bc
            i += 1
            j += 1
        while i < len(left) and left[i] == "0":
            i += 1
        while j < len(right) and right[j] == "0":
            j += 1
        while (
            i < len(left)
            and "0" <= left[i] <= "9"
            and j < len(right)
            and "0" <= right[j] <= "9"
        ):
            if first_diff == 0:
                first_diff = ord(left[i]) - ord(right[j])
            i += 1
            j += 1
        if i < len(left) and "0" <= left[i] <= "9":
            return 1
        if j < len(right) and "0" <= right[j] <= "9":
            return -1
        if first_diff != 0:
            return first_diff
    return 0


def _split_version(version):
    need(
        isinstance(version, str) and DEB_VERSION_RE.fullmatch(version) is not None,
        "DEPENDS_CONFLICT",
    )
    epoch = 0
    rest = version
    if ":" in rest:
        head, rest = rest.split(":", 1)
        need(
            head != "" and all("0" <= char <= "9" for char in head) and rest != "",
            "DEPENDS_CONFLICT",
        )
        epoch = int(head)
    if "-" in rest:
        upstream, revision = rest.rsplit("-", 1)
        need(upstream != "" and revision != "" and ":" not in revision, "DEPENDS_CONFLICT")
    else:
        upstream, revision = rest, "0"
    need(upstream != "", "DEPENDS_CONFLICT")
    return epoch, upstream, revision


def compare_versions(left, right):
    left_epoch, left_upstream, left_revision = _split_version(left)
    right_epoch, right_upstream, right_revision = _split_version(right)
    if left_epoch != right_epoch:
        return -1 if left_epoch < right_epoch else 1
    result = _verrevcmp(left_upstream, right_upstream)
    if result != 0:
        return -1 if result < 0 else 1
    result = _verrevcmp(left_revision, right_revision)
    if result != 0:
        return -1 if result < 0 else 1
    return 0


def merge_depends(qualify, *values):
    merged = {}
    for value in values:
        for name, op, version in parse_depends_items(value, qualify):
            existing = merged.get(name)
            if existing is None:
                merged[name] = (op, version)
            elif existing == (op, version):
                continue
            elif existing[0] is None:
                merged[name] = (op, version)
            elif op is None:
                continue
            elif existing[0] == ">=" and op == ">=":
                if compare_versions(version, existing[1]) > 0:
                    merged[name] = (op, version)
            else:
                raise Refused("DEPENDS_CONFLICT")
    return ", ".join(
        format_depends_item(name, *merged[name]) for name in sorted(merged)
    )


def installed_size_kib(sizes):
    need(len(sizes) > 0 and all(isinstance(size, int) and size > 0 for size in sizes), "INSTALLED_SIZE")
    total = sum((size + 1023) // 1024 for size in sizes)
    need(total > 0, "INSTALLED_SIZE")
    return total


def parse_control_fields(text):
    need("\r" not in text and not text.startswith("\ufeff"), "CONTROL_ENCODING")
    lines = text.split("\n")
    need(len(lines) >= 2 and lines[-1] == "", "CONTROL_TRAILING_NEWLINE")
    fields = []
    current = None
    for line in lines[:-1]:
        need(line != "", "CONTROL_BLANK_LINE")
        if line[0] in " \t":
            need(current is not None, "CONTROL_CONTINUATION")
            current[1].append(line)
        else:
            need(":" in line, "CONTROL_FIELD")
            key, value = line.split(":", 1)
            need(re.fullmatch(r"[A-Za-z0-9-]+", key) is not None, "CONTROL_FIELD")
            need(value == "" or value.startswith(" "), "CONTROL_FIELD")
            current = (key, [value[1:] if value.startswith(" ") else ""])
            fields.append(current)
    need(len({key for key, _ in fields}) == len(fields), "CONTROL_DUPLICATE_FIELD")
    return fields


def field_map(fields):
    return {key: "\n".join(lines) for key, lines in fields}


def render_control(template, version, maintainer, derived_depends, installed_size, qualify):
    need(VERSION_RE.fullmatch(version) is not None, "VERSION_SHAPE")
    need(MAINTAINER_RE.fullmatch(maintainer) is not None, "MAINTAINER_SHAPE")
    need(isinstance(installed_size, int) and installed_size > 0, "INSTALLED_SIZE")
    need("\r" not in template and not template.startswith("\ufeff"), "CONTROL_ENCODING")
    rendered = (
        template.replace("@VERSION@", version)
        .replace("@MAINTAINER@", maintainer)
        .replace("@INSTALLED_SIZE@", str(installed_size))
    )
    need(PLACEHOLDER_RE.search(rendered) is None, "CONTROL_UNRESOLVED_PLACEHOLDER")
    fields = parse_control_fields(rendered)
    keys = [key for key, _ in fields]
    need(set(keys) == set(ALLOWED_CONTROL_FIELDS), "CONTROL_FIELDS")
    need(not any(key in FORBIDDEN_CONTROL_FIELDS for key in keys), "CONTROL_FORBIDDEN_FIELD")
    values = field_map(fields)
    need(values["Package"] == PACKAGE, "CONTROL_PACKAGE")
    need(values["Architecture"] == ARCHITECTURE, "CONTROL_ARCHITECTURE")
    need(VERSION_RE.fullmatch(values["Version"]) is not None, "VERSION_SHAPE")
    need(MAINTAINER_RE.fullmatch(values["Maintainer"]) is not None, "MAINTAINER_SHAPE")
    need(re.fullmatch(r"[1-9][0-9]{0,9}", values["Installed-Size"]) is not None, "INSTALLED_SIZE")
    recorded = merge_depends(qualify, values["Depends"])
    derived = merge_depends(qualify, derived_depends)
    need(recorded == derived, "DEPENDS_DRIFT")
    description = values["Description"].split("\n")
    need(len(description) >= 2 and description[0] != "", "CONTROL_DESCRIPTION")
    need(all(line.startswith(" ") and line.strip() != "" for line in description[1:]), "CONTROL_DESCRIPTION")
    return rendered


def validate_no_v4_paths(paths):
    for path in paths:
        need(
            isinstance(path, str)
            and path.startswith("/")
            and "//" not in path
            and "/./" not in path
            and "/../" not in path
            and not path.endswith("/"),
            "PATH_SHAPE",
        )
        need("/opt/comgu" not in path.lower(), "LEGACY_V4_PATH")
        for part in path.split("/")[1:]:
            lower = part.lower()
            need(
                lower not in (LEGACY_PACKAGE, "comgu.exe", LEGACY_APP_ID)
                and not lower.startswith(LEGACY_APP_ID + "."),
                "LEGACY_V4_PATH",
            )


def render_desktop_entry(template):
    need("\r" not in template and not template.startswith("\ufeff"), "DESKTOP_ENCODING")
    lines = template.split("\n")
    need(len(lines) >= 2 and lines[-1] == "", "DESKTOP_TRAILING_NEWLINE")
    need(lines[0] == "[Desktop Entry]", "DESKTOP_HEADER")
    entries = {}
    for line in lines[1:-1]:
        need(line != "" and "=" in line, "DESKTOP_FIELD")
        key, value = line.split("=", 1)
        need(key not in entries, "DESKTOP_DUPLICATE_KEY")
        entries[key] = value
    need(set(entries) == set(DESKTOP_KEYS), "DESKTOP_KEYS")
    for key, expected in DESKTOP_KEYS.items():
        need(entries[key] == expected, "DESKTOP_VALUE")
    need("%" not in entries["Exec"] and "%" not in entries["TryExec"], "DESKTOP_FIELD_CODE")
    validate_no_v4_paths([entries["Exec"], entries["TryExec"]])
    return template


def validate_role_contract(contract):
    need(contract.get("format") == "comgu-provisional-deb-role-metadata-v1", "CONTRACT_FORMAT")
    package = contract.get("package", {})
    need(package.get("provisionalName") == PACKAGE, "CONTRACT_PACKAGE")
    need(package.get("architecture") == ARCHITECTURE, "CONTRACT_ARCHITECTURE")
    need(package.get("legacyPackage") == LEGACY_PACKAGE, "CONTRACT_LEGACY")
    archive = contract.get("archive", {})
    directories = archive.get("directories", {})
    need(
        directories.get("mode") == "0755"
        and directories.get("uid") == 0
        and directories.get("gid") == 0,
        "CONTRACT_DIRECTORIES",
    )
    files = archive.get("files", [])
    need(
        isinstance(files, list)
        and len(files) == len(ROLE_FILES)
        and all(isinstance(entry, dict) for entry in files),
        "CONTRACT_FILES",
    )
    by_role = {entry.get("role"): entry for entry in files}
    need(set(by_role) == {role for role, _, _ in ROLE_FILES}, "CONTRACT_FILES")
    for role, path, mode in ROLE_FILES:
        entry = by_role[role]
        need(entry.get("path") == path, "CONTRACT_PATH")
        need(entry.get("kind") == "ordinary-file", "CONTRACT_KIND")
        need(entry.get("mode") == f"{mode:04o}", "CONTRACT_MODE")
        need(entry.get("uid") == 0 and entry.get("gid") == 0, "CONTRACT_OWNER")
    need(by_role["desktop"].get("targetAdmission") == "STATIC_QUALIFIED", "CONTRACT_ADMISSION")
    need(by_role["cua-driver"].get("targetAdmission") == "STATIC_QUALIFIED", "CONTRACT_ADMISSION")
    need(by_role["desktop-entry"].get("template") == "comgu5.desktop.in", "CONTRACT_TEMPLATE")
    need(by_role["legal-data"].get("source") == "copyright", "CONTRACT_COPYRIGHT")
    need(by_role["desktop-icon"].get("source") == ICON_SOURCE, "CONTRACT_ICON")
    for key in (
        "packageAuthoredMaintainerScripts",
        "packageAuthoredTriggers",
        "conffiles",
        "hostLifecycleFiles",
        "links",
        "packageGrantedPrivileges",
    ):
        need(archive.get(key) == [], "CONTRACT_FORBIDDEN_ARCHIVE")
    desktop = contract.get("desktopEntry", {})
    need(desktop.get("type") == "Application", "CONTRACT_DESKTOP")
    need(desktop.get("absoluteExec") == DESKTOP_EXEC, "CONTRACT_DESKTOP")
    need(desktop.get("absoluteTryExec") == DESKTOP_EXEC, "CONTRACT_DESKTOP")
    need(desktop.get("arguments") == [] and desktop.get("handlers") == [], "CONTRACT_DESKTOP")
    need(desktop.get("dbusActivatable") is False, "CONTRACT_DESKTOP")
    need(desktop.get("terminal") is False, "CONTRACT_DESKTOP")
    need(desktop.get("icon") == ICON_NAME, "CONTRACT_ICON")
    need(desktop.get("mayStartCore") is True, "CONTRACT_DESKTOP")
    validate_no_v4_paths([path for _, path, _ in ROLE_FILES])


def checked_icon(root):
    # Fixed checkout resource: no package-builder argument or runtime path override.
    path = root / ICON_SOURCE
    st = path.lstat()
    need(stat.S_ISREG(st.st_mode) and st.st_uid == os.geteuid()
         and 0 < st.st_size <= 512 * 1024, "ICON_FILE")
    raw = path.read_bytes()
    need(len(raw) == st.st_size and sha256_bytes(raw) == ICON_SHA256, "ICON_DIGEST")
    need(raw[:16] == b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"
         and raw[16:24] == b"\x00\x00\x01\x00" * 2, "ICON_FORMAT")
    return raw


def product_version(root):
    versions = {}
    for rel in (
        "apps/desktop-linux-v5/Cargo.toml",
        "apps/desktop-windows-v5/Cargo.toml",
    ):
        manifest = tomllib.loads((root / rel).read_text(encoding="utf-8"))
        versions[rel] = manifest["package"]["version"]
    for rel in (
        "apps/desktop-linux-v5/tauri.conf.json",
        "apps/desktop-windows-v5/tauri.conf.json",
    ):
        config = json.loads((root / rel).read_text(encoding="utf-8"))
        versions[rel] = config["version"]
    need(len(set(versions.values())) == 1, "PRODUCT_VERSION_MISMATCH")
    version = next(iter(versions.values()))
    need(VERSION_RE.fullmatch(version) is not None, "VERSION_SHAPE")
    return version


def validate_host():
    need(sys.platform == "linux" and platform.machine() == "x86_64", "HOST_NOT_LINUX_X86_64")
    need(os.geteuid() != 0, "HOST_ROOT_REFUSED")


def validate_private_dir(path, code):
    st = path.lstat()
    need(
        stat.S_ISDIR(st.st_mode)
        and st.st_uid == os.geteuid()
        and stat.S_IMODE(st.st_mode) == 0o700,
        code,
    )


def validate_inputs(desktop, cua_driver, sysroot, admindir, scratch, qualify):
    validate_private_dir(sysroot, "SYSROOT_DIR")
    validate_private_dir(admindir, "ADMINDIR_DIR")
    status_path = admindir / "status"
    st = status_path.lstat()
    need(
        stat.S_ISREG(st.st_mode)
        and st.st_uid == os.geteuid()
        and st.st_nlink == 1
        and 0 < st.st_size <= MAX_STATUS,
        "ADMINDIR_STATUS",
    )
    known_packages = qualify.package_names(status_path.read_text(encoding="utf-8"))
    need(len(known_packages) >= 425, "ADMINDIR_STATUS_PACKAGES")
    desktop_elf = qualify.inspect_elf(desktop, scratch)
    need(
        all(library in desktop_elf["needed"] for library in qualify.GUI_LIBRARIES),
        "DESKTOP_GUI",
    )
    cua_driver_elf = qualify.inspect_elf(cua_driver, scratch)
    return desktop_elf, cua_driver_elf, known_packages


def copy_verified(source, dest, expected_sha256, expected_bytes):
    fd = os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK)
    try:
        before = os.fstat(fd)
        need(
            stat.S_ISREG(before.st_mode)
            and before.st_uid == os.geteuid()
            and before.st_size == expected_bytes,
            "SOURCE_DRIFT",
        )
        digest = hashlib.sha256()
        total = 0
        with os.fdopen(fd, "rb", closefd=False) as stream, open(dest, "wb") as out:
            while chunk := stream.read(1024 * 1024):
                total += len(chunk)
                need(total <= expected_bytes, "SOURCE_DRIFT")
                digest.update(chunk)
                out.write(chunk)
        after = os.fstat(fd)
        need(
            total == expected_bytes and digest.hexdigest() == expected_sha256,
            "SOURCE_DRIFT",
        )
        need(
            (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns, before.st_ctime_ns)
            == (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns, after.st_ctime_ns),
            "SOURCE_DRIFT",
        )
    finally:
        os.close(fd)


def checked_provider_members(root, directory):
    validate_private_dir(directory, "PROVIDER_DIR")
    source = root / "scripts/rewrite/openai-provider-v0012.json"
    pins = json.loads(source.read_text(encoding="utf-8"))
    need(pins["version"] == "v0.0.12", "PROVIDER_VERSION")
    members = pins["targets"]["linux-amd64"]["payloads"]
    names = {name for _, name, _ in PROVIDER_ROLES}
    need(set(members) == names == {p.name for p in directory.iterdir()}, "PROVIDER_MEMBERS")
    for name in names:
        pin = members[name]
        st = (directory / name).lstat()
        need(stat.S_ISREG(st.st_mode) and st.st_nlink == 1 and st.st_uid == os.geteuid()
             and 0 < st.st_size == pin["bytes"] <= MAX_ELF
             and re.fullmatch(r"[0-9a-f]{64}", pin["sha256"]), "PROVIDER_SOURCE")
    return members


def check_static_provider_elf(path):
    # Independently check that our amd64 upstream pins have no extra runtime
    # dependencies to add to the qualified DEB Depends. Do not execute them.
    with path.open("rb") as stream:
        header = stream.read(64)
        need(len(header) == 64 and header[:7] == b"\x7fELF\x02\x01\x01"
             and int.from_bytes(header[18:20], "little") == 62, "PROVIDER_ELF")
        offset = int.from_bytes(header[32:40], "little")
        size = int.from_bytes(header[54:56], "little")
        count = int.from_bytes(header[56:58], "little")
        need(64 <= offset <= 4096 and size == 56 and 0 < count < 128, "PROVIDER_HEADERS")
        stream.seek(offset)
        records = stream.read(size * count)
        need(len(records) == size * count, "PROVIDER_HEADERS")
        types = {int.from_bytes(records[i:i + 4], "little") for i in range(0, len(records), size)}
        need(1 in types and not types.intersection({2, 3}), "PROVIDER_NOT_STATIC")


def write_staged(path, data, mode):
    path.write_bytes(data)
    os.chmod(path, mode)


def stage_package(
    scratch,
    desktop,
    desktop_elf,
    cua_driver,
    cua_driver_elf,
    control_text,
    desktop_text,
    copyright_bytes,
    icon_bytes,
    provider_dir,
    members,
):
    stage = scratch / "stage"
    need(not stage.exists() and not stage.is_symlink(), "STAGE_EXISTS")
    os.mkdir(stage, 0o755)
    for rel in (
        "DEBIAN",
        "usr",
        "usr/bin",
        "usr/lib",
        "usr/lib/comgu5",
        "usr/lib/comgu5/provider",
        "usr/share",
        "usr/share/applications",
        "usr/share/doc",
        "usr/share/doc/comgu5",
        "usr/share/icons",
        "usr/share/icons/hicolor",
        "usr/share/icons/hicolor/256x256",
        "usr/share/icons/hicolor/256x256/apps",
    ):
        directory = stage / rel
        directory.mkdir(mode=0o755)
        os.chmod(directory, 0o755)
    write_staged(stage / "DEBIAN/control", control_text.encode("utf-8"), 0o644)
    copy_verified(
        desktop,
        stage / DESKTOP_EXEC.lstrip("/"),
        desktop_elf["sha256"],
        desktop_elf["bytes"],
    )
    os.chmod(stage / DESKTOP_EXEC.lstrip("/"), 0o755)
    copy_verified(
        cua_driver,
        stage / CUA_DRIVER_EXEC.lstrip("/"),
        cua_driver_elf["sha256"],
        cua_driver_elf["bytes"],
    )
    os.chmod(stage / CUA_DRIVER_EXEC.lstrip("/"), 0o755)
    write_staged(stage / DESKTOP_PATH.lstrip("/"), desktop_text.encode("utf-8"), 0o644)
    write_staged(stage / COPYRIGHT_PATH.lstrip("/"), copyright_bytes, 0o644)
    write_staged(stage / ICON_PATH.lstrip("/"), icon_bytes, 0o644)
    for _, name, mode in PROVIDER_ROLES:
        dest = stage / PROVIDER_ROOT.lstrip("/") / name
        pin = members[name]
        copy_verified(provider_dir / name, dest, pin["sha256"], pin["bytes"])
        os.chmod(dest, mode)
        if mode == 0o755:
            check_static_provider_elf(dest)
    for current, dirs, files in os.walk(stage, topdown=False):
        for name in files + dirs:
            os.utime(Path(current) / name, (FIXED_MTIME, FIXED_MTIME), follow_symlinks=False)
    os.utime(stage, (FIXED_MTIME, FIXED_MTIME))
    expected = {
        "DEBIAN/control": (0o644, control_text.encode("utf-8")),
        DESKTOP_EXEC.lstrip("/"): (0o755, None),
        CUA_DRIVER_EXEC.lstrip("/"): (0o755, None),
        DESKTOP_PATH.lstrip("/"): (0o644, desktop_text.encode("utf-8")),
        COPYRIGHT_PATH.lstrip("/"): (0o644, copyright_bytes),
        ICON_PATH.lstrip("/"): (0o644, icon_bytes),
    }
    for _, name, mode in PROVIDER_ROLES:
        expected[f"{PROVIDER_ROOT.lstrip('/')}/{name}"] = (mode, None)
    observed = {}
    for current, dirs, files in os.walk(stage):
        for name in dirs:
            path = Path(current) / name
            st = path.lstat()
            need(
                stat.S_ISDIR(st.st_mode)
                and stat.S_IMODE(st.st_mode) == 0o755
                and st.st_uid == os.geteuid(),
                "STAGE_DIRECTORY",
            )
        for name in files:
            path = Path(current) / name
            rel = path.relative_to(stage).as_posix()
            need(rel in expected, "STAGE_EXTRA_FILE")
            st = path.lstat()
            need(
                stat.S_ISREG(st.st_mode)
                and stat.S_IMODE(st.st_mode) == expected[rel][0]
                and st.st_uid == os.geteuid(),
                "STAGE_FILE",
            )
            observed[rel] = path
    need(set(observed) == set(expected), "STAGE_MISSING_FILE")
    for rel, (_, data) in expected.items():
        if data is not None:
            need(observed[rel].read_bytes() == data, "STAGE_DRIFT")
    return stage


def run_tool(argv, cwd, env, timeout, limit=MAX_TOOL_OUTPUT):
    result = subprocess.run(
        argv,
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
        check=False,
    )
    need(
        result.returncode == 0
        and len(result.stdout) <= limit
        and len(result.stderr) <= MAX_TOOL_OUTPUT,
        "TOOL_FAILED",
    )
    return result.stdout


def tar_member_name(member):
    name = member.name[2:] if member.name.startswith("./") else member.name
    name = name.rstrip("/")
    if name == ".":
        return ""
    return name


def verify_control_tar(control_tar, expected_control):
    with tarfile.open(fileobj=io.BytesIO(control_tar), mode="r:") as archive:
        names = []
        for member in archive.getmembers():
            name = tar_member_name(member)
            if name == "":
                need(member.isdir(), "READBACK_CONTROL_MEMBER")
                continue
            need(member.isfile() and name == "control", "READBACK_CONTROL_MEMBER")
            names.append(name)
            need(member.mode == 0o644 and member.uid == 0 and member.gid == 0, "READBACK_CONTROL_MODE")
            stream = archive.extractfile(member)
            need(stream is not None, "READBACK_CONTROL_MEMBER")
            need(stream.read() == expected_control.encode("utf-8"), "READBACK_CONTROL_BYTES")
        need(names == ["control"], "READBACK_CONTROL_MEMBERS")


def verify_data_tar(data_tar, expected_files):
    observed_files = {}
    observed_dirs = set()
    with tarfile.open(fileobj=io.BytesIO(data_tar), mode="r:") as archive:
        for member in archive.getmembers():
            name = tar_member_name(member)
            if member.isdir():
                need(name not in observed_dirs, "READBACK_DUPLICATE_MEMBER")
                observed_dirs.add(name)
                need(member.mode == 0o755 and member.uid == 0 and member.gid == 0, "READBACK_DIRECTORY")
                continue
            need(member.isfile(), "READBACK_NONREGULAR_MEMBER")
            need(name not in observed_files, "READBACK_DUPLICATE_MEMBER")
            need(name in expected_files, "READBACK_EXTRA_MEMBER")
            mode, expected_sha, expected_bytes = expected_files[name]
            need(
                member.mode == mode
                and member.uid == 0
                and member.gid == 0
                and member.size == expected_bytes,
                "READBACK_FILE_META",
            )
            stream = archive.extractfile(member)
            need(stream is not None, "READBACK_FILE")
            digest = hashlib.sha256()
            total = 0
            while chunk := stream.read(1024 * 1024):
                total += len(chunk)
                need(total <= expected_bytes, "READBACK_FILE_BYTES")
                digest.update(chunk)
            need(total == expected_bytes and digest.hexdigest() == expected_sha, "READBACK_FILE_HASH")
            observed_files[name] = expected_bytes
    need(set(observed_files) == set(expected_files), "READBACK_MISSING_MEMBER")
    allowed_dirs = {""}
    for name in expected_files:
        parts = name.split("/")
        for index in range(1, len(parts)):
            allowed_dirs.add("/".join(parts[:index]))
    need(observed_dirs <= allowed_dirs, "READBACK_EXTRA_DIRECTORY")
    need(allowed_dirs <= observed_dirs, "READBACK_MISSING_DIRECTORY")


def readback_deb(deb, scratch, expected_control, expected_files, qualify):
    env = {
        "PATH": "/usr/bin:/bin",
        "LC_ALL": "C",
        "HOME": str(scratch),
        "SOURCE_DATE_EPOCH": str(FIXED_MTIME),
    }
    field_text = run_tool(
        ["/usr/bin/dpkg-deb", "--field", str(deb)], scratch, env, 60
    ).decode("utf-8")
    fields = field_map(parse_control_fields(field_text.rstrip("\n") + "\n"))
    need(set(fields) == set(ALLOWED_CONTROL_FIELDS), "READBACK_CONTROL_FIELDS")
    expected_fields = field_map(parse_control_fields(expected_control))
    for key in ALLOWED_CONTROL_FIELDS:
        need(fields[key] == expected_fields[key], "READBACK_CONTROL_VALUE")
    need(merge_depends(qualify, fields["Depends"]) == merge_depends(qualify, expected_fields["Depends"]), "READBACK_DEPENDS")

    control_tar = run_tool(
        ["/usr/bin/dpkg-deb", "--ctrl-tarfile", str(deb)], scratch, env, 60
    )
    verify_control_tar(control_tar, expected_control)

    data_tar = run_tool(
        ["/usr/bin/dpkg-deb", "--fsys-tarfile", str(deb)],
        scratch,
        env,
        120,
        limit=sum(entry[2] for entry in expected_files.values()) + 1024 * 1024,
    )
    verify_data_tar(data_tar, expected_files)
    return fields


def build(args):
    root = repo_root()
    qualify = load_qualify(root)
    validate_host()
    packaging = root / "native/packaging/linux-v5/ubuntu24-amd64"
    contract = json.loads((packaging / "role_contract.json").read_text(encoding="utf-8"))
    validate_role_contract(contract)
    control_template = read_text_lf(packaging / "control.in", "CONTROL_ENCODING")
    desktop_template = read_text_lf(packaging / "comgu5.desktop.in", "DESKTOP_ENCODING")
    desktop_text = render_desktop_entry(desktop_template)
    icon_bytes = checked_icon(root)
    copyright_path = (
        Path(os.path.abspath(args.copyright))
        if args.copyright
        else packaging / "copyright"
    )
    st = copyright_path.lstat()
    need(
        stat.S_ISREG(st.st_mode)
        and st.st_uid == os.geteuid()
        and 0 < st.st_size <= 1024 * 1024,
        "COPYRIGHT_FILE",
    )
    copyright_bytes = copyright_path.read_bytes()
    need(len(copyright_bytes) == st.st_size and b"\r" not in copyright_bytes, "COPYRIGHT_FILE")
    version = product_version(root)
    maintainer = args.maintainer
    need(MAINTAINER_RE.fullmatch(maintainer) is not None, "MAINTAINER_SHAPE")
    out = Path(os.path.abspath(args.out))
    need(out.parent.is_dir(), "OUTPUT_PARENT")
    need(not out.exists() and not out.is_symlink(), "OUTPUT_EXISTS")
    desktop = Path(os.path.abspath(args.desktop))
    cua_driver = Path(os.path.abspath(args.cua_driver))
    sysroot = Path(os.path.abspath(args.sysroot))
    admindir = Path(os.path.abspath(args.admindir))
    if args.scratch:
        scratch = Path(os.path.abspath(args.scratch))
        validate_private_dir(scratch, "SCRATCH_DIR")
        need(not any(scratch.iterdir()), "SCRATCH_NOT_EMPTY")
        owns_scratch = False
    else:
        scratch = Path(tempfile.mkdtemp(prefix="comgu5-deb-"))
        os.chmod(scratch, 0o700)
        owns_scratch = True
    try:
        desktop_elf, cua_driver_elf, known_packages = validate_inputs(
            desktop, cua_driver, sysroot, admindir, scratch, qualify
        )
        desktop_depends, desktop_warnings = qualify.derive(
            desktop, admindir, sysroot, scratch, known_packages
        )
        cua_driver_depends, cua_driver_warnings = qualify.derive(
            cua_driver, admindir, sysroot, scratch, known_packages
        )
        # The executable calls this one distribution-owned helper by absolute
        # path, so it cannot appear in readelf/shlibs dependencies.
        depends = merge_depends(qualify, desktop_depends, cua_driver_depends, "libsecret-tools")
        provider_dir = Path(os.path.abspath(args.provider_dir))
        members = checked_provider_members(root, provider_dir)
        installed_size = installed_size_kib(
            [
                desktop_elf["bytes"],
                cua_driver_elf["bytes"],
                len(desktop_text.encode("utf-8")),
                len(copyright_bytes),
                len(icon_bytes),
                *(pin["bytes"] for pin in members.values()),
            ]
        )
        control_text = render_control(
            control_template,
            version,
            maintainer,
            depends,
            installed_size,
            qualify,
        )
        stage = stage_package(
            scratch,
            desktop,
            desktop_elf,
            cua_driver,
            cua_driver_elf,
            control_text,
            desktop_text,
            copyright_bytes,
            icon_bytes,
            provider_dir,
            members,
        )
        env = {
            "PATH": "/usr/bin:/bin",
            "LC_ALL": "C",
            "HOME": str(scratch),
            "SOURCE_DATE_EPOCH": str(FIXED_MTIME),
        }
        run_tool(
            [
                "/usr/bin/dpkg-deb",
                "--root-owner-group",
                "--build",
                str(stage),
                str(out),
            ],
            scratch,
            env,
            180,
        )
        need(out.is_file() and not out.is_symlink(), "OUTPUT_MISSING")
        expected_files = {
            DESKTOP_EXEC.lstrip("/"): (
                0o755,
                desktop_elf["sha256"],
                desktop_elf["bytes"],
            ),
            CUA_DRIVER_EXEC.lstrip("/"): (
                0o755,
                cua_driver_elf["sha256"],
                cua_driver_elf["bytes"],
            ),
            DESKTOP_PATH.lstrip("/"): (
                0o644,
                sha256_bytes(desktop_text.encode("utf-8")),
                len(desktop_text.encode("utf-8")),
            ),
            COPYRIGHT_PATH.lstrip("/"): (
                0o644,
                sha256_bytes(copyright_bytes),
                len(copyright_bytes),
            ),
            ICON_PATH.lstrip("/"): (0o644, sha256_bytes(icon_bytes), len(icon_bytes)),
        }
        for _, name, mode in PROVIDER_ROLES:
            pin = members[name]
            expected_files[f"{PROVIDER_ROOT.lstrip('/')}/{name}"] = (mode, pin["sha256"], pin["bytes"])
        readback_deb(out, scratch, control_text, expected_files, qualify)
        deb_bytes = out.read_bytes()
        receipt = {
            "format": "comgu5-deb-build-receipt-v1",
            "package": PACKAGE,
            "version": version,
            "architecture": ARCHITECTURE,
            "maintainer": maintainer,
            "depends": depends,
            "installed_size_kib": installed_size,
            "roles": {
                **{role: {**members[name], "component": "openai/tunnel-client", "version": "v0.0.12"}
                   for role, name, _ in PROVIDER_ROLES},
                "desktop": {
                    "bytes": desktop_elf["bytes"],
                    "sha256": desktop_elf["sha256"],
                    "depends": desktop_depends,
                    "warnings": desktop_warnings,
                },
                "cua-driver": {
                    "bytes": cua_driver_elf["bytes"],
                    "sha256": cua_driver_elf["sha256"],
                    "depends": cua_driver_depends,
                    "warnings": cua_driver_warnings,
                },
            },
            "files": [
                {
                    "path": path,
                    "mode": f"{mode:04o}",
                    "bytes": expected_files[path.lstrip("/")][2],
                    "sha256": expected_files[path.lstrip("/")][1],
                }
                for _, path, mode in ROLE_FILES
            ],
            "deb": {
                "path": str(out),
                "bytes": len(deb_bytes),
                "sha256": sha256_bytes(deb_bytes),
            },
            "effects": {
                "packageBuild": "RUN",
                "packageReadback": "RUN",
                "install": "NOT_RUN",
                "applicationRun": "NOT_RUN",
                "artifactRetention": "REQUESTED_OUTPUT_ONLY",
            },
        }
        text = json.dumps(receipt, indent=2, sort_keys=True) + "\n"
        if args.receipt:
            Path(os.path.abspath(args.receipt)).write_bytes(text.encode("utf-8"))
        return text
    finally:
        if owns_scratch:
            shutil.rmtree(scratch, ignore_errors=True)


def parse_args(argv):
    parser = argparse.ArgumentParser(
        description="Build the provisional Ubuntu 24.04 amd64 comgu5 .deb."
    )
    parser.add_argument("--desktop", required=True)
    parser.add_argument("--cua-driver", required=True)
    parser.add_argument("--provider-dir", required=True)
    parser.add_argument("--sysroot", required=True)
    parser.add_argument("--admindir", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--maintainer", required=True)
    parser.add_argument("--copyright")
    parser.add_argument("--scratch")
    parser.add_argument("--receipt")
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_args(sys.argv[1:] if argv is None else argv)
    try:
        sys.stdout.write(build(args))
        return 0
    except Refused as error:
        print(f"COMGU5_DEB_REFUSED::{error}", file=sys.stderr)
        return 77
    except subprocess.TimeoutExpired:
        print("COMGU5_DEB_REFUSED::TOOL_TIMEOUT", file=sys.stderr)
        return 77
    except Exception as error:
        if type(error).__name__ == "Refused":
            print(f"COMGU5_DEB_REFUSED::{error}", file=sys.stderr)
            return 77
        raise


if __name__ == "__main__":
    raise SystemExit(main())
