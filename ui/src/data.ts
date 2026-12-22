import { formatRuntime, type DateFormat, type Language, type TimeFormat } from "./locale";
import raw from "../fixtures/library.json";
import { notInLibrary, parseSeerrId, seerrArt, seerrItem, type SeerrDetail, type SeerrList, type SeerrMark, type SeerrPage, type SeerrRequestInfo, type SeerrRequests, type SeerrStatus, type SeerrTargets } from "./seerr";

export type Ratings = { imdb?: number; rottenTomatoes?: number; metacritic?: number };
export type AudioTrackInfo = { language: string; format: string; channels: number; atmos: boolean; dtsx: boolean; auro3d?: boolean; default: boolean };
export type SubtitleInfo = { language: string; forced: boolean; default: boolean; sdh: boolean };
export type MediaInfo = {
  video?: { codec: string; width: number; height: number; range: string; dvProfile?: number };
  audio: AudioTrackInfo[];
  subtitles: SubtitleInfo[];
};

/** One of the cast or the crew: an actor with the character they play, a director or a producer. */
export type Person = { id: string; name: string; role?: string; kind: "actor" | "gueststar" | "director" | "producer"; image?: boolean };

export type Item = {
  id: string;
  kind: "movie" | "series" | "episode";
  title: string;
  year: number | null;
  rating: number | null;
  runtimeMin: number | null;
  genres: string[];
  plot: string;
  badges: string[];
  progress?: number;
  /** Watched, and where playback stopped last (milliseconds). */
  played?: boolean;
  resumeMs?: number;
  unwatched?: number;
  subtitle?: string;
  /** The scores of IMDb, Rotten Tomatoes and Metacritic; the server fills in what it has. */
  ratings?: Ratings;
  media?: MediaInfo;
  officialRating?: string;
  tagline?: string;
  /** Episodes: the series, season and episode, and the premiere date (`2026-11-24`). */
  /** The chapters of the file: start in milliseconds and name. */
  chapters?: { startMs: number; name: string }[];
  /** Timed segments reported by Jellyfin's MediaSegments API (`intro`, `outro`, etc.). */
  segments?: { kind: string; startMs: number; endMs: number }[];
  seriesId?: string;
  /** Episodes in Continue Watching: the title of their show. */
  seriesTitle?: string;
  /** When the user played the item last (ISO time); picks the episode a series resumes with. */
  lastPlayed?: string;
  /** Cast and crew, sent with the details of a title. */
  people?: Person[];
  season?: number;
  episode?: number;
  premiere?: string;
  /** A title of Seerr's that the library does not have (see seerr.ts): it is drawn like a library title but cannot play. */
  seerr?: SeerrMark;
};

export type Row = {
  id: string;
  title: string;
  style: "landscape" | "poster";
  items: Item[];
};

export type Episode = { n: number; title: string; runtime: string; date: string; progress?: number };

export const library = raw as Item[];

/** Every item the server has sent, by id; the bundled fixture stands in without a server. */
const known = new Map<string, Item>();
export const itemById = (id: string): Item | undefined => known.get(id) ?? library.find((i) => i.id === id);

export const art = (id: string, file: "poster.jpg" | "card.jpg" | "backdrop.jpg" | "logo.png" | "person.jpg") =>
  id.startsWith("seerr") ? seerrArt(id, file, import.meta.env.BASE_URL) : `${import.meta.env.BASE_URL}art/${id}/${file}`;

const byTitle = (prefix: string) => {
  const hit = library.find((i) => i.title.startsWith(prefix));
  if (!hit) throw new Error(`fixture item missing: ${prefix}`);
  return hit;
};

const withProgress = (prefix: string, progress: number): Item => ({ ...byTitle(prefix), progress });
const withUnwatched = (prefix: string, unwatched: number): Item => ({ ...byTitle(prefix), unwatched });

const fixtureRows: Row[] = [
  {
    id: "continue",
    title: "Continue Watching",
    style: "landscape",
    items: [
      withProgress("Orbital Drift", 0.06),
      withProgress("High Altitude", 0.62),
      withProgress("Northern Pines", 0.04),
      withProgress("Solar Transit", 0.58),
      withProgress("River Signal", 0.71),
    ],
  },
  {
    id: "movies",
    title: "Recently Added Movies",
    style: "landscape",
    items: ["Red Horizon", "Solar Transit", "Northern Pines", "River Signal", "High Altitude", "Orbital Drift"].map(byTitle),
  },
  {
    id: "shows",
    title: "TV Shows",
    style: "poster",
    items: [
      withUnwatched("Neon District", 8),
      withUnwatched("Floor Nine", 4),
      withUnwatched("Outer Relay", 12),
      withUnwatched("Deep Belt", 6),
      withUnwatched("Shelter Seven", 3),
      withUnwatched("Pinewood Echo", 9),
    ],
  },
];

/** The home rows: from the server's /api/rows when it answers, from the bundled fixture otherwise. */
export let rows: Row[] = fixtureRows;

export async function loadRows(): Promise<void> {
  try {
    const response = await fetch(`${import.meta.env.BASE_URL}api/rows`);
    if (!response.ok) return;
    const body = (await response.json()) as { rows: Row[] };
    if (body.rows.length) {
      rows = body.rows;
      for (const row of body.rows) for (const item of row.items) known.set(item.id, item);
    }
  } catch {
    /* standalone: keep the fixture */
  }
}

/** A title with its tracks and, for a series, its episodes (`/api/item/:id`); null without a server. */
export type Detail = {
  item: Item; episodes: Item[]; nextEpisode?: Item | null;
  /** A title of Seerr's: what Seerr says of it and, when the library has it, the id of the library's own page. */
  seerr?: SeerrDetail; libraryId?: string; error?: string;
};
export async function loadDetail(id: string): Promise<Detail | null> {
  const seerrTitle = parseSeerrId(id);
  if (seerrTitle) return loadSeerrDetail(id, seerrTitle.kind, seerrTitle.tmdbId);
  try {
    const response = await fetch(`${import.meta.env.BASE_URL}api/item/${encodeURIComponent(id)}`);
    if (!response.ok) return null;
    const detail = (await response.json()) as Detail;
    known.set(detail.item.id, detail.item);
    return detail;
  } catch {
    return null;
  }
}

/** The page of a Seerr title. A movie the library has, or a show that is all there, goes to the library's own page
 * (`libraryId`); a failure comes back as `error` so that the page can say why. */
async function loadSeerrDetail(id: string, kind: "movie" | "show", tmdbId: number): Promise<Detail | null> {
  const result = await seerrApi.title(kind, tmdbId);
  const base = known.get(id);
  if (!result.ok) return base ? { item: base, episodes: [], error: result.error } : null;
  const d = result.data;
  const item = seerrItem(d);
  known.set(id, item);
  const inLibrary = d.libraryId && (kind === "movie" || d.state === "available");
  return { item, episodes: [], seerr: d, ...(inLibrary ? { libraryId: d.libraryId! } : {}) };
}

export const tabs = ["Home", "Movies", "TV shows", "Favourites", "Search", "Settings"];
/** The id the server knows a tab by; Settings is a dialog and has none. */
export const tabIds = ["home", "movies", "shows", "favourites", "search"] as const;
export type TabId = (typeof tabIds)[number];

/** The rows of a tab, from the server or, without one, built from the bundled library. `null` while the server cannot
 * answer yet (Jellyfin is not reachable after a boot): the screen keeps loading and asks again. */
export async function loadTabRows(tab: TabId, query = ""): Promise<Row[] | null> {
  let response: Response;
  try {
    response = await fetch(`${import.meta.env.BASE_URL}api/rows?tab=${tab}&q=${encodeURIComponent(query)}`);
  } catch {
    // no server at all: the page runs on its own, with the bundled library
    return fixtureTabRows(tab, query);
  }
  // a server that answers with an error (Jellyfin is down) has no rows yet, and the bundled titles are not its own
  if (!response.ok) return null;
  const body = (await response.json()) as { rows: Row[] };
  for (const row of body.rows) for (const item of row.items) known.set(item.id, item);
  // a search goes on to Seerr: what the library does not have can be requested
  if (tab === "search" && query.trim()) {
    const more = await seerrSearchRow(query);
    if (more) return [...body.rows, more];
  }
  return body.rows;
}

/** Searches are kept a few minutes, so that the screen's half-minute refresh does not ask Seerr again. */
const seerrSearches = new Map<string, { at: number; row: Row | null }>();
const SEERR_SEARCH_TTL_MS = 5 * 60 * 1000;

/** "Not in your library": the results of Seerr (movies and shows) that the library does not have. Null without an account,
 * when Seerr does not answer, or when nothing is left; a failure here never hides the library's own results. */
async function seerrSearchRow(query: string): Promise<Row | null> {
  const key = query.trim().toLowerCase();
  const kept = seerrSearches.get(key);
  if (kept && Date.now() - kept.at < SEERR_SEARCH_TTL_MS) return kept.row;
  const result = await seerrApi.search(query);
  if (!result.ok) return null;
  const items = notInLibrary(result.data).map((card) => {
    const item = seerrItem(card);
    known.set(item.id, item);
    return item;
  });
  const row: Row | null = items.length ? { id: "seerr-found", title: "Not in your library", style: "poster", items } : null;
  seerrSearches.set(key, { at: Date.now(), row });
  return row;
}

/** Forgets the kept searches: after a request, a new account or a disconnect. */
export const forgetSeerrSearches = () => seerrSearches.clear();

export function fixtureTabRows(tab: TabId, query: string): Row[] {
  const poster = (id: string, title: string, items: Item[]): Row[] => (items.length ? [{ id, title, style: "poster", items }] : []);
  const byTitle = (a: Item, b: Item) => a.title.localeCompare(b.title);
  if (tab === "home") return fixtureRows;
  if (tab === "movies") return poster("movies", "Movies", library.filter((i) => i.kind === "movie").sort(byTitle));
  if (tab === "shows") return poster("shows", "TV Shows", library.filter((i) => i.kind === "series").sort(byTitle));
  if (tab === "favourites") return [];
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  const hits = library.filter((i) => words.every((w) => i.title.toLowerCase().includes(w))).sort(byTitle);
  return [...poster("found-movies", "Movies", hits.filter((i) => i.kind === "movie")), ...poster("found-shows", "TV Shows", hits.filter((i) => i.kind === "series"))];
}

export const episodes: Episode[] = [
  { n: 1, title: "Hades", runtime: "1h 2m", date: "11/24/2026", progress: 0.1 },
  { n: 2, title: "Weltengebärerin", runtime: "1h 1m", date: "11/24/2026" },
  { n: 3, title: "Träume jenseits aller Zeit", runtime: "55m", date: "11/24/2026" },
  { n: 4, title: "Goldene Erinnerung", runtime: "52m", date: "11/24/2026" },
  { n: 5, title: "My Lord", runtime: "53m", date: "12/01/2026" },
  { n: 6, title: "Du sollst die Mörder töten", runtime: "49m", date: "12/01/2026" },
];

/** `1:05:09` or `42:10`: a position given in milliseconds. */
export const fmtClock = (ms: number) => {
  const t = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(t / 3600), m = Math.floor((t % 3600) / 60), x = t % 60;
  return h ? `${h}:${String(m).padStart(2, "0")}:${String(x).padStart(2, "0")}` : `${m}:${String(x).padStart(2, "0")}`;
};

export const fmtRuntime = formatRuntime;

export const metaLine = (item: Item) =>
  [item.year, item.genres.slice(0, 2).join(" / "), fmtRuntime(item.runtimeMin)].filter(Boolean).join("  ·  ");

export const cardSubtitle = (item: Item) =>
  [item.year, item.genres.slice(0, 2).join(" / ")].filter(Boolean).join("  ·  ");

/** What the server reports about the running playback session (`GET /api/player`). */
export type PlayerStatus = {
  state: "idle" | "loading" | "playing" | "paused" | "ended" | "error";
  message?: string | null;
  positionMs?: number;
  durationMs?: number;
  width?: number;
  height?: number;
  fps?: number;
  transfer?: string;
  hdr10?: { maxCll: number | null; maxFall: number | null; maxLuminance?: number | null; minLuminance?: number | null } | null;
  /** The display mode the file asks for, such as `2160p24hz`. */
  wantedMode?: string | null;
  framesShown?: number;
  hdmiHdr?: string | null;
  /** The audio track that plays, such as `EAC3 5.1`. */
  audio?: string | null;
  audioTrack?: number | null;
  audioTracks?: { id: number; label: string; language: string | null; name: string | null; default: boolean; playable: boolean;
    /** For a DTS track: what the receiver gets, `dts` (the core), `dts-hd-ma` (Master Audio and DTS:X) or `dts-hd-hra` (High Resolution). */
    profile?: "dts" | "dts-hd-ma" | "dts-hd-hra" | null }[];
  subtitleTrack?: number | null;
  subtitleTracks?: { id: number; codec: string; language: string | null; name: string | null; default: boolean; forced: boolean; hearingImpaired: boolean; playable: boolean }[];
  /** The stream: bits per channel, chroma subsampling and the colour primaries the file flags (`Bt2020`). */
  bitDepth?: number;
  chroma?: string;
  primaries?: string | null;
  /** The subtitle line on screen now. */
  subtitle?: string | null;
  /** The bitmap subtitle (PGS / VobSub) on screen now. */
  subtitleImage?: { id: number; x: number; y: number; width: number; height: number; canvasW: number; canvasH: number } | null;
  dolbyVision?: string | null;
  dolbyVisionConverted?: boolean;
  /** Milliseconds until the sleep timer stops the playback. */
  sleepInMs?: number;
  /** A line the server asks the screen to show large (on-screen tests). */
  note?: string;
};

const call = async (path: string, init?: RequestInit): Promise<PlayerStatus | null> => {
  try {
    const response = await fetch(`${import.meta.env.BASE_URL}${path}`, init);
    return response.ok ? ((await response.json()) as PlayerStatus) : null;
  } catch {
    return null; // no server: the player screen keeps its own clock
  }
};
const post = (path: string, body?: unknown) =>
  call(path, { method: "POST", headers: { "content-type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body) });

export const api = {
  play: (id: string, detailId?: string, fromStart = false) => post("api/play", { id, detailId, fromStart }),
  watched: (id: string, watched: boolean) => post("api/watched", { id, watched }),
  audio: (track: number) => post("api/audio", { track }),
  subtitle: (track: number | null) => post("api/subtitle", { track }),
  sleep: (minutes: number) => post("api/sleep", { minutes }),
  stop: () => post("api/stop"),
  pause: (paused: boolean) => post("api/pause", { paused }),
  seek: (positionMs: number) => post("api/seek", { positionMs }),
  player: () => call("api/player"),
};

/** The state of the scores fetched from OMDb (`/api/ratings`). */
export type RatingsStatus = { configured: boolean; titles: number; fetched: number };

/** The Jellyfin users the box can act as (`/api/users`): `available` with an administrator's account and more than one user. */
export type UserInfo = { id: string; name: string; image: boolean };
export type UsersStatus = { available: boolean; current: string | null; users: UserInfo[] };

export const usersApi = {
  status: () => getJson<UsersStatus>("api/users"),
  switchTo: (id: string) => postJson<UsersStatus>("api/users/switch", { id }),
  avatar: (id: string) => `${import.meta.env.BASE_URL}api/users/${encodeURIComponent(id)}/avatar`,
};

/** The MDBList account of the box (`/api/mdblist`): whether the app is set up, signed in, and a sign-in that waits. */
export type MdblistLogin = { userCode: string; verificationUri: string; verificationUriComplete: string; error?: string };
export type MdblistStatus = { available: boolean; connected: boolean; login: MdblistLogin | null };

export const mdblistApi = {
  status: () => getJson<MdblistStatus>("api/mdblist"),
  login: () => postJson<MdblistStatus>("api/mdblist/login"),
  cancel: () => postJson<MdblistStatus>("api/mdblist/cancel"),
  logout: () => postJson<MdblistStatus>("api/mdblist/logout"),
};

export const ratingsApi = {
  status: () => getJson<RatingsStatus>("api/ratings"),
  setKey: (key: string) => postJson<RatingsStatus>("api/ratings/key", { key }),
  forget: () => postJson<RatingsStatus>("api/ratings/forget"),
};

/** The shutdown dialog (`/api/power`). */
export const powerApi = {
  actions: async () => (await getJson<{ actions: string[] }>("api/power"))?.actions ?? null,
  run: (action: string) => postJson<{ ok: boolean }>("api/power", { action }),
};

/** The user's settings (`/api/settings`) and what the display and the receiver support (`/api/display`). */
export type SettingsData = {
  dolbyVision: boolean; convertDvTo81: boolean; hdr10Plus: boolean;
  passthroughAc3: boolean; passthroughEac3: boolean; passthroughDts: boolean; passthroughDtsHd: boolean; passthroughTruehd: boolean;
  delayAc3Ms: number; delayEac3Ms: number; delayDtsMs: number; delayTruehdMs: number;
  downmixStereo: boolean; nightMode: boolean;
  /** HDMI-CEC: the volume overlay, TV on at start and standby at power off; all off by default. */
  cecVolumeOsd: boolean; cecOneTouchPlay: boolean; cecStandby: boolean;
  /** Dialogs, menus and buttons as liquid glass (a shader); off keeps the simple frosted look. */
  liquidGlass: boolean;
  /** How dark the glass is, 0 to 100 percent. */
  glassDim: number;
  subtitleSize: "small" | "medium" | "large";
  /** An item with this percentage of its runtime or less left counts as watched. */
  watchedThresholdPct: number;
  /** The zone times are shown in (empty: the box's own), the language, and the formats of times and dates. */
  timezone: string;
  language: Language;
  timeFormat: TimeFormat;
  dateFormat: DateFormat;
};

/** What the page needs besides the settings: the zone in effect, the box's own zone and the zones to choose from. */
export type LocaleInfo = { timezone: string; systemTimezone: string; timezones: string[] };
export type AudioCaps = { pcmChannels: number; ac3: boolean; eac3: boolean; dts: boolean; dtsHd: boolean; truehd: boolean };
export type HdmiCaps = {
  productName: string | null;
  manufacturer: string | null;
  sinkType: string | null;
  physicalSize: string | null;
  currentMode: string | null;
  currentHdr: string | null;
  maxTmdsMhz: number | null;
  maxFrlRate: number;
  allm: boolean;
  dvVersion: string | null;
  dv4k60: boolean;
  dvModes: string[];
  modes: string[];
  colorDepths: string[];
  speakers: string[];
};
export type DisplayData = { dolbyVision: boolean; hdr10: boolean; hdr10Plus: boolean; hlg: boolean; audio: AudioCaps; hdmi?: HdmiCaps };
export type AccountData = { signedIn: boolean; url: string | null; user: string | null };

export const defaultSettings: SettingsData = {
  dolbyVision: true, convertDvTo81: false, hdr10Plus: true,
  passthroughAc3: true, passthroughEac3: true, passthroughDts: true, passthroughDtsHd: true, passthroughTruehd: true,
  delayAc3Ms: 0, delayEac3Ms: 0, delayDtsMs: 0, delayTruehdMs: 0,
  downmixStereo: false, nightMode: false, cecVolumeOsd: false, cecOneTouchPlay: false, cecStandby: false, liquidGlass: true, glassDim: 0, subtitleSize: "medium", watchedThresholdPct: 10, timezone: "", language: "en", timeFormat: "12h", dateFormat: "mdy",
};
/** Without a server the page shows a display and a receiver that support the common modes. */
export const defaultDisplay: DisplayData = {
  dolbyVision: true, hdr10: true, hdr10Plus: false, hlg: true,
  audio: { pcmChannels: 8, ac3: true, eac3: true, dts: true, dtsHd: true, truehd: true },
};

const url = (path: string) => `${import.meta.env.BASE_URL}${path}`;

const getJson = async <T,>(path: string): Promise<T | null> => {
  try {
    const response = await fetch(url(path));
    return response.ok ? ((await response.json()) as T) : null;
  } catch {
    return null;
  }
};

export type Outcome<T> = { ok: true; data: T } | { ok: false; error: string };

/** GETs JSON; a refusal carries the server's reason, as `postJson` does. */
const getOutcome = async <T,>(path: string): Promise<Outcome<T>> => {
  try {
    const response = await fetch(url(path));
    const json = await response.json().catch(() => ({}));
    return response.ok ? { ok: true, data: json as T } : { ok: false, error: json.error ?? `error ${response.status}` };
  } catch {
    return { ok: false, error: "the server does not answer" };
  }
};

/** POSTs JSON; a refusal carries the server's reason (which never contains a password or a token). */
const postJson = async <T,>(path: string, body?: unknown): Promise<Outcome<T>> => {
  try {
    const response = await fetch(url(path), {
      method: "POST", headers: { "content-type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body),
    });
    const json = await response.json().catch(() => ({}));
    return response.ok ? { ok: true, data: json as T } : { ok: false, error: json.error ?? `error ${response.status}` };
  } catch {
    return { ok: false, error: "the server does not answer" };
  }
};

export const settingsApi = {
  get: () => getJson<SettingsData>("api/settings"),
  display: () => getJson<DisplayData>("api/display"),
  locale: () => getJson<LocaleInfo>("api/locale"),
  set: async (patch: Partial<SettingsData>): Promise<SettingsData | null> => {
    const result = await postJson<SettingsData>("api/settings", patch);
    return result.ok ? result.data : null;
  },
};

export const accountApi = {
  status: () => getJson<AccountData>("api/jellyfin"),
  login: (address: string, username: string, password: string) => postJson<AccountData>("api/jellyfin/login", { url: address, username, password }),
  token: (address: string, token: string, username: string) => postJson<AccountData>("api/jellyfin/token", { url: address, token, username }),
  logout: () => postJson<AccountData>("api/jellyfin/logout"),
};

/** Seerr through the server (`/api/seerr/...`); the API key stays on the box. A refusal carries the server's reason. */
export const seerrApi = {
  status: () => getJson<SeerrStatus>("api/seerr"),
  setKey: (address: string, key: string, userId?: number) => postJson<SeerrStatus>("api/seerr/key", { url: address, key, userId }),
  forget: () => postJson<SeerrStatus>("api/seerr/forget"),
  discover: (list: SeerrList, page = 1) => getOutcome<SeerrPage>(`api/seerr/discover?list=${list}&page=${page}`),
  search: (query: string, page = 1) => getOutcome<SeerrPage>(`api/seerr/search?q=${encodeURIComponent(query)}&page=${page}`),
  title: (kind: "movie" | "show", tmdbId: number) => getOutcome<SeerrDetail>(`api/seerr/title/${kind}/${tmdbId}`),
  requests: (filter = "all", skip = 0) => getOutcome<SeerrRequests>(`api/seerr/requests?filter=${filter}&skip=${skip}`),
  request: (body: { kind: "movie" | "show"; tmdbId: number; seasons?: number[]; is4k?: boolean; profileId?: number }) => postJson<SeerrRequestInfo>("api/seerr/request", body),
  cancel: (id: number) => postJson<{ ok: boolean }>(`api/seerr/request/${id}/cancel`),
  retry: (id: number) => postJson<SeerrRequestInfo>(`api/seerr/request/${id}/retry`),
  targets: (kind: "movie" | "show") => getOutcome<SeerrTargets>(`api/seerr/targets?kind=${kind}`),
  test: () => postJson<SeerrStatus>("api/seerr/test"),
  image: (size: string, path: string) => `${import.meta.env.BASE_URL}api/seerr/img/${size}/${path.replace(/^\/+/, "")}`,
};
