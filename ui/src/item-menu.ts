import { t } from "./locale.ts";
import type { SeerrActionId, SeerrMark } from "./seerr.ts";
import { cardActions } from "./seerr.ts";

/** The context menu of a movie or an episode: mark it as watched or not seen, play it from the beginning. */

export type MenuItem = {
  id: string;
  kind: string;
  title: string;
  /** Episodes: the show, season and number, for the title of the menu. */
  seriesTitle?: string;
  season?: number;
  episode?: number;
  played?: boolean;
  progress?: number;
  resumeMs?: number;
  /** A title of Seerr's: what its menu offers is a request, not a watched flag. */
  seerr?: SeerrMark;
  seerrActions?: SeerrActionId[];
};

export type ItemChoice = "fromStart" | "watched" | "unwatched" | "cancel" | `seerr:${SeerrActionId}`;
export type ItemMenuRow = { id: ItemChoice; label: string; desc: string };

/** Only movies and episodes have a watched state of their own here. */
export const hasItemMenu = (item: { kind: string; seerr?: SeerrMark; seerrActions?: SeerrActionId[] } | undefined | null): boolean =>
  item?.seerr ? (item.seerrActions ?? cardActions(item.seerr)).length > 0 : item?.kind === "movie" || item?.kind === "episode";

const seerrRowText: Record<SeerrActionId, { label: string; desc: string }> = {
  request: { label: "Request", desc: "Ask Seerr for this title." },
  cancel: { label: "Cancel request", desc: "Takes the request back." },
  retry: { label: "Retry", desc: "Sends the failed request again." },
  open: { label: "Open in your library", desc: "Shows the title the library has." },
};

/** The rows of the menu in the language of the screens. */
export function itemMenuRows(item: MenuItem): ItemMenuRow[] {
  return itemMenuRowsEn(item).map((r) => ({ ...r, label: t(r.label), desc: t(r.desc) }));
}

function itemMenuRowsEn(item: MenuItem): ItemMenuRow[] {
  const rows: ItemMenuRow[] = [];
  if (item.seerr) {
    for (const id of item.seerrActions ?? cardActions(item.seerr)) rows.push({ id: `seerr:${id}`, ...seerrRowText[id] });
    rows.push({ id: "cancel", label: "Cancel", desc: "Close this menu." });
    return rows;
  }
  if ((item.resumeMs ?? 0) > 0 || (item.progress ?? 0) > 0) rows.push({ id: "fromStart", label: "Play from the beginning", desc: "Forgets where you stopped." });
  rows.push(item.played
    ? { id: "unwatched", label: "Mark as not seen", desc: "Shows the title as unwatched again." }
    : { id: "watched", label: "Mark as watched", desc: "Shows the title as watched and drops its resume point." });
  rows.push({ id: "cancel", label: "Cancel", desc: "Close this menu." });
  return rows;
}

export type ItemMenuStep = { row: number; close: boolean; choice: ItemChoice | null };

/** One key in the menu: up and down move, Enter chooses (Cancel just closes), Escape closes. */
export function itemMenuStep(rows: ItemMenuRow[], row: number, key: string): ItemMenuStep {
  const last = rows.length - 1;
  if (key === "Escape" || key === "Backspace" || key === "c") return { row, close: true, choice: null };
  if (key === "ArrowUp") return { row: Math.max(0, row - 1), close: false, choice: null };
  if (key === "ArrowDown") return { row: Math.min(last, row + 1), close: false, choice: null };
  if (key === "Enter") {
    const chosen = rows[row]?.id;
    return { row, close: true, choice: chosen && chosen !== "cancel" ? chosen : null };
  }
  return { row, close: false, choice: null };
}

/** An item with its watched state changed as the server does it: watched drops the resume point and the progress. */
export function withWatched<T extends { played?: boolean; progress?: number; resumeMs?: number; unwatched?: number }>(item: T, watched: boolean): T {
  return { ...item, played: watched, progress: undefined, resumeMs: undefined };
}
