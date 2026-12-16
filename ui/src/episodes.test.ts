import assert from "node:assert/strict";
import { test } from "node:test";
import type { Item } from "./data.ts";
import { episodeCode, resumeIndex } from "./episodes.ts";

const ep = (season: number, episode: number, extra: Partial<Item> = {}): Item => ({
  id: `s${season}e${episode}`, kind: "episode", title: `E${episode}`, year: null, rating: null, runtimeMin: 22, genres: [], plot: "", badges: [], season, episode, ...extra,
});

test("the started episode played last resumes, not the first started one in the list", () => {
  const list = [
    ep(36, 5, { progress: 0.4, lastPlayed: "2026-06-02T20:00:00Z" }),
    ep(36, 6),
    ep(37, 1, { played: true, lastPlayed: "2026-12-08T20:00:00Z" }),
    ep(37, 2, { progress: 0.3, lastPlayed: "2026-12-09T20:00:00Z" }),
  ];
  assert.equal(resumeIndex(list), 3);
});

test("after a watched episode the next unwatched one plays", () => {
  const list = [ep(1, 1, { played: true, lastPlayed: "2026-01-01T00:00:00Z" }), ep(1, 2, { played: true, lastPlayed: "2026-01-02T00:00:00Z" }), ep(1, 3), ep(1, 4)];
  assert.equal(resumeIndex(list), 2);
});

test("a watched episode played after a started one wins: the series goes on from there", () => {
  const list = [ep(1, 1, { progress: 0.5, lastPlayed: "2026-01-01T00:00:00Z" }), ep(2, 1, { played: true, lastPlayed: "2026-02-01T00:00:00Z" }), ep(2, 2)];
  assert.equal(resumeIndex(list), 2);
});

test("without dates the first started episode plays, else the first unwatched after watched ones, else the first", () => {
  assert.equal(resumeIndex([ep(1, 1), ep(1, 2, { progress: 0.2 }), ep(1, 3, { progress: 0.1 })]), 1);
  assert.equal(resumeIndex([ep(1, 1, { played: true }), ep(1, 2), ep(1, 3)]), 1);
  assert.equal(resumeIndex([ep(1, 1), ep(1, 2)]), 0);
  assert.equal(resumeIndex([]), 0);
});

test("the last watched episode of a series without a next one falls back to the first unwatched", () => {
  const list = [ep(1, 1), ep(1, 2, { played: true, lastPlayed: "2026-03-01T00:00:00Z" })];
  assert.equal(resumeIndex(list), 0);
});

test("an episode code leaves out what is missing", () => {
  assert.equal(episodeCode({ season: 6, episode: 2 }), "S6 E2");
  assert.equal(episodeCode({ season: 12, episode: undefined }), "S12");
  assert.equal(episodeCode({ season: undefined, episode: undefined }), "");
});
