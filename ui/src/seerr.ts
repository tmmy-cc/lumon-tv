// The data of the Requests screens (docs/seerr.md): the shapes the server's `/api/seerr/...` proxy answers with, and the
// rules that decide what a title offers. Pure, so that they are tested without a server; the calls are `seerrApi` in data.ts.

/** What a title is in Seerr's eyes: `none` can be requested, `pending` waits for approval, `processing` was approved. */
export type SeerrState = "none" | "pending" | "processing" | "partial" | "available" | "blocklisted";
export type SeerrKind = "movie" | "show";
export type SeerrCard = {
  kind: SeerrKind; tmdbId: number; title: string; year: number | null; overview: string;
  poster: string | null; backdrop: string | null; score: number | null; state: SeerrState;
};
export type SeerrPage = { page: number; totalPages: number; results: SeerrCard[] };
export type SeerrRequestState = "pending" | "approved" | "declined" | "failed" | "completed";
export type SeerrRequestInfo = { id: number; state: SeerrRequestState; is4k: boolean; by: string | null; seasons: number[] };
export type SeerrSeason = { number: number; name: string; episodes: number; state: SeerrState };
export type SeerrDetail = SeerrCard & {
  tagline: string | null; runtimeMin: number | null; genres: string[]; state4k: SeerrState; seasons: SeerrSeason[]; requests: SeerrRequestInfo[];
};
export type SeerrRequestItem = SeerrRequestInfo & {
  kind: SeerrKind; tmdbId: number; title: string; poster: string | null; mediaState: SeerrState; created: string | null;
};
export type SeerrRequests = { total: number; results: SeerrRequestItem[] };
export type SeerrStatus = { configured: boolean; url: string | null; userId: number | null; user?: string | null };

export type SeerrList = "trending" | "movies" | "shows" | "upcomingMovies" | "upcomingShows";
/** The discover rows of the Requests tab, in order, with the English title the row shows. */
export const seerrRows: { list: SeerrList; title: string }[] = [
  { list: "trending", title: "Trending" },
  { list: "movies", title: "Popular Movies" },
  { list: "shows", title: "Popular TV Shows" },
  { list: "upcomingMovies", title: "Upcoming Movies" },
  { list: "upcomingShows", title: "Upcoming TV Shows" },
];

export const TMDB_SIZES = ["w92", "w154", "w185", "w300", "w342", "w500", "w780", "w1280", "original"] as const;
/** The address of a TMDB picture through the server (`poster` is TMDB's path, `/abc.jpg`); null without a picture. */
export const seerrImage = (base: string, size: (typeof TMDB_SIZES)[number], path: string | null | undefined): string | null => {
  const file = path?.replace(/^\/+/, "");
  return file && /^[A-Za-z0-9._-]+$/.test(file) ? `${base}api/seerr/img/${size}/${file}` : null;
};

/** The English wording of a state; the screens pass it through `t()`. */
export const stateLabel = (state: SeerrState): string =>
  ({ none: "Not in the library", pending: "Waiting for approval", processing: "Requested, on its way", partial: "Partly available", available: "Available", blocklisted: "Not available" })[state];

export const requestStateLabel = (state: SeerrRequestState): string =>
  ({ pending: "Waiting for approval", approved: "Approved", declined: "Declined", failed: "Failed", completed: "Completed" })[state];

/** What the main button of a title page does. */
export type RequestAction =
  | { kind: "request"; label: string }
  | { kind: "choose-seasons"; label: string }
  | { kind: "none"; label: string; reason: SeerrState };

/** The seasons of a show that can still be requested: no state yet, and not part of an open request. */
export const requestableSeasons = (detail: Pick<SeerrDetail, "seasons" | "requests">): SeerrSeason[] => {
  const open = new Set(detail.requests.filter((r) => r.state === "pending" || r.state === "approved").flatMap((r) => r.seasons));
  return detail.seasons.filter((s) => s.state === "none" && !open.has(s.number));
};

export function requestAction(detail: SeerrDetail): RequestAction {
  if (detail.kind === "show") {
    if (requestableSeasons(detail).length > 0) return { kind: "choose-seasons", label: detail.state === "none" ? "Request" : "Request more seasons" };
    return { kind: "none", label: stateLabel(detail.state === "none" ? "pending" : detail.state), reason: detail.state };
  }
  switch (detail.state) {
    case "none": return { kind: "request", label: "Request" };
    case "blocklisted": return { kind: "none", label: stateLabel("blocklisted"), reason: "blocklisted" };
    default: return { kind: "none", label: stateLabel(detail.state), reason: detail.state };
  }
}

/** The body of `POST /api/seerr/request`: always the seasons by number, so that a request never reaches for what is there. */
export function requestBody(detail: Pick<SeerrCard, "kind" | "tmdbId">, seasons: number[], is4k = false) {
  return detail.kind === "show"
    ? { kind: detail.kind, tmdbId: detail.tmdbId, seasons: [...new Set(seasons)].sort((a, b) => a - b), is4k }
    : { kind: detail.kind, tmdbId: detail.tmdbId, is4k };
}

/** The state a card shows after its request went through: a request that needs approval stays `pending`. */
export const afterRequest = (result: Pick<SeerrRequestInfo, "state">): SeerrState => (result.state === "pending" ? "pending" : "processing");

/** The badge on a card of a discover row or a search result; nothing for a title that can be requested. */
export const cardBadge = (state: SeerrState): string | null => (state === "none" ? null : stateLabel(state));
