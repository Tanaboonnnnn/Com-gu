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


class SmokeInterruption(BaseException):
    """Do not turn an interrupted smoke into optional visual evidence failure."""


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


def window_id(app, title="ComGu"):
    # Scope to the live PID, exact title and visible window in the unique
    # Xvfb display. Never send keystrokes or clicks to an arbitrary window.
    result = subprocess.run(["xdotool", "search", "--all", "--onlyvisible", "--pid", str(app.pid),
                             "--name", "^" + re.escape(title) + "$"], capture_output=True, text=True, timeout=5)
    ids = result.stdout.split()
    if result.returncode != 0 or len(ids) != 1 or not ids[0].isdigit():
        return None
    window = ids[0]
    if checked_command(["xdotool", "getwindowpid", window], "Window PID unavailable") != str(app.pid):
        return None
    if checked_command(["xdotool", "getwindowname", window], "Window title unavailable") != title:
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
    return matching_button_action(pyatspi, lambda name: name == label)


def matching_button_action(pyatspi, matches, *, disclosure=False, scroll=False):
    try:
        desktop = pyatspi.Registry.getDesktop(0)
        frames = [node for node in descendants(desktop)
                  if node.getRole() == pyatspi.ROLE_FRAME and node.name == "ComGu"]
        if len(frames) != 1:
            return None
        # WebKit may expose a summary's text as a separate accessible child
        # rather than the clickable summary itself. Match only the exact
        # requested text and inspect its nearest eligible action ancestor.
        def exact_text(node):
            if matches((node.name or '').strip()):
                return True
            if disclosure:
                try:
                    value = node.queryText()
                    if 0 < value.characterCount <= 128:
                        return matches(value.getText(0, value.characterCount).strip())
                except Exception:
                    pass
            return False

        for node in descendants(frames[0]):
            try:
                if not exact_text(node):
                    continue
                candidates = [node]
                if disclosure:
                    parent = node.parent
                    for _ in range(2):
                        if parent is None or parent == frames[0]:
                            break
                        candidates.append(parent)
                        parent = parent.parent
                for candidate in candidates:
                    try:
                        if not disclosure and candidate.getRole() != pyatspi.ROLE_PUSH_BUTTON:
                            continue
                        state = candidate.getState()
                        if not all(state.contains(flag) for flag in (
                            pyatspi.STATE_VISIBLE, pyatspi.STATE_ENABLED, pyatspi.STATE_SENSITIVE,
                        )):
                            continue
                        # Resolve an actual semantic action before scrolling;
                        # do not send keys to an unnamed panel or webview.
                        action = candidate.queryAction()
                        # WebKitGTK exposes a <summary> disclosure as an unnamed
                        # default action (action name ""); accept it only for the
                        # exact-name disclosure match above.
                        accepted = [i for i in range(action.nActions)
                                    if action.getName(i).lower() in
                                    ("click", "press", "activate", "expand", "collapse", "toggle")
                                    or (disclosure and not action.getName(i).strip())]
                        if not accepted:
                            continue
                        if not state.contains(pyatspi.STATE_SHOWING):
                            if not (disclosure or scroll):
                                continue
                            component = candidate.queryComponent()
                            try:
                                component.scrollTo(pyatspi.SCROLL_ANYWHERE)
                            except Exception:
                                pass
                            # Focusable summary/button may scroll into view
                            # asynchronously. Re-await showing; never force
                            # an invisible control's default action.
                            try:
                                if candidate.getState().contains(pyatspi.STATE_FOCUSABLE):
                                    component.grabFocus()
                            except Exception:
                                pass
                            time.sleep(0.1)
                            if not candidate.getState().contains(pyatspi.STATE_SHOWING):
                                continue
                        return action, accepted[0]
                    except Exception:
                        continue
            except Exception:
                continue
    except Exception:
        return None
    return None


def scroll_review_text(pyatspi, text):
    """Reveal a specific short named text node; never scroll arbitrary app data."""
    try:
        desktop = pyatspi.Registry.getDesktop(0)
        frames = [node for node in descendants(desktop)
                  if node.getRole() == pyatspi.ROLE_FRAME and node.name == "ComGu"]
        if len(frames) != 1:
            return False
        for node in descendants(frames[0]):
            try:
                name = (node.name or "").strip()
                if name != text:
                    value = node.queryText()
                    if not 0 < value.characterCount <= 120 or value.getText(0, value.characterCount).strip() != text:
                        continue
                if not node.getState().contains(pyatspi.STATE_VISIBLE):
                    continue
                if not node.getState().contains(pyatspi.STATE_SHOWING):
                    node.queryComponent().scrollTo(pyatspi.SCROLL_ANYWHERE)
                    time.sleep(.15)
                if node.getState().contains(pyatspi.STATE_SHOWING):
                    return True
            except Exception:
                continue
    except Exception:
        pass
    return False



def disclosure_node(pyatspi, text):
    """Return the exact visible disclosure node for a keyboard activation."""
    try:
        desktop = pyatspi.Registry.getDesktop(0)
        frames = [node for node in descendants(desktop)
                  if node.getRole() == pyatspi.ROLE_FRAME and node.name == "ComGu"]
        if len(frames) != 1:
            return None
        for node in descendants(frames[0]):
            try:
                if ((node.name or "").strip() == text
                        and node.getState().contains(pyatspi.STATE_SHOWING)):
                    return node
            except Exception:
                continue
    except Exception:
        return None
    return None


def reveal_setup_advanced(pyatspi, app, owned_window):
    action = matching_button_action(
        pyatspi, lambda name: name == "Advanced — method, program, startup",
        disclosure=True)
    if action:
        return action
    # The initial Setup navigation and heading were verified by the caller.
    # Actual wheel scrolling is confined to the far-right interior of this
    # exact owned active client; never activate any provider/control by click.
    require(window_id(app) == owned_window, "Setup owner changed")
    require(checked_command(["xdotool", "getactivewindow"], "Setup focus unavailable")
            == owned_window, "Setup owner is not active")
    _, _, width, height = client_bounds(checked_command(
        ["xwininfo", "-id", owned_window], "Setup bounds unavailable"))
    require(width >= 500 and height >= 350, "Setup geometry invalid")
    checked_command(["xdotool", "mousemove", "--window", owned_window,
                     str(width - 18), str(height // 2)],
                    "Could not reach owned Setup scroll region")
    require(checked_command(["xdotool", "getactivewindow"], "Setup focus unavailable")
            == owned_window, "Setup owner is not active")
    checked_command(["xdotool", "click", "--repeat", "3", "5"], "Owned Setup scroll failed")
    time.sleep(.15)
    return None


def capture(app, wanted_window, output, scratch, label, seconds=15):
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
    deadline = time.monotonic() + seconds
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


def roots_match(raw, expected):
    """Accept precisely the real CLI's complete approved-root projection."""
    try:
        roots = json.loads(raw)
        if not isinstance(roots, list) or len(roots) != len(expected):
            return False
        actual = {}
        for root in roots:
            if not isinstance(root, dict) or set(root) != {"name", "path"}:
                return False
            if not isinstance(root["name"], str) or not isinstance(root["path"], str):
                return False
            if root["name"] in actual:
                return False
            actual[root["name"]] = root["path"]
        return actual == expected
    except (TypeError, ValueError):
        return False


def add_review_roots(cli, profile, scratch, deadline):
    """Only use the real offline owner CLI while the fresh Core is stopped.

    No settings JSON is modified directly, and no existing real user's path
    or provider is involved. The mandatory existing lifecycle checks remain
    independent of these optional visual review fixtures.
    """
    require(core_stopped(cli, profile), "Review roots require confirmed stopped Core")
    workspace = scratch / "visual-review-roots"
    workspace.mkdir(mode=0o700)
    expected = {}
    for index in range(1, 7):
        if time.monotonic() + 4 >= deadline:
            raise SmokeFailure("Review root preparation time budget exhausted")
        alias = f"example{index:02d}"
        root = workspace / alias
        root.mkdir(mode=0o700)
        receipt = checked_command([str(cli), "roots", "add", str(root),
                                   "--profile", str(profile), "--json"],
                                  "Native offline root add refused", timeout=4)
        require(json.loads(receipt) == {"saved": True, "runtime": "not_started"},
                "Native offline root receipt unavailable")
        expected[alias] = str(root)
    require(core_stopped(cli, profile), "Offline root edit unexpectedly started Core")
    return expected


def review_dialog_text_visible(pyatspi, text):
    """Inspect only the open modal dialog's accessible subtree."""
    try:
        desktop = pyatspi.Registry.getDesktop(0)
        frames = [node for node in descendants(desktop)
                  if node.getRole() == pyatspi.ROLE_FRAME and node.name == "ComGu"]
        if len(frames) != 1:
            return False
        needle = text.casefold()
        for dialog in descendants(frames[0]):
            try:
                if dialog.getRole() != pyatspi.ROLE_DIALOG:
                    continue
                if not dialog.getState().contains(pyatspi.STATE_SHOWING):
                    continue
                for node in descendants(dialog):
                    state = node.getState()
                    if not all(state.contains(flag) for flag in
                               (pyatspi.STATE_SHOWING, pyatspi.STATE_VISIBLE)):
                        continue
                    if needle in (node.name or "").casefold():
                        return True
                    try:
                        content = node.queryText()
                        if needle in content.getText(0, min(content.characterCount, 4096)).casefold():
                            return True
                    except Exception:
                        continue
            except Exception:
                continue
    except Exception:
        pass
    return False


def review_text_visible(pyatspi, text):
    """Inspect only the test app's accessible tree; no DOM injection."""
    try:
        desktop = pyatspi.Registry.getDesktop(0)
        frames = [node for node in descendants(desktop)
                  if node.getRole() == pyatspi.ROLE_FRAME and node.name == "ComGu"]
        if len(frames) != 1:
            return False
        # CSS text-transform (for example the uppercase update state tag) is
        # reflected in the accessible text, so compare case-insensitively.
        needle = text.casefold()
        for node in descendants(frames[0]):
            try:
                state = node.getState()
                if not all(state.contains(flag) for flag in
                           (pyatspi.STATE_SHOWING, pyatspi.STATE_VISIBLE)):
                    continue
                if needle in (node.name or "").casefold():
                    return True
                try:
                    content = node.queryText()
                    if needle in content.getText(0, min(content.characterCount, 4096)).casefold():
                        return True
                except Exception:
                    continue
            except Exception:
                continue
    except Exception:
        pass
    return False


def review_screens(app, owned_window, cli, profile, scratch, output, pyatspi,
                   expected_roots, deadline, *, required_pages=False):
    """Real hosted visual evidence; required only for requested UI parity."""
    roots_verified = False
    if expected_roots:
        try:
            raw = checked_command([str(cli), "roots", "list", "--profile",
                                   str(profile), "--json"],
                                  "Authenticated review root projection failed", timeout=5)
            require(roots_match(raw, expected_roots), "Review root projection did not match owner edits")
            roots_verified = True
            print("PASS: visual review roots verified through authenticated native CLI", flush=True)
        except (SmokeFailure, ValueError):
            print("FAIL: review root projection; populated Home is not verified", flush=True)
    else:
        print("NOT_RUN: populated Home review fixture unavailable", flush=True)

    def remaining():
        return max(0.0, deadline - time.monotonic())

    def optional_screen(label, navigate, ready, confirm_roots=False, ready_seconds=6):
        if remaining() < 4:
            print(f"NOT_RUN: optional visual evidence {label} (time budget)", flush=True)
            return
        try:
            process_ok(app, "Optional visual review")
            require(window_id(app) == owned_window, "Review window unavailable")
            action = wait_for(app, "Review navigation unavailable", navigate,
                              seconds=min(6, remaining()))
            require(action[0].doAction(action[1]), "Review navigation refused")
            wait_for(app, "Review target not visible", ready, seconds=min(ready_seconds, remaining()))
            if confirm_roots:
                if roots_verified and review_text_visible(pyatspi, "/example01"):
                    print("PASS: real Home exposes a fixture folder in accessibility tree", flush=True)
                else:
                    print("NOT_RUN: fixture folder not confirmed in Home accessibility tree; see actual screenshot only", flush=True)
            if remaining() < 3:
                print(f"NOT_RUN: optional visual capture {label} (time budget)", flush=True)
                return
            capture(app, owned_window, output, scratch, label,
                    seconds=min(7, remaining()))
            return True
        except SmokeFailure as exc:
            # Preserve actual screenshot failures honestly without converting
            # them into an extra mandatory release gate.
            print(f"FAIL: optional visual evidence {label} ({exc})", flush=True)
        except Exception as exc:
            # An AT-SPI node can disappear between discovery and doAction;
            # do not promote a review-only capture to a mandatory failure.
            print(f"FAIL: optional visual evidence {label} ({type(exc).__name__})", flush=True)

    failures = []
    def page(label, navigate, ready, **kwargs):
        if not optional_screen(label, navigate, ready, **kwargs):
            failures.append(label)

    page("linux-home-review",
         lambda: button_action(pyatspi, "Home"),
         lambda: button_action(pyatspi, "Add"),
         confirm_roots=True)
    page("linux-connections-review",
         lambda: button_action(pyatspi, "Setup"),
         lambda: scroll_review_text(pyatspi, "Connect Gemini"))
    # Separately prove the wizard below the Gemini block, which cannot always
    # fit in the same client frame. This is an actual visible extra PNG.
    if "linux-connections-review" not in failures:
        if not optional_screen("linux-chatgpt-wizard-review",
                               lambda: button_action(pyatspi, "Setup"),
                               lambda: scroll_review_text(pyatspi, "Pick a folder to share")):
            print("NOT_RUN: separate wizard frame unavailable; other requested pages remain required", flush=True)
    page("linux-activity-review",
         lambda: button_action(pyatspi, "Activity"),
         lambda: review_text_visible(pyatspi, "Device actions")
                 and review_text_visible(pyatspi, "No device actions observed since ComGu opened."))
    # Classic Version opens the modal and starts exactly one metadata-only
    # check itself. Never click a second Check or any Install.
    version = checked_command([str(cli), "version"], "Native CLI version unavailable") if required_pages else None
    if required_pages:
        require(bool(re.fullmatch(r"5\.\d+\.\d+", version)), "Unexpected native CLI version")
    page("linux-status-updates-review",
         lambda: matching_button_action(pyatspi, lambda name:
                    name == "Open Updates · v" + version if version else name.startswith("Open Updates · v5")),
         # WebKitGTK's AT-SPI tree exposes each key/value row as a section
         # named by its value only; the inline "Current version" label is not
         # a separate accessible node. Require the modal's own terminal check
         # button, the exact local package version and the update note.
         lambda: review_text_visible(pyatspi, "Check for updates")
                 and (not version or review_dialog_text_visible(pyatspi, version))
                 and review_text_visible(pyatspi, "Updates replace ComGu 5"), ready_seconds=25)
    if "linux-status-updates-review" not in failures:
        if review_text_visible(pyatspi, "Update failed"):
            print("FAIL: GitHub update metadata request; UI terminal error is visible", flush=True)
        elif review_text_visible(pyatspi, "Up to date") or review_text_visible(pyatspi, "Update available"):
            print("PASS: explicit Version metadata-only check returned a release result", flush=True)
        else:
            print("NOT_RUN: live GitHub metadata outcome could not be classified", flush=True)
    if required_pages and failures:
        raise SmokeFailure("Requested visual evidence missing: " + ", ".join(failures))
    if required_pages:
        for label in ("linux-home-review", "linux-connections-review",
                      "linux-activity-review", "linux-status-updates-review"):
            require(valid_capture(output / (label + ".png")),
                    "Required prior-page PNG is not valid: " + label)
    if "linux-status-updates-review" not in failures:
        # The restored Version panel is a dialog; close only that local panel.
        close = wait_for(app, "Updates Close action unavailable",
                         lambda: button_action(pyatspi, "Close"), seconds=5)
        require(close[0].doAction(close[1]), "Updates Close action refused")

    if remaining() < 8:
        print("NOT_RUN: narrow Home visual review (time budget)", flush=True)
        return
    try:
        checked_command(["xdotool", "windowsize", "--sync", owned_window, "620", "760"],
                        "Could not size the owned narrow test window", timeout=5)
        checked_command(["xdotool", "windowmove", "--sync", owned_window, "50", "50"],
                        "Could not position the owned narrow test window", timeout=5)
        bounds = client_bounds(checked_command(["xwininfo", "-id", owned_window],
                                               "Narrow window geometry unavailable"))
        require(500 <= bounds[2] <= 700, "Native window did not reach narrow width")
        optional_screen("linux-home-narrow-review",
                        lambda: button_action(pyatspi, "Home"),
                        lambda: button_action(pyatspi, "Add"))
    except SmokeFailure as exc:
        print(f"FAIL: optional narrow visual evidence ({exc})", flush=True)
    except Exception as exc:
        print(f"FAIL: optional narrow visual evidence ({type(exc).__name__})", flush=True)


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
    session_started = time.monotonic()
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
        capture(app, owned_window, output, scratch, "linux-desktop-ready")
        setup = wait_for(app, "Visible Setup action not present in real accessibility tree",
                         lambda: button_action(pyatspi, "Setup"))
        require(setup[0].doAction(setup[1]), "Accessible Setup action refused")
        wait_for(app, "Classic Setup Gemini heading absent",
                 lambda: scroll_review_text(pyatspi, "Connect Gemini"))
        capture(app, owned_window, output, scratch, "linux-setup-before-advanced")
        advanced = wait_for(app, "Classic Setup Advanced control absent",
                            lambda: reveal_setup_advanced(pyatspi, app, owned_window), seconds=20)
        if not advanced[0].doAction(advanced[1]):
            # WebKitGTK exposes the <summary> disclosure with an unnamed default
            # action that doAction cannot invoke. Activate it as the keyboard
            # user would: focus the exact visible disclosure, then press Space.
            node = wait_for(app, "Classic Setup Advanced control absent",
                            lambda: disclosure_node(pyatspi, "Advanced — method, program, startup"),
                            seconds=5)
            try:
                node.queryComponent().grabFocus()
            except Exception:
                pass
            require(checked_command(["xdotool", "getactivewindow"], "Setup focus unavailable")
                    == owned_window, "Setup owner is not active")
            checked_command(["xdotool", "key", "--clearmodifiers", "space"],
                            "Classic Setup Advanced key refused")
            time.sleep(0.2)
        wait_for(app, "Visible Stop Core action not present in real accessibility tree",
                 lambda: matching_button_action(pyatspi, lambda name: name == "Stop Core", scroll=True))
        print("PASS: first-run Desktop, private profile, real authenticated Core readiness", flush=True)

        stop = wait_for(app, "Visible Stop Core action unavailable after capture",
                        lambda: matching_button_action(pyatspi, lambda name: name == "Stop Core", scroll=True))
        require(stop[0].doAction(stop[1]), "Accessible Stop Core action refused")
        wait_for(app, "GUI Stop did not remove Core ownership", lambda: core_stopped(cli, profile))
        wait_for(app, "Visible Start Core action did not follow Stop",
                 lambda: matching_button_action(pyatspi, lambda name: name == "Start Core", scroll=True))
        capture(app, owned_window, output, scratch, "linux-desktop-stopped")
        print("PASS: GUI Stop action and independent CLI/socket cessation", flush=True)

        # Only after the original mandatory real Stop/lease cessation can
        # the native CLI act as a temporary offline owner of this fixture.
        expected_roots = None
        if time.monotonic() + 8 < session_started + 75:
            try:
                expected_roots = add_review_roots(cli, profile, scratch, session_started + 75)
            except Exception as exc:
                print(f"FAIL: optional visual root preparation ({type(exc).__name__}); no populated screenshot claim", flush=True)
        else:
            print("NOT_RUN: optional visual root preparation (time budget)", flush=True)

        start = wait_for(app, "Visible Start Core action unavailable after capture",
                         lambda: matching_button_action(pyatspi, lambda name: name == "Start Core", scroll=True))
        require(start[0].doAction(start[1]), "Accessible Start Core action refused")
        wait_for(app, "GUI Start did not restore authenticated Core readiness",
                 lambda: status_is_running(cli_status(cli, profile)))
        wait_for(app, "Visible Stop Core action did not follow restart",
                 lambda: matching_button_action(pyatspi, lambda name: name == "Stop Core", scroll=True))
        capture(app, owned_window, output, scratch, "linux-desktop-restarted")
        print("PASS: GUI Start action restored Core without reopening Desktop", flush=True)

        # The owner requested actual Home/Setup/Activity/Version visual proof.
        # Retain bounded time and explicit result; do not silently skip a page.
        review_screens(app, owned_window, cli, profile, scratch, output, pyatspi,
                       expected_roots, session_started + 180, required_pages=True)
        print("PASS: all four requested native visual pages captured", flush=True)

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
        command = ["timeout", "--signal=TERM", "--kill-after=15s", "225s",
                   "xvfb-run", "-a", "-s", "-screen 0 1280x900x24",
                   "dbus-run-session", "--", sys.executable, "-B", str(Path(__file__).resolve()),
                   "--session", str(scratch), str(desktop), str(cli), str(output)]
        result = subprocess.run(command, env=env)
        require(result.returncode == 0, f"Linux GUI smoke failed (exit {result.returncode})")


def main():
    def interrupted(signum, _frame):
        raise SmokeInterruption(f"Received smoke interruption signal {signum}")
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
    except (SmokeFailure, SmokeInterruption) as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        sys.exit(1)
    except Exception as exc:
        # Avoid revealing arbitrary native/OS exceptions (which can contain
        # paths or local control details) in the public CI job.
        print(f"FAIL: Linux GUI smoke could not complete ({type(exc).__name__})", file=sys.stderr)
        sys.exit(1)
