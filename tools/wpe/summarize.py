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
