"""Rendering checks of the Lumen UI on the box: runs test sessions with one browser engine, captures the display plane and
writes a report with numbers and pictures to tools/wpe/results/<time>-<engine>/ (git-ignored).

    tools/wpe/check-render.sh [--engine lumon-shell|cog] [--parts tour,tiles,anim,soak,overlay,inject] [--runs 2]
                              [--soak-minutes 30] [--cog-module <libcogplatform-drm.so>] [--host <box>]

Parts (each runs its own session; one session at a time, the player of the box is restored after each):
  tour     every screen of the UI by key presses (POST /api/key); after each step the display plane is captured and
           compared tile by tile with a reference render of the same state in headless Chrome (?still=1&state=...,
           the state comes from the page itself with ?probe=1); flags differing tiles, colour shifts, banding and alpha holes
  tiles    tools/wpe/tiles.html: a closed round of keys whose five resting pictures must always look the same
  anim     the scripted demo (?demo=1): frames that reached the display while the picture moved, home transitions
  soak     random key presses for --soak-minutes with a capture every minute: frozen picture, memory trend, refused flips
  overlay  a playback of the test clip under the player screen: the page must be transparent where the video shows
  inject   the web process is killed and the display mode is changed under the running browser: time until the picture
           moves again
Needs the devShell of the flake (numpy, Pillow), ssh access to the box and Google Chrome for the references.
"""
import argparse
import datetime
import http.server
import json
import os
import random
import re
import shlex
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request

import numpy as np
from PIL import Image, ImageDraw

from soak_logic import frozen as picture_frozen, holes_judged, visible

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
CHROOT = "/storage/wpe"
STORE = CHROOT + "/storage"
CHROME = os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
CLIP = "/storage/videos/sync90.mkv"
TILE = 32
# the system's ssh where there is one: it has the keys of the user (on macOS from the keychain), the one of the devShell does not
SSH = "/usr/bin/ssh" if os.path.exists("/usr/bin/ssh") else "ssh"
SCP = "/usr/bin/scp" if os.path.exists("/usr/bin/scp") else "scp"

# The settings pages in the order of the menu, and the player's buttons with the menu each opens (see ui/src/app.tsx).
SETTINGS_PAGES = ["video", "audio", "playback", "region", "ratings", "jellyfin", "about"]
PLAYER_MENUS = [(1, "chapters"), (5, "subs"), (6, "audio"), (7, "settings"), (8, "sleep"), (9, "info")]
POWER_TAB = 6


class Tour:
    """Drives the UI to a screen by the keys of a remote, reading the state the page reports (?probe=1) to know where the focus
    is. Enter is pressed only on links and on buttons that open screens; left and right never on a row of the settings or of
    a player menu, which would change a setting."""

    def __init__(self, box):
        self.box = box

    def state(self):
        time.sleep(0.6)
        return (self.box.probe() or {}).get("state", {})

    def press(self, *keys):
        for key in keys:
            self.box.key(key)
            time.sleep(0.45)

    def until(self, done, key, limit=12):
        for _ in range(limit):
            state = self.state()
            if done(state):
                return state
            self.press(key)
        return self.state()

    def to_tabs(self):
        state = self.state()
        while state.get("dialog") or state.get("kb"):
            self.press("Escape")
            state = self.state()
        while state.get("route") != "home":
            self.press("Escape")
            state = self.state()
        return self.until(lambda s: s.get("zone") == "tabs", "ArrowUp")

    def tab(self, index):
        state = self.to_tabs()
        key = "ArrowRight" if state.get("tab", 0) < index else "ArrowLeft"
        self.until(lambda s: s.get("tab") == index, key)
        self.press("Enter")

    def row(self, index):
        state = self.state()
        if state.get("zone") == "tabs":
            self.press("ArrowDown")
            state = self.state()
        key = "ArrowDown" if state.get("row", 0) < index else "ArrowUp"
        return self.until(lambda s: s.get("row") == index and s.get("zone") == "rows", key)

    def settings_page(self, name):
        state = self.state()
        if state.get("dialog") != "settings":
            self.tab(5)
            state = self.state()
        while state.get("settingsPage") not in ("menu", None):
            self.press("Escape")
            state = self.state()
        self.until(lambda s: s.get("setRow") == SETTINGS_PAGES.index(name), "ArrowDown")
        self.press("Enter")

    def row_of(self, kind):
        """The first home row whose first item is of this kind."""
        for index, row in enumerate(self.state().get("rows", [])):
            if row.get("items") and row["items"][0].get("kind") == kind:
                return index
        return None

    def player_button(self, index):
        state = self.state()
        key = "ArrowRight" if state.get("pidx", 3) < index else "ArrowLeft"
        self.until(lambda s: s.get("pidx") == index, key)
        self.press("Enter")


def tour_steps(tour):
    """The steps of the tour: a name, what to do, and what the state must be afterwards."""
    steps = [
        ("home, first row", lambda: tour.row(0), lambda s: s.get("route") == "home" and s.get("row") == 0),
        ("home, second row", lambda: tour.row(1), lambda s: s.get("row") == 1),
        ("home, third row", lambda: tour.row(2), lambda s: s.get("row") == 2),
        ("home, card further right", lambda: tour.press("ArrowRight", "ArrowRight"), lambda s: (s.get("cols") or [0, 0, 0])[s.get("row", 0)] >= 1),
        ("item context menu", lambda: (tour.row(tour.row_of("movie") or 0), tour.press("c")), lambda s: s.get("dialog") == "item"),
        ("home after the menu", lambda: tour.press("Escape"), lambda s: s.get("dialog") is None),
        ("tabs", tour.to_tabs, lambda s: s.get("zone") == "tabs"),
        ("movies tab", lambda: tour.tab(1), lambda s: s.get("activeTab") == 1),
        ("tv shows tab", lambda: tour.tab(2), lambda s: s.get("activeTab") == 2),
        ("favourites tab", lambda: tour.tab(3), lambda s: s.get("activeTab") == 3),
        ("search: text entry", lambda: tour.tab(4), lambda s: bool(s.get("kb"))),
        ("search closed", lambda: tour.press("Escape"), lambda s: not s.get("kb")),
        ("settings", lambda: tour.tab(5), lambda s: s.get("dialog") == "settings" and s.get("settingsPage") == "menu"),
    ]
    for page in SETTINGS_PAGES:
        steps.append(("settings: " + page, lambda page=page: tour.settings_page(page), lambda s, page=page: s.get("settingsPage") == page))
        if page == "region":
            steps.append(("settings: time zones", lambda: (tour.until(lambda s: s.get("setRow") == 1, "ArrowDown"), tour.press("Enter")),
                          lambda s: s.get("settingsPage") == "timezone"))
    steps += [
        ("power dialog", lambda: tour.tab(POWER_TAB), lambda s: s.get("dialog") == "power"),
        ("home tab again", lambda: (tour.press("Escape"), tour.tab(0)), lambda s: s.get("activeTab") == 0 and not s.get("dialog")),
        ("detail of a movie", lambda: (tour.row(tour.row_of("movie") or 0), tour.press("Enter")), lambda s: s.get("route") == "detail"),
        ("home from the detail", lambda: tour.press("Escape"), lambda s: s.get("route") == "home"),
        ("detail of a series", lambda: (tour.row(tour.row_of("series") or 0), tour.press("Enter")), lambda s: s.get("route") == "detail"),
        ("episode row", lambda: tour.press("ArrowDown"), lambda s: s.get("detailZone") == "episodes"),
        ("episode further right", lambda: tour.press("ArrowRight"), lambda s: s.get("ep", 0) >= 1),
        ("player with its controls", lambda: tour.press("Enter"), lambda s: s.get("route") == "player" and s.get("osd")),
    ]
    for index, menu in PLAYER_MENUS:
        steps.append(("player: " + menu, lambda index=index: (tour.press("Escape") if tour.state().get("menu") else None, tour.player_button(index)),
                      lambda s, menu=menu: s.get("menu") == menu))
    steps += [
        ("player, progress bar", lambda: tour.press("Escape", "ArrowDown"), lambda s: s.get("pzone") == "scrub" and not s.get("menu")),
        ("player without its controls", lambda: tour.press("Escape"), lambda s: s.get("route") == "player" and not s.get("osd")),
        ("detail after the player", lambda: tour.press("Escape"), lambda s: s.get("route") == "detail"),
        ("home at the end", lambda: tour.press("Escape"), lambda s: s.get("route") == "home"),
    ]
    return steps


def log(message):
    print("%s %s" % (time.strftime("%H:%M:%S"), message), flush=True)


class Box:
    """Commands on the box over one shared ssh connection."""

    def __init__(self, host, scratch):
        self.host = host
        self.base = [SSH, "-o", "ControlMaster=auto", "-o", "ControlPath=%s/cm-%%r@%%h" % scratch, "-o", "ControlPersist=900",
                     "-o", "ConnectTimeout=10", "root@" + host]

    def run(self, command, check=False, timeout=120):
        done = subprocess.run(self.base + [command], capture_output=True, text=True, timeout=timeout)
        if check and done.returncode:
            raise RuntimeError("%s: %s" % (command[:80], done.stderr.strip()))
        return done.stdout

    def copy_to(self, local, remote):
        subprocess.run([SCP, "-q", "-o", "ControlPath=" + self.base[4].split("=", 1)[1], local, "root@%s:%s" % (self.host, remote)], check=True)

    def copy_from(self, remote, local):
        subprocess.run([SCP, "-q", "-o", "ControlPath=" + self.base[4].split("=", 1)[1], "root@%s:%s" % (self.host, remote), local], check=True)

    def key(self, key):
        body = json.dumps({"key": key})
        self.run("curl -s -m 3 -X POST -H 'content-type: application/json' -d %s http://127.0.0.1:8099/api/key" % shlex.quote(body))

    def probe(self):
        """The last state the page reported (?probe=1), or None."""
        line = self.run("grep '\"probe\"' %s/telemetry.log | tail -n 1" % STORE).strip()
        if not line:
            return None
        return json.loads(line[line.index("{"):])

    def free(self):
        """Whether no playback and no other session runs, and the player of the box is up."""
        out = self.run("curl -s -m 5 http://127.0.0.1:8099/api/player | grep -oE '\"state\":\"[a-z]+\"'; ps | grep '[/]supervise.sh' | grep -vc none.mkv; "
                       "systemctl is-active lumen")
        return out.split() == ['"state":"idle"', "0", "active"]

    def health(self):
        return self.run("echo \"$(systemctl is-active lumen) $(cat /sys/class/display/mode) mounts=$(mount | grep -c ' /storage/wpe/') "
                        "next=$(mount | grep -c ' /storage/wpe-next/') cgroup=$(ls /sys/fs/cgroup | wc -l)\"").strip()

    def capture(self, remote):
        """Writes the primary display plane (the first one fb-dump.py lists) to <remote>.raw.gz; returns its geometry."""
        out = self.run("rm -f %s-*.raw; python3 %s/fb-dump.py %s" % (remote, STORE, remote))
        match = re.search(r"plane (\d+) fb \d+ (\d+) x (\d+) (\w{4}) pitch (\d+)", out)
        if not match:
            raise RuntimeError("no plane captured: " + out.strip())
        self.run("mv %s-%s.raw %s.raw && gzip -1 -f %s.raw && rm -f %s-*.raw" % (remote, match.group(1), remote, remote, remote))
        return int(match.group(2)), int(match.group(3)), match.group(4), int(match.group(5))

    def pss(self):
        """PSS in MB of the browser processes."""
        out = self.run("for p in $(pgrep -f 'lumon-shell|cog |WPEWebProcess|WPENetworkProcess|WPEGPUProcess'); do "
                       "echo \"$(awk '/^Pss:/{print int($2/1024)}' /proc/$p/smaps_rollup 2>/dev/null) $(tr '\\0' ' ' < /proc/$p/cmdline | cut -d' ' -f1)\"; done")
        total = {}
        for line in out.splitlines():
            parts = line.split(None, 1)
            if len(parts) == 2 and parts[0].isdigit():
                name = os.path.basename(parts[1].split()[0])
                total[name] = total.get(name, 0) + int(parts[0])
        return total


class Session:
    """tools/wpe/session.sh in the background: the browser shows <page> for <seconds> or until stop()."""

    def __init__(self, box, args, page, seconds, web, log_path, extra_env=""):
        self.box = box
        env = dict(os.environ, UI_ENGINE=args.engine, LUMEN_PLAY_FILE=CLIP, LUMEN_PLAY_FILE_FORCE="1", NO_SWITCH="1", FLIP_TRACE="1",
                   CPU_RASTER="0")
        # session.sh calls ssh and scp from the PATH: the system's first, as above
        env["PATH"] = os.path.dirname(SSH) + os.pathsep + env["PATH"] if os.path.isabs(SSH) else env["PATH"]
        extra = extra_env
        if args.engine == "cog":
            extra = "COG_PLATFORM_DRM_PIPELINE=1 COG_PLATFORM_DRM_FRAME_LOG=1 " + extra
            if args.cog_module:
                box.run("mkdir -p %s/tuning/cog" % STORE)
                box.copy_to(args.cog_module, STORE + "/tuning/cog/libcogplatform-drm.so")
                extra = "COG_MODULEDIR=/storage/tuning/cog " + extra
        env["EXTRA_ENV"] = extra.strip()
        if not box.free():
            raise RuntimeError("the box is busy (a playback or another session)")
        self.out = open(log_path, "w")
        self.process = subprocess.Popen([os.path.join(ROOT, "tools/wpe/session.sh"), web, page, str(seconds), box.host], env=env,
                                        stdout=self.out, stderr=subprocess.STDOUT)

    def wait_for(self, check, timeout=60):
        end = time.time() + timeout
        while time.time() < end:
            if self.process.poll() is not None:
                raise RuntimeError("the session ended early, see %s" % self.out.name)
            if check():
                return True
            time.sleep(1)
        return False

    def stop(self):
        self.box.run("touch %s/session-stop" % STORE)
        self.process.wait(timeout=180)
        self.out.close()
        return open(self.out.name).read()


def web_dir(scratch):
    """ui/dist with tiles.html next to the page."""
    web = os.path.join(scratch, "web")
    if not os.path.exists(web):
        shutil.copytree(os.path.join(ROOT, "ui", "dist"), web)
        shutil.copy(os.path.join(ROOT, "tools", "wpe", "tiles.html"), web)
    return web


def load_capture(path, width, height, fourcc, pitch):
    """The capture as premultiplied RGBA (uint8, height x width x 4)."""
    import gzip
    data = np.frombuffer(gzip.open(path).read(), dtype=np.uint8).reshape(height, pitch)[:, :width * 4].reshape(height, width, 4)
    if fourcc == "AR24":  # B, G, R, A in memory
        data = data[:, :, [2, 1, 0, 3]]
    return np.ascontiguousarray(data)


def to_png(rgba_premultiplied, path, scale=1):
    """Writes a capture composited over black (what the display shows without a video below it)."""
    Image.fromarray(rgba_premultiplied[:, :, :3]).resize((1920 // scale, 1080 // scale)).save(path)


class Proxy:
    """A local server for Chrome: /__state/<n> gives a state of the tour, everything else comes from the server of the box
    through the ssh tunnel. A state is passed this way because it is too long for an address."""

    def __init__(self, upstream_port, states):
        upstream = "http://127.0.0.1:%d" % upstream_port

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                if self.path.startswith("/__state/"):
                    body = json.dumps(states[int(self.path.rsplit("/", 1)[1])]).encode()
                    status, kind = 200, "application/json"
                else:
                    try:
                        with urllib.request.urlopen(upstream + self.path, timeout=30) as response:
                            body, status, kind = response.read(), response.status, response.headers.get("content-type", "")
                    except urllib.error.HTTPError as error:
                        body, status, kind = error.read(), error.code, error.headers.get("content-type", "")
                self.send_response(status)
                self.send_header("content-type", kind)
                self.send_header("content-length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()


def reference(states, out_dir, tunnel_port, video):
    """Renders every state with headless Chrome; returns premultiplied RGBA arrays."""
    proxy = Proxy(tunnel_port, states)
    results = {}

    def render(index):
        query = {"still": "1", "stateFrom": "/__state/%d" % index}
        if video:
            query["video"] = "1"
        url = "http://127.0.0.1:%d/index.html?%s" % (proxy.port, urllib.parse.urlencode(query))
        path = os.path.join(out_dir, "ref-%02d-full.png" % index)
        subprocess.run([CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1", "--window-size=1920,1200",
                        "--default-background-color=00000000", "--virtual-time-budget=6000", "--user-data-dir=" + os.path.join(out_dir, ".chrome-%d" % index),
                        "--screenshot=" + path, url], capture_output=True, timeout=120)
        shutil.rmtree(os.path.join(out_dir, ".chrome-%d" % index), ignore_errors=True)
        if os.path.exists(path):
            image = np.asarray(Image.open(path).convert("RGBA").crop((0, 0, 1920, 1080)), dtype=np.uint16)
            premultiplied = image.copy()
            premultiplied[:, :, :3] = image[:, :, :3] * image[:, :, 3:4] // 255
            results[index] = premultiplied.astype(np.uint8)
            os.remove(path)

    try:
        threads = []
        for index in states:
            thread = threading.Thread(target=render, args=(index,))
            thread.start()
            threads.append(thread)
            if len(threads) >= 4:
                threads.pop(0).join()
        for thread in threads:
            thread.join()
    finally:
        proxy.close()
    return results


def masks(state):
    """Regions that differ by time and not by rendering: the clocks, the end time and the moving position of a playback."""
    boxes = [(1540, 0, 1920, 150)]
    if state.get("route") == "player":
        boxes += [(0, 930, 1920, 1030), (1300, 80, 1920, 150)]
    if state.get("kb"):
        boxes += [(240, 280, 1680, 410)]  # the blinking caret of the text entry
    return boxes


def compare(box, ref, state):
    """Per 32 x 32 tile: the mean of the largest channel difference, the colour shift, banding and alpha holes."""
    mask = np.zeros(box.shape[:2], dtype=bool)
    for x0, y0, x1, y1 in masks(state):
        mask[y0:y1, x0:x1] = True
    # each pixel against the closest of its 3 x 3 neighbours in the reference: the engines place the edges of glyphs and
    # scaled pictures up to a pixel apart, which is not a defect; a missing tile or wrong content differs everywhere
    b16, r16 = box.astype(np.int16), np.pad(ref.astype(np.int16), ((1, 1), (1, 1), (0, 0)), mode="edge")
    colour = None
    for dy in range(3):
        for dx in range(3):
            d = np.abs(b16[:, :, :3] - r16[dy:dy + box.shape[0], dx:dx + box.shape[1], :3]).max(axis=2)
            colour = d if colour is None else np.minimum(colour, d)
    h, w = colour.shape
    th, tw = h // TILE, w // TILE
    def tiles(a):
        return a[:th * TILE, :tw * TILE].reshape(th, TILE, tw, TILE).swapaxes(1, 2)
    masked = tiles(mask).any(axis=(2, 3))
    mean_diff = tiles(colour).mean(axis=(2, 3))
    def tile_means(a):
        return a[:th * TILE, :tw * TILE, :3].astype(np.float32).reshape(th, TILE, tw, TILE, 3).mean(axis=(1, 3))
    shift = np.abs(tile_means(box) - tile_means(ref)).max(axis=2)
    # an alpha hole: the reference is opaque where the capture lets the plane below show through
    holes = (ref[:, :, 3] == 255) & (box[:, :, 3] < 200) & ~mask
    hole_tiles = tiles(holes).any(axis=(2, 3))
    # banding: a smooth gradient in the reference (many levels, small steps) that has few levels in the capture
    luma_box = tiles(box[:, :, :3].mean(axis=2).astype(np.uint8))
    luma_ref = tiles(ref[:, :, :3].mean(axis=2).astype(np.uint8))
    banded = np.zeros((th, tw), dtype=bool)
    for y in range(th):
        for x in range(tw):
            if masked[y, x] or mean_diff[y, x] > 12:
                continue
            levels_ref = len(np.unique(luma_ref[y, x]))
            # a gradient: many levels and no edge in the reference
            smooth = np.abs(np.diff(luma_ref[y, x].astype(np.int16), axis=0)).max() <= 2 and np.abs(np.diff(luma_ref[y, x].astype(np.int16), axis=1)).max() <= 2
            if smooth and levels_ref >= 8 and len(np.unique(luma_box[y, x])) * 2 < levels_ref:
                banded[y, x] = True
    flagged = (mean_diff > 6) & ~masked
    shifted = (shift > 8) & ~masked & ~flagged
    return {
        "flagged": flagged, "shifted": shifted, "tile_diff": mean_diff, "banded": banded, "holes": hole_tiles,
        "hole_pixels": int(holes.sum()), "max_tile_diff": float(mean_diff[~masked].max()) if (~masked).any() else 0.0,
        "mean_diff": float(mean_diff[~masked].mean()) if (~masked).any() else 0.0,
    }


def diff_picture(box, result, path):
    picture = Image.fromarray(box[:, :, :3]).convert("RGB")
    draw = ImageDraw.Draw(picture)
    for name, colour in (("flagged", (255, 0, 0)), ("shifted", (255, 160, 0)), ("banded", (0, 160, 255)), ("holes", (255, 0, 255))):
        for y, x in zip(*np.nonzero(result[name])):
            draw.rectangle([x * TILE, y * TILE, x * TILE + TILE - 1, y * TILE + TILE - 1], outline=colour, width=2)
    picture.resize((960, 540)).save(path)


def describe(state):
    if not state:
        return "?"
    parts = [state.get("route", "?")]
    for key in ("dialog", "settingsPage", "menu"):
        if state.get(key) and not (key == "settingsPage" and state.get("dialog") != "settings"):
            parts.append("%s=%s" % (key, state[key]))
    if state.get("kb"):
        parts.append("text entry")
    return ", ".join(parts)


def part_tour(box, args, out, scratch, run):
    """Every screen, captured and compared with Chrome's render of the same state."""
    name = "tour-%d" % run
    folder = os.path.join(out, name)
    os.makedirs(folder)
    session = Session(box, args, "index.html?video=1&probe=1", 600, web_dir(scratch), os.path.join(folder, "session.log"))
    rows = []
    try:
        if not session.wait_for(lambda: box.probe() is not None, 60):
            raise RuntimeError("the page did not report its state")
        # the boot animation: captured twice while it plays; it has no reference, only the alpha is checked
        for i, delay in enumerate((0.5, 1.5)):
            time.sleep(delay)
            geometry = box.capture("/tmp/rc-splash-%d" % i)
            box.copy_from("/tmp/rc-splash-%d.raw.gz" % i, os.path.join(folder, "splash-%d.raw.gz" % i))
            pixels = load_capture(os.path.join(folder, "splash-%d.raw.gz" % i), *geometry)
            to_png(pixels, os.path.join(folder, "splash-%d.png" % i), 2)
            rows.append({"step": "boot animation %d" % (i + 1), "screen": "splash", "alpha_below_255": int((pixels[:, :, 3] < 255).sum())})
        time.sleep(4)
        states = {}
        captures = {}
        tour = Tour(box)
        steps = tour_steps(tour)
        reached = {}
        for index, (step, action, expect) in enumerate(steps):
            action()
            time.sleep(1.6)
            geometry = box.capture("/tmp/rc-%02d" % index)
            state = box.probe()["state"]
            states[index] = state
            reached[index] = bool(expect(state))
            local = os.path.join(folder, "step-%02d.raw.gz" % index)
            box.copy_from("/tmp/rc-%02d.raw.gz" % index, local)
            captures[index] = (local, geometry)
            log("tour %d: %s (%s)%s" % (run, step, describe(state), "" if reached[index] else " NOT REACHED"))
        box.run("rm -f /tmp/rc-*")
        # the references need the server of the box, through a tunnel, while the session still runs
        port = 18000 + random.randint(100, 900)
        tunnel = subprocess.Popen(box.base[:-1] + ["-N", "-L", "%d:127.0.0.1:8099" % port, box.base[-1]])
        time.sleep(2)
        try:
            refs = reference(states, folder, port, video=True)
        finally:
            tunnel.terminate()
    finally:
        session_log = session.stop()
    with open(os.path.join(folder, "states.json"), "w") as f:
        json.dump(states, f)
    for index, (step, _, _) in enumerate(steps):
        local, geometry = captures[index]
        capture = load_capture(local, *geometry)
        to_png(capture, os.path.join(folder, "step-%02d.png" % index), 2)
        row = {"step": step, "screen": describe(states[index]), "reached": reached[index]}
        if index not in refs:
            row["note"] = "no reference render"
            rows.append(row)
            continue
        Image.fromarray(refs[index][:, :, :3]).resize((960, 540)).save(os.path.join(folder, "ref-%02d.png" % index))
        result = compare(capture, refs[index], states[index])
        diff_picture(capture, result, os.path.join(folder, "diff-%02d.png" % index))
        # the worst flagged tile, box above and reference below, at four times its size
        if result["flagged"].any():
            y, x = np.unravel_index(np.where(result["flagged"], result["tile_diff"], -1).argmax(), result["flagged"].shape)
            y0, x0 = max(0, y * TILE - TILE), max(0, x * TILE - TILE)
            pair = np.concatenate([capture[y0:y0 + 3 * TILE, x0:x0 + 3 * TILE, :3], refs[index][y0:y0 + 3 * TILE, x0:x0 + 3 * TILE, :3]], axis=0)
            Image.fromarray(np.ascontiguousarray(pair)).resize((pair.shape[1] * 4, pair.shape[0] * 4), Image.NEAREST).save(os.path.join(folder, "worst-%02d.png" % index))
        row.update({"flagged_tiles": int(result["flagged"].sum()), "colour_shift_tiles": int(result["shifted"].sum()), "banded_tiles": int(result["banded"].sum()),
                    "alpha_hole_tiles": int(result["holes"].sum()), "alpha_hole_pixels": result["hole_pixels"],
                    "mean_diff": round(result["mean_diff"], 2), "max_tile_diff": round(result["max_tile_diff"], 1)})
        rows.append(row)
    with open(os.path.join(folder, "session.log"), "w") as f:
        f.write(session_log)
    return {"part": "tour", "run": run, "rows": rows, "folder": name}


def part_tiles(box, args, out, scratch, run):
    folder = os.path.join(out, "tiles-%d" % run)
    os.makedirs(folder)
    box.copy_to(os.path.join(ROOT, "tools/wpe/tile-check.py"), "/tmp/tile-check.py")
    session = Session(box, args, "tiles.html", 400, web_dir(scratch), os.path.join(folder, "session.log"))
    try:
        time.sleep(18)
        # five resting pictures per round of about eleven seconds: 300 seconds give more than a hundred rests
        result = box.run("python3 /tmp/tile-check.py %d /tmp/tp; gzip -1 -f /tmp/tp-*.raw" % args.tile_seconds, timeout=args.tile_seconds + 120)
    finally:
        session.stop()
    subprocess.run(SCP + " -q -o ControlPath=%s 'root@%s:/tmp/tp-*.raw.gz' %s/ 2>/dev/null" % (box.base[4].split("=", 1)[1], box.host, folder), shell=True)
    box.run("rm -f /tmp/tp-*")
    match = re.search(r"pictures at rest: (\d+), the five pictures: \[([\d, ]*)\], with defects: (\d+)", result)
    with open(os.path.join(folder, "tile-check.txt"), "w") as f:
        f.write(result)
    if not match:
        return {"part": "tiles", "run": run, "error": result.strip()[-300:]}
    return {"part": "tiles", "run": run, "rests": int(match.group(1)), "defects": int(match.group(3)),
            "details": [l for l in result.splitlines() if l.startswith("defect")]}


def summarize_session(text):
    done = subprocess.run([sys.executable, os.path.join(ROOT, "tools/wpe/summarize.py")], input=text, capture_output=True, text=True)
    return done.stdout


def part_anim(box, args, out, scratch, run):
    folder = os.path.join(out, "anim-%d" % run)
    os.makedirs(folder)
    session = Session(box, args, "index.html?demo=1&telemetry=1&video=1", 75, web_dir(scratch), os.path.join(folder, "session.log"))
    session.process.wait(timeout=400)
    session.out.close()
    summary = summarize_session(open(session.out.name).read())
    with open(os.path.join(folder, "summary.txt"), "w") as f:
        f.write(summary)
    numbers = {}
    for pattern, key in ((r"display \(kernel\): (\d+) flips, (\d+) refreshes missed: ([\d.]+) fps while moving, longest gap (\d+)", "kernel"),
                         (r"fps\s+mean ([\d.]+)", "page"), (r"home transitions: ([\d.]+)", "home")):
        match = re.search(pattern, summary)
        if match:
            numbers[key] = match.groups()
    return {"part": "anim", "run": run, "numbers": numbers}


def flips_logged(box):
    """The flips the browser reported so far (the lines of its frame log)."""
    out = box.run("grep -h 'frames: flips=' %s/cog.log %s/cog.log.1 2>/dev/null | sed 's/.*flips=\\([0-9]*\\).*/\\1/'" % (STORE, STORE))
    return sum(int(n) for n in out.split() if n.isdigit())


def refusals(box):
    return int(box.run("grep -c 'refused a frame\\|Cannot schedule page flip\\|Failed to render frame' %s/cog.log" % STORE).strip() or 0)


def safe_key(state):
    """A random key that never triggers an action: in dialogs, menus and the text entry only up, down and Escape (left and right
    change a setting there, Enter runs a power action or marks a title), never the context menu, no Enter in the player."""
    if state.get("dialog") or state.get("menu") or state.get("kb"):
        return random.choice(["ArrowUp", "ArrowDown", "Escape", "Escape"])
    key = random.choice(["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "ArrowRight", "ArrowDown", "Escape", "Enter"])
    if key == "Enter" and (state.get("zone") == "tabs" or state.get("route") == "player"):
        return "ArrowDown"
    return key


def part_soak(box, args, out, scratch, run):
    folder = os.path.join(out, "soak-%d" % run)
    os.makedirs(folder)
    seconds = int(args.soak_minutes * 60)
    session = Session(box, args, "index.html?video=1&probe=1&nosplash=1", seconds + 300, web_dir(scratch), os.path.join(folder, "session.log"))
    samples, frozen, captures = [], [], 0
    try:
        session.wait_for(lambda: box.probe() is not None, 60)
        start = time.time()
        last_check, last_flips = time.time(), flips_logged(box)
        last_capture = 0
        last_visible, visible_changes = visible((box.probe() or {}).get("state", {})), 0
        while time.time() - start < seconds:
            state = (box.probe() or {}).get("state", {})
            if visible(state) != last_visible:
                last_visible, visible_changes = visible(state), visible_changes + 1
            box.key(safe_key(state))
            time.sleep(random.uniform(0.6, 1.8))
            now = time.time()
            if now - last_check >= 15:
                # frozen: the page changed what it shows (focus, screen, menu; not the playback position, which changes under a
                # video with nothing drawn) at least twice and no frame reached the display
                flips = flips_logged(box)
                if picture_frozen(visible_changes, last_flips, flips):
                    frozen.append(round(now - start))
                last_check, last_flips, visible_changes = now, flips, 0
            if now - last_capture >= 60:
                last_capture = now
                before = (box.probe() or {}).get("state", {})
                geometry = box.capture("/tmp/rc-soak")
                local = os.path.join(folder, "capture-%02d.raw.gz" % captures)
                box.copy_from("/tmp/rc-soak.raw.gz", local)
                pixels = load_capture(local, *geometry)
                state = (box.probe() or {}).get("state", {})
                # a count belongs to the screen only when the screen did not change while the plane was read
                holes = int((pixels[:, :, 3] < 200).sum()) if holes_judged(before, state) else None
                to_png(pixels, os.path.join(folder, "capture-%02d.png" % captures), 4)
                os.remove(local)
                captures += 1
                samples.append({"minute": round((now - start) / 60, 1), "pss": box.pss(), "flips": flips_logged(box), "refusals": refusals(box),
                                "screen": describe(before), "transparent_pixels_off_player": holes})
                log("soak %d: minute %.0f, %s" % (run, (now - start) / 60, samples[-1]["pss"]))
    finally:
        session_log = session.stop()
    totals = [sum(s["pss"].values()) for s in samples]
    slope = 0.0
    if len(totals) > 2:
        xs = [s["minute"] for s in samples]
        mx, my = statistics.mean(xs), statistics.mean(totals)
        slope = sum((x - mx) * (y - my) for x, y in zip(xs, totals)) / max(sum((x - mx) ** 2 for x in xs), 1e-9)
    return {"part": "soak", "run": run, "minutes": args.soak_minutes, "samples": samples, "frozen_at_s": frozen,
            "pss_first": totals[0] if totals else None, "pss_last": totals[-1] if totals else None, "pss_slope_mb_per_min": round(slope, 2),
            "refusals": samples[-1]["refusals"] if samples else None, "restarts": session_log.count("starting it again")}


def part_overlay(box, args, out, scratch, run):
    """The player screen over a playback: transparent where the video shows, the controls where they belong."""
    folder = os.path.join(out, "overlay-%d" % run)
    os.makedirs(folder)
    session = Session(box, args, "index.html?video=1&probe=1&nosplash=1", 300, web_dir(scratch), os.path.join(folder, "session.log"))
    rows = []
    try:
        session.wait_for(lambda: box.probe() is not None, 60)
        tour = Tour(box)
        tour.row(tour.row_of("movie") or 0)
        tour.press("Enter")
        time.sleep(1.5)
        tour.press("Enter")
        session.wait_for(lambda: '"playing"' in box.run("curl -s -m 3 http://127.0.0.1:8099/api/player"), 30)
        time.sleep(3)
        for name, keys in (("controls shown", []), ("controls hidden", ["Escape"])):
            for key in keys:
                box.key(key)
                time.sleep(1.2)
            frames_before = box.run("grep 'frame count' /sys/class/vdec/vdec_status | head -1")
            geometry = box.capture("/tmp/rc-ov")
            time.sleep(1)
            frames_after = box.run("grep 'frame count' /sys/class/vdec/vdec_status | head -1")
            local = os.path.join(folder, name.replace(" ", "-") + ".raw.gz")
            box.copy_from("/tmp/rc-ov.raw.gz", local)
            pixels = load_capture(local, *geometry)
            to_png(pixels, local.replace(".raw.gz", ".png"), 2)
            Image.fromarray(pixels[:, :, 3]).resize((960, 540)).save(local.replace(".raw.gz", "-alpha.png"))
            alpha = pixels[:, :, 3]
            # the middle of the screen (below the top scrim, above the bottom one) has no controls: the video must show through it
            middle = alpha[340:630, 200:1720]
            state = (box.probe() or {}).get("state", {})
            numbers = lambda s: [int(n) for n in re.findall(r"\d+", s)]
            rows.append({"case": name, "screen": describe(state), "middle_opaque_pixels": int((middle > 8).sum()), "middle_max_alpha": int(middle.max()),
                         "opaque_share_whole": round(float((alpha > 250).mean()), 3),
                         "video_frames_advance": (numbers(frames_after) or [0])[-1] > (numbers(frames_before) or [0])[-1]})
        box.run("rm -f /tmp/rc-ov*")
    finally:
        session.stop()
    return {"part": "overlay", "run": run, "rows": rows}


def part_inject(box, args, out, scratch, run):
    """Faults under a running browser: the web process is killed, and the display mode changes."""
    folder = os.path.join(out, "inject-%d" % run)
    os.makedirs(folder)
    session = Session(box, args, "index.html?demo=1&telemetry=1&video=1&probe=1", 240, web_dir(scratch), os.path.join(folder, "session.log"))
    results = []
    try:
        session.wait_for(lambda: flips_logged(box) > 0, 60)
        time.sleep(5)
        for fault, command in (("web process killed", "pkill -9 -f WPEWebProcess"),
                               ("display mode changed", "echo 1080p50hz > /sys/class/display/mode; sleep 2; echo 1080p60hz > /sys/class/display/mode")):
            before = flips_logged(box)
            start = time.time()
            box.run(command)
            recovered = None
            while time.time() - start < 45:
                time.sleep(0.5)
                if flips_logged(box) > before + 30:
                    recovered = round(time.time() - start, 1)
                    break
                before = max(before, 0)
            results.append({"fault": fault, "picture_moves_again_after_s": recovered, "refusals": refusals(box)})
            log("inject %d: %s -> %s" % (run, fault, recovered))
            time.sleep(8)
    finally:
        session_log = session.stop()
    return {"part": "inject", "run": run, "results": results, "restarts": session_log.count("starting it again")}


PARTS = {"tour": part_tour, "tiles": part_tiles, "anim": part_anim, "soak": part_soak, "overlay": part_overlay, "inject": part_inject}


def report(out, args, results, display):
    lines = ["# Rendering checks: %s" % args.engine, "", "Box display: %s. Started %s." % (display, os.path.basename(out)), ""]
    for result in results:
        part, run = result["part"], result["run"]
        lines.append("## %s, run %d" % (part, run))
        lines.append("")
        if "error" in result:
            lines += ["Error: `%s`" % result["error"], "", "Box after the session: `%s`" % result.get("health", "?"), ""]
            continue
        if part == "tour":
            missed = [r["step"] for r in result["rows"] if r.get("reached") is False]
            lines += ["Screens not reached: %s." % (", ".join(missed) if missed else "none"), "",
                      "| step | screen | flagged tiles | colour shift | banding | alpha holes (tiles / px) | mean diff | worst tile |", "|---|---|---|---|---|---|---|---|"]
            for r in result["rows"]:
                if "alpha_below_255" in r:
                    lines.append("| %s | %s | | | | %d px below opaque | | |" % (r["step"], r["screen"], r["alpha_below_255"]))
                elif "note" in r:
                    lines.append("| %s | %s | %s | | | | | |" % (r["step"], r["screen"], r["note"]))
                else:
                    lines.append("| %s | %s | %d | %d | %d | %d / %d | %.2f | %.1f |" % (r["step"], r["screen"], r["flagged_tiles"], r["colour_shift_tiles"], r["banded_tiles"],
                                                                                    r["alpha_hole_tiles"], r["alpha_hole_pixels"], r["mean_diff"], r["max_tile_diff"]))
            lines += ["", "Pictures: `%s/` (step-NN.png capture, ref-NN.png Chrome, diff-NN.png with flagged tiles red, colour shifts orange, banding blue, holes magenta)." % result["folder"], ""]
        elif part == "tiles":
            lines += ["%d pictures at rest, %d with defects." % (result["rests"], result["defects"])] + ["- %s" % d for d in result["details"]] + [""]
        elif part == "anim":
            n = result["numbers"]
            if "kernel" in n:
                k = n["kernel"]
                lines.append("Display: %s flips, %s refreshes missed, %s fps while moving, longest gap %s ms." % k)
            lines += ["Page: mean %s fps; home transitions %s fps." % ((n.get("page") or ["?"])[0], (n.get("home") or ["?"])[0]), ""]
        elif part == "soak":
            lines += ["%s minutes. Frozen picture (the page changed what it shows twice, no flips for 15 s) at: %s. Refused frames: %s. Browser restarts: %d." % (
                result["minutes"], result["frozen_at_s"] or "never", result["refusals"], result["restarts"]),
                "Memory (PSS of the browser processes): %s MB at the first capture, %s MB at the last, trend %+.2f MB per minute." % (
                    result["pss_first"], result["pss_last"], result["pss_slope_mb_per_min"]), "",
                "| minute | screen | PSS MB | flips | refused | transparent px off the player |", "|---|---|---|---|---|---|"]
            for s in result["samples"]:
                lines.append("| %s | %s | %s | %s | %s | %s |" % (s["minute"], s["screen"], sum(s["pss"].values()), s["flips"], s["refusals"], s["transparent_pixels_off_player"]))
            lines.append("")
        elif part == "overlay":
            lines += ["| case | screen | opaque px in the middle | max alpha in the middle | opaque share of the screen | video frames advance |", "|---|---|---|---|---|---|"]
            for r in result["rows"]:
                lines.append("| %s | %s | %d | %d | %.3f | %s |" % (r["case"], r["screen"], r["middle_opaque_pixels"], r["middle_max_alpha"], r["opaque_share_whole"], r["video_frames_advance"]))
            lines.append("")
        elif part == "inject":
            for r in result["results"]:
                lines.append("- %s: the picture moves again after %s s (refused frames so far: %d)" % (r["fault"], r["picture_moves_again_after_s"], r["refusals"]))
            lines += ["- browser restarts by the supervisor: %d" % result["restarts"], ""]
        lines += ["Box after the session: `%s`" % result.get("health", "?"), ""]
    with open(os.path.join(out, "report.md"), "w") as f:
        f.write("\n".join(lines) + "\n")
    with open(os.path.join(out, "results.json"), "w") as f:
        json.dump(results, f, indent=1, default=str)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", default="lumon-shell", choices=["lumon-shell", "cog"])
    parser.add_argument("--parts", default="tour,tiles,anim,overlay,inject,soak")
    parser.add_argument("--runs", type=int, default=2)
    parser.add_argument("--soak-minutes", type=float, default=30)
    parser.add_argument("--tile-seconds", type=int, default=300)
    parser.add_argument("--cog-module", help="a libcogplatform-drm.so to load instead of the installed one (engine cog)")
    parser.add_argument("--host", default="coreelec.local")
    parser.add_argument("--out", default=os.path.join(ROOT, "tools/wpe/results"))
    args = parser.parse_args()
    out = os.path.join(args.out, datetime.datetime.now().strftime("%Y%m%d-%H%M%S") + "-" + args.engine)
    os.makedirs(out)
    scratch = tempfile.mkdtemp(prefix="render-check-")
    box = Box(args.host, scratch)
    display = box.run("echo \"mode $(cat /sys/class/display/mode); modes $(tr '\\n' ' ' < /sys/class/amhdmitx/amhdmitx0/disp_cap)\"").strip()
    box.copy_to(os.path.join(ROOT, "tools/wpe/fb-dump.py"), STORE + "/fb-dump.py")
    results = []
    try:
        for part in args.parts.split(","):
            for run in range(1, args.runs + 1):
                log("%s, run %d" % (part, run))
                try:
                    results.append(PARTS[part](box, args, out, scratch, run))
                except Exception as error:  # noqa: BLE001 - the report says what failed and the next part runs
                    results.append({"part": part, "run": run, "error": str(error)})
                    log("%s, run %d failed: %s" % (part, run, error))
                # the player of the box comes back between sessions; its state is part of the result
                for _ in range(30):
                    if box.free():
                        break
                    time.sleep(2)
                time.sleep(5)
                results[-1]["health"] = box.health()
                report(out, args, results, display)
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    log("report: %s" % os.path.join(out, "report.md"))


if __name__ == "__main__":
    main()
