#!/usr/bin/env python3
"""Compares the Skia render with the WebGL render inside the panel: mean and 99th percentile of the absolute difference per channel
(0..255), and writes an amplified difference picture. Usage: compare.py <skia.png> <webgl.png> <diff.png>"""
import sys
import numpy as np
from PIL import Image

a = np.asarray(Image.open(sys.argv[1]).convert("RGB")).astype(float)
b = np.asarray(Image.open(sys.argv[2]).convert("RGB")).astype(float)
x, y, w, h = 560, 300, 800, 420
d = np.abs(a - b)[y:y + h, x:x + w]
print(f"panel {w}x{h}: mean |diff| {d.mean():.2f}, p99 {np.percentile(d, 99):.1f}, max {d.max():.0f} (of 255)")
inner = np.abs(a - b)[y + 120:y + h - 120, x + 120:x + w - 120]
print(f"flat top: mean |diff| {inner.mean():.2f}, max {inner.max():.0f}")
Image.fromarray(np.clip(np.abs(a - b) * 8, 0, 255).astype(np.uint8)).save(sys.argv[3])
