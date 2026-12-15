import test from "node:test";
import assert from "node:assert/strict";
import type { Item } from "./data.ts";
import { activePlayerPrompt, detectIntro, detectOutroStart, detectRecap } from "./player-prompts.ts";

const ep = (extra: Partial<Item> = {}): Item => ({
  id: "ep1",
  kind: "episode",
  title: "Pilot",
  year: 2024,
  rating: 8.5,
  runtimeMin: 45,
  genres: [],
  plot: "",
  badges: [],
  seriesId: "s1",
  season: 1,
  episode: 1,
  ...extra,
});

const nextEp = ep({ id: "ep2", title: "Second", episode: 2 });

test("movies never trigger episode prompts", () => {
  const movie: Item = { ...ep(), kind: "movie", chapters: [{ startMs: 0, name: "Intro" }, { startMs: 60_000, name: "Act 1" }] };
  assert.equal(activePlayerPrompt({ item: movie, nextEpisode: nextEp, positionMs: 30_000, durationMs: 3_600_000, watchedThresholdPct: 10 }), null);
  assert.equal(activePlayerPrompt({ item: movie, nextEpisode: nextEp, positionMs: 3_500_000, durationMs: 3_600_000, watchedThresholdPct: 10 }), null);
});

test("intro is detected from Jellyfin media segments or chapter names", () => {
  const withSeg = ep({ segments: [{ kind: "intro", startMs: 45_000, endMs: 110_000 }] });
  assert.deepEqual(detectIntro(withSeg, 2_700_000), { startMs: 45_000, endMs: 110_000 });
  assert.deepEqual(
    activePlayerPrompt({ item: withSeg, nextEpisode: nextEp, positionMs: 60_000, durationMs: 2_700_000, watchedThresholdPct: 10 }),
    { kind: "intro", label: "Skip intro", endMs: 110_000 },
  );
  assert.equal(activePlayerPrompt({ item: withSeg, nextEpisode: nextEp, positionMs: 110_000, durationMs: 2_700_000, watchedThresholdPct: 10 }), null);

  const withChapter = ep({
    chapters: [
      { startMs: 0, name: "Cold Open" },
      { startMs: 120_000, name: "Opening Credits" },
      { startMs: 185_000, name: "Act One" },
    ],
  });
  assert.deepEqual(detectIntro(withChapter, 2_700_000), { startMs: 120_000, endMs: 185_000 });
  assert.equal(detectOutroStart(withChapter, 2_700_000), null, "opening credits is an intro, not an outro");
});

test("next episode uses watched threshold when no outro chapter is present", () => {
  const item = ep();
  const dur = 2_000_000;
  assert.equal(activePlayerPrompt({ item, nextEpisode: nextEp, positionMs: 1_799_000, durationMs: dur, watchedThresholdPct: 10 }), null);
  assert.deepEqual(
    activePlayerPrompt({ item, nextEpisode: nextEp, positionMs: 1_800_000, durationMs: dur, watchedThresholdPct: 10 }),
    { kind: "next", label: "Next episode", episode: nextEp },
  );
  assert.equal(activePlayerPrompt({ item, nextEpisode: null, positionMs: 1_950_000, durationMs: dur, watchedThresholdPct: 10 }), null, "no button on the final episode");
});

test("outro or credits chapter supersedes the watched threshold in both directions", () => {
  const dur = 2_000_000;
  // credits start at 1_900_000 (5% left), AFTER the 10% watched threshold (1_800_000)
  const lateCredits = ep({
    chapters: [
      { startMs: 0, name: "Episode" },
      { startMs: 1_900_000, name: "End Credits" },
    ],
  });
  assert.equal(detectOutroStart(lateCredits, dur), 1_900_000);
  assert.equal(activePlayerPrompt({ item: lateCredits, nextEpisode: nextEp, positionMs: 1_850_000, durationMs: dur, watchedThresholdPct: 10 }), null, "waits for credits chapter even past 10% threshold");
  assert.deepEqual(
    activePlayerPrompt({ item: lateCredits, nextEpisode: nextEp, positionMs: 1_900_000, durationMs: dur, watchedThresholdPct: 10 }),
    { kind: "next", label: "Next episode", episode: nextEp },
  );

  // credits start at 1_700_000 (15% left), BEFORE the 10% watched threshold (1_800_000)
  const earlyCredits = ep({
    chapters: [
      { startMs: 0, name: "Episode" },
      { startMs: 1_700_000, name: "Abspann" },
    ],
  });
  assert.deepEqual(
    activePlayerPrompt({ item: earlyCredits, nextEpisode: nextEp, positionMs: 1_700_000, durationMs: dur, watchedThresholdPct: 10 }),
    { kind: "next", label: "Next episode", episode: nextEp },
  );
});

test("recap (Previously on...) is detected from Jellyfin media segments or chapter names", () => {
  const withSeg = ep({ segments: [{ kind: "recap", startMs: 0, endMs: 55_000 }] });
  assert.deepEqual(detectRecap(withSeg, 2_700_000), { startMs: 0, endMs: 55_000 });
  assert.deepEqual(
    activePlayerPrompt({ item: withSeg, nextEpisode: nextEp, positionMs: 12_000, durationMs: 2_700_000, watchedThresholdPct: 10 }),
    { kind: "recap", label: "Skip recap", endMs: 55_000 },
  );

  const withChapters = ep({
    chapters: [
      { startMs: 0, name: "Previously on Severance..." },
      { startMs: 48_000, name: "Intro" },
      { startMs: 112_000, name: "Act One" },
    ],
  });
  assert.deepEqual(detectRecap(withChapters, 2_700_000), { startMs: 0, endMs: 48_000 });
  assert.deepEqual(detectIntro(withChapters, 2_700_000), { startMs: 48_000, endMs: 112_000 });
  assert.deepEqual(
    activePlayerPrompt({ item: withChapters, nextEpisode: nextEp, positionMs: 20_000, durationMs: 2_700_000, watchedThresholdPct: 10 }),
    { kind: "recap", label: "Skip recap", endMs: 48_000 },
  );
  assert.deepEqual(
    activePlayerPrompt({ item: withChapters, nextEpisode: nextEp, positionMs: 60_000, durationMs: 2_700_000, watchedThresholdPct: 10 }),
    { kind: "intro", label: "Skip intro", endMs: 112_000 },
  );

  const german = ep({
    chapters: [
      { startMs: 0, name: "Was bisher geschah" },
      { startMs: 40_000, name: "Kapitel 1" },
    ],
  });
  assert.deepEqual(detectRecap(german, 2_700_000), { startMs: 0, endMs: 40_000 });
});
