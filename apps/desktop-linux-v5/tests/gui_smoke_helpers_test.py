"""Unit tests for smoke evidence checks; not a real GUI launch claim."""
import subprocess
import tempfile
import unittest
from pathlib import Path

from PIL import Image, ImageDraw
from gui_smoke import SmokeFailure, client_bounds, crop_visible_client, inspect_capture, status_is_running, valid_capture


class GuiSmokeHelperTests(unittest.TestCase):
    def test_reject_empty_uniform_and_titlebar_only(self):
        with tempfile.TemporaryDirectory() as directory:
            image_path = Path(directory) / "capture.png"
            self.assertFalse(valid_capture(image_path))
            image = Image.new("RGB", (800, 600), "#141414")
            image.save(image_path)
            self.assertFalse(valid_capture(image_path))
            draw = ImageDraw.Draw(image)
            # A title bar with text and borders must not turn a blank client
            # area into passing visual evidence.
            draw.rectangle((0, 0, 799, 40), fill="white")
            draw.rectangle((20, 5, 100, 35), fill="blue")
            image.save(image_path)
            self.assertFalse(valid_capture(image_path))
            draw.rectangle((250, 250, 350, 350), fill="red")
            draw.rectangle((450, 250, 550, 350), fill="green")
            image.save(image_path)
            self.assertTrue(valid_capture(image_path))

    def test_capture_crops_actual_root_pixels_and_refuses_clipping(self):
        info = """xwininfo: Window id: 0x200001 "ComGu 5"
  Absolute upper-left X:  50
  Absolute upper-left Y:  80
  Relative upper-left X:  0
  Relative upper-left Y:  0
  Width: 1100
  Height: 760
  Map State: IsViewable
"""
        bounds = client_bounds(info)
        self.assertEqual(bounds, (50, 80, 1100, 760))
        with self.assertRaises(SmokeFailure):
            client_bounds(info.replace("IsViewable", "IsUnMapped"))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "display.png"
            client = Path(directory) / "client.png"
            image = Image.new("RGB", (1280, 900), "white")
            draw = ImageDraw.Draw(image)
            draw.rectangle((50, 80, 1149, 839), fill="#151515")
            # Nonuniform background outside the window must not make an
            # actually blank client area pass the capture check.
            draw.rectangle((0, 0, 25, 500), fill="red")
            draw.rectangle((1180, 0, 1279, 899), fill="blue")
            image.save(root)
            crop_visible_client(root, bounds, client)
            self.assertEqual(inspect_capture(client), (False, "1100x760, interior colors 1"))
            draw.rectangle((300, 300, 400, 400), fill="green")
            draw.rectangle((500, 300, 600, 400), fill="blue")
            image.save(root)
            crop_visible_client(root, bounds, client)
            self.assertTrue(valid_capture(client))
            with self.assertRaises(SmokeFailure):
                crop_visible_client(root, (300, 80, 1100, 760), client)
            with self.assertRaises(SmokeFailure):
                crop_visible_client(root, (-1, 80, 1100, 760), client)

    def test_status_requires_successful_authenticated_running_and_held(self):
        def result(code, payload):
            return subprocess.CompletedProcess([], code, payload, "")
        self.assertTrue(status_is_running(result(0, '{"runtime":"running","lease":"held"}')))
        self.assertFalse(status_is_running(result(1, '{"runtime":"running","lease":"held"}')))
        self.assertFalse(status_is_running(result(0, '{"runtime":"running","lease":"released"}')))
        self.assertFalse(status_is_running(result(0, '{"runtime":"stopped","lease":"held"}')))
        self.assertFalse(status_is_running(result(0, 'not-json')))


if __name__ == "__main__":
    unittest.main()
