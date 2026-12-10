import assert from "node:assert/strict";
import { test } from "node:test";
import type { Item, PlayerStatus } from "./data.ts";
import { colourSpace, hdrFormat, playerMarks } from "./formats.ts";

const live = (extra: Partial<PlayerStatus> = {}): PlayerStatus => ({ state: "playing", width: 3840, height: 2160, transfer: "pq", bitDepth: 10, chroma: "4:2:0", primaries: "Bt2020", audio: "TRUEHD 7.1", audioTrack: 3, audioTracks: [
  { id: 2, label: "AC3 5.1", language: "ger", name: null, default: false, playable: true }, { id: 3, label: "TRUEHD 7.1", language: "eng", name: null, default: true, playable: true }], ...extra });
const item = (video: NonNullable<Item["media"]>["video"], atmos = [false, true]): Item => ({ id: "a", kind: "movie", title: "A", year: 2020, rating: null, runtimeMin: 100, genres: [], plot: "", badges: [],
  media: { video, audio: atmos.map((a) => ({ language: "x", format: "y", channels: 6, atmos: a, dtsx: false, default: false })), subtitles: [] } });
const video = (range: string, dvProfile?: number) => ({ codec: "HEVC", width: 3840, height: 2160, range, dvProfile });

test("the HDR format is Dolby Vision when the session outputs it, with the profile and how it plays", () => {
  assert.deepEqual(hdrFormat(live({ dolbyVision: "layered" }), item(video("Dolby Vision", 7))), { format: "Dolby Vision", detail: "profile 7, both layers" });
  assert.deepEqual(hdrFormat(live({ dolbyVision: "rpu", dolbyVisionConverted: true }), item(video("Dolby Vision", 7))), { format: "Dolby Vision", detail: "profile 7 converted to 8.1" });
  assert.deepEqual(hdrFormat(live({ dolbyVision: "rpu" }), item(video("Dolby Vision", 8))), { format: "Dolby Vision", detail: "profile 8" });
});

test("without Dolby Vision the transfer function and the file tell HDR10+, HDR10, HLG or SDR", () => {
  assert.equal(hdrFormat(live(), item(video("HDR10+"))).format, "HDR10+");
  assert.equal(hdrFormat(live(), item(video("HDR10"))).format, "HDR10");
  assert.equal(hdrFormat(live({ transfer: "hlg" }), undefined).format, "HLG");
  assert.equal(hdrFormat(live({ transfer: "sdr" }), undefined).format, "SDR");
  assert.equal(hdrFormat(live({ transfer: "pq", dolbyVision: null }), item(video("Dolby Vision", 7))).format, "HDR10", "Dolby Vision turned off plays the HDR10 layer");
});

test("the colour space has the primaries, the bit depth and the chroma subsampling", () => {
  assert.equal(colourSpace(live()), "BT.2020 · 10-bit · 4:2:0");
  assert.equal(colourSpace(live({ primaries: null, transfer: "sdr", bitDepth: 8 })), "BT.709 · 8-bit · 4:2:0");
  assert.equal(colourSpace(live({ primaries: "Unknown", transfer: "pq" })), "BT.2020 · 10-bit · 4:2:0", "an unflagged HDR stream is BT.2020");
  assert.equal(colourSpace(null), "");
});

test("the marks at the bottom have logos for the trademarked formats and Atmos only where the track has it", () => {
  const marks = playerMarks(live({ dolbyVision: "layered" }), item(video("Dolby Vision", 7)), []);
  assert.deepEqual(marks.map((m) => (m.kind === "text" ? m.label : m.kind)), ["4K", "dolby-vision", "dolby-truehd", "dolby-atmos", "7.1"]);
  const plain = playerMarks(live({ audioTrack: 2, audio: "AC3 5.1", transfer: "sdr" }), item(video("SDR")), []);
  assert.deepEqual(plain.map((m) => (m.kind === "text" ? m.label : m.kind)), ["4K", "dolby-digital", "5.1"]);
  const dts = playerMarks(live({ audio: "DTS 5.1", transfer: "pq" }), item(video("HDR10+")), []);
  assert.deepEqual(dts.map((m) => (m.kind === "text" ? m.label : m.kind)), ["4K", "hdr10-plus", "dts", "5.1"]);
});

test("before a session runs the badges of the list are shown as text", () => {
  assert.deepEqual(playerMarks(null, undefined, ["4K", "HDR10"]), [{ kind: "text", label: "4K" }, { kind: "text", label: "HDR10" }]);
});
