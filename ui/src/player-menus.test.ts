import assert from "node:assert/strict";
import { test } from "node:test";
import type { Item, PlayerStatus } from "./data.ts";
import { delayKeyOf, infoStep, INFO_LINES, menuRows, menuStep, startIndex, type MenuContext } from "./player-menus.ts";

const live = (extra: Partial<PlayerStatus> = {}): PlayerStatus => ({
  state: "playing", positionMs: 65_000, durationMs: 7_000_000, width: 3840, height: 2160, fps: 23.976, transfer: "pq", audio: "TRUEHD 7.1", audioTrack: 2,
  audioTracks: [
    { id: 2, label: "TRUEHD 7.1", language: "ger", name: null, default: true, playable: true },
    { id: 3, label: "AC3 5.1", language: "eng", name: "Commentary", default: false, playable: true },
    { id: 4, label: "AAC 2.0", language: "fra", name: null, default: false, playable: false },
  ],
  subtitleTrack: null,
  subtitleTracks: [
    { id: 5, codec: "S_TEXT/UTF8", language: "eng", name: null, default: false, forced: false, hearingImpaired: true, playable: true },
    { id: 6, codec: "S_HDMV/PGS", language: "ger", name: null, default: true, forced: true, hearingImpaired: false, playable: false },
  ],
  ...extra,
});
const item = (chapters: Item["chapters"] = []): Item => ({ id: "a", kind: "movie", title: "A", year: 2020, rating: null, runtimeMin: 100, genres: [], plot: "", badges: [], chapters });
const ctx = (l: PlayerStatus | null, extra: Partial<MenuContext> = {}): MenuContext => ({ live: l, item: item(), delays: { delayTruehdMs: -150 }, subtitleSize: "medium", ...extra });

test("the audio menu lists the tracks of the file, marks the one that plays and shows what cannot be played", () => {
  const rows = menuRows("audio", ctx(live()));
  assert.deepEqual(rows.map((r) => [r.label, r.check, r.enabled]), [["German", true, true], ["English · Commentary", false, true], ["French", false, false]]);
  assert.equal(rows[2].detail, "AAC 2.0 · not supported");
  assert.deepEqual(rows[1].cmd, { type: "audio", id: 3 });
  assert.equal(rows[2].cmd, undefined);
  assert.equal(startIndex(rows), 0);
});

test("choosing an audio track closes the menu and asks for it, an unsupported track does nothing", () => {
  const rows = menuRows("audio", ctx(live()));
  assert.deepEqual(menuStep("audio", rows, 1, "Enter"), { idx: 1, close: true, cmd: { type: "audio", id: 3 } });
  assert.deepEqual(menuStep("audio", rows, 2, "Enter"), { idx: 2, close: false, cmd: null });
  assert.equal(menuStep("audio", rows, 2, "ArrowDown").idx, 2, "the last row stays");
  assert.equal(menuStep("audio", rows, 0, "ArrowUp").idx, 0);
  assert.equal(menuStep("audio", rows, 1, "Escape").close, true);
});

test("the subtitle menu has Off first, checked when no track is shown, and picture tracks are disabled", () => {
  const rows = menuRows("subs", ctx(live()));
  assert.deepEqual(rows.map((r) => [r.label, r.check, r.enabled]), [["Off", true, true], ["English", false, true], ["German", false, false]]);
  assert.equal(rows[1].detail, "SDH");
  assert.equal(rows[2].detail, "Picture subtitles are not supported yet");
  assert.deepEqual(menuStep("subs", rows, 1, "Enter").cmd, { type: "subtitle", id: 5 });
  assert.deepEqual(menuStep("subs", rows, 0, "Enter").cmd, { type: "subtitle", id: null });
  const shown = menuRows("subs", ctx(live({ subtitleTrack: 5 })));
  assert.deepEqual(shown.map((r) => r.check), [false, true, false]);
  assert.equal(startIndex(shown), 1, "the menu opens on the track that is shown");
});

test("without a session the menus show what the file is said to hold and cannot be chosen from", () => {
  const withMedia: Item = { ...item(), media: { audio: [{ language: "English", format: "Dolby Digital+", channels: 6, atmos: true, dtsx: false, default: true }], subtitles: [{ language: "German", forced: true, default: false, sdh: false }] } };
  const audio = menuRows("audio", ctx(null, { item: withMedia }));
  assert.deepEqual([audio[0].detail, audio[0].enabled], ["Dolby Digital+ Atmos 5.1", false]);
  const subs = menuRows("subs", ctx(null, { item: withMedia }));
  assert.deepEqual(subs.map((r) => r.label), ["Off", "German"]);
});

test("the chapters menu marks the current chapter and a choice seeks to its start", () => {
  const chapters = [{ startMs: 0, name: "Opening" }, { startMs: 60_000, name: "The bridge" }, { startMs: 900_000, name: "Finale" }];
  const rows = menuRows("chapters", ctx(live(), { item: item(chapters) }));
  assert.deepEqual(rows.map((r) => [r.label, r.detail, r.check]), [["Opening", "0:00", false], ["The bridge", "1:00", true], ["Finale", "15:00", false]]);
  assert.deepEqual(menuStep("chapters", rows, 2, "Enter"), { idx: 2, close: true, cmd: { type: "seek", ms: 900_000 } });
  assert.deepEqual(menuRows("chapters", ctx(live())), [], "a file without chapters has an empty menu");
});

test("the sleep timer lists the times, shows the one that runs and Off cancels", () => {
  const off = menuRows("sleep", ctx(live()));
  assert.deepEqual(off.map((r) => r.label), ["Off", "15 minutes", "30 minutes", "45 minutes", "60 minutes", "90 minutes"]);
  assert.equal(off[0].check, true);
  const running = menuRows("sleep", ctx(live({ sleepInMs: 29 * 60_000 + 30_000 })));
  assert.deepEqual([running[0].check, running[2].check], [false, true]);
  assert.equal(running[0].detail, "Stops in 30 min");
  assert.deepEqual(menuStep("sleep", running, 0, "Enter").cmd, { type: "sleep", minutes: 0 });
  assert.deepEqual(menuStep("sleep", running, 4, "Enter").cmd, { type: "sleep", minutes: 60 });
});

test("the information menu names the resolution, the colour space with its bit depth, the HDR format, the sound and the subtitles", () => {
  const withMedia: Item = { ...item(), media: { video: { codec: "HEVC", width: 3840, height: 2160, range: "Dolby Vision", dvProfile: 7 }, audio: [], subtitles: [] } };
  const rows = menuRows("info", ctx(live({ dolbyVision: "layered", bitDepth: 10, chroma: "4:2:0", primaries: "Bt2020", hdmiHdr: "DolbyVision-Std" }), { item: withMedia }));
  const labels = rows.map((r) => r.label);
  assert.deepEqual([labels.slice(0, 5), labels.at(-1)], [["Resolution", "Colour space", "HDR format", "Audio", "Subtitles"], "Length"]);
  assert.ok(labels.includes("HDMI signal") && labels.includes("Audio tracks") && labels.includes("Subtitle tracks"));
  const detail = (label: string) => rows.find((r) => r.label === label)?.detail;
  assert.equal(rows[0].detail, "3840×2160 · 23.976 fps · HEVC");
  assert.equal(rows[1].detail, "BT.2020 · 10-bit · 4:2:0");
  assert.equal(rows[2].detail, "Dolby Vision · profile 7, both layers");
  assert.deepEqual([detail("Audio"), detail("Subtitles"), detail("HDMI signal"), detail("Length")], ["TRUEHD 7.1", "Off", "DolbyVision-Std", "1:05 of 1:56:40"]);
  const lit = menuRows("info", ctx(live({ hdr10: { maxCll: 1000, maxFall: 400, maxLuminance: 1000, minLuminance: 0.005 }, wantedMode: "2160p24hz" }), { item: withMedia }));
  assert.equal(lit.find((r) => r.label === "Light levels")?.detail, "MaxCLL 1000 nits · MaxFALL 400 nits");
  assert.equal(lit.find((r) => r.label === "Mastering display")?.detail, "1000 nits peak · 0.005 nits black");
  assert.equal(lit.find((r) => r.label === "Display mode")?.detail, "2160p24hz");
  const hdr10 = menuRows("info", ctx(live({ bitDepth: 10, primaries: "Bt2020" }), { item: { ...item(), media: { video: { codec: "HEVC", width: 3840, height: 2160, range: "HDR10+" }, audio: [], subtitles: [] } } }));
  assert.equal(hdr10[2].detail, "HDR10+ · PQ with dynamic metadata");
});

test("the settings menu changes the delay of the playing format and the subtitle size with left and right", () => {
  const rows = menuRows("settings", ctx(live()));
  assert.equal(rows[0].label, "Audio delay");
  assert.ok(rows[0].detail.startsWith("-150 ms for TRUEHD"));
  assert.deepEqual(menuStep("settings", rows, 0, "ArrowRight").cmd, { type: "delay", key: "delayTruehdMs", ms: -100 });
  assert.deepEqual(menuStep("settings", rows, 0, "ArrowLeft").cmd, { type: "delay", key: "delayTruehdMs", ms: -200 });
  assert.deepEqual(menuStep("settings", rows, 1, "ArrowRight").cmd, { type: "subSize", size: "large" });
  assert.deepEqual(menuStep("settings", rows, 1, "ArrowLeft").cmd, { type: "subSize", size: "small" });
  assert.deepEqual(menuStep("settings", rows, 0, "Enter"), { idx: 0, close: false, cmd: null }, "Enter alone changes nothing on an adjustable row");
  const limit = menuRows("settings", ctx(live(), { delays: { delayTruehdMs: 1000 } }));
  assert.equal((menuStep("settings", limit, 0, "ArrowRight").cmd as { ms: number }).ms, 1000, "the delay stays within a second");
});

test("the delay key follows the format of the track", () => {
  assert.equal(delayKeyOf("EAC3 5.1"), "delayEac3Ms");
  assert.equal(delayKeyOf("DTS 5.1"), "delayDtsMs");
  assert.equal(delayKeyOf("AC3 5.1"), "delayAc3Ms");
  assert.equal(delayKeyOf("FLAC 2.0"), null);
  assert.equal(delayKeyOf(null), null);
});

test("the information window scrolls by lines and stops at its ends", () => {
  const lines = INFO_LINES + 5;
  assert.deepEqual(infoStep(lines, 0, "ArrowDown"), { idx: 2, close: false, cmd: null });
  assert.equal(infoStep(lines, 4, "ArrowDown").idx, 5, "the last line is at the bottom after five lines");
  assert.equal(infoStep(lines, 5, "ArrowDown").idx, 5);
  assert.equal(infoStep(lines, 1, "ArrowUp").idx, 0);
  assert.equal(infoStep(3, 0, "ArrowDown").idx, 0, "a short text does not scroll");
  assert.equal(infoStep(lines, 3, "Escape").close, true);
  assert.equal(menuStep("info", [], 0, "ArrowDown").idx, 0);
});
