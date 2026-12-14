"""Compares the old glass path of the page with the CSS glass (`?cssglass=1`) on the box.

Three variants, one session each, always with the installed UI and lumon-server of the box:
  old      the box's own root file system (/storage/wpe-next, Debian WebKit), the page as the service shows it
  nix-old  the Nix closure (patched WebKit) with the same page: the old path again, to see what the WebKit alone changes
  nix-css  the Nix closure with `&cssglass=1`: the elements that lie over the page are glass by backdrop-filter

In each session the UI is driven by key presses (the way tools/wpe/render_check.py does it) to the home screen, the context menu of a card, the
details of a film and the settings, the display plane is captured in each, and the dialogs are opened and closed a number of times to read the time
the page takes from the key to the second frame after the dialog (`dialogOpenMs` of ?probe=1) and the frames the shell reports during that time.
Afterwards the pictures are compared, variant against variant, state by state.

    compare_glass.py [--cycles 8] [--variants old,nix-old,nix-css] [--host <box>]

Needs the devShell of the flake or numpy and Pillow, ssh access, build/lumon-wpe.tar.gz (the closure) and the UI installed on the box. The box must be
idle (/api/player); a session stops lumon.service, and the supervisor starts it again at its end. Results are in build/compare-glass/.
"""
import argparse
import gzip
import json
import os
import re
import statistics
import subprocess
import sys
import time

import numpy as np
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, os.path.join(ROOT, "tools", "wpe"))
import render_check as rc  # noqa: E402  (the Box and the Tour of the rendering checks)

STORE = rc.STORE
CLOSURE_ROOT = "/storage/lumon-nix-test/root"
PAGE = "index.html?video=1&probe=1"


def prepare_closure(box, tar):
    """Unpacks the closure into a root directory with what the supervisor expects of the root of lumon-shell: /usr/local/bin/lumon-shell and /usr/bin/env."""
    names = subprocess.run(["tar", "-tzf", tar], capture_output=True, text=True, check=True).stdout.splitlines()
    shell = "/" + next(n for n in names if re.fullmatch(r"nix/store/[a-z0-9]{32}-lumon-shell-[0-9.]+/bin/lumon-shell", n))
    env = "/" + next(n for n in names if re.fullmatch(r"nix/store/[a-z0-9]{32}-coreutils-[0-9.]+/bin/env", n))
    box.run("mkdir -p /storage/lumon-nix-test/root", check=True)
    box.copy_to(tar, "/storage/lumon-nix-test/closure.tar.gz")
    box.run("tar -xzf /storage/lumon-nix-test/closure.tar.gz -C %s && rm /storage/lumon-nix-test/closure.tar.gz && "
            "mkdir -p %s/usr/local/bin %s/usr/bin %s/tmp %s/etc && ln -sf %s %s/usr/local/bin/lumon-shell && ln -sf %s %s/usr/bin/env && "
            "echo 'root:x:0:0:root:/tmp:/bin/false' > %s/etc/passwd && echo 'root:x:0:' > %s/etc/group"
            % (CLOSURE_ROOT, CLOSURE_ROOT, CLOSURE_ROOT, CLOSURE_ROOT, CLOSURE_ROOT, shell, CLOSURE_ROOT, env, CLOSURE_ROOT, CLOSURE_ROOT, CLOSURE_ROOT),
            check=True, timeout=600)


def remove_closure(box):
    box.run("for m in $(grep ' /storage/lumon-nix-test/' /proc/mounts | awk '{print $2}' | sort -r); do umount \"$m\"; done; "
            "grep -q ' /storage/lumon-nix-test/' /proc/mounts || rm -rf /storage/lumon-nix-test")


def start_session(box, variant):
    """Starts the supervisor of the box (not as the service) in an ssh connection of its own, which stays open for the session: the supervisor stops
    lumon.service, runs the server and the shell, and at its end the player of the box is started again by restore-ui.sh. Returns the process."""
    env = "UI_ENGINE=lumon-shell CPU_RASTER=0 NO_SWITCH=1 FLIP_TRACE=1"
    page = PAGE
    if variant != "old":
        env += " NEXT_ROOT=" + CLOSURE_ROOT
    if variant == "nix-css":
        page += "&cssglass=1"
    command = "rm -f %s/session-stop; cd %s && env %s sh %s/supervise.sh /storage/wpe '%s' 900 /storage/videos/none.mkv > %s/session.out 2>&1" % (
        STORE, STORE, env, STORE, page, STORE)
    return subprocess.Popen([rc.SSH, "-o", "ConnectTimeout=10", "root@" + box.host, command], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL)


def stop_session(box, process=None):
    """Ends the session (the supervisor leaves its loop when session-stop exists) and makes sure that the player of the box runs again."""
    box.run("touch %s/session-stop" % STORE)
    for _ in range(60):
        time.sleep(2)
        out = box.run("ps | grep '[s]upervise.sh' | grep -vc none.mkv; systemctl is-active lumon").split()
        if out[:2] == ["0", "active"]:
            break
    else:
        box.run("systemctl start lumon")
        raise RuntimeError("the session did not end and the player was started again by hand")
    if process is not None:
        try:
            process.wait(timeout=20)
        except subprocess.TimeoutExpired:
            process.kill()


def png_of(box, name, directory):
    geometry = box.capture("/tmp/cg-" + name)
    local = os.path.join(directory, name + ".raw.gz")
    box.copy_from("/tmp/cg-%s.raw.gz" % name, local)
    box.run("rm -f /tmp/cg-%s.raw.gz" % name)
    width, height, fourcc, pitch = geometry
    raw = np.frombuffer(gzip.decompress(open(local, "rb").read()), dtype=np.uint8).reshape(height, pitch // 4, 4)[:, :width]
    # XR24 / AR24 are B, G, R, X; AB24 is R, G, B, A
    rgb = raw[:, :, [0, 1, 2]] if fourcc == "AB24" else raw[:, :, [2, 1, 0]]
    os.remove(local)
    Image.fromarray(rgb).save(os.path.join(directory, name + ".png"))
    return rgb


def dialog_latency(box, tour, opener, cycles):
    """Opens and closes a dialog `cycles` times; the page posts dialogOpenMs each time it is on the page. Returns the list of milliseconds."""
    before = int(box.run("grep -c dialogOpenMs %s/telemetry.log" % STORE).strip() or 0)
    for _ in range(cycles):
        opener()
        time.sleep(1.2)
        tour.press("Escape")
        time.sleep(1.0)
    lines = box.run("grep dialogOpenMs %s/telemetry.log" % STORE).splitlines()[before:]
    return [json.loads(line[line.index("{"):])["dialogOpenMs"] for line in lines]


def run_variant(box, variant, directory, cycles):
    os.makedirs(directory, exist_ok=True)
    process = start_session(box, variant)
    tour = rc.Tour(box)
    shots = {}
    result = {"variant": variant, "frames": []}
    try:
        state = {}
        for _ in range(60):
            time.sleep(2)
            state = (box.probe() or {}).get("state", {})
            if state.get("route") == "home":
                break
        else:
            raise RuntimeError("the page did not report its state")
        time.sleep(6)   # the boot animation
        tour.to_tabs()
        tour.press("ArrowDown")
        time.sleep(1.5)
        shots["home"] = png_of(box, "home", directory)
        tour.press("c")
        time.sleep(1.5)
        shots["menu"] = png_of(box, "menu", directory)
        tour.press("Escape")
        time.sleep(1.0)
        tour.press("Enter")
        time.sleep(2.5)
        shots["detail"] = png_of(box, "detail", directory)
        tour.press("Escape")
        time.sleep(1.0)
        tour.tab(5)
        time.sleep(1.5)
        shots["settings"] = png_of(box, "settings", directory)
        tour.press("Escape")
        time.sleep(1.0)
        # the latency of the settings dialog and of the menu
        tour.to_tabs()
        result["settings_open_ms"] = dialog_latency(box, tour, lambda: (tour.to_tabs(), tour.tab(5)), cycles)
        tour.to_tabs()
        tour.press("ArrowDown")
        time.sleep(1.0)
        result["menu_open_ms"] = dialog_latency(box, tour, lambda: tour.press("c"), cycles)
        result["pss_mb"] = box.pss()
        result["frames"] = box.run("grep -h 'frames:' %s/shell.log | tail -n 30" % STORE).splitlines()
    finally:
        stop_session(box, process)
    return shots, result


def compare(a, b):
    diff = np.abs(a.astype(int) - b.astype(int))
    return {"mean": float(diff.mean()), "p99": float(np.percentile(diff, 99)), "over16": float((diff.max(axis=2) > 16).mean() * 100)}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--cycles", type=int, default=8)
    parser.add_argument("--variants", default="old,nix-old,nix-css")
    parser.add_argument("--host", default="coreelec.local")
    args = parser.parse_args()
    out = os.path.join(ROOT, "build", "compare-glass")
    os.makedirs(out, exist_ok=True)
    # the control socket of ssh has a path length limit: a short directory of its own
    control = os.path.expanduser("~/.cache/cg")
    os.makedirs(control, exist_ok=True)
    box = rc.Box(args.host, control)
    if not box.free():
        sys.exit("the box is busy (a playback or another session)")
    variants = args.variants.split(",")
    print("health before:", box.health())
    all_shots, results = {}, {}
    try:
        if any(v != "old" for v in variants):
            prepare_closure(box, os.path.join(ROOT, "build", "lumon-wpe.tar.gz"))
        for variant in variants:
            print("== " + variant, flush=True)
            all_shots[variant], results[variant] = run_variant(box, variant, os.path.join(out, variant), args.cycles)
            time.sleep(25)   # the player of the box is up again
    finally:
        remove_closure(box)
        print("health after:", box.health())
    for variant, result in results.items():
        for key in ("settings_open_ms", "menu_open_ms"):
            values = result.get(key, [])
            if values:
                print("%-8s %-16s n=%d median %.0f ms, mean %.0f, max %d  %s" % (variant, key, len(values), statistics.median(values), statistics.mean(values), max(values), values))
        print("%-8s memory (PSS MB) %s" % (variant, result.get("pss_mb")))
        print("%-8s last frame lines: %s" % (variant, "; ".join(result.get("frames", [])[-3:])))
    json.dump(results, open(os.path.join(out, "results.json"), "w"), indent=1)
    names = [v for v in variants if v in all_shots]
    for i, left in enumerate(names):
        for right in names[i + 1:]:
            for state in ("home", "menu", "detail", "settings"):
                if state in all_shots[left] and state in all_shots[right]:
                    d = compare(all_shots[left][state], all_shots[right][state])
                    print("%s vs %s, %-8s mean |diff| %.2f, p99 %.0f, pixels over 16: %.2f %%" % (left, right, state, d["mean"], d["p99"], d["over16"]))


if __name__ == "__main__":
    main()
