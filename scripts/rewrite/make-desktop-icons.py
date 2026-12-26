"""Rebuild the checked-in native branding from the original v4.1.7 header artwork.

Build-time only (Pillow 13.0.0). No installer/runtime image dependency.
Keep Linux's 256px RGBA PNG byte-identical to the largest Windows ICO frame.
"""
import hashlib
import io
import struct
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "artwork/comgu-logo.jpg"
SOURCE_SHA = "f740010871186c47a43c8fa47ffec2044ed393851921c7eb5f6ad9ab6c6a5ec5"
if hashlib.sha256(SOURCE.read_bytes()).hexdigest() != SOURCE_SHA:
    raise ValueError("Unexpected mascot artwork")
with Image.open(SOURCE) as image:
    image = image.convert("RGBA")
    frames = []
    for side in (256, 128, 64, 48, 32, 16):
        data = io.BytesIO()
        image.resize((side, side), Image.Resampling.LANCZOS).save(
            data, format="PNG", compress_level=9
        )
        frames.append((side, data.getvalue()))

offset = 6 + 16 * len(frames)
headers = [struct.pack("<HHH", 0, 1, len(frames))]
for side, frame in frames:
    headers.append(struct.pack("<BBBBHHII", side % 256, side % 256, 0, 0, 1, 32, len(frame), offset))
    offset += len(frame)
(ROOT / "apps/desktop-windows-v5/icons/icon.ico").write_bytes(
    b"".join(headers) + b"".join(frame for _, frame in frames)
)
(ROOT / "apps/desktop-linux-v5/icons/icon.png").write_bytes(frames[0][1])
