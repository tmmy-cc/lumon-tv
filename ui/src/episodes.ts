/** Which episode of a series the main button of the details page plays. Pure functions over the episodes of all seasons. */

import type { Item } from "./data";

/** Started and not finished: the episode has a resume point. */
const started = (e: Item) => !e.played && ((e.progress ?? 0) > 0 || (e.resumeMs ?? 0) >= 10000);

/**
 * The position of the episode to play, in the order of the list (all seasons):
 * the episode the user touched last decides. When that one is started, it resumes; when it is watched, the first
 * unwatched episode after it plays. Without dates the first started episode plays, else the first unwatched one after
 * a watched one, else the first.
 */
export function resumeIndex(episodes: Item[]): number {
  let latest = -1;
  for (let i = 0; i < episodes.length; i++) {
    const e = episodes[i];
    if (!e.lastPlayed || !(started(e) || e.played)) continue;
    if (latest < 0 || e.lastPlayed > episodes[latest].lastPlayed!) latest = i;
  }
  if (latest >= 0) {
    if (started(episodes[latest])) return latest;
    const after = episodes.findIndex((e, i) => i > latest && !e.played);
    if (after >= 0) return after;
  }
  const first = episodes.findIndex(started);
  if (first >= 0) return first;
  if (episodes.some((e) => e.played)) {
    const unwatched = episodes.findIndex((e) => !e.played);
    if (unwatched >= 0) return unwatched;
  }
  return 0;
}

/** `S37 E2`; only the season when the episode has no number, nothing without either. */
export function episodeCode(e: Pick<Item, "season" | "episode">): string {
  if (e.episode == null) return e.season == null ? "" : `S${e.season}`;
  return `S${e.season ?? 1} E${e.episode}`;
}
