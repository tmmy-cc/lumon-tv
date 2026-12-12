#!/usr/bin/env python3
"""Reads the captures of the animated page of tools/webkit/glass-smoke.html?anim=1 (raw XR24 planes 1920x1080, in time order) and checks the
transition of the lumon-glass() arguments: the white bar at y = 35 gives the progress of each capture (width - 1) / 1000 while the animation is paused
at 16 progress values; the distance of the panel from the capture at progress 0 must grow with the progress without a jump. Prints a table and
exits 1 when the distance is not monotonic or a step is larger than 3 times the mean step (the response is concave: the first step is the largest).
Usage: analyse-transition.py <capture.raw>..."""
import sys

import numpy as np

W, H = 1920, 1080
frames = []
for path in sys.argv[1:]:
    raw = np.frombuffer(open(path, "rb").read(), dtype=np.uint8).reshape(H, W, 4)[:, :, [2, 1, 0]].astype(float)
    bar = int((raw[35, :1100, :].min(axis=1) > 200).sum())   # white pixels of the bar
    frames.append((bar, raw[300:720, 560:1360]))
# the reference is the capture with the smallest progress that is a step (the bar is progress * 1000 + 1 px wide)
steps_seen = [f for f in frames if f[0] > 0]
zero_bar = min(f[0] for f in steps_seen)
zero = next(f for f in steps_seen if f[0] == zero_bar)[1]
base = (zero_bar - 1) / 1000
by_progress = {}
for bar, panel in frames:
    if bar == 0:
        continue
    by_progress.setdefault(round((bar - 1) / 1000, 1), []).append(np.abs(panel - zero).mean())
print(f"progress  captures  mean |panel - panel at {base:.1f}|")
for p in sorted(by_progress):
    print(f"{p:8.1f}  {len(by_progress[p]):8d}  {np.mean(by_progress[p]):8.3f}  (spread {np.ptp(by_progress[p]):.3f})")
ps = sorted(by_progress)
d = [np.mean(by_progress[p]) for p in ps]
steps = np.diff(d)
mono = bool((steps > -0.05).all())
jump = float(steps.max() / steps.mean()) if len(steps) and steps.mean() > 0 else 0
print(f"monotonic {mono}, largest step / mean step {jump:.2f}")
rest = [np.abs(panel - zero).mean() for bar, panel in frames if bar == 0]
if rest:
    print(f"running CSS transition: {len(rest)} captures, distance from progress 0: min {min(rest):.2f} max {max(rest):.2f} (end state {d[-1]:.2f})")
sys.exit(0 if mono and jump <= 3.0 else 1)
