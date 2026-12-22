// What the Seerr screens know (docs/seerr.md): the shapes the server's `/api/seerr/...` proxy answers with, the mapping of a
// Seerr title to the `Item` the library screens already draw, and the rules of the buttons, the status text and the request
// dialog. Pure, so that they are tested without a server; the calls are `seerrApi` in data.ts.
//
// Seerr titles run through the same rows, cards, item menu and detail page as the library. They carry `item.seerr`, which
// says "not in the library"; the components read that flag where they would otherwise play.

import type { Item, Person } from "./data.ts";
import { t } from "./locale.ts";

/** What a title is in Seerr's eyes: `none` can be requested, `pending` waits for approval, `processing` was approved. */
export type SeerrState = "none" | "pending" | "processing" | "partial" | "available" | "blocklisted";
export type SeerrKind = "movie" | "show";
export type SeerrCard = {
  kind: SeerrKind; tmdbId: number; title: string; year: number | null; overview: string;
  poster: string | null; backdrop: string | null; score: number | null; state: SeerrState; libraryId: string | null;
};
export type SeerrPage = { page: number; totalPages: number; results: SeerrCard[] };
export type SeerrRequestState = "pending" | "approved" | "declined" | "failed" | "completed";
export type SeerrRequestInfo = { id: number; state: SeerrRequestState; is4k: boolean; by: string | null; seasons: number[] };
export type SeerrSeason = { number: number; name: string; episodes: number; state: SeerrState };
export type SeerrDownload = { percent: number; etaSeconds: number | null; items: number };
export type SeerrPerson = { id: string; name: string; role: string | null; kind: "actor" | "director"; image: string | null };
export type SeerrDetail = SeerrCard & {
  tagline: string | null; runtimeMin: number | null; genres: string[]; state4k: SeerrState; seasons: SeerrSeason[]; requests: SeerrRequestInfo[];
  download: SeerrDownload | null; download4k: SeerrDownload | null; people: SeerrPerson[]; imdbId: string | null;
  /** Seerr says available and the library does not have it yet (Jellyfin has not scanned it). */
  syncing?: boolean;
};
export type SeerrRequestItem = SeerrRequestInfo & {
  kind: SeerrKind; tmdbId: number; title: string; poster: string | null; mediaState: SeerrState; created: string | null;
};
export type SeerrRequests = { total: number; results: SeerrRequestItem[] };
export type SeerrStatus = { configured: boolean; url: string | null; userId: number | null; user?: string | null };
export type SeerrProfile = { id: number; name: string };
export type SeerrServer = { id: number; name: string; is4k: boolean; isDefault: boolean; activeProfileId: number | null; rootFolder: string | null; profiles: SeerrProfile[] };
export type SeerrTargets = { fourK: boolean; servers: SeerrServer[] };

export type SeerrList = "trending" | "movies" | "shows" | "upcomingMovies" | "upcomingShows";
/** The discover rows of the Requests tab, in order, with the English title the row shows (not built yet). */
export const seerrRows: { list: SeerrList; title: string }[] = [
  { list: "trending", title: "Trending" },
  { list: "movies", title: "Popular Movies" },
  { list: "shows", title: "Popular TV Shows" },
  { list: "upcomingMovies", title: "Upcoming Movies" },
  { list: "upcomingShows", title: "Upcoming TV Shows" },
];

/** What an `Item` of Seerr's carries (`item.seerr`): the title's id at TMDB and what Seerr knows of it. */
export type SeerrMark = { kind: SeerrKind; tmdbId: number; state: SeerrState; libraryId?: string | null };

/** The id of a Seerr title among the ids of the library: `seerr:movie:603`. */
export const seerrId = (kind: SeerrKind, tmdbId: number) => `seerr:${kind}:${tmdbId}`;
export function parseSeerrId(id: string): { kind: SeerrKind; tmdbId: number } | null {
  const m = /^seerr:(movie|show):(\d+)$/.exec(id);
  return m ? { kind: m[1] as SeerrKind, tmdbId: Number(m[2]) } : null;
}
export const isSeerrId = (id: string) => parseSeerrId(id) !== null;

export const TMDB_SIZES = ["w92", "w154", "w185", "w300", "w342", "w500", "w780", "w1280", "original"] as const;
/** The address of a TMDB picture through the server (`poster` is TMDB's path, `/abc.jpg`); null without a picture. */
export const seerrImage = (base: string, size: (typeof TMDB_SIZES)[number], path: string | null | undefined): string | null => {
  const file = path?.replace(/^\/+/, "");
  return file && /^[A-Za-z0-9._-]+$/.test(file) ? `${base}api/seerr/img/${size}/${file}` : null;
};

/** The pictures of the Seerr titles seen so far, by id, and of their people: TMDB paths the server fetches and keeps. */
const pictures = new Map<string, { poster: string | null; backdrop: string | null }>();

/** The picture an item of Seerr's shows: the poster, the card (a backdrop) and the backdrop come from TMDB; there is no logo. */
export function seerrArt(id: string, file: string, base: string): string {
  const person = /^seerr-p:(.+)$/.exec(id);
  if (person) return seerrImage(base, "w185", person[1]) ?? "";
  const known = pictures.get(id);
  const url =
    file === "poster.jpg" ? seerrImage(base, "w342", known?.poster ?? known?.backdrop)
    : file === "card.jpg" ? seerrImage(base, "w780", known?.backdrop ?? known?.poster)
    : file === "backdrop.jpg" ? seerrImage(base, "w1280", known?.backdrop ?? known?.poster)
    : null;
  // a logo is not there: the image fails and the title is shown instead
  return url ?? `${base}api/seerr/img/none/${file}`;
}

/** A title of Seerr's as the item the screens draw. `libraryId` is set when Jellyfin has it. */
export function seerrItem(c: SeerrCard | SeerrDetail): Item {
  const id = seerrId(c.kind, c.tmdbId);
  pictures.set(id, { poster: c.poster, backdrop: c.backdrop });
  const d = c as Partial<SeerrDetail>;
  const people: Person[] | undefined = d.people?.map((p) => {
    const pid = p.image ? `seerr-p:${p.image.replace(/^\/+/, "")}` : `seerr-p-none:${p.id}`;
    return { id: pid, name: p.name, role: p.role ?? undefined, kind: p.kind, image: Boolean(p.image) };
  });
  return {
    id,
    kind: c.kind === "show" ? "series" : "movie",
    title: c.title, year: c.year, rating: c.score, runtimeMin: d.runtimeMin ?? null, genres: d.genres ?? [], plot: c.overview, badges: [],
    ...(d.tagline ? { tagline: d.tagline } : {}),
    ...(people?.length ? { people } : {}),
    seerr: { kind: c.kind, tmdbId: c.tmdbId, state: c.state, libraryId: c.libraryId },
  };
}

/** The row of a search: the results Seerr has that the library does not, with the titles Jellyfin already has left out. */
export function notInLibrary(page: SeerrPage): SeerrCard[] {
  return page.results.filter((c) => c.state !== "available" && !c.libraryId && c.state !== "blocklisted");
}

/** The English wording of a state; the screens pass it through `t()`. */
export const stateLabel = (state: SeerrState): string =>
  ({ none: "Not in the library", pending: "Waiting for approval", processing: "Requested, on its way", partial: "Partly available", available: "Available", blocklisted: "Not available" })[state];

export const requestStateLabel = (state: SeerrRequestState): string =>
  ({ pending: "Waiting for approval", approved: "Approved", declined: "Declined", failed: "Failed", completed: "Completed" })[state];

/** The badge on a card (short, a card is narrow); nothing for a title that can be requested. */
export const cardBadge = (state: SeerrState): string | null =>
  ({ none: null, pending: "Requested", processing: "On its way", partial: "Partly there", available: "Available", blocklisted: "Not available" } as const)[state];

/** The seasons of a show that can still be requested: no state yet, and not part of an open request. */
export const requestableSeasons = (detail: Pick<SeerrDetail, "seasons" | "requests">): SeerrSeason[] => {
  const open = new Set(detail.requests.filter((r) => r.state === "pending" || r.state === "approved").flatMap((r) => r.seasons));
  return detail.seasons.filter((s) => s.state === "none" && !open.has(s.number));
};

/** The requests that can still be taken back: waiting for approval, or approved and on their way. */
export const openRequests = (d: Pick<SeerrDetail, "requests">) => d.requests.filter((r) => r.state === "pending" || r.state === "approved");

/** What the page of a title can do. `open` goes to the library's own page of the title. */
export type SeerrActionId = "request" | "cancel" | "retry" | "open";
export type SeerrAction = { id: SeerrActionId; label: string };

/** The buttons of the page of a title that is not (fully) in the library, in order. Nothing while the page loads. */
export function seerrActions(d: SeerrDetail | null): SeerrAction[] {
  if (!d) return [];
  const out: SeerrAction[] = [];
  const open = openRequests(d);
  const failed = d.requests.filter((r) => r.state === "failed");
  if (d.state !== "blocklisted") {
    if (d.kind === "show") {
      if (requestableSeasons(d).length > 0) out.push({ id: "request", label: d.state === "none" && open.length === 0 ? "Request" : "Request more seasons" });
    } else if (d.state === "none" && open.length === 0 && failed.length === 0) out.push({ id: "request", label: "Request" });
  }
  if (failed.length > 0) out.push({ id: "retry", label: "Retry" });
  if (open.length > 0 || failed.length > 0) out.push({ id: "cancel", label: failed.length > 0 && open.length === 0 ? "Remove request" : "Cancel request" });
  if (d.libraryId) out.push({ id: "open", label: "Open in your library" });
  return out;
}

/** The actions of a card in a row, where the page has not been read: only a request can be made from a state alone. */
export const cardActions = (m: SeerrMark): SeerrActionId[] => (m.state === "none" || m.state === "partial" ? ["request"] : []);

/** `12 min`, `1 h 05 min`: the time left of a download. */
export function etaText(seconds: number): string {
  if (seconds < 60) return t("less than a minute");
  const min = Math.round(seconds / 60);
  if (min < 60) return t("{n} min", { n: min });
  return t("{h} h {m} min", { h: Math.floor(min / 60), m: String(min % 60).padStart(2, "0") });
}

/** The line that says where a title stands, and the progress when there is one (0 to 100). */
export type SeerrStatusLine = { text: string; progress: number | null; tone: "plain" | "work" | "good" | "bad" };

export function seerrStatus(d: SeerrDetail | null, error = ""): SeerrStatusLine {
  if (error) return { text: error, progress: null, tone: "bad" };
  if (!d) return { text: t("Loading…"), progress: null, tone: "plain" };
  const open = openRequests(d);
  const failed = d.requests.find((r) => r.state === "failed");
  const by = (r: SeerrRequestInfo | undefined) => (r?.by ? ` · ${t("requested by {name}", { name: r.by })}` : "");
  if (d.state === "blocklisted") return { text: t(stateLabel("blocklisted")), progress: null, tone: "bad" };
  if (failed && open.length === 0 && d.state !== "available") return { text: `${t("The request failed")}${by(failed)}`, progress: null, tone: "bad" };
  if (d.download) {
    const eta = d.download.etaSeconds != null ? ` · ${t("{time} left", { time: etaText(d.download.etaSeconds) })}` : "";
    return { text: `${t("Downloading")} ${d.download.percent} %${eta}`, progress: d.download.percent, tone: "work" };
  }
  switch (d.state) {
    case "pending": return { text: `${t(stateLabel("pending"))}${by(open[0])}`, progress: null, tone: "work" };
    case "processing":
      if (d.syncing) return { text: t("Downloaded, waiting for Jellyfin to add it"), progress: null, tone: "work" };
      return { text: open.some((r) => r.state === "approved") ? t("Approved, waiting for the download") : t(stateLabel("processing")), progress: null, tone: "work" };
    case "partial": return { text: t(stateLabel("partial")), progress: null, tone: "good" };
    case "available": return { text: t(stateLabel("available")), progress: null, tone: "good" };
    default: return { text: t(stateLabel("none")), progress: null, tone: "plain" };
  }
}

/** The state of the 4K version as a line, when it is not simply absent. */
export function seerr4kLine(d: SeerrDetail | null): string | null {
  if (!d || d.state4k === "none") return null;
  if (d.download4k) return `4K: ${t("Downloading")} ${d.download4k.percent} %`;
  return `4K: ${t(stateLabel(d.state4k))}`;
}

/** The seasons of a show with their states, for the chips under the status line. */
export const seasonChips = (d: SeerrDetail | null): { label: string; state: SeerrState }[] =>
  d?.kind === "show" ? d.seasons.map((s) => ({ label: `S${s.number}`, state: s.state })) : [];

/* ---------------------------------------------------------------- the request dialog */

export type SeerrDlgMode = "request" | "cancel" | "retry";
export type SeerrDlg = {
  mode: SeerrDlgMode;
  /** The focused row. */
  row: number;
  /** The seasons chosen (a show). */
  seasons: number[];
  is4k: boolean;
  /** The quality profile chosen; null keeps the server's own. */
  profile: number | null;
  /** The call has been sent and has not answered. */
  busy: boolean;
  error: string;
};

export const newDlg = (mode: SeerrDlgMode, detail: SeerrDetail | null): SeerrDlg => ({
  mode, row: 0, seasons: detail && mode === "request" ? requestableSeasons(detail).map((s) => s.number) : [], is4k: false, profile: null, busy: false, error: "",
});

export type DlgRow =
  | { id: string; kind: "season"; label: string; desc: string; on: boolean; enabled: boolean }
  | { id: "4k"; kind: "toggle"; label: string; desc: string; on: boolean; enabled: boolean }
  | { id: "profile"; kind: "choice"; label: string; desc: string; value: string; enabled: true }
  | { id: "confirm"; kind: "action"; label: string; desc: string; enabled: boolean }
  | { id: "close"; kind: "action"; label: string; desc: string; enabled: true };

/** The server a request would go to, for the chosen 4K setting. */
export function targetServer(targets: SeerrTargets | null, is4k: boolean): SeerrServer | null {
  const of = targets?.servers.filter((s) => s.is4k === is4k) ?? [];
  return of.find((s) => s.isDefault) ?? of[0] ?? null;
}

/** The profiles an administrator may choose between (the server's own default first, as `null`), when there are at least two. */
export function profileChoices(targets: SeerrTargets | null, is4k: boolean): { id: number | null; name: string }[] {
  const server = targetServer(targets, is4k);
  if (!server || server.profiles.length < 2) return [];
  const own = server.profiles.find((p) => p.id === server.activeProfileId);
  return [{ id: null, name: own ? `${t("Default")} (${own.name})` : t("Default") }, ...server.profiles.map((p) => ({ id: p.id, name: p.name }))];
}

export function dlgRows(detail: SeerrDetail | null, targets: SeerrTargets | null, dlg: SeerrDlg): DlgRow[] {
  const close: DlgRow = { id: "close", kind: "action", label: "Cancel", desc: dlg.mode === "request" ? "Close this dialog without requesting." : "Close this dialog.", enabled: true };
  if (dlg.mode === "cancel") return [{ id: "confirm", kind: "action", label: "Cancel the request", desc: "Takes the request back; Seerr stops looking for the title.", enabled: !dlg.busy }, { ...close, label: "Keep it", desc: "Leave the request as it is." }];
  if (dlg.mode === "retry") return [{ id: "confirm", kind: "action", label: "Try again", desc: "Sends the request to Radarr or Sonarr once more.", enabled: !dlg.busy }, close];
  const rows: DlgRow[] = [];
  if (detail?.kind === "show") {
    const free = new Set(requestableSeasons(detail).map((s) => s.number));
    for (const s of detail.seasons) {
      const can = free.has(s.number);
      rows.push({ id: `season:${s.number}`, kind: "season", label: t("Season {n}", { n: s.number }), desc: can ? t("{n} episodes", { n: s.episodes }) : t(stateLabel(s.state === "none" ? "pending" : s.state)), on: can && dlg.seasons.includes(s.number), enabled: can });
    }
  }
  // 4K only where Seerr has a 4K server for the kind of title; the title may have it already
  if (targets?.fourK) {
    const taken = detail != null && detail.state4k !== "none";
    rows.push({ id: "4k", kind: "toggle", label: "4K", desc: taken ? t(stateLabel(detail!.state4k)) : "Use the 4K server of Seerr instead of the normal one.", on: dlg.is4k && !taken, enabled: !taken });
  }
  const choices = profileChoices(targets, dlg.is4k && !!targets?.fourK);
  if (choices.length) {
    const at = Math.max(0, choices.findIndex((c) => c.id === dlg.profile));
    rows.push({ id: "profile", kind: "choice", label: "Quality", desc: "The profile Radarr or Sonarr fetches it with.", value: choices[at].name, enabled: true });
  }
  const n = dlg.seasons.length;
  const ready = detail?.kind !== "show" || n > 0;
  rows.push({ id: "confirm", kind: "action", label: detail?.kind === "show" ? t(n === 1 ? "Request 1 season" : "Request {n} seasons", { n }) : "Request", desc: ready ? (dlg.is4k ? "In 4K." : "In the quality Seerr is set up for.") : "Choose at least one season.", enabled: ready && !dlg.busy });
  rows.push(close);
  return rows;
}

export type DlgStep = { dlg: SeerrDlg; close: boolean; send: boolean };

/** One key in the dialog: up and down move, left and right change a choice, Enter toggles, chooses or sends, Back closes. */
export function dlgStep(rows: DlgRow[], targets: SeerrTargets | null, dlg: SeerrDlg, key: string): DlgStep {
  const same = { dlg, close: false, send: false };
  if (dlg.busy) return same;
  if (key === "Escape" || key === "Backspace") return { ...same, close: true };
  const row = rows[dlg.row];
  if (key === "ArrowUp") return { ...same, dlg: { ...dlg, row: Math.max(0, dlg.row - 1) } };
  if (key === "ArrowDown") return { ...same, dlg: { ...dlg, row: Math.min(rows.length - 1, dlg.row + 1) } };
  if (!row) return same;
  const cycle = (by: number): DlgStep => {
    const choices = profileChoices(targets, dlg.is4k);
    if (!choices.length) return same;
    const at = Math.max(0, choices.findIndex((c) => c.id === dlg.profile));
    return { ...same, dlg: { ...dlg, profile: choices[(at + by + choices.length) % choices.length].id } };
  };
  if (row.id === "profile" && (key === "ArrowLeft" || key === "ArrowRight")) return cycle(key === "ArrowRight" ? 1 : -1);
  if (key !== "Enter") return same;
  if (row.id === "profile") return cycle(1);
  if (row.id === "close") return { ...same, close: true };
  if (row.id === "confirm") return row.enabled ? { dlg: { ...dlg, busy: true, error: "" }, close: false, send: true } : same;
  if (row.id === "4k") return row.enabled ? { ...same, dlg: { ...dlg, is4k: !dlg.is4k, profile: null } } : same;
  if (row.kind === "season" && row.enabled) {
    const n = Number(row.id.slice("season:".length));
    return { ...same, dlg: { ...dlg, seasons: dlg.seasons.includes(n) ? dlg.seasons.filter((x) => x !== n) : [...dlg.seasons, n].sort((a, b) => a - b) } };
  }
  return same;
}

/** The body of `POST /api/seerr/request`: always the seasons by number, so that a request never reaches for what is there. */
export function requestBody(detail: Pick<SeerrCard, "kind" | "tmdbId">, dlg: Pick<SeerrDlg, "seasons" | "is4k" | "profile">) {
  return {
    kind: detail.kind, tmdbId: detail.tmdbId, is4k: dlg.is4k,
    ...(detail.kind === "show" ? { seasons: [...new Set(dlg.seasons)].sort((a, b) => a - b) } : {}),
    ...(dlg.profile != null ? { profileId: dlg.profile } : {}),
  };
}

/** The request a cancel or a retry acts on: the oldest one that is open (cancel) or failed (retry), by id. */
export function requestFor(d: SeerrDetail | null, mode: "cancel" | "retry"): SeerrRequestInfo | null {
  if (!d) return null;
  const list = mode === "retry" ? d.requests.filter((r) => r.state === "failed") : [...openRequests(d), ...d.requests.filter((r) => r.state === "failed")];
  return list.sort((a, b) => a.id - b.id)[0] ?? null;
}

/** What a failure means to the person at the TV; Seerr's own message stays where it says something. */
export function failureText(error: string): string {
  const e = error.toLowerCase();
  if (e.includes("does not answer") || e.includes("server does not")) return t("Seerr does not answer.");
  if (e.includes("already exists") || e.includes("already requested")) return t("That title has already been requested.");
  if (e.includes("quota")) return t("The request quota is used up.");
  if (e.includes("refused the api key")) return t("Seerr refused the API key. Enter it again under Settings > Seerr.");
  return error;
}
