"""Qualify the real Linux desktop product role at one immutable source revision.

Static inspection only: verify the amd64 desktop ELF payload (which hosts the
Core runtime in-process) and the CUA driver sidecar ELF, then derive runtime
Depends with stock dpkg-shlibdeps against the private dpkg admindir built from
the verified Noble runtime packages. Never runs the ELFs, never loads their
libraries, never installs or packages anything.
"""
import hashlib
import os
from pathlib import Path
import re
import stat
import subprocess
import sys

HASH = re.compile(r"[0-9a-f]{64}")
NEEDED = re.compile(r"\(NEEDED\)\s+Shared library: \[([^\]]+)\]")
DEP = re.compile(
    r"[a-z0-9][a-z0-9+.-]+(?: \([<>=]+ [0-9][0-9A-Za-z.+:~-]*\))?"
)
PACKAGE = re.compile(r"Package: ([a-z0-9][a-z0-9+.-]+)")
MAX_ELF = 128 * 1024 * 1024
MAX_TOOL_OUTPUT = 1024 * 1024
GUI_LIBRARIES = ("libgtk-3.so.0", "libwebkit2gtk-4.1.so.0")


class Refused(Exception):
    pass


def need(ok, code):
    if not ok:
        raise Refused(code)


def run(argv, *, cwd, home, timeout):
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(home)}
    return subprocess.run(
        argv,
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
        check=False,
    )


def parse_needed(dynamic):
    return tuple(NEEDED.findall(dynamic))


def parse_depends(stdout):
    lines = [line for line in stdout.splitlines() if line.startswith("shlibs:Depends=")]
    need(len(lines) == 1, "SHLIBDEPS_OUTPUT")
    value = lines[0].removeprefix("shlibs:Depends=").strip()
    need(bool(value), "SHLIBDEPS_EMPTY")
    items = [item.strip() for item in value.split(",")]
    need(all(DEP.fullmatch(item) for item in items), "SHLIBDEPS_SHAPE")
    return ", ".join(items)


def package_names(status):
    return set(PACKAGE.findall(status))


def inspect_elf(path, scratch):
    st = path.lstat()
    need(
        stat.S_ISREG(st.st_mode)
        and st.st_uid == os.geteuid()
        and 0 < st.st_size <= MAX_ELF,
        "ELF_SHAPE",
    )
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        before = os.fstat(stream.fileno())
        digest = hashlib.sha256()
        total = 0
        while chunk := stream.read(min(1024 * 1024, MAX_ELF + 1 - total)):
            total += len(chunk)
            need(total <= MAX_ELF, "ELF_BYTES")
            digest.update(chunk)
        after = os.fstat(stream.fileno())
    need(
        total == before.st_size
        and (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns, before.st_ctime_ns)
        == (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns, after.st_ctime_ns),
        "ELF_DRIFT",
    )
    header = run(
        ["/usr/bin/timeout", "--kill-after=2s", "30s", "/usr/bin/readelf", "-hW", str(path)],
        cwd=scratch,
        home=scratch,
        timeout=40,
    )
    need(
        header.returncode == 0
        and len(header.stdout) <= MAX_TOOL_OUTPUT
        and len(header.stderr) <= MAX_TOOL_OUTPUT,
        "ELF_HEADER_TOOL",
    )
    text = header.stdout.decode("ascii", "replace")
    need(re.search(r"^ +Class: +ELF64$", text, re.MULTILINE) is not None, "ELF_CLASS")
    need(re.search(r"^ +Data: .*little endian", text, re.MULTILINE) is not None, "ELF_DATA")
    need(
        re.search(r"^ +Machine: +Advanced Micro Devices X86-64$", text, re.MULTILINE)
        is not None,
        "ELF_MACHINE",
    )
    dynamic = run(
        ["/usr/bin/timeout", "--kill-after=2s", "30s", "/usr/bin/readelf", "-dW", str(path)],
        cwd=scratch,
        home=scratch,
        timeout=40,
    )
    need(
        dynamic.returncode == 0
        and len(dynamic.stdout) <= MAX_TOOL_OUTPUT
        and len(dynamic.stderr) <= MAX_TOOL_OUTPUT,
        "ELF_DYNAMIC_TOOL",
    )
    dyn = dynamic.stdout.decode("ascii", "replace")
    if re.search(r"^ +Type: +EXEC\b", text, re.MULTILINE) is None:
        need(re.search(r"^ +Type: +DYN\b", text, re.MULTILINE) is not None, "ELF_TYPE")
        need(re.search(r"\(FLAGS_1\).*Flags:.*\bPIE\b", dyn) is not None, "ELF_PIE")
    needed = parse_needed(dyn)
    need(bool(needed), "ELF_NEEDED")
    return {
        "bytes": total,
        "sha256": digest.hexdigest(),
        "needed": needed,
        "identity": (before.st_dev, before.st_ino),
    }


def probe(admindir, sysroot, scratch):
    env = {
        "PATH": "/usr/bin:/bin",
        "LC_ALL": "C",
        "HOME": str(scratch),
        "DPKG_ADMINDIR": str(admindir),
    }
    library = sysroot / "usr/lib/x86_64-linux-gnu/libgdk-3.so.0"
    for label, argv in (
        ("search", ["/usr/bin/dpkg-query", "--search", "--", str(library)]),
        ("symbols", ["/usr/bin/dpkg-query", "--control-path", "libgtk-3-0t64", "symbols"]),
        ("status", ["/usr/bin/dpkg-query", "-W", "-f=${Package} ${Status} ${Architecture}\\n", "libgtk-3-0t64"]),
    ):
        result = subprocess.run(
            ["/usr/bin/timeout", "--kill-after=2s", "20s", *argv],
            cwd=scratch,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=30,
            check=False,
        )
        out = result.stdout.decode("utf-8", "replace").strip().splitlines()
        err = result.stderr.decode("utf-8", "replace").strip().splitlines()
        print(
            f"LINUX_ROLE_SHLIBDEPS_PROBE {label} rc={result.returncode} "
            f"out={out[:2]!r} err={err[:2]!r}",
            flush=True,
        )


def derive(elf, admindir, sysroot, scratch, known_packages):
    cwd = scratch / "cwd"
    debian = cwd / "debian"
    os.makedirs(debian, mode=0o700, exist_ok=True)
    control = debian / "control"
    if not control.exists():
        control.write_text(
            "Source: comgu5-role-qualification\n"
            "Section: misc\n"
            "Priority: optional\n"
            "Maintainer: ComGu Role Qualification <noreply@example.invalid>\n"
            "Standards-Version: 4.6.2\n"
            "\n"
            "Package: comgu5-role-qualification\n"
            "Architecture: amd64\n"
            "Description: Static role qualification input\n"
        )
        os.chmod(control, 0o600)
    env = {
        "PATH": "/usr/bin:/bin",
        "LC_ALL": "C",
        "HOME": str(scratch),
        "DPKG_ADMINDIR": str(admindir),
    }
    result = subprocess.run(
        [
            "/usr/bin/timeout",
            "--kill-after=5s",
            "120s",
            "/usr/bin/dpkg-shlibdeps",
            "-O",
            f"--admindir={admindir}",
            f"-l{sysroot / 'usr/lib/x86_64-linux-gnu'}",
            f"-e{elf}",
        ],
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=150,
        check=False,
    )
    if (
        result.returncode != 0
        or len(result.stdout) > MAX_TOOL_OUTPUT
        or len(result.stderr) > MAX_TOOL_OUTPUT
    ):
        lines = result.stderr.decode("utf-8", "replace").strip().splitlines()
        detail = lines[0][:240] if lines else ""
        print(
            f"LINUX_ROLE_SHLIBDEPS_DIAGNOSTIC rc={result.returncode} "
            f"stderr_bytes={len(result.stderr)} line={detail!r}",
            flush=True,
        )
        probe(admindir, sysroot, scratch)
        raise Refused("SHLIBDEPS_FAILED")
    stderr = result.stderr.decode("utf-8", "replace")
    need("no dependency information found" not in stderr, "SHLIBDEPS_MISSING_INFO")
    depends = parse_depends(result.stdout.decode("ascii", "replace"))
    for item in depends.split(", "):
        name = item.split(" ", 1)[0]
        need(name in known_packages, "SHLIBDEPS_UNVERIFIED_PACKAGE")
    warnings = sum(1 for line in stderr.splitlines() if line.strip())
    return depends, warnings


def parse_args(args):
    need(
        len(args) == 10
        and args[0] == "--desktop"
        and args[2] == "--cua-driver"
        and args[4] == "--sysroot"
        and args[6] == "--admindir"
        and args[8] == "--scratch",
        "QUALIFY_ARGS",
    )
    return {
        "desktop": Path(args[1]),
        "cua_driver": Path(args[3]),
        "sysroot": Path(args[5]),
        "admindir": Path(args[7]),
        "scratch": Path(args[9]),
    }


def main():
    parsed = parse_args(sys.argv[1:])
    desktop = parsed["desktop"]
    cua_driver = parsed["cua_driver"]
    sysroot = parsed["sysroot"]
    admindir = parsed["admindir"]
    scratch = parsed["scratch"]
    runner_temp = Path("/home/runner/work/_temp")
    need(
        os.geteuid() != 0
        and sys.executable == "/usr/bin/python3.12"
        and os.environ.get("RUNNER_TEMP") == str(runner_temp)
        and runner_temp.resolve(strict=True) == runner_temp,
        "QUALIFY_RUNNER",
    )
    for path in (sysroot, admindir):
        st = path.lstat()
        need(
            stat.S_ISDIR(st.st_mode)
            and st.st_uid == os.geteuid()
            and stat.S_IMODE(st.st_mode) == 0o700,
            "QUALIFY_INPUT_DIR",
        )
    need(not scratch.exists() and not scratch.is_symlink(), "QUALIFY_SCRATCH_EXISTS")
    os.mkdir(scratch, 0o700)
    os.chmod(scratch, 0o700)
    status_path = admindir / "status"
    st = status_path.lstat()
    need(
        stat.S_ISREG(st.st_mode)
        and st.st_uid == os.geteuid()
        and st.st_nlink == 1
        and 0 < st.st_size <= 8 * 1024 * 1024,
        "QUALIFY_STATUS",
    )
    known_packages = package_names(status_path.read_text())
    need(len(known_packages) >= 425, "QUALIFY_STATUS_PACKAGES")
    desktop_elf = inspect_elf(desktop, scratch)
    need(
        all(library in desktop_elf["needed"] for library in GUI_LIBRARIES),
        "QUALIFY_DESKTOP_GUI",
    )
    cua_driver_elf = inspect_elf(cua_driver, scratch)
    desktop_depends, desktop_warnings = derive(
        desktop, admindir, sysroot, scratch, known_packages
    )
    cua_driver_depends, cua_driver_warnings = derive(
        cua_driver, admindir, sysroot, scratch, known_packages
    )
    print(
        f"LINUX_ROLE_QUALIFIED role=desktop bytes={desktop_elf['bytes']} "
        f"sha256={desktop_elf['sha256']} warnings={desktop_warnings} depends={desktop_depends}",
        flush=True,
    )
    print(
        f"LINUX_ROLE_QUALIFIED role=cua-driver bytes={cua_driver_elf['bytes']} "
        f"sha256={cua_driver_elf['sha256']} warnings={cua_driver_warnings} depends={cua_driver_depends}",
        flush=True,
    )


if __name__ == "__main__":
    try:
        main()
    except Refused as error:
        print(f"LINUX_ROLE_UNQUALIFIED::{error}")
        raise SystemExit(77) from None
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError):
        print("LINUX_ROLE_UNQUALIFIED::STOCK_API_OR_LOCAL_INPUT")
        raise SystemExit(77) from None
