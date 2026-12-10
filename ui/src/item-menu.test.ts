import assert from "node:assert/strict";
import { test } from "node:test";
import { hasItemMenu, itemMenuRows, itemMenuStep, withWatched } from "./item-menu.ts";

const movie = { id: "a", kind: "movie", title: "A" };

test("only movies and episodes have the menu", () => {
  assert.equal(hasItemMenu({ kind: "movie" }), true);
  assert.equal(hasItemMenu({ kind: "episode" }), true);
  assert.equal(hasItemMenu({ kind: "series" }), false);
  assert.equal(hasItemMenu(undefined), false);
});

test("an unwatched item offers to mark it watched, a watched one to mark it not seen", () => {
  assert.deepEqual(itemMenuRows(movie).map((r) => r.id), ["watched", "cancel"]);
  assert.deepEqual(itemMenuRows({ ...movie, played: true }).map((r) => r.id), ["unwatched", "cancel"]);
});

test("a started item can be played from the beginning", () => {
  assert.deepEqual(itemMenuRows({ ...movie, resumeMs: 60000 }).map((r) => r.id), ["fromStart", "watched", "cancel"]);
  assert.deepEqual(itemMenuRows({ ...movie, progress: 0.3 }).map((r) => r.id), ["fromStart", "watched", "cancel"]);
});

test("keys move through the rows and Enter chooses, Cancel and Escape only close", () => {
  const rows = itemMenuRows({ ...movie, resumeMs: 1 });
  assert.deepEqual(itemMenuStep(rows, 0, "ArrowUp"), { row: 0, close: false, choice: null });
  assert.deepEqual(itemMenuStep(rows, 0, "ArrowDown"), { row: 1, close: false, choice: null });
  assert.deepEqual(itemMenuStep(rows, 2, "ArrowDown"), { row: 2, close: false, choice: null });
  assert.deepEqual(itemMenuStep(rows, 1, "Enter"), { row: 1, close: true, choice: "watched" });
  assert.deepEqual(itemMenuStep(rows, 2, "Enter"), { row: 2, close: true, choice: null });
  assert.deepEqual(itemMenuStep(rows, 1, "Escape"), { row: 1, close: true, choice: null });
});

test("marking an item changes its flag and drops the resume point", () => {
  assert.deepEqual(withWatched({ played: false, progress: 0.4, resumeMs: 5 }, true), { played: true, progress: undefined, resumeMs: undefined });
});
