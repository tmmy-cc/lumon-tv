"""Summarizes the telemetry lines printed by run-on-box.sh (read from stdin).

Each line is "<time> {json}" with fps, p95 and max frame times per two-second window. The first
window covers page load and is left out.

Usage: run-on-box.sh ... | summarize.py
"""
import json
import re
import statistics
import sys

windows = []
for line in sys.stdin:
    match = re.match(r"^(?:\d\d:\d\d:\d\d )?(\{\"fps\".*\})\s*$", line)
    if match:
        windows.append(json.loads(match.group(1)))

windows = windows[1:]
if not windows:
    sys.exit("no telemetry windows found")

fps = [w["fps"] for w in windows]
p95 = [w["p95"] for w in windows]
print("windows (2 s each): %d" % len(windows))
print("fps   mean %.1f  median %.1f  min %.1f" % (statistics.mean(fps), statistics.median(fps), min(fps)))
print("windows at 55 fps or more: %d%%" % round(100 * sum(1 for f in fps if f >= 55) / len(fps)))
print("windows below 45 fps:      %d%%" % round(100 * sum(1 for f in fps if f < 45) / len(fps)))
print("p95 frame time: median %.0f ms  worst %.0f ms   (16.7 ms = 60 fps)" % (statistics.median(p95), max(p95)))
print("longest single frame: %.0f ms" % max(w["max"] for w in windows))

# per demo step: frames, mean and worst frame time, over all windows
steps = {}
for w in windows:
    for name, (n, mean, worst) in w.get("steps", {}).items():
        a = steps.setdefault(name, [0, 0.0, 0.0])
        a[0] += n
        a[1] += n * mean
        a[2] = max(a[2], worst)
if steps:
    print("%-26s %6s %9s %8s" % ("step (key @screen)", "frames", "mean ms", "worst ms"))
    for name, (n, total, worst) in sorted(steps.items(), key=lambda kv: -kv[1][1] / kv[1][0]):
        print("%-26s %6d %9.1f %8.0f" % (name, n, total / n, worst))
