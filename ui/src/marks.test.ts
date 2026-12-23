import assert from "node:assert/strict";
import { test } from "node:test";
import type { Item } from "./data.ts";
import { detailMarks } from "./marks.ts";

const item = (media: Item["media"], badges: string[] = []): Item => ({ id: "a", kind: "movie", title: "A", year: 2021, rating: null, runtimeMin: 100, genres: [], plot: "", badges, media });
const audio = (format: string, channels: number, extra: Partial<{ atmos: boolean; dtsx: boolean; auro3d: boolean }> = {}) => ({ language: "English", format, channels, atmos: false, dtsx: false, default: false, ...extra });
const video = (width: number, range: string) => ({ codec: "HEVC", width, height: Math.round((width * 9) / 16), range });

test("Dolby Vision and Atmos get their marks next to the resolution", () => {
  assert.deepEqual(detailMarks(item({ video: video(3840, "Dolby Vision"), audio: [audio("Dolby Digital+", 6, { atmos: true })], subtitles: [] })), ["4K", "DOLBY VISION", "ATMOS"]);
});

test("without Atmos the best audio track is named with its layout", () => {
  assert.deepEqual(detailMarks(item({ video: video(1920, "HDR10"), audio: [audio("Dolby Digital", 2), audio("DTS-HD MA", 8)], subtitles: [] })), ["HD", "HDR10", "DTS-HD MA", "7.1"]);
});

test("DTS:X is marked and a plain SDR file has the resolution and the audio only", () => {
  assert.deepEqual(detailMarks(item({ video: video(3840, "HDR10+"), audio: [audio("DTS-HD MA", 8, { dtsx: true })], subtitles: [] })), ["4K", "HDR10+", "DTS:X", "7.1"]);
  assert.deepEqual(detailMarks(item({ video: video(1280, "SDR"), audio: [audio("AAC", 2)], subtitles: [] })), ["SD", "AAC 2.0"]);
});

test("without media information the badges of the list stand in", () => {
  assert.deepEqual(detailMarks(item(undefined, ["4K", "DOLBY VISION", "ATMOS"])), ["4K", "DOLBY VISION", "ATMOS"]);
});

test("an Auro-3D track adds its mark after the other sound formats", () => {
  assert.deepEqual(detailMarks(item({ video: video(1920, "SDR"), audio: [audio("DTS-HD MA", 6, { auro3d: true })], subtitles: [] })).slice(-3), ["DTS-HD MA", "5.1", "AURO-3D"]);
});

test("a Dolby Vision file that also carries HDR10+ shows both marks", () => {
  assert.deepEqual(detailMarks(item({ video: video(3840, "Dolby Vision"), audio: [audio("Dolby Digital+", 6)], subtitles: [] }, ["4K", "DOLBY VISION", "HDR10+"])).slice(0, 3), ["4K", "DOLBY VISION", "HDR10+"]);
});

test("each DTS format has its mark and the layout after it, DTS:X before Master Audio", () => {
  const marks = (a: ReturnType<typeof audio>) => detailMarks(item({ video: video(3840, "HDR10"), audio: [a], subtitles: [] })).slice(2);
  assert.deepEqual(marks(audio("DTS", 6)), ["DTS", "5.1"]);
  assert.deepEqual(marks(audio("DTS-HD HRA", 8)), ["DTS-HD HRA", "7.1"]);
  assert.deepEqual(marks(audio("DTS-HD MA", 6)), ["DTS-HD MA", "5.1"]);
  assert.deepEqual(marks(audio("DTS-HD MA", 8, { dtsx: true })), ["DTS:X", "7.1"], "Master Audio with the objects of DTS:X");
  assert.deepEqual(marks(audio("DTS:X", 8)), ["DTS:X", "7.1"], "a track the server names DTS:X");
  assert.deepEqual(marks(audio("Dolby TrueHD", 8)), ["Dolby TrueHD 7.1"], "the other formats keep their text");
});
