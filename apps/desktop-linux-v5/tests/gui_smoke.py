"""Real Noble X11 Desktop smoke for the existing native PR CI job.

Run with the actual built Desktop and CLI paths and a fresh PNG output dir.
Requires Xvfb, xauth, D-Bus, Openbox, xdotool, AT-SPI and ImageMagick.
The test never creates a mock UI, changes a sandbox setting, reads a
developer profile, or contacts a live connector. It runs a nested X11/DBus
session and uses normal first-run creation and authenticated CLI status.
"""
import collections
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from PIL import Image


class SmokeFailure(Exception):
    """Fixed diagnostic; never contains private paths, tokens or raw stderr."""


def require(condition, stage):
    if not condition:
        raise SmokeFailure(stage)


def process_ok(process, stage):
    code = process.poll()
    if code is not None:
        raise SmokeFailure(f"{stage}: Desktop exited with code {code}")


def checked_command(argv, stage, timeout=8):
    try:
        result = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired):
        raise SmokeFailure(stage) from None
    require(result.returncode == 0, stage)
    return result.stdout.strip()


def wait_for(app, stage, probe, seconds=30):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        process_ok(app, stage)
        value = probe()
        if value:
            return value
        time.sleep(0.25)
    raise SmokeFailure(stage)


def inspect_capture(path):
    # Reject a uniform client area even when X11 reports successful capture.
    # This is not a substitute for visual review of the retained real PNGs.
    try:
        with Image.open(path) as image:
            width, height = image.size
            dimensions = f"{width}x{height}"
            if width < 500 or height < 350:
                return False, f"undersized {dimensions}"
            crop = image.convert("RGB").crop((width//10, height//5, 9*width//10, 9*height//10))
            colors = crop.getcolors(256)
            if colors is None:
                return True, f"{dimensions}, interior colors >256"
            return len(colors) >= 3, f"{dimensions}, interior colors {len(colors)}"
    except (OSError, ValueError):
        return False, "unreadable image"


def valid_capture(path):
    return inspect_capture(path)[0]


def client_bounds(xwininfo):
    """Root-relative client rectangle from xwininfo's C-locale output."""
    fields = []
    for label in ("Absolute upper-left X", "Absolute upper-left Y", "Width", "Height"):
        match = re.search(r"^\s*" + re.escape(label) + r":\s*(-?\d+)\s*$",
                          xwininfo, re.MULTILINE)
        if match is None:
            raise SmokeFailure("Could not establish owned client geometry")
        fields.append(int(match.group(1)))
    x, y, width, height = fields
    require(width > 0 and height > 0 and
            re.search(r"^\s*Map State:\s*IsViewable\s*$", xwininfo, re.MULTILINE),
            "Owned client is not viewable")
    return x, y, width, height


def crop_visible_client(screen, rect, image_path):
    """Crop actual displayed pixels, never pad a partly off-screen window."""
    with Image.open(screen) as display:
        x, y, width, height = rect
        require(x >= 0 and y >= 0 and width > 0 and height > 0 and
                x + width <= display.width and y + height <= display.height,
                "Owned client is clipped outside the Xvfb display")
        display.crop((x, y, x + width, y + height)).save(image_path)


def status_is_running(result):
    if result.returncode != 0:
        return False
    try:
        payload = json.loads(result.stdout)
        return payload["runtime"] == "running" and payload["lease"] == "held"
    except (KeyError, TypeError, ValueError):
        return False


def cli_status(cli, profile):
    try:
        # The real CLI verifies the local token and reads the private socket.
        # The smoke itself never opens the token or prints arbitrary CLI output.
        return subprocess.run([str(cli), "status", "--profile", str(profile), "--json"],
                              capture_output=True, text=True, timeout=5)
    except (subprocess.TimeoutExpired, OSError):
        raise SmokeFailure("Authenticated CLI status invocation failed") from None


def core_stopped(cli, profile):
    result = cli_status(cli, profile)
    return (result.returncode != 0 and not (profile/"control.sock").exists()
            and "No ComGu Core owns this profile." in result.stderr)


def window_id(app):
    # Scope to the live PID, exact title and visible window in the unique
    # Xvfb display. Never send keystrokes or clicks to an arbitrary window.
    result = subprocess.run(["xdotool", "search", "--all", "--onlyvisible", "--pid", str(app.pid),
                             "--name", "^ComGu 5$"], capture_output=True, text=True, timeout=5)
    ids = result.stdout.split()
    if result.returncode != 0 or len(ids) != 1 or not ids[0].isdigit():
        return None
    window = ids[0]
    if checked_command(["xdotool", "getwindowpid", window], "Window PID unavailable") != str(app.pid):
        return None
    if checked_command(["xdotool", "getwindowname", window], "Window title unavailable") != "ComGu 5":
        return None
    return window


def descendants(node):
    # Bound traversal: WebKit accessibility objects can be transient while
    # a poll updates the DOM. Re-query on the next bounded sample.
    queue = collections.deque([node])
    for _ in range(2000):
        if not queue:
            break
        current = queue.popleft()
        try:
            if current is None:
                continue
            yield current
            for index in range(min(current.childCount, 500)):
                child = current.getChildAtIndex(index)
                if child is not None:
                    queue.append(child)
        except Exception:
            continue


def button_action(pyatspi, label):
    try:
        desktop = pyatspi.Registry.getDesktop(0)
        frames = [node for node in descendants(desktop)
                  if node.getRole() == pyatspi.ROLE_FRAME and node.name == "ComGu 5"]
        if len(frames) != 1:
            return None
        for node in descendants(frames[0]):
            if node.getRole() != pyatspi.ROLE_PUSH_BUTTON or node.name.strip() != label:
                continue
            state = node.getState()
            if not all(state.contains(flag) for flag in (
                pyatspi.STATE_SHOWING, pyatspi.STATE_VISIBLE, pyatspi.STATE_ENABLED,
                pyatspi.STATE_SENSITIVE,
            )):
                continue
            action = node.queryAction()
            for index in range(action.nActions):
                if action.getName(index).lower() in ("click", "press", "activate"):
                    return action, index
    except Exception:
        return None
    return None


def capture(app, wanted_window, output, scratch, label):
    process_ok(app, "Capture")
    require(window_id(app) == wanted_window, "Owned visible window changed before capture")
    checked_command(["xdotool", "windowactivate", "--sync", wanted_window],
                    "Could not activate the owned test window")
    image = scratch / f"{label}.png"
    screen = scratch / f"{label}-screen.png"
    last_result = "no verified client frame captured"
    valid_in_sequence = 0
    previous_bounds = None
    captured = False
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        process_ok(app, "Capture")
        require(window_id(app) == wanted_window, "Owned visible window changed during capture")
        require(checked_command(["xdotool", "getactivewindow"], "Active window unavailable")
                == wanted_window, "Owned window is not active during capture")
        bounds = client_bounds(checked_command(["xwininfo", "-id", wanted_window],
                                               "Owned window geometry unavailable"))
        # WebKitGTK may draw accelerated content onto child surfaces; asking
        # X11 for only the parent drawable can yield a blank result although
        # the actual display is painted. Capture visible pixels on the
        # disposable root display and crop to the verified client geometry.
        screen.unlink(missing_ok=True)  # Prior owned test frame cannot satisfy this capture.
        checked_command(["import", "-silent", "-window", "root", str(screen)],
                        "X11 display capture failed")
        require(window_id(app) == wanted_window, "Owned visible window changed during capture")
        require(checked_command(["xdotool", "getactivewindow"], "Active window unavailable")
                == wanted_window, "Owned window lost focus during capture")
        after_bounds = client_bounds(checked_command(["xwininfo", "-id", wanted_window],
                                                     "Owned window geometry unavailable"))
        if bounds != after_bounds:
            valid_in_sequence = 0
            last_result = "client geometry was changing"
            time.sleep(0.25)
            continue
        crop_visible_client(screen, bounds, image)
        captured = True
        valid, last_result = inspect_capture(image)
        if bounds != previous_bounds:
            valid_in_sequence = 0
        previous_bounds = bounds
        valid_in_sequence = valid_in_sequence + 1 if valid else 0
        # Accessibility readiness can precede final WebKit painting. Require
        # two qualifying actual frames, not a fixed sleep or accepting blank.
        if valid_in_sequence >= 2:
            shutil.copyfile(image, output / f"{label}.png")
            print(f"Captured real visible Desktop PNG: {label} ({last_result})", flush=True)
            return
        time.sleep(0.35)
    if captured:
        # Preserve actual failed evidence under an unmistakably different
        # filename. It is never counted as a passing screenshot.
        shutil.copyfile(image, output / f"{label}-UNVERIFIED.png")
    raise SmokeFailure(f"Desktop display did not produce nonblank evidence: {label} ({last_result})")


def stop_process(process):
    if process is None or process.poll() is not None:
        return
    try:
        os.killpg(process.pid, signal.SIGTERM)
        process.wait(timeout=8)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=5)
    except ProcessLookupError:
        pass


def inner_session(scratch, desktop, cli, output):
    # Only the disposable nested display and D-Bus session are available.
    require(bool(os.environ.get("DISPLAY") and os.environ.get("DBUS_SESSION_BUS_ADDRESS")),
            "Missing nested X11 or D-Bus session")
    profile = Path(os.environ["XDG_DATA_HOME"]) / "comgu5"
    require(not profile.exists(), "Expected a fresh, uncreated Desktop profile")
    app = wm = None
    try:
        import pyatspi
        pyatspi.Registry.getDesktop(0)  # Start accessibility discovery before WebKit.
        wm = subprocess.Popen(["openbox"], start_new_session=True,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            result = checked_command(["xprop", "-root", "_NET_SUPPORTING_WM_CHECK"],
                                     "X11 display unavailable")
            if re.search(r"window id # 0x[1-9a-f][0-9a-f]*", result, re.I):
                break
            require(wm.poll() is None, "Window manager exited")
            time.sleep(0.25)
        else:
            raise SmokeFailure("Window manager did not become ready")

        app = subprocess.Popen([str(desktop)], start_new_session=True,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        owned_window = wait_for(app, "Desktop did not create a visible owned window",
                                lambda: window_id(app))
        checked_command(["xdotool", "windowsize", "--sync", owned_window, "1100", "760"],
                        "Could not size the owned test window")
        # Resizing a centered default window can leave its right/bottom edge
        # off-screen; position explicitly and check actual bounds at capture.
        checked_command(["xdotool", "windowmove", "--sync", owned_window, "50", "50"],
                        "Could not position the owned test window")
        wait_for(app, "Fresh hosted Core did not authenticate over private control",
                 lambda: status_is_running(cli_status(cli, profile)))
        # Check that actual first run created only an unconfigured synthetic
        # native state. Do not read or log its generated credentials.
        require(profile.is_dir() and profile.stat().st_uid == os.getuid()
                and profile.stat().st_mode & 0o777 == 0o700, "First-run profile mode/owner mismatch")
        settings = json.loads((profile / "settings.json").read_text())
        require(settings.get("approved_roots") == [] and
                settings.get("connections") == {"gemini_gateway": False, "tailscale": False,
                    "zrok2": False, "openai_tunnel": False}, "Expected no live connector or granted folder")
        wait_for(app, "Visible Stop Core action not present in real accessibility tree",
                 lambda: button_action(pyatspi, "Stop Core"))
        capture(app, owned_window, output, scratch, "linux-desktop-ready")
        print("PASS: first-run Desktop, private profile, real authenticated Core readiness", flush=True)

        stop = wait_for(app, "Visible Stop Core action unavailable after capture",
                        lambda: button_action(pyatspi, "Stop Core"))
        require(stop[0].doAction(stop[1]), "Accessible Stop Core action refused")
        wait_for(app, "GUI Stop did not remove Core ownership", lambda: core_stopped(cli, profile))
        wait_for(app, "Visible Start Core action did not follow Stop",
                 lambda: button_action(pyatspi, "Start Core"))
        capture(app, owned_window, output, scratch, "linux-desktop-stopped")
        print("PASS: GUI Stop action and independent CLI/socket cessation", flush=True)

        start = wait_for(app, "Visible Start Core action unavailable after capture",
                         lambda: button_action(pyatspi, "Start Core"))
        require(start[0].doAction(start[1]), "Accessible Start Core action refused")
        wait_for(app, "GUI Start did not restore authenticated Core readiness",
                 lambda: status_is_running(cli_status(cli, profile)))
        wait_for(app, "Visible Stop Core action did not follow restart",
                 lambda: button_action(pyatspi, "Stop Core"))
        capture(app, owned_window, output, scratch, "linux-desktop-restarted")
        print("PASS: GUI Start action restored Core without reopening Desktop", flush=True)

        require(window_id(app) == owned_window, "Owned window unavailable before close")
        # Window-manager close (not a CLI stop) tests actual Desktop shutdown.
        checked_command(["xdotool", "windowactivate", "--sync", owned_window],
                        "Could not activate owned window for close")
        require(checked_command(["xdotool", "getactivewindow"], "Active window unavailable")
                == owned_window, "Owned window was not active at close")
        checked_command(["xdotool", "key", "--clearmodifiers", "alt+F4"], "Window close refused")
        exit_code = app.wait(timeout=20)
        require(exit_code == 0, f"Desktop clean close exit was nonzero ({exit_code})")
        require(core_stopped(cli, profile), "Core was still owned after Desktop close")
        print("PASS: actual Desktop close released Core ownership", flush=True)
    finally:
        stop_process(app)
        stop_process(wm)


def outer_session(desktop, cli, output):
    require(os.getuid() != 0, "Smoke must be an ordinary non-root desktop process")
    for binary in (desktop, cli):
        require(binary.is_file() and os.access(binary, os.X_OK), "Missing built native executable")
    # Fail on an existing output directory rather than treating stale PNGs as
    # evidence from this run. Keep all other files within a disposable tree.
    output.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="cg-gui-", dir="/tmp") as tmp:
        scratch = Path(tmp)
        for name in ("home", "data", "config", "cache", "runtime", "temp"):
            (scratch/name).mkdir(mode=0o700)
        # Deliberately omit COMGU_V5_DATA_HOME: exercise normal default first
        # setup, and inherit no real user's HOME, settings, provider or auth.
        env = {
            "PATH": "/usr/bin:/bin",
            "LANG": "C.UTF-8",
            "HOME": str(scratch/"home"),
            "XDG_DATA_HOME": str(scratch/"data"),
            "XDG_CONFIG_HOME": str(scratch/"config"),
            "XDG_CACHE_HOME": str(scratch/"cache"),
            "XDG_RUNTIME_DIR": str(scratch/"runtime"),
            "TMPDIR": str(scratch/"temp"),
            "XDG_SESSION_TYPE": "x11",
            "GDK_BACKEND": "x11",
            "NO_AT_BRIDGE": "0",
            "GTK_MODULES": "atk-bridge",
            "NO_COLOR": "1",
        }
        command = ["timeout", "--signal=TERM", "--kill-after=15s", "180s",
                   "xvfb-run", "-a", "-s", "-screen 0 1280x900x24",
                   "dbus-run-session", "--", sys.executable, "-B", str(Path(__file__).resolve()),
                   "--session", str(scratch), str(desktop), str(cli), str(output)]
        result = subprocess.run(command, env=env)
        require(result.returncode == 0, f"Linux GUI smoke failed (exit {result.returncode})")


def main():
    def interrupted(signum, _frame):
        raise SmokeFailure(f"Received smoke interruption signal {signum}")
    signal.signal(signal.SIGTERM, interrupted)
    if len(sys.argv) == 6 and sys.argv[1] == "--session":
        inner_session(*(Path(arg) for arg in sys.argv[2:]))
    elif len(sys.argv) == 4:
        outer_session(*(Path(arg).resolve() for arg in sys.argv[1:]))
    else:
        raise SmokeFailure("Expected Desktop executable, CLI executable and fresh PNG output directory")


if __name__ == "__main__":
    try:
        main()
    except SmokeFailure as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        sys.exit(1)
    except Exception as exc:
        # Avoid revealing arbitrary native/OS exceptions (which can contain
        # paths or local control details) in the public CI job.
        print(f"FAIL: Linux GUI smoke could not complete ({type(exc).__name__})", file=sys.stderr)
        sys.exit(1)
