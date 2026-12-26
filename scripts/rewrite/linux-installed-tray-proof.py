"""Optional ordinary-user Xfce Status Tray observation on the disposable X11 bus.

This is a system panel, not a simulated tray or a renderer drawing of our icon.
Read the installed process's SNI pixmap, then observe what changed in the actual
tray-only panel after it registered. Never capture app windows or full screens.
No provider, personal session or account is used. Called only by the qualified
installed upgrade probe; it is not a separate release gate.
"""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import time
from xml.etree import ElementTree as ET


WATCHER = "org.kde.StatusNotifierWatcher"
WATCH_PATH = "/StatusNotifierWatcher"
PROPS = "org.freedesktop.DBus.Properties"
DAEMON = "org.freedesktop.DBus"
DAEMON_PATH = "/org/freedesktop/DBus"
ICON = Path("/usr/share/icons/hicolor/256x256/apps/com.comgu.v5.desktop.png")
# Matches apps/desktop-linux-v5/icons/icon.png in this candidate. SNI returns
# the uncompressed ARGB pixels; the real package also verifies the PNG bytes.


class Mismatch(Exception):
    """An exercised conflict, not a missing desktop prerequisite."""


class Tray:
    def __init__(self, scratch, smoke):
        self.scratch = scratch
        self.smoke = smoke
        self.process = None
        self.qualified = False
        self.capture = None

    def result(self, status, reason):
        print(f"LINUX_INSTALLED_TRAY {status} {reason}", flush=True)

    def call(self, service, path, interface, method, sig, values):
        return self.bus.call_sync(service, path, interface, method,
            self.GLib.Variant(sig, tuple(values)), None,
            self.Gio.DBusCallFlags.NO_AUTO_START, 700, None).unpack()[0]

    def get(self, service, path, interface, prop):
        return self.call(service, path, PROPS, "Get", "(ss)", (interface, prop))

    def panel_rect(self):
        ids = subprocess.run(["xdotool", "search", "--onlyvisible", "--pid", str(self.process.pid),
                              "--class", "xfce4-panel"], capture_output=True, text=True, timeout=2)
        for win in ids.stdout.split()[:16]:
            if not win.isdecimal():
                continue
            types = self.smoke.checked_command(["xprop", "-id", win, "_NET_WM_WINDOW_TYPE"],
                                               "panel type unavailable", timeout=2)
            if "_NET_WM_WINDOW_TYPE_DOCK" not in types:
                continue
            who = self.smoke.checked_command(["xdotool", "getwindowpid", win], "panel pid unknown", 2)
            if who != str(self.process.pid):
                continue
            rect = self.smoke.client_bounds(self.smoke.checked_command(
                ["xwininfo", "-id", win], "panel geometry unavailable", 2))
            x, y, w, h = rect
            if x >= 0 and y >= 0 and 32 <= w <= 4096 and 16 <= h <= 64:
                return (x, y, x + w, y + h)
        return None

    def pixels(self, rect):
        from PIL import ImageGrab
        return ImageGrab.grab(bbox=rect, xdisplay=os.environ["DISPLAY"]).convert("RGB")

    def start(self):
        try:
            if not shutil.which("xfce4-panel"):
                self.result("NOT_RUN", "optional_xfce_panel_unavailable")
                return
            from gi.repository import Gio, GLib
            self.Gio, self.GLib = Gio, GLib
            self.bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
            base = self.scratch / "config"
            if Path(os.environ["XDG_CONFIG_HOME"]) != base:
                self.result("NOT_RUN", "isolated_config_unavailable")
                return
            # Xfconf's version comes from this runner's own stock package.
            default = ET.parse("/etc/xdg/xfce4/panel/default.xml").getroot()
            version = default.find("property[@name='configver']").get("value")
            if not version or not version.isdecimal():
                self.result("NOT_RUN", "panel_schema_unavailable")
                return
            cfg = base / "xfce4/xfconf/xfce-perchannel-xml"
            cfg.mkdir(parents=True, mode=0o700, exist_ok=True)
            xml = ET.Element("channel", name="xfce4-panel", version="1.0")
            def prop(node, name, kind, value=None):
                return ET.SubElement(node, "property", {"name":name, "type":kind,
                    **({"value":str(value)} if value is not None else {})})
            prop(xml, "configver", "int", version)
            panels = prop(xml, "panels", "array")
            ET.SubElement(panels, "value", type="int", value="1")
            one = prop(panels, "panel-1", "empty")
            for key, kind, val in (("position","string","p=6;x=0;y=0"),
                ("position-locked","bool","true"), ("length","uint","100"),
                ("size","uint","38"), ("icon-size","uint","32")):
                prop(one,key,kind,val)
            ids = prop(one,"plugin-ids","array")
            ET.SubElement(ids, "value", type="int", value="1")
            systray = prop(prop(xml,"plugins","empty"),"plugin-1","string","systray")
            prop(systray,"icon-size","int","32")
            target = cfg / "xfce4-panel.xml"
            with target.open("xb") as f:  # never replace another session's configuration
                ET.ElementTree(xml).write(f, encoding="utf-8", xml_declaration=True)
            self.process = subprocess.Popen(["xfce4-panel", "--disable-wm-check"],
                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                start_new_session=True)
            end = time.monotonic() + 7
            while self.process.poll() is None and time.monotonic() < end:
                try:
                    active = self.get(WATCHER,WATCH_PATH,WATCHER,"IsStatusNotifierHostRegistered")
                    entries = self.get(WATCHER,WATCH_PATH,WATCHER,"RegisteredStatusNotifierItems")
                    rect = self.panel_rect() if active and not entries else None
                    if rect:
                        first = self.pixels(rect)
                        time.sleep(.2)
                        baseline = self.pixels(rect)
                        if first.tobytes() != baseline.tobytes():
                            continue
                        self.bounds, self.before, self.qualified = rect, baseline, True
                        return
                except Exception:
                    pass  # panel may still be registering its watcher
                time.sleep(.15)
            self.result("NOT_RUN", "no_ready_empty_native_status_tray")
        except Exception:
            self.result("NOT_RUN", "isolated_panel_or_pixel_capture_unavailable")

    def registered_pixmaps(self, pid):
        entries = self.get(WATCHER,WATCH_PATH,WATCHER,"RegisteredStatusNotifierItems")
        if len(entries) > 1:
            raise ValueError("ambiguous tray population")
        for entry in entries:
            dest, _, path = entry.partition("/")
            # Obtain the real bus client's unique name and OS PID, not its title.
            if not dest:
                continue
            owner = self.call(DAEMON,DAEMON_PATH,DAEMON,"GetNameOwner","(s,)",(dest,))
            if self.call(DAEMON,DAEMON_PATH,DAEMON,"GetConnectionUnixProcessID","(s,)",(owner,)) != pid:
                continue
            return self.get(owner, "/"+(path or "StatusNotifierItem"),
                            "org.kde.StatusNotifierItem", "IconPixmap")
        return None

    def observe(self, app):
        if not self.qualified:
            return
        try:
            from PIL import Image, ImageChops
            if self.process.poll() is not None:
                self.result("NOT_RUN", "native_panel_exited")
                return
            with Image.open(ICON) as icon:
                rgba = icon.convert("RGBA")
                dims = rgba.size
                r, g, b, a = rgba.split()
                argb = Image.merge("RGBA", (a,r,g,b)).tobytes()
            seen = False
            end = time.monotonic() + 6
            while time.monotonic() < end and app.poll() is None:
                pixmaps = self.registered_pixmaps(app.pid)
                if pixmaps is None:
                    time.sleep(.15)
                    continue
                if not any((w,h) == dims and bytes(data) == argb for w,h,data in pixmaps[:16]):
                    raise Mismatch("registered_pixmap_not_the_packaged_crt")
                seen = True
                if self.panel_rect() != self.bounds:
                    self.result("NOT_RUN", "panel_geometry_changed")
                    return
                panel = self.pixels(self.bounds)
                change = ImageChops.difference(self.before,panel).convert("L")
                mask = change.point(lambda x: 255 if x > 12 else 0)
                box = mask.getbbox()
                if box and box[2]-box[0] <= 105 and mask.histogram()[255] >= 40:
                    # Only one SNI item was added to a verified empty/status-
                    # tray-only panel. Save a bounded crop of those real pixels.
                    x0,y0,x1,y1 = box
                    cropped = panel.crop((max(0,x0-6),max(0,y0-6),
                                          min(panel.width,x1+6),min(panel.height,y1+6)))
                    self.capture = (cropped, box)
                    return
                time.sleep(.18)
            if self.process.poll() is not None or app.poll() is not None:
                self.result("NOT_RUN", "native_host_or_app_went_away")
                return
            if not seen:
                raise Mismatch("installed_app_registered_no_tray_item_on_verified_host")
            self.result("NOT_RUN", "exact_sni_icon_observed_but_panel_pixels_unproven")
        except Mismatch as e:
            self.result("FAIL", str(e))
        except Exception:
            self.result("NOT_RUN", "panel_or_bus_became_unavailable")

    def after_app_exit(self):
        # A transient overlay must not become tray evidence. Require the SNI
        # item and the exact newly occupied region to disappear with the app.
        if self.capture is None:
            return
        try:
            from PIL import ImageChops
            cropped, box = self.capture
            end = time.monotonic() + 4
            while self.process.poll() is None and time.monotonic() < end:
                gone = not self.get(WATCHER,WATCH_PATH,WATCHER,"RegisteredStatusNotifierItems")
                if gone and self.panel_rect() == self.bounds:
                    now = self.pixels(self.bounds).crop(box)
                    diff = ImageChops.difference(now,self.before.crop(box)).convert("L")
                    # The panel itself may dither by one level. A surviving
                    # icon-sized change will not pass this equality check.
                    if diff.point(lambda x: 255 if x > 12 else 0).histogram()[255] <= 3:
                        output = self.scratch / "installed-crt-tray.png"
                        with output.open("xb") as f:
                            cropped.save(f,format="PNG")
                        digest = hashlib.sha256(output.read_bytes()).hexdigest()
                        self.result("PASS", "native_xfce_panel=visible item_removed=verified "
                                    f"sni_owner_pid=verified argb=exact crop_sha256={digest}")
                        return
                time.sleep(.15)
            self.result("NOT_RUN", "exact_sni_observed_but_panel_removal_unproven")
        except Exception:
            self.result("NOT_RUN", "post_exit_panel_capture_unavailable")

    def close(self):
        self.smoke.stop_process(self.process)
