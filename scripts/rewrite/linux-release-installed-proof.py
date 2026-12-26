#!/usr/bin/env python3
"""Hosted, disposable UI/Core proof against installed ComGu5 release packages.

The preceding release step already builds and hashes the candidate. This
script never downloads/installs packages; the reviewed workflow does that
on its own disposable runner. No existing profile or provider is opened.
"""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time

SMOKE = Path(__file__).resolve().parents[2] / "apps/desktop-linux-v5/tests/gui_smoke.py"
spec = importlib.util.spec_from_file_location("owned_gui_smoke", SMOKE)
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)


def require(value, label):
    if not value:
        raise smoke.SmokeFailure(label)


def qualification():
    require(os.getuid() != 0 and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("RUNNER_OS") == "Linux"
            and os.environ.get("RUNNER_ARCH") == "X64"
            and os.environ.get("GITHUB_REPOSITORY") == "Tanaboonnnnn/Com-gu"
            and os.environ.get("GITHUB_REF") == "refs/heads/rewrite/v5-native"
            and os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and os.environ.get("GITHUB_RUN_ATTEMPT") == "1"
            and len(os.environ.get("GITHUB_SHA", "")) == 40
            and os.environ.get("GITHUB_SHA") == os.environ.get("GITHUB_WORKFLOW_SHA")
            and os.environ.get("GITHUB_JOB") == "linux-x64", "hosted release context not qualified")


def file_digest(path):
    st = path.lstat()
    require(path.is_file() and not path.is_symlink() and st.st_uid == os.getuid()
            and st.st_nlink == 1 and not st.st_mode & 0o077,
            "private fixture state not qualified")
    return hashlib.sha256(path.read_bytes()).hexdigest()


def cli_json(cli, profile, command):
    result = subprocess.run([str(cli), command, "--profile", str(profile), "--json"],
                            capture_output=True, text=True, timeout=8)
    require(result.returncode == 0, "authenticated CLI reply unavailable")
    return json.loads(result.stdout)


def route_identity(profile):
    # Synthetic credentials are compared only in memory/private fixture
    # outputs. Gemini scope may intentionally rotate in 5.0.3; GPT
    # Core/Desktop credentials and owner token must remain stable.
    path = profile / "mcp-routes.json"
    file_digest(path)
    obj = json.loads(path.read_text())
    return {key: hashlib.sha256(obj[key].encode()).hexdigest() for key in ("core", "desktop")}


def check_settings(cli, profile, project):
    settings = cli_json(cli, profile, "settings")
    require(settings.get("read_only") is True, "read-only owner setting was lost")
    roots = settings.get("approved_roots")
    require(isinstance(roots, list) and len(roots) == 1
            and roots[0].get("alias") == "proofproject"
            and roots[0].get("path") == str(project), "approved old workspace was lost")


def old_init(scratch, cli):
    profile = scratch / "comgu5"
    project = scratch / "proofproject"
    profile.mkdir(mode=0o700)
    project.mkdir(mode=0o700)
    # Use the previous published Desktop's real private profile bootstrap.
    # Only synthetic workspace/settings are preselected; the old installed
    # application creates the runtime state and credentials itself.
    settings = {
        "version": 1, "approved_roots": [{"alias": "proofproject", "path": str(project)}],
        "connections": {"gemini_gateway": False, "tailscale": False,
                        "zrok2": False, "openai_tunnel": False}, "read_only": True,
    }
    (profile / "settings.json").write_text(json.dumps(settings))
    (profile / "settings.json").chmod(0o600)
    run_gui(scratch, cli, "old-init-inner")
    # Actual old installed Core generated these private files. Do not log
    # tokens or invent durable job rows; verify the DB is real and readable.
    names = ("settings.json", "control.token", "mcp-routes.json", "v5-jobs.sqlite3")
    snapshot = {"files": {name: file_digest(profile / name) for name in names},
                "routes": route_identity(profile)}
    with sqlite3.connect(f"file:{profile / 'v5-jobs.sqlite3'}?mode=ro", uri=True) as db:
        require(db.execute("PRAGMA integrity_check").fetchone() == ("ok",),
                "old durable store not readable")
        snapshot["jobs"] = db.execute("SELECT count(*) FROM jobs").fetchone()[0]
    record = scratch / "before.json"
    record.write_text(json.dumps(snapshot))
    record.chmod(0o600)
    print("LINUX_RELEASE_PROOF old_runtime=PASS old_profile_created=PASS", flush=True)


def environment(scratch):
    dirs = ("home", "config", "cache", "runtime", "temp")
    for name in dirs:
        (scratch / name).mkdir(mode=0o700, exist_ok=True)
    return {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8",
            "HOME": str(scratch/"home"), "XDG_DATA_HOME": str(scratch),
            "XDG_CONFIG_HOME": str(scratch/"config"),
            "XDG_CACHE_HOME": str(scratch/"cache"),
            "XDG_RUNTIME_DIR": str(scratch/"runtime"),
            "TMPDIR": str(scratch/"temp"), "XDG_SESSION_TYPE": "x11",
            "GDK_BACKEND": "x11", "NO_AT_BRIDGE": "0", "GTK_MODULES": "atk-bridge",
            "COMGU_V5_DATA_HOME": str(scratch/"comgu5")}


def check_before_launch(scratch):
    profile = scratch / "comgu5"
    before = json.loads((scratch / "before.json").read_text())
    for name, digest in before["files"].items():
        require(file_digest(profile / name) == digest,
                "package upgrade changed existing private profile before launch")
    print("LINUX_RELEASE_PROOF package_profile_bytes_preserved=PASS", flush=True)


def reopen(scratch, cli, prior=False):
    profile = scratch / "comgu5"
    before = None if prior else json.loads((scratch / "before.json").read_text())
    project = scratch / "proofproject"
    wm = app = tray = None
    try:
        wm = subprocess.Popen(["openbox"], start_new_session=True,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        # Reuse the same bounded, same-owned-window X11/CLI checks for
        # both prior and upgraded installed hosted Desktop executables.
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            import re
            if re.search(r"window id # 0x[1-9a-f][0-9a-f]*",
                         smoke.checked_command(["xprop","-root","_NET_SUPPORTING_WM_CHECK"], "X11 unavailable"), re.I):
                break
            require(wm.poll() is None, "Window manager exited")
            time.sleep(0.25)
        else:
            raise smoke.SmokeFailure("window manager not ready")
        if not prior:
            tray_spec = importlib.util.spec_from_file_location("installed_tray",
                Path(__file__).with_name("linux-installed-tray-proof.py"))
            tray_module = importlib.util.module_from_spec(tray_spec)
            tray_spec.loader.exec_module(tray_module)
            tray = tray_module.Tray(scratch, smoke)
            tray.start()
        app = subprocess.Popen(["/usr/bin/comgu5-desktop"], start_new_session=True,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        title = "ComGu 5" if prior else "ComGu"
        window = smoke.wait_for(app, "installed upgraded Desktop window unavailable",
                                lambda: smoke.window_id(app, title))
        smoke.wait_for(app, "upgraded installed Core not authenticated",
                       lambda: smoke.status_is_running(smoke.cli_status(cli, profile)))
        check_settings(cli, profile, project)
        if tray is not None:
            tray.observe(app)
        if not prior:
            # Re-launch exactly the installed binary under this disposable
            # session bus, not the test binary or a second explicit profile.
            # Confirm the original process, window id and Core survive.
            second = subprocess.run(["/usr/bin/comgu5-desktop"], timeout=9,
                                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                     stderr=subprocess.DEVNULL, check=False)
            require(second.returncode == 0 and app.poll() is None
                    and smoke.window_id(app, title) == window
                    and smoke.status_is_running(smoke.cli_status(cli, profile)),
                    "second launch did not preserve the owned window/Core")
            print("LINUX_RELEASE_PROOF installed_second_launch=PASS", flush=True)
            require(file_digest(profile/"settings.json") == before["files"]["settings.json"]
                    and file_digest(profile/"control.token") == before["files"]["control.token"]
                    and route_identity(profile) == before["routes"], "old owner identity/settings lost on reopen")
        smoke.checked_command(["xdotool","windowactivate","--sync",window],"owned window activation failed")
        require(smoke.checked_command(["xdotool","getactivewindow"],"active window missing") == window
                and smoke.window_id(app, title) == window, "owned window changed before close")
        smoke.checked_command(["xdotool","key","--clearmodifiers","alt+F4"],"owned window close failed")
        require(app.wait(timeout=20) == 0 and smoke.core_stopped(cli,profile), "upgraded app stop unconfirmed")
        if tray is not None:
            tray.after_app_exit()
        if not prior:
            with sqlite3.connect(f"file:{profile/'v5-jobs.sqlite3'}?mode=ro",uri=True) as db:
                require(db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
                        and db.execute("SELECT count(*) FROM jobs").fetchone()[0] == before["jobs"],
                        "old durable job store changed or corrupted")
            print("LINUX_RELEASE_PROOF upgraded_runtime=PASS state_preserved=PASS", flush=True)
    finally:
        smoke.stop_process(app)
        if tray is not None:
            tray.close()
        smoke.stop_process(wm)


def run_gui(scratch, cli, mode):
    require(mode in ("old-init-inner", "reopen-inner"), "unknown nested proof mode")
    result = subprocess.run(["timeout","--signal=TERM","--kill-after=15s","100s",
                             "xvfb-run","-a","-s","-screen 0 1280x900x24 -nolisten tcp",
                             "dbus-run-session","--",sys.executable,"-B",str(Path(__file__).resolve()),
                             mode,str(scratch),str(cli)],env=environment(scratch))
    require(result.returncode == 0, "installed hosted Desktop proof failed")


def main():
    if len(sys.argv) != 4:
        raise smoke.SmokeFailure("expected fixed proof mode, synthetic scratch and CLI")
    mode, scratch, cli = sys.argv[1], Path(sys.argv[2]).resolve(), Path(sys.argv[3]).resolve()
    require(scratch.parent == Path("/tmp").resolve()
            and scratch.name.startswith("comgu5-release-proof-"), "unexpected fixture root")
    require(scratch.is_dir() and not scratch.is_symlink() and scratch.stat().st_uid == os.getuid()
            and scratch.stat().st_mode & 0o777 == 0o700, "fixture root not private")
    require(cli.is_file() and os.access(cli, os.X_OK), "candidate CLI unavailable")
    if mode in ("old-init-inner", "reopen-inner"):
        # The qualified outer invocation supplies this app-owned nested X11
        # instance with an empty environment apart from synthetic HOME/XDG.
        require(bool(os.environ.get("DISPLAY") and os.environ.get("DBUS_SESSION_BUS_ADDRESS")),
                "nested X11/DBus context missing")
        for name in ("home", "config", "cache", "runtime", "temp", "comgu5"):
            item = scratch / name
            require(item.is_dir() and not item.is_symlink()
                    and item.stat().st_uid == os.getuid(), "nested fixture path not owned")
        expected = environment(scratch)
        for key in ("HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME",
                    "XDG_RUNTIME_DIR", "TMPDIR", "COMGU_V5_DATA_HOME"):
            require(os.environ.get(key) == expected[key], "nested fixture HOME/XDG/profile identity mismatch")
        require(not (scratch / "comgu5").is_symlink(), "nested fixture profile is a symlink")
        reopen(scratch, cli, prior=mode == "old-init-inner")
        return
    qualification()
    if mode == "old-init":
        old_init(scratch, cli)
    elif mode == "upgrade":
        check_before_launch(scratch)
        run_gui(scratch, cli, "reopen-inner")
    else:
        raise smoke.SmokeFailure("unknown proof mode")


if __name__ == "__main__":
    try:
        main()
    except smoke.SmokeFailure as exc:
        print(f"LINUX_RELEASE_PROOF FAIL reason={exc}", file=sys.stderr)
        sys.exit(1)
    except Exception as exc:
        print(f"LINUX_RELEASE_PROOF FAIL reason={type(exc).__name__}", file=sys.stderr)
        sys.exit(1)
