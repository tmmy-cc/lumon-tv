#!/usr/bin/env python3
"""Compares a capture of the display (1920x1080 PNG, e.g. <out>-gray.png of tools/wpe/fb2png.py) showing tools/webkit/glass-smoke.html with
the render of the Skia harness (glass-harness/reference/skia.png, the crop 460,240 to 1460,780 of the page). Prints the mean and the 99th
percentile of the absolute difference per channel inside the panel (800x420 at 560,300) and over its flat top, and writes an amplified
difference picture. Usage: compare-capture.py <capture.png> <diff.png>"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image

reference = np.asarray(Image.open(Path(__file__).parent / "glass-harness/reference/skia.png").convert("RGB")).astype(float)
capture = np.asarray(Image.open(sys.argv[1]).convert("RGB")).astype(float)[240:780, 460:1460]
diff = np.abs(reference - capture)
px, py, pw, ph = 100, 60, 800, 420   # the panel inside the crop
panel = diff[py:py + ph, px:px + pw]
flat = diff[py + 120:py + ph - 120, px + 120:px + pw - 120]
print(f"panel: mean |diff| {panel.mean():.2f}, p99 {np.percentile(panel, 99):.1f}, max {panel.max():.0f} (of 255)")
print(f"flat top: mean |diff| {flat.mean():.2f}, max {flat.max():.0f}")
print(f"outside the panel: mean |diff| {np.delete(diff.reshape(-1, 3), np.s_[:0], axis=0).mean():.2f}")
Image.fromarray(np.clip(diff * 8, 0, 255).astype(np.uint8)).save(sys.argv[2])
