"""Unit tests for smoke evidence checks; not a real GUI launch claim."""
import subprocess
import tempfile
import unittest
from pathlib import Path

from PIL import Image, ImageDraw
from gui_smoke import status_is_running, valid_capture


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
