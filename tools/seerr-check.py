#!/usr/bin/env python3
"""Drives the UI's Seerr screens in WebKit against a fake API and checks what they do.

The page is the real UI (Vite's dev server); every `/api/**` call is answered by a fake of the server and of Seerr that keeps
state (a request made moves a title from "not requested" to "waiting for approval", a cancel moves it back). Only the
keyboard is used: if a screen cannot be reached with the D-pad, the check fails. Screenshots are written when a directory
is given, so that they can be looked at; none belong in the repository.

    python3 -m venv /tmp/pw && /tmp/pw/bin/pip install playwright && /tmp/pw/bin/playwright install webkit
    (cd ui && npx vite --port 5199 --strictPort) &
    /tmp/pw/bin/python tools/seerr-check.py [url [screenshot-dir]]
"""

import asyncio
import json
import sys
from pathlib import Path
from urllib.parse import parse_qs, urlparse

from playwright.async_api import async_playwright

URL = sys.argv[1] if len(sys.argv) > 1 else "http://localhost:5199/"
SHOTS = Path(sys.argv[2]) if len(sys.argv) > 2 else None
ROOT = Path(__file__).resolve().parent.parent
LIBRARY = json.loads((ROOT / "ui/fixtures/library.json").read_text())

SETTINGS = {
    "dolbyVision": True, "convertDvTo81": False, "hdr10Plus": True, "passthroughAc3": True, "passthroughEac3": True, "passthroughDts": True,
    "passthroughDtsHd": True, "passthroughTruehd": True, "delayAc3Ms": 0, "delayEac3Ms": 0, "delayDtsMs": 0, "delayTruehdMs": 0,
    "subtitleSize": "medium", "watchedThresholdPct": 10, "timezone": "UTC", "language": "en", "timeFormat": "24h", "dateFormat": "dmy",
    "downmixStereo": False, "nightMode": False, "liquidGlass": False, "glassDim": 0, "cecVolumeOsd": False, "cecOneTouchPlay": False, "cecStandby": False,
}


def title(tmdb, kind, name, state="none", year=2024, **extra):
    base = {
        "kind": kind, "tmdbId": tmdb, "title": name, "year": year, "overview": f"{name}: a story that is not in your library yet. " * 3,
        "poster": f"/p{tmdb}.jpg", "backdrop": f"/b{tmdb}.jpg", "score": 7.4, "state": state, "libraryId": None,
        "tagline": None, "runtimeMin": 118 if kind == "movie" else 52, "genres": ["Science Fiction", "Drama"], "state4k": "none",
        "seasons": [], "requests": [], "download": None, "download4k": None, "imdbId": None, "syncing": False,
        "people": [{"id": "1", "name": "Ada Quill", "role": "Captain", "kind": "actor", "image": "/a.jpg"}, {"id": "2", "name": "Ben Fell", "role": None, "kind": "director", "image": None}],
    }
    base.update(extra)
    return base


def seasons(n, states=None):
    states = states or {}
    return [{"number": i, "name": f"Season {i}", "episodes": 8 + i, "state": states.get(i, "none")} for i in range(1, n + 1)]


def fresh_titles():
    req = lambda i, state, **kw: {"id": i, "state": state, "is4k": False, "by": "Admin", "seasons": [], **kw}
    return {
        ("movie", 1): title(1, "movie", "Dune: Part Three"),
        ("movie", 2): title(2, "movie", "Blade Runner 2099", "pending", requests=[req(12, "pending")]),
        ("movie", 3): title(3, "movie", "Arrival Station", "processing", requests=[req(13, "approved")], download={"percent": 42, "etaSeconds": 754, "items": 1}),
        ("movie", 4): title(4, "movie", "The Long Signal", "none", requests=[req(14, "failed")]),
        ("movie", 5): title(5, "movie", "Orbital Drift", "available", libraryId=LIBRARY[0]["id"]),
        ("show", 6): title(6, "show", "Severance Rising", seasons=seasons(4)),
        ("show", 7): title(7, "show", "Deep Belt", "partial", seasons=seasons(3, {1: "available", 2: "processing"}), requests=[req(17, "approved", seasons=[2])]),
    }


def card(t):
    keys = ["kind", "tmdbId", "title", "year", "overview", "poster", "backdrop", "score", "state", "libraryId"]
    return {k: t[k] for k in keys}


class Fake:
    """The server and Seerr, with just enough memory to follow a request through its states."""

    def __init__(self):
        self.titles = fresh_titles()
        self.language = "en"
        self.four_k = True
        self.configured = True
        self.fail_request = None
        self.log = []

    def svg(self, label):
        hue = sum(map(ord, label)) % 360
        text = label.replace("&", "and")
        return (f'<svg xmlns="http://www.w3.org/2000/svg" width="780" height="1170" viewBox="0 0 780 1170"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">'
                f'<stop offset="0" stop-color="hsl({hue},45%,38%)"/><stop offset="1" stop-color="hsl({(hue + 60) % 360},50%,14%)"/></linearGradient></defs>'
                f'<rect width="780" height="1170" fill="url(#g)"/><text x="40" y="1100" font-size="64" fill="white" font-family="sans-serif">{text[:22]}</text></svg>')

    def targets(self):
        servers = [{"id": 0, "name": "Radarr", "is4k": False, "isDefault": True, "activeProfileId": 4, "rootFolder": "/movies", "profiles": [{"id": 4, "name": "HD-1080p"}, {"id": 5, "name": "Any"}]}]
        if self.four_k:
            servers.append({"id": 1, "name": "Radarr 4K", "is4k": True, "isDefault": True, "activeProfileId": 9, "rootFolder": "/movies4k", "profiles": [{"id": 9, "name": "Ultra-HD"}]})
        return {"fourK": self.four_k, "servers": servers}

    def handle(self, method, path, query, body):
        """(status, content type, body) for a call of the page."""
        self.log.append((method, path, query, body))
        j = lambda data, status=200: (status, "application/json", json.dumps(data))
        if path.startswith("/art/"):
            return 200, "image/svg+xml", self.svg(path.split("/")[2])
        if path.startswith("/api/seerr/img/none/"):
            return 404, "text/plain", ""
        if path.startswith("/api/seerr/img/"):
            return 200, "image/svg+xml", self.svg(path.rsplit("/", 1)[1])
        if path == "/api/rows":
            tab, q = query.get("tab", ["home"])[0], query.get("q", [""])[0].lower()
            if tab == "search":
                hits = [i for i in LIBRARY if q and q in i["title"].lower()]
                return j({"rows": [{"id": "found-movies", "title": "Movies", "style": "poster", "items": hits}] if hits else []})
            return j({"rows": [{"id": "movies", "title": "Movies", "style": "poster", "items": LIBRARY[:6]}]})
        if path.startswith("/api/item/"):
            item = next((i for i in LIBRARY if i["id"] == path.rsplit("/", 1)[1]), None)
            return j({"item": item, "episodes": []}) if item else j({}, 404)
        if path == "/api/settings":
            return j({**SETTINGS, "language": self.language})
        if path == "/api/locale":
            return j({"timezone": "UTC", "systemTimezone": "UTC", "timezones": ["UTC"]})
        if path == "/api/jellyfin":
            return j({"signedIn": True, "url": "http://jf", "user": "tom"})
        if path in ("/api/users",):
            return j({"available": False, "current": None, "users": []})
        if path == "/api/mdblist":
            return j({"available": False, "connected": False, "login": None})
        if path == "/api/ratings":
            return j({"configured": False, "titles": 0, "fetched": 0})
        if path == "/api/health":
            return j({"ok": True, "items": len(LIBRARY), "jellyfin": True, "version": "test"})
        if path == "/api/power":
            return j({"actions": ["poweroff", "reboot"]})
        if path == "/api/display":
            return j({"dolbyVision": True, "hdr10": True, "hdr10Plus": True, "hlg": True, "audio": {"pcmChannels": 2, "ac3": True, "eac3": True, "dts": True, "dtsHd": True, "truehd": True}})
        if path == "/api/input":
            return 200, "text/event-stream", ""
        if path.startswith("/api/seerr"):
            return self.seerr(method, path, query, body)
        return j({})

    def seerr(self, method, path, query, body):
        j = lambda data, status=200: (status, "application/json", json.dumps(data))
        if not self.configured and path not in ("/api/seerr", "/api/seerr/key"):
            return j({"error": "Seerr is not set up on this box"}, 404)
        if path == "/api/seerr":
            return j({"configured": self.configured, "url": "https://seerr.example.org" if self.configured else None, "userId": None})
        if path == "/api/seerr/key":
            self.configured = True
            return j({"configured": True, "url": "https://seerr.example.org", "userId": None, "user": "Admin"})
        if path == "/api/seerr/test":
            return j({"configured": True, "url": "https://seerr.example.org", "userId": None, "user": "Admin"})
        if path == "/api/seerr/forget":
            self.configured = False
            return j({"configured": False, "url": None, "userId": None})
        if path == "/api/seerr/search":
            q = query.get("q", [""])[0].lower()
            return j({"page": 1, "totalPages": 1, "results": [card(t) for t in self.titles.values() if q and t["libraryId"] is None]})
        if path == "/api/seerr/targets":
            return j(self.targets())
        if path.startswith("/api/seerr/title/"):
            _, _, _, _, kind, tmdb = path.split("/")
            found = self.titles.get((kind, int(tmdb)))
            return j(found) if found else j({"error": "not found"}, 404)
        if path == "/api/seerr/request" and method == "POST":
            if self.fail_request:
                return j({"error": self.fail_request[1]}, self.fail_request[0])
            data = json.loads(body)
            t = self.titles[(data["kind"], data["tmdbId"])]
            t["state"] = "pending"
            t["requests"].append({"id": 90, "state": "pending", "is4k": data["is4k"], "by": "Admin", "seasons": data.get("seasons", [])})
            if data.get("seasons"):
                for s in t["seasons"]:
                    if s["number"] in data["seasons"]:
                        s["state"] = "pending"
            return j(t["requests"][-1], 201)
        parts = path.split("/")
        if len(parts) == 6 and parts[3] == "request" and method == "POST":
            rid, action = int(parts[4]), parts[5]
            for t in self.titles.values():
                for r in t["requests"]:
                    if r["id"] == rid:
                        if action == "cancel":
                            t["requests"].remove(r)
                            t["state"] = "none"
                            return j({"ok": True})
                        r["state"] = "approved"
                        t["state"] = "processing"
                        return j(r)
            return j({"error": "Request not found."}, 404)
        return j({})


async def main():
    failures = []

    def check(name, ok, detail=""):
        print(("ok    " if ok else "FAIL  ") + name + (f"  {detail}" if detail and not ok else ""))
        if not ok:
            failures.append(name)

    async with async_playwright() as p:
        browser = await p.webkit.launch()

        async def open_page(fake, state, language="en"):
            fake.language = language
            context = await browser.new_context(viewport={"width": 1920, "height": 1080})
            page = await context.new_page()

            async def route(r):
                u = urlparse(r.request.url)
                if u.path.startswith(("/api/", "/art/", "/telemetry")):
                    status, ctype, body = fake.handle(r.request.method, u.path, parse_qs(u.query), r.request.post_data or "")
                    await r.fulfill(status=status, content_type=ctype, body=body)
                else:
                    await r.continue_()

            await page.route("**/*", route)
            await page.goto(f"{URL}?state={json.dumps(state, separators=(',', ':'))}")
            return page

        async def shot(page, name):
            if SHOTS:
                SHOTS.mkdir(parents=True, exist_ok=True)
                await page.screenshot(path=str(SHOTS / name))

        async def press(page, *keys, wait=350):
            for k in keys:
                await page.keyboard.press(k)
                await page.wait_for_timeout(wait)

        text = lambda page, sel: page.eval_on_selector_all(sel, "els => els.map(e => e.textContent.trim())")
        search_state = {"tab": 4, "activeTab": 4, "search": "orbital", "tabLoad": {"tab": "search", "q": "orbital"}, "zone": "tabs", "rows": [], "cols": []}

        for lang in ("en", "de"):
            fake = Fake()
            page = await open_page(fake, search_state, lang)
            await page.wait_for_selector(".row-title", timeout=8000)
            await page.wait_for_timeout(800)
            titles = await text(page, ".row-title")
            check(f"[{lang}] the search shows the library results first and Seerr's row below", len(titles) == 2 and titles[1] in ("Not in your library", "Nicht in deiner Mediathek"), str(titles))
            cards = await text(page, ".row:nth-of-type(2) .card .t")
            check(f"[{lang}] the row holds the titles Jellyfin lacks (not the one the library links)", cards == ["Dune: Part Three", "Blade Runner 2099", "Arrival Station", "The Long Signal", "Severance Rising", "Deep Belt"], str(cards))
            await shot(page, f"{lang}-01-search-row.png")
            # the D-pad: down into the library row, down to Seerr's row, right to a pending title
            await press(page, "ArrowDown", "ArrowDown", "ArrowRight")
            await shot(page, f"{lang}-02-search-row-focus.png")
            badges = await text(page, ".card .sbadge")
            check(f"[{lang}] cards show the state of the request", len(badges) >= 3, str(badges))
            await press(page, "ArrowLeft", "Enter", wait=900)
            pill = await text(page, ".pills .pill")
            check(f"[{lang}] a title that is not requested opens the detail page with Request instead of Play", pill == ["Anfragen" if lang == "de" else "Request"], str(pill))
            status = await text(page, ".seerr-status .sline")
            check(f"[{lang}] the status says it is not in the library", len(status) == 1, str(status))
            await shot(page, f"{lang}-03-detail-not-requested.png")

            # the dialog: 4K and a quality row, and the whole of it with the D-pad
            await press(page, "Enter", wait=700)
            rows = await text(page, ".dialog.seerr .srow .slabel")
            check(f"[{lang}] the dialog offers 4K, the quality and Request / Cancel", len(rows) == 4 and rows[0] == "4K", str(rows))
            await shot(page, f"{lang}-04-dialog-4k.png")
            await press(page, "Enter", "ArrowDown", wait=250)
            rows = await text(page, ".dialog.seerr .srow .slabel")
            check(f"[{lang}] with 4K chosen the quality row goes (the 4K server has one profile)", len(rows) == 3, str(rows))
            await shot(page, f"{lang}-05-dialog-4k-chosen.png")
            await press(page, "Enter", wait=900)
            sent = [e for e in fake.log if e[0] == "POST" and e[1] == "/api/seerr/request"]
            check(f"[{lang}] Request sends the title, 4K on and no profile (the 4K server has one)", len(sent) == 1 and json.loads(sent[0][3]) == {"kind": "movie", "tmdbId": 1, "is4k": True}, str(sent))
            check(f"[{lang}] the dialog closes and the page says it waits for approval", not await page.query_selector(".dialog.seerr") and "Admin" in (await text(page, ".seerr-status .sline"))[0], str(await text(page, ".seerr-status .sline")))
            pill = await text(page, ".pills .pill")
            check(f"[{lang}] the button becomes Cancel request", len(pill) == 1 and ("zurückziehen" in pill[0] or "Cancel" in pill[0]), str(pill))
            await shot(page, f"{lang}-06-detail-pending.png")

            # Back closes: a dialog first, then the page
            await press(page, "Enter", wait=600)
            check(f"[{lang}] Cancel request asks once", bool(await page.query_selector(".dialog.seerr")))
            await shot(page, f"{lang}-07-dialog-cancel.png")
            await press(page, "Escape", wait=500)
            check(f"[{lang}] Back closes the dialog and leaves the request", not await page.query_selector(".dialog.seerr") and fake.titles[("movie", 1)]["state"] == "pending")
            await press(page, "Enter", "Enter", wait=900)
            check(f"[{lang}] confirming takes the request back", fake.titles[("movie", 1)]["state"] == "none" and (await text(page, ".pills .pill"))[0] in ("Request", "Anfragen"))
            # the quality: the first step off "Default" is the first profile of the server
            await press(page, "Enter", "ArrowDown", "ArrowRight", wait=250)
            await shot(page, f"{lang}-07b-dialog-quality.png")
            await press(page, "ArrowDown", "Enter", wait=900)
            sent = [json.loads(e[3]) for e in fake.log if e[0] == "POST" and e[1] == "/api/seerr/request"]
            check(f"[{lang}] a chosen quality is sent as the profile", sent[-1] == {"kind": "movie", "tmdbId": 1, "is4k": False, "profileId": 4}, str(sent[-1]))
            await press(page, "Escape", wait=500)
            check(f"[{lang}] Back leaves the page", await page.query_selector(".rows .card") is not None and await page.query_selector(".detail-body") is None)
            await page.context.close()

        # the other states of the page, in English
        fake = Fake()
        page = await open_page(fake, search_state)
        await page.wait_for_selector(".row-title", timeout=8000)
        await page.wait_for_timeout(600)
        await press(page, "ArrowDown", "ArrowDown", "ArrowRight", "ArrowRight", "Enter", wait=900)
        status = await text(page, ".seerr-status .sline")
        check("a title on its way shows the percentage and the time left", status and status[0] == "Downloading 42 % · 13 min left" and await page.query_selector(".seerr-status .sbar i") is not None, str(status))
        await shot(page, "en-08-detail-downloading.png")
        await press(page, "Escape", "ArrowRight", "Enter", wait=900)
        pill = await text(page, ".pills .pill")
        check("a failed request offers Retry and Remove request", pill == ["Retry", "Remove request"], str(pill))
        await shot(page, "en-09-detail-failed.png")
        await press(page, "Enter", wait=600)
        await shot(page, "en-10-dialog-retry.png")
        await press(page, "Enter", wait=900)
        check("Retry sends the failed request again", any(e[1] == "/api/seerr/request/14/retry" for e in fake.log) and (await text(page, ".pills .pill"))[0] == "Cancel request")

        # the item menu (Options) on the page and on a card
        await press(page, "c", wait=600)
        menu = await text(page, ".dialog.item .srow .slabel")
        check("Options on the page opens the same menu with what the buttons do", menu == ["Cancel request", "Cancel"], str(menu))
        await shot(page, "en-11-item-menu.png")
        await press(page, "Escape", "Escape", "ArrowLeft", "ArrowLeft", "ArrowLeft", wait=400)
        await press(page, "c", wait=600)
        menu = await text(page, ".dialog.item .srow .slabel")
        check("Options on a card of a title not yet requested offers Request", menu == ["Request", "Cancel"], str(menu))
        await press(page, "Enter", wait=1200)
        check("choosing it opens the page and then the dialog", bool(await page.query_selector(".dialog.seerr")))
        await shot(page, "en-12-dialog-from-menu.png")
        await press(page, "Escape", wait=400)

        # a show: the season choice, without a 4K server
        fake.four_k = False
        await press(page, "Escape", "ArrowRight", "ArrowRight", "ArrowRight", "ArrowRight", "Enter", wait=900)
        chips = await text(page, ".seerr-status .schip")
        check("a show lists its seasons with their state", chips == ["S1", "S2", "S3", "S4"], str(chips))
        await press(page, "Enter", wait=700)
        rows = await text(page, ".dialog.seerr .srow .slabel")
        check("without a 4K server the dialog has no 4K row", rows[:4] == ["Season 1", "Season 2", "Season 3", "Season 4"] and "4K" not in rows and rows[-2] == "Request 4 seasons", str(rows))
        await shot(page, "en-13-dialog-seasons.png")
        await press(page, "Enter", "ArrowDown", "Enter", wait=250)
        rows = await text(page, ".dialog.seerr .srow .slabel")
        check("seasons toggle with Select and the button counts them", rows[-2] == "Request 2 seasons", str(rows))
        await shot(page, "en-14-dialog-seasons-two.png")
        await press(page, "ArrowDown", "ArrowDown", "ArrowDown", "ArrowDown", "Enter", wait=900)
        sent = [json.loads(e[3]) for e in fake.log if e[1] == "/api/seerr/request" and e[0] == "POST"]
        check("a show is requested by its season numbers", bool(sent) and sent[-1] == {"kind": "show", "tmdbId": 6, "is4k": False, "seasons": [3, 4]}, str(fake.log[-6:]))
        await shot(page, "en-15-show-pending.png")

        # a request that fails says why, and Back still closes
        fake.fail_request = (409, "Request for this media already exists.")
        await press(page, "Escape", "ArrowLeft", "ArrowLeft", "ArrowLeft", "ArrowLeft", "Enter", wait=700)
        await press(page, "Enter", wait=600)
        await press(page, "ArrowDown", "Enter", wait=900)
        await shot(page, "en-16-dialog-error.png")
        err = await text(page, ".dialog.seerr .sinfo")
        check("a refusal shows Seerr's reason in the dialog", err and "already been requested" in err[0], str(err))
        await press(page, "Escape", wait=400)
        check("Back closes the dialog after an error", not await page.query_selector(".dialog.seerr"))
        fake.fail_request = (502, "Seerr does not answer")
        await press(page, "Enter", "ArrowDown", "Enter", wait=900)
        err = await text(page, ".dialog.seerr .sinfo")
        check("Seerr being down is said plainly", err and err[0] == "Seerr does not answer.", str(err))
        await page.context.close()

        # a title that Seerr has and the library has: the library's own page, Play and all
        fake = Fake()
        page = await open_page(fake, {"route": "detail", "detailId": "seerr:movie:5"})
        await page.wait_for_timeout(1500)
        pill = await text(page, ".pills .pill")
        check("a title the library has opens the library's page with Play", pill and pill[0] == "Play" and await page.query_selector(".seerr-status") is None, str(pill))
        await shot(page, "en-17-available-opens-library.png")
        await page.context.close()

        # a partly available show
        page = await open_page(fake, {"route": "detail", "detailId": "seerr:show:7"})
        await page.wait_for_timeout(1200)
        chips = await text(page, ".seerr-status .schip")
        pill = await text(page, ".pills .pill")
        check("a partly available show asks for the rest and can be taken back", chips == ["S1 ✓", "S2 …", "S3"] and pill == ["Request more seasons", "Cancel request"], str((chips, pill)))
        await shot(page, "en-18-show-partial.png")
        await press(page, "ArrowDown", wait=500)
        await shot(page, "en-19-cast-row.png")
        await page.context.close()

        # Settings > Seerr
        for lang in ("en", "de"):
            fake = Fake()
            page = await open_page(fake, {"tab": 5, "zone": "tabs"}, lang)
            await page.wait_for_timeout(800)
            await press(page, "Enter", wait=800)
            await press(page, *["ArrowDown"] * 7, wait=120)
            await shot(page, f"{lang}-20-settings-menu.png")
            await press(page, "Enter", wait=600)
            rows = await text(page, ".dialog.settings .srow .slabel")
            check(f"[{lang}] Settings > Seerr has the address, the key, save, test and disconnect", len(rows) == 5, str(rows))
            await shot(page, f"{lang}-21-settings-seerr.png")
            await press(page, "Enter", wait=600)
            check(f"[{lang}] Select on the address opens the on-screen keyboard", await page.query_selector(".entry") is not None)
            await shot(page, f"{lang}-22-settings-keyboard.png")
            # Back deletes a letter at a time and closes the entry when it is empty
            await press(page, *["Escape"] * (len("https://seerr.example.org") + 1), wait=15)
            await page.wait_for_timeout(300)
            await press(page, "ArrowDown", "ArrowDown", "ArrowDown", "Enter", wait=900)
            check(f"[{lang}] Test connection asks Seerr", any(e[1] == "/api/seerr/test" for e in fake.log))
            await shot(page, f"{lang}-23-settings-tested.png")
            await press(page, "ArrowDown", "Enter", wait=900)
            check(f"[{lang}] Disconnect forgets the account", fake.configured is False)
            await press(page, "Escape", "Escape", wait=500)
            await page.context.close()

        # without an account the search has no Seerr row
        fake = Fake()
        fake.configured = False
        page = await open_page(fake, search_state)
        await page.wait_for_selector(".row-title", timeout=8000)
        await page.wait_for_timeout(600)
        titles = await text(page, ".row-title")
        check("without an account the search shows the library only", titles == ["Movies"], str(titles))
        await browser.close()

    print(f"\n{'all checks passed' if not failures else str(len(failures)) + ' failed'}")
    sys.exit(1 if failures else 0)


asyncio.run(main())
