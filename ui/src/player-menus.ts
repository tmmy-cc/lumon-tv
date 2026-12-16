/** The menus of the player: what each lists and what choosing a row does, without the screen. */

import type { Item, PlayerStatus } from "./data";
import { colourSpace, hdrFormat } from "./formats.ts";

export type MenuKind = "audio" | "subs" | "chapters" | "info" | "sleep" | "settings";

/** The delay settings of the audio formats, by the codec prefix of the audio label (`EAC3 5.1`). */
export const delayKeys = { AC3: "delayAc3Ms", EAC3: "delayEac3Ms", DTS: "delayDtsMs", TRUEHD: "delayTruehdMs" } as const;
export type DelayKey = (typeof delayKeys)[keyof typeof delayKeys];
export const subtitleSizes = ["small", "medium", "large"] as const;
export type SubtitleSize = (typeof subtitleSizes)[number];

/** What a chosen row asks the server (or the screen) to do. */
export type PlayerCmd =
  | { type: "audio"; id: number }
  | { type: "subtitle"; id: number | null }
  | { type: "seek"; ms: number }
  | { type: "sleep"; minutes: number }
  | { type: "delay"; key: DelayKey; ms: number }
  | { type: "subSize"; size: SubtitleSize };

export type MenuRow = {
  id: string;
  label: string;
  detail: string;
  /** The row is what is chosen now (audio, subtitles, sleep timer). */
  check?: boolean;
  /** A row that is shown but cannot be chosen (a track the box cannot play). */
  enabled: boolean;
  /** What Enter does; none for a row that only informs. */
  cmd?: PlayerCmd;
  /** Left and right change the value of the row (settings). */
  adjust?: (direction: -1 | 1) => PlayerCmd;
};

export type MenuContext = {
  live: PlayerStatus | null;
  item: Item | undefined;
  /** The settings the menu shows; null until the server answered. */
  delays: Partial<Record<DelayKey, number>>;
  subtitleSize: SubtitleSize;
};

export const menuTitle = (kind: MenuKind): string => t(menuTitleEn(kind));
const menuTitleEn = (kind: MenuKind): string =>
  ({ audio: "Audio", subs: "Subtitles", chapters: "Chapters", info: "Information", sleep: "Sleep timer", settings: "Player settings" })[kind];

import { t } from "./locale.ts";

const languageName = (code: string | null | undefined) => {
  const names: Record<string, string> = { und: "Unknown", eng: "English", ger: "German", deu: "German", fre: "French", fra: "French", spa: "Spanish", ita: "Italian", jpn: "Japanese", kor: "Korean", chi: "Chinese", zho: "Chinese", por: "Portuguese", rus: "Russian", dut: "Dutch", nld: "Dutch", swe: "Swedish", dan: "Danish", nor: "Norwegian", fin: "Finnish", pol: "Polish", tur: "Turkish" };
  return code ? (names[code.toLowerCase()] ? t(names[code.toLowerCase()]) : code.toUpperCase()) : t("Unknown");
};

const clock = (ms: number) => {
  const t = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(t / 3600), m = Math.floor((t % 3600) / 60), s = t % 60;
  return h ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}` : `${m}:${String(s).padStart(2, "0")}`;
};

export const sleepChoices = [0, 15, 30, 45, 60, 90] as const;

/** The key of the delay setting of the format that plays, from the label of the track (`TRUEHD 7.1`). */
export const delayKeyOf = (audioLabel: string | null | undefined): DelayKey | null => {
  const codec = (audioLabel ?? "").split(" ")[0].toUpperCase();
  return (delayKeys as Record<string, DelayKey>)[codec] ?? null;
};

/** The rows of a menu in the language of the screens. */
export function menuRows(kind: MenuKind, c: MenuContext): MenuRow[] {
  return menuRowsEn(kind, c).map((r) => ({ ...r, label: t(r.label), detail: t(r.detail) }));
}

function menuRowsEn(kind: MenuKind, c: MenuContext): MenuRow[] {
  const live = c.live;
  if (kind === "audio") {
    if (live?.audioTracks?.length) {
      return live.audioTracks.map((track) => ({
        id: String(track.id),
        label: [languageName(track.language), track.name && track.name !== languageName(track.language) ? track.name : ""].filter(Boolean).join(" · "),
        detail: track.playable ? track.label : `${track.label} · ${t("not supported")}`,
        check: track.id === live.audioTrack,
        enabled: track.playable,
        cmd: track.playable ? { type: "audio", id: track.id } : undefined,
      }));
    }
    // no session: what the file is said to hold (it cannot be switched)
    return (c.item?.media?.audio ?? []).map((a, i) => ({ id: String(i), label: a.language, detail: [a.format, a.atmos ? "Atmos" : a.dtsx ? "DTS:X" : "", a.channels === 6 ? "5.1" : a.channels === 8 ? "7.1" : a.channels === 2 ? "2.0" : ""].filter(Boolean).join(" "), check: a.default, enabled: false }));
  }
  if (kind === "subs") {
    const off: MenuRow = { id: "off", label: "Off", detail: "", check: !live?.subtitleTrack && live?.subtitleTrack !== 0, enabled: true, cmd: { type: "subtitle", id: null } };
    if (live?.subtitleTracks) {
      const rows = live.subtitleTracks.map((t) => ({
        id: String(t.id),
        label: [languageName(t.language), t.name && t.name !== languageName(t.language) ? t.name : ""].filter(Boolean).join(" · "),
        detail: t.playable ? [t.forced && "Forced", t.hearingImpaired && "SDH", t.default && "Default"].filter(Boolean).join(" · ") : "Picture subtitles are not supported yet",
        check: t.id === live.subtitleTrack,
        enabled: t.playable,
        cmd: t.playable ? ({ type: "subtitle", id: t.id } as PlayerCmd) : undefined,
      }));
      return [off, ...rows];
    }
    return [off, ...(c.item?.media?.subtitles ?? []).map((t, i) => ({ id: String(i), label: t.language, detail: [t.forced && "Forced", t.sdh && "SDH"].filter(Boolean).join(" · "), enabled: false }))];
  }
  if (kind === "chapters") {
    const position = live?.positionMs ?? 0;
    const chapters = c.item?.chapters ?? [];
    const current = chapters.reduce((best, ch, i) => (ch.startMs <= position ? i : best), 0);
    return chapters.map((ch, i) => ({ id: String(i), label: ch.name, detail: clock(ch.startMs), check: i === current, enabled: true, cmd: { type: "seek", ms: ch.startMs } as PlayerCmd }));
  }
  if (kind === "sleep") {
    const left = live?.sleepInMs;
    return sleepChoices.map((m) => ({
      id: String(m),
      label: m === 0 ? "Off" : t("{n} minutes", { n: m }),
      detail: m === 0 ? (left ? t("Stops in {n} min", { n: Math.ceil(left / 60000) }) : "") : "",
      check: m === 0 ? !left : left !== undefined && Math.abs(Math.ceil(left / 60000) - m) <= 1,
      enabled: true,
      cmd: { type: "sleep", minutes: m } as PlayerCmd,
    }));
  }
  if (kind === "info") {
    const v = c.item?.media?.video;
    const info = (label: string, detail: string): MenuRow => ({ id: label, label, detail, enabled: true });
    const rows: MenuRow[] = [];
    if (live?.width) {
      rows.push(info("Resolution", [`${live.width}×${live.height}`, live.fps ? `${live.fps.toFixed(3).replace(/\.?0+$/, "")} fps` : "", v?.codec].filter(Boolean).join(" · ")));
      rows.push(info("Colour space", colourSpace(live)));
      const hdr = hdrFormat(live, c.item);
      rows.push(info("HDR format", [hdr.format, t(hdr.detail)].filter(Boolean).join(" · ")));
    }
    rows.push(info("Audio", live?.audio ?? t("none")));
    const sub = live?.subtitleTracks?.find((t) => t.id === live.subtitleTrack);
    rows.push(info("Subtitles", sub ? `${languageName(sub.language)}${sub.name ? ` · ${sub.name}` : ""}` : "Off"));
    const h = live?.hdr10;
    if (h && (h.maxLuminance || h.maxCll)) {
      const nits = (v: number | null | undefined) => (v == null ? "" : `${Math.round(v)} nits`);
      const black = `${(h.minLuminance ?? 0).toFixed(4).replace(/0+$/, "").replace(/\.$/, "")} nits`;
      if (h.maxLuminance) rows.push(info("Mastering display", t("{peak} peak · {black} black", { peak: nits(h.maxLuminance), black })));
      if (h.maxCll || h.maxFall) rows.push(info("Light levels", [h.maxCll ? `MaxCLL ${nits(h.maxCll)}` : "", h.maxFall ? `MaxFALL ${nits(h.maxFall)}` : ""].filter(Boolean).join(" · ")));
    }
    if (live?.wantedMode) rows.push(info("Display mode", live.wantedMode));
    if (live?.hdmiHdr) rows.push(info("HDMI signal", live.hdmiHdr));
    if (live?.audioTracks?.length) rows.push(info("Audio tracks", String(live.audioTracks.length)));
    if (live?.subtitleTracks) rows.push(info("Subtitle tracks", String(live.subtitleTracks.length)));
    if (live?.durationMs) rows.push(info("Length", `${clock(live.positionMs ?? 0)} ${t("of")} ${clock(live.durationMs)}`));
    return rows;
  }
  // settings
  const key = delayKeyOf(live?.audio);
  const delay = key ? (c.delays[key] ?? 0) : 0;
  const audioRow: MenuRow = {
    id: "delay",
    label: "Audio delay",
    detail: key ? `${delay > 0 ? "+" : ""}${delay} ms ${t("for")} ${live?.audio?.split(" ")[0]} · ${t("left and right change it")}` : "The audio format has no delay setting",
    enabled: key !== null,
    adjust: key ? (d) => ({ type: "delay", key, ms: Math.max(-1000, Math.min(1000, delay + d * 50)) }) : undefined,
  };
  const sizeRow: MenuRow = {
    id: "size",
    label: "Subtitle size",
    detail: `${t(c.subtitleSize[0].toUpperCase() + c.subtitleSize.slice(1))} · ${t("left and right change it")}`,
    enabled: true,
    adjust: (d) => ({ type: "subSize", size: subtitleSizes[Math.max(0, Math.min(subtitleSizes.length - 1, subtitleSizes.indexOf(c.subtitleSize) + d))] }),
  };
  return [audioRow, sizeRow];
}

/** The row the focus starts on: the one that is chosen, else the first that can be chosen. */
export function startIndex(rows: MenuRow[]): number {
  const checked = rows.findIndex((r) => r.check);
  if (checked >= 0) return checked;
  const first = rows.findIndex((r) => r.enabled);
  return first >= 0 ? first : 0;
}

export type MenuStep = { idx: number; close: boolean; cmd: PlayerCmd | null };

/** The information window is text, not a list of choices: this many lines show at once and a key press scrolls this many. */
export const INFO_LINES = 6;
export const INFO_SCROLL = 2;

/** The first line that shows, at most the one that puts the last line at the bottom. */
export const infoScrollMax = (lines: number) => Math.max(0, lines - INFO_LINES);

/** One key in the information window: up and down scroll, anything that leaves closes it. */
export function infoStep(lines: number, top: number, key: string): MenuStep {
  const max = infoScrollMax(lines);
  if (key === "Escape" || key === "Backspace" || key === "Enter") return { idx: top, close: true, cmd: null };
  if (key === "ArrowUp") return { idx: Math.max(0, Math.min(max, top - INFO_SCROLL)), close: false, cmd: null };
  if (key === "ArrowDown") return { idx: Math.min(max, top + INFO_SCROLL), close: false, cmd: null };
  return { idx: top, close: false, cmd: null };
}

/** One key in an open menu: up and down move, Enter chooses (a menu with a choice closes), left and right adjust. */
export function menuStep(kind: MenuKind, rows: MenuRow[], idx: number, key: string): MenuStep {
  if (kind === "info") return infoStep(rows.length, idx, key);
  const last = Math.max(0, rows.length - 1);
  const row = rows[idx];
  if (key === "Escape" || key === "Backspace") return { idx, close: true, cmd: null };
  if (key === "ArrowUp") return { idx: Math.max(0, idx - 1), close: false, cmd: null };
  if (key === "ArrowDown") return { idx: Math.min(last, idx + 1), close: false, cmd: null };
  if ((key === "ArrowLeft" || key === "ArrowRight") && row?.adjust) return { idx, close: false, cmd: row.adjust(key === "ArrowRight" ? 1 : -1) };
  if (key === "Enter") {
    if (!row) return { idx, close: true, cmd: null };
    if (row.adjust) return { idx, close: false, cmd: null };
    if (!row.enabled) return { idx, close: false, cmd: null };
    return { idx, close: true, cmd: row.cmd ?? null };
  }
  return { idx, close: false, cmd: null };
}
