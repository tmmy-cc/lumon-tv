/** Detection of in-player prompts for TV show episodes: "Skip recap", "Skip intro" and "Next episode". */

import type { Item } from "./data";

export type PromptKind = "recap" | "intro" | "next";

export type SegmentRange = { startMs: number; endMs: number };

export type PlayerPrompt =
  | { kind: "recap"; label: "Skip recap"; endMs: number }
  | { kind: "intro"; label: "Skip intro"; endMs: number }
  | { kind: "next"; label: "Next episode"; episode: Item };

const RECAP_EXACT = new Set([
  "recap",
  "previously",
  "previously on",
  "last time",
  "last time on",
  "zusammenfassung",
  "rückblick",
  "bisher",
  "bisher geschah",
  "was bisher geschah",
]);

const RECAP_PHRASES = [
  "previously on",
  "last time on",
  "was bisher geschah",
  "bisher geschah",
  "rückblick",
  "zusammenfassung",
];

const INTRO_EXACT = new Set([
  "intro",
  "introduction",
  "opening",
  "opening credits",
  "opening theme",
  "opening sequence",
  "opening title",
  "opening titles",
  "title sequence",
  "main title",
  "main titles",
  "theme",
  "theme song",
  "vorspann",
]);

const INTRO_PHRASES = [
  "opening credits",
  "opening theme",
  "opening sequence",
  "opening title",
  "title sequence",
  "main title",
  "theme song",
  "vorspann",
];

const OUTRO_EXACT = new Set([
  "outro",
  "credits",
  "end credits",
  "closing credits",
  "closing",
  "ending",
  "ending credits",
  "end title",
  "end titles",
  "closing title",
  "closing titles",
  "closing theme",
  "abspann",
]);

const OUTRO_PHRASES = [
  "outro",
  "end credits",
  "closing credits",
  "ending credits",
  "end title",
  "closing title",
  "closing theme",
  "abspann",
];

const normalize = (name: string): string =>
  name
    .toLowerCase()
    .replace(/[_-]+/g, " ")
    .replace(/[.…:!?]+$/g, "")
    .replace(/\s+/g, " ")
    .trim();

const hasWord = (text: string, word: string): boolean => new RegExp(`(?:^|\\b)${word}(?:\\b|$)`).test(text);

export function isRecapChapter(name: string): boolean {
  const n = normalize(name);
  if (!n) return false;
  if (RECAP_EXACT.has(n)) return true;
  if (RECAP_PHRASES.some((p) => n.includes(p))) return true;
  return hasWord(n, "recap") || n.startsWith("previously ");
}

export function isIntroChapter(name: string): boolean {
  const n = normalize(name);
  if (!n || isRecapChapter(n)) return false;
  if (INTRO_EXACT.has(n)) return true;
  if (INTRO_PHRASES.some((p) => n.includes(p))) return true;
  return hasWord(n, "intro");
}

export function isOutroChapter(name: string): boolean {
  const n = normalize(name);
  if (!n || isIntroChapter(n) || isRecapChapter(n)) return false;
  if (OUTRO_EXACT.has(n)) return true;
  if (OUTRO_PHRASES.some((p) => n.includes(p))) return true;
  return hasWord(n, "credits") && !n.includes("opening");
}

/** Finds an episode's recap ("Previously on...") range from Jellyfin media segments first, then from its chapter list. */
export function detectRecap(item: Item | null | undefined, durationMs: number): SegmentRange | null {
  if (!item || item.kind !== "episode") return null;
  const seg = item.segments?.find((s) => s.kind.toLowerCase() === "recap" && s.endMs > s.startMs);
  if (seg) return { startMs: seg.startMs, endMs: seg.endMs };

  const chapters = item.chapters ?? [];
  const maxStart = durationMs > 0 ? Math.min(durationMs * 0.5, 600_000) : 600_000;
  for (let i = 0; i < chapters.length - 1; i++) {
    const ch = chapters[i];
    const next = chapters[i + 1];
    if (!isRecapChapter(ch.name)) continue;
    const len = next.startMs - ch.startMs;
    if (ch.startMs <= maxStart && len >= 5_000 && len <= 300_000) {
      return { startMs: ch.startMs, endMs: next.startMs };
    }
  }
  return null;
}

/** Finds an episode's intro range from Jellyfin media segments first, then from its chapter list. */
export function detectIntro(item: Item | null | undefined, durationMs: number): SegmentRange | null {
  if (!item || item.kind !== "episode") return null;
  const seg = item.segments?.find((s) => s.kind.toLowerCase() === "intro" && s.endMs > s.startMs);
  if (seg) return { startMs: seg.startMs, endMs: seg.endMs };

  const chapters = item.chapters ?? [];
  const maxStart = durationMs > 0 ? Math.max(durationMs * 0.5, 900_000) : 900_000;
  for (let i = 0; i < chapters.length - 1; i++) {
    const ch = chapters[i];
    const next = chapters[i + 1];
    if (!isIntroChapter(ch.name)) continue;
    const len = next.startMs - ch.startMs;
    if (ch.startMs <= maxStart && len >= 5_000 && len <= 300_000) {
      return { startMs: ch.startMs, endMs: next.startMs };
    }
  }
  return null;
}

/** Finds when an episode's outro/credits begin from Jellyfin media segments first, then from its chapter list. */
export function detectOutroStart(item: Item | null | undefined, durationMs: number): number | null {
  if (!item || item.kind !== "episode") return null;
  const seg = item.segments?.find((s) => {
    const k = s.kind.toLowerCase();
    return (k === "outro" || k === "credits") && s.endMs > s.startMs;
  });
  if (seg) return seg.startMs;

  const chapters = item.chapters ?? [];
  const minStart = durationMs > 0 ? durationMs * 0.5 : 0;
  for (const ch of chapters) {
    if (ch.startMs >= minStart && isOutroChapter(ch.name)) {
      return ch.startMs;
    }
  }
  return null;
}

/** Which in-player prompt ("Skip intro" or "Next episode") should be shown at `positionMs`, if any.
 * When an outro/credits chapter or segment is detected, it supersedes the percentage-based watched threshold. */
export function activePlayerPrompt(args: {
  item: Item | null | undefined;
  nextEpisode: Item | null | undefined;
  positionMs: number;
  durationMs: number;
  watchedThresholdPct: number;
}): PlayerPrompt | null {
  const { item, nextEpisode, positionMs, durationMs, watchedThresholdPct } = args;
  if (!item || item.kind !== "episode") return null;

  if (nextEpisode) {
    const outroStart = detectOutroStart(item, durationMs);
    const pastNextTrigger =
      outroStart != null
        ? positionMs >= outroStart
        : durationMs > 0 && watchedThresholdPct > 0 && (durationMs - positionMs) * 100 <= durationMs * watchedThresholdPct;
    if (pastNextTrigger) {
      return { kind: "next", label: "Next episode", episode: nextEpisode };
    }
  }

  const recap = detectRecap(item, durationMs);
  if (recap && positionMs >= recap.startMs && positionMs < recap.endMs - 1000) {
    return { kind: "recap", label: "Skip recap", endMs: recap.endMs };
  }

  const intro = detectIntro(item, durationMs);
  if (intro && positionMs >= intro.startMs && positionMs < intro.endMs - 1000) {
    return { kind: "intro", label: "Skip intro", endMs: intro.endMs };
  }

  return null;
}
