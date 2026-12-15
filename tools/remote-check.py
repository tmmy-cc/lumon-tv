#!/usr/bin/env python3
"""Drives the phone remote against a running lumon-server and checks what the TV page does.

A WebKit page plays the TV (the UI on LUMON_BIND) and an iPhone-sized WebKit page is the remote (the page on
LUMON_REMOTE_BIND). The remote swipes to the Search tab, selects, types on the phone and finishes; the TV's text
entry must open, show the text, and close with the search result.

    python3 -m venv /tmp/remote-check && /tmp/remote-check/bin/pip install playwright
    /tmp/remote-check/bin/playwright install webkit
    LUMON_BIND=127.0.0.1:8099 LUMON_REMOTE_BIND=127.0.0.1:8100 LUMON_WEB=ui/dist \\
        LUMON_FIXTURES=ui/fixtures/library.json target/debug/lumon-server &
    /tmp/remote-check/bin/python tools/remote-check.py [tv-url remote-url [screenshot-dir]]
"""

import asyncio
import sys
from pathlib import Path

from playwright.async_api import async_playwright

TV_URL = sys.argv[1] if len(sys.argv) > 1 else "http://localhost:8099/"
REMOTE_URL = sys.argv[2] if len(sys.argv) > 2 else "http://localhost:8100/remote/"
SHOTS = Path(sys.argv[3]) if len(sys.argv) > 3 else None

TAB_ROW = "[...document.querySelectorAll('.tabs .tab')].map(e => e.className)"


async def main():
    failures = []

    def check(name, ok, detail=""):
        print(("ok    " if ok else "FAIL  ") + name + (f"  {detail}" if detail and not ok else ""))
        if not ok:
            failures.append(name)

    async def shot(page, name):
        if SHOTS:
            SHOTS.mkdir(parents=True, exist_ok=True)
            await page.screenshot(path=str(SHOTS / name))

    async with async_playwright() as p:
        browser = await p.webkit.launch()
        tv = await (await browser.new_context(viewport={"width": 1920, "height": 1080})).new_page()
        await tv.goto(TV_URL)
        await tv.wait_for_timeout(1500)
        phone = await (await browser.new_context(**p.devices["iPhone 15"])).new_page()
        await phone.goto(REMOTE_URL)
        await phone.wait_for_timeout(800)
        check("the remote connects", await phone.get_attribute("#link", "data-state") == "online")
        check("the sheet is closed without an entry", not await phone.evaluate("document.getElementById('entry').classList.contains('open')"))

        box = await phone.locator("#pad").bounding_box()
        cx, cy = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2

        async def swipe(dx, dy):
            await phone.mouse.move(cx, cy)
            await phone.mouse.down()
            for i in range(1, 9):
                await phone.mouse.move(cx + dx * i / 8, cy + dy * i / 8)
            await phone.mouse.up()
            await phone.wait_for_timeout(250)

        # up to the tabs (twelve key presses are more than the rows need), then four to the right: Home, Movies, TV shows, Favourites, Search
        await swipe(0, -270)
        await swipe(0, -270)
        for _ in range(4):
            await swipe(60, 0)
        tabs = await tv.evaluate(TAB_ROW)
        check("swipes move the focus to the Search tab", "focus" in tabs[4], str(tabs))

        await phone.mouse.click(cx, cy)
        await phone.wait_for_timeout(700)
        check("a tap selects and the TV's text entry opens the phone's sheet", await phone.evaluate("document.getElementById('entry').classList.contains('open')"))
        check("the sheet carries the label of the entry", (await phone.inner_text("#entry-label")).lower() == "search")
        await shot(phone, "remote-entry.png")

        await phone.fill("#entry-field", "x")
        await phone.evaluate("document.getElementById('entry-cancel').click()")
        await phone.wait_for_timeout(800)
        check("Cancel closes the entry on the TV and the sheet", not await tv.evaluate("!!document.querySelector('.entry')") and not await phone.evaluate("document.getElementById('entry').classList.contains('open')"))
        await phone.mouse.click(cx, cy)
        await phone.wait_for_timeout(700)
        check("Select opens the entry again", await phone.evaluate("document.getElementById('entry').classList.contains('open')"))

        await phone.fill("#entry-field", "sev")
        await phone.wait_for_timeout(500)
        check("text typed on the phone is the text on the TV", await tv.evaluate("document.querySelector('.entry-field')?.textContent") == "sev")
        await shot(tv, "tv-typed.png")

        await phone.evaluate("document.getElementById('entry-done').click()")
        await phone.wait_for_timeout(1200)
        check("Done closes the entry on the TV", not await tv.evaluate("!!document.querySelector('.entry')"))
        check("Done closes the sheet", not await phone.evaluate("document.getElementById('entry').classList.contains('open')"))
        check("the search shows its result", "Shelter Seven" in await tv.evaluate("document.body.innerText"))
        await shot(tv, "tv-result.png")

        await browser.close()

    print("passed" if not failures else f"{len(failures)} failed")
    sys.exit(1 if failures else 0)


asyncio.run(main())
