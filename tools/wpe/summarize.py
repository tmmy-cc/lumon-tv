"""Summarizes the telemetry lines printed by session.sh or run-on-box.sh (read from stdin).

Each line is "<time> {json}" with fps, p95 and max frame times per two-second window. The first
window covers page load and is left out. These are the frames the page's main thread produced: WebKit drives them
with a timer of its own. What reached the display are the flips that cog reports with COG_PLATFORM_DRM_FRAME_LOG=1
("frames: flips=..."); a refresh counts as missed when the picture was moving and no new frame was there for it.

Usage: session.sh ... | summarize.py
"""
import json
import re
import statistics
import sys

windows = []
flips = []
kernel_flips = []
for line in sys.stdin:
    frame_log = re.search(r"frames: flips=(\d+) missed=(\d+) longest_ms=([\d.]+)", line)
    if frame_log:
        (kernel_flips if "kernel frames:" in line else flips).append((int(frame_log.group(1)), int(frame_log.group(2)), float(frame_log.group(3))))
        continue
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

for name, log in (("display", flips), ("display (kernel)", kernel_flips)):
    moving = [f for f in log[1:] if f[0] >= 20]
    if moving:
        shown, missed = sum(f[0] for f in moving), sum(f[1] for f in moving)
        print("%s: %d flips, %d refreshes missed: %.1f fps while moving, longest gap %.0f ms"
              % (name, shown, missed, 60 * shown / (shown + missed), max(f[2] for f in moving)))

# per demo step: frames, mean and worst frame time, over all windows
steps = {}
for w in windows:
    for name, (n, mean, worst) in w.get("steps", {}).items():
        a = steps.setdefault(name, [0, 0.0, 0.0])
        a[0] += n
        a[1] += n * mean
        a[2] = max(a[2], worst)
home = [v for name, v in steps.items() if name.endswith("@home")]
if home:
    print("home transitions: %.1f fps" % (1000 * sum(v[0] for v in home) / sum(v[1] for v in home)))
if steps:
    print("%-26s %6s %9s %8s" % ("step (key @screen)", "frames", "mean ms", "worst ms"))
    for name, (n, total, worst) in sorted(steps.items(), key=lambda kv: -kv[1][1] / kv[1][0]):
        print("%-26s %6d %9.1f %8.0f" % (name, n, total / n, worst))
