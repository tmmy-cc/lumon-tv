import raw from "../fixtures/library.json";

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
  unwatched?: number;
  subtitle?: string;
};

export type Row = {
  id: string;
  title: string;
  style: "landscape" | "poster";
  items: Item[];
};

export type Episode = { n: number; title: string; runtime: string; date: string; progress?: number };

export const library = raw as Item[];

export const art = (id: string, file: "poster.jpg" | "card.jpg" | "backdrop.jpg" | "logo.png") =>
  `${import.meta.env.BASE_URL}art/${id}/${file}`;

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
      withProgress("Mortal Engines", 0.06),
      withProgress("Top Gun", 0.62),
      withProgress("Wildwood", 0.04),
      withProgress("Der Astronaut", 0.58),
      withProgress("Hoppers", 0.71),
    ],
  },
  {
    id: "movies",
    title: "Recently Added Movies",
    style: "landscape",
    items: ["Dune", "Der Astronaut", "Wildwood", "Hoppers", "Top Gun", "Mortal Engines"].map(byTitle),
  },
  {
    id: "shows",
    title: "TV Shows",
    style: "poster",
    items: [
      withUnwatched("Blade Runner 2099", 8),
      withUnwatched("Severance", 4),
      withUnwatched("Andor", 12),
      withUnwatched("The Expanse", 6),
      withUnwatched("Fallout", 3),
      withUnwatched("Stranger Things", 9),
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
    if (body.rows.length) rows = body.rows;
  } catch {
    /* standalone: keep the fixture */
  }
}

export const tabs = ["Home", "Movies", "TV shows", "Favourites", "Add-ons", "Search", "Settings"];

export const episodes: Episode[] = [
  { n: 1, title: "Hades", runtime: "1h 2m", date: "11/24/2026", progress: 0.1 },
  { n: 2, title: "Weltengebärerin", runtime: "1h 1m", date: "11/24/2026" },
  { n: 3, title: "Träume jenseits aller Zeit", runtime: "55m", date: "11/24/2026" },
  { n: 4, title: "Goldene Erinnerung", runtime: "52m", date: "11/24/2026" },
  { n: 5, title: "My Lord", runtime: "53m", date: "12/01/2026" },
  { n: 6, title: "Du sollst die Mörder töten", runtime: "49m", date: "12/01/2026" },
];

export const audioTracks = [
  { lang: "German", detail: "Dolby Digital+ 5.1", current: true },
  { lang: "English", detail: "Dolby Digital+ Atmos 5.1", current: false },
];

export const subtitleTracks = [
  { lang: "German", detail: "Forced", current: false },
  { lang: "English", detail: "SDH", current: false },
];

export const fmtRuntime = (min: number | null) =>
  min == null ? "" : min >= 60 ? `${Math.floor(min / 60)}h ${min % 60}m` : `${min}m`;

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
  hdr10?: { maxCll: number | null; maxFall: number | null } | null;
  framesShown?: number;
  hdmiHdr?: string | null;
  /** The audio track that plays, such as `EAC3 5.1`. */
  audio?: string | null;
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
  play: (id: string) => post("api/play", { id }),
  stop: () => post("api/stop"),
  pause: (paused: boolean) => post("api/pause", { paused }),
  seek: (positionMs: number) => post("api/seek", { positionMs }),
  player: () => call("api/player"),
};

/** The user's settings (`/api/settings`) and what the display and the receiver support (`/api/display`). */
export type SettingsData = {
  dolbyVision: boolean; convertDvTo81: boolean; hdr10Plus: boolean;
  passthroughAc3: boolean; passthroughEac3: boolean; passthroughDts: boolean; passthroughDtsHd: boolean; passthroughTruehd: boolean;
  delayAc3Ms: number; delayEac3Ms: number; delayDtsMs: number; delayTruehdMs: number;
  downmixStereo: boolean; nightMode: boolean;
};
export type AudioCaps = { pcmChannels: number; ac3: boolean; eac3: boolean; dts: boolean; dtsHd: boolean; truehd: boolean };
export type DisplayData = { dolbyVision: boolean; hdr10: boolean; hdr10Plus: boolean; hlg: boolean; audio: AudioCaps };
export type AccountData = { signedIn: boolean; url: string | null; user: string | null };

export const defaultSettings: SettingsData = {
  dolbyVision: true, convertDvTo81: false, hdr10Plus: true,
  passthroughAc3: true, passthroughEac3: true, passthroughDts: true, passthroughDtsHd: true, passthroughTruehd: true,
  delayAc3Ms: 0, delayEac3Ms: 0, delayDtsMs: -300, delayTruehdMs: 0,
  downmixStereo: false, nightMode: false,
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
  set: async (patch: Partial<SettingsData>): Promise<SettingsData | null> => {
    const result = await postJson<SettingsData>("api/settings", patch);
    return result.ok ? result.data : null;
  },
};

export const accountApi = {
  status: () => getJson<AccountData>("api/jellyfin"),
  login: (address: string, username: string, password: string) => postJson<AccountData>("api/jellyfin/login", { url: address, username, password }),
  token: (address: string, token: string) => postJson<AccountData>("api/jellyfin/token", { url: address, token }),
  logout: () => postJson<AccountData>("api/jellyfin/logout"),
};
