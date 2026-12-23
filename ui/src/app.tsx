import { memo, useEffect, useLayoutEffect, useReducer, useRef, useState } from "react";
import { markFrames } from "./fps";
import { Keyboard, keyboardKey, newKeyboard, type KbState } from "./keyboard";
import {
  accountApi, api, art, cardSubtitle, defaultDisplay, defaultSettings, episodes as fixtureEpisodes, fmtClock, fmtRuntime, itemById, loadDetail, metaLine, powerApi,
  loadTabRows, mdblistApi, ratingsApi, usersApi, rows as homeRows, settingsApi, tabIds, tabs, seerrApi, forgetSeerrSearches,
  type AccountData, type MdblistStatus, type UsersStatus, type Detail, type DisplayData, type LocaleInfo, type Item, type Person, type PlayerStatus, type RatingsStatus, type Row, type SettingsData,
} from "./data";
import { detailMarks } from "./marks";
import { cssGlassOn, setCssGlassDim } from "./css-glass";
import { GlassCanvas, glassCapable, glassSupported, LiquidGlass, preloadGlassArt, setGlassDim, setGlassEnabled, useSnapshotGate } from "./glass-panel";
import { dateFormatNames, dateFormats, formatDate, formatTime, languageNames, languages, setLocale, t, type DateFormat, type Language, type TimeFormat } from "./locale";
import { hasItemMenu, itemMenuRows, itemMenuStep, withWatched, type MenuItem } from "./item-menu";
import { INFO_LINES, menuRows, menuStep, menuTitle, startIndex, type DelayKey, type MenuContext, type MenuKind, type PlayerCmd, type SubtitleSize } from "./player-menus";
import { activePlayerPrompt, type PlayerPrompt } from "./player-prompts";
import { episodeCode, resumeIndex } from "./episodes";
import { choicesFor, powerChoices, powerStep } from "./power-logic";
import { Auro3dLogo, DolbyAtmosLogo, DolbyDigitalLogo, DolbyDigitalPlusLogo, DolbyTrueHdLogo, DolbyVisionLogo, DtsCoreLogo, DtsHdHighResolutionLogo, DtsHdMasterAudioLogo, DtsXLogo, HdrLogo, ImdbMark, MetacriticMark, TomatoMark } from "./logos";
import { playerMarks, type Mark } from "./formats.ts";
import {
  cardActions, cardBadge, dlgRows, isSeerrId, seerrId, dlgStep, failureText, newDlg, requestBody, requestFor, seasonChips, seerr4kLine, seerrActions, seerrStatus, stateLabel, targetServer,
  type SeerrActionId, type SeerrDetail, type SeerrDlg, type SeerrStatus, type SeerrTargets,
} from "./seerr";

/* ---------------------------------------------------------------- state */

type Route = "home" | "detail" | "player";
/** A dialog over the home screen. */
type Dialog = null | "settings" | "power" | "item" | "users" | "seerr";
type SettingsPage = "menu" | "video" | "audio" | "display" | "playback" | "cec" | "region" | "timezone" | "ratings" | "mdblist" | "jellyfin" | "seerr" | "about";
type FormField = "url" | "user" | "password" | "token" | "omdbKey" | "search" | "seerrUrl" | "seerrKey";
type Act = "login" | "token" | "logout" | "saveKey" | "forgetKey" | "mdblistLogin" | "mdblistCancel" | "mdblistLogout" | "seerrSave" | "seerrTest" | "seerrForget";
type Menu = null | MenuKind;

export type State = {
  route: Route;
  dialog: Dialog;
  /** Power dialog: the focused row, the actions the server offers (null until it answered) and the one that was chosen. */
  powerRow: number;
  powerActions: string[] | null;
  powerChosen: string;
  /** Context menu: the movie or episode it is for, the screen's title and what plays when it starts, and the focused row. */
  itemMenu: { item: MenuItem; detailId: string; playId: string; row: number } | null;
  /** A watched flag the server has not been told yet, and a start from the beginning that the next play asks for. */
  watchReq: { id: string; watched: boolean } | null;
  fromStart: boolean;
  /** The title on the detail screen with its tracks and episodes, once the server has sent them. */
  detail: Detail | null;
  /** What plays: the title itself or one of its episodes. */
  playId: string;
  ratings: RatingsStatus | null;
  /** The Jellyfin users the box can act as, the focused one of the user switch, a switch the server has not been told
   * yet (the id), and why the last one failed. */
  users: UsersStatus | null;
  userIdx: number;
  userSwitch: string | null;
  usersError: string;
  /** The MDBList account and a sign-in that waits, once the server has answered. */
  mdblist: MdblistStatus | null;
  /** The Seerr account (null until the settings asked), the dialog that requests, cancels or retries, the servers it may
   * choose from, and an action of the details page that waits for the title's page to be read. */
  seerr: SeerrStatus | null;
  seerrDlg: SeerrDlg | null;
  seerrTargets: SeerrTargets | null;
  seerrAction: SeerrActionId | null;
  zone: "tabs" | "rows";
  /** The rows the home screen shows: those of the active tab. */
  rows: Row[];
  /** The tab whose rows are shown, the last search and a tab whose rows the server has not sent yet. */
  activeTab: number;
  search: string;
  tabLoad: { tab: (typeof tabIds)[number]; q: string } | null;
  /** What the home screen says when a tab has no rows. */
  tabNote: string;
  tab: number;
  row: number;
  cols: number[];
  detailId: string;
  detailZone: "button" | "seasons" | "episodes" | "cast";
  /** The focused person of the cast row. */
  castIdx: number;
  /** The button of the details page that has the focus: 0 plays (resumes), 1 plays from the beginning. */
  detailBtn: number;
  /** Selected season filter on a multi-season series detail page (`null` = auto `"all"`). */
  season: "all" | number | null;
  /** Focused tab index inside the season selector bar (`0` = `"All seasons"`). */
  seasonTab: number;
  ep: number;
  osd: boolean;
  pzone: "transport" | "scrub" | "prompt";
  pidx: number;
  menu: Menu;
  menuIdx: number;
  /** A choice in a player menu that the server has not been told yet. */
  playerCmd: PlayerCmd | null;
  /** The item that plays (an episode, not its series): its chapters and tracks. */
  playItem: Item | null;
  /** The following episode of the series, when playing a TV show episode. */
  nextEpisode: Item | null;
  /** Prompts ("recap" / "intro" / "next") the user dismissed during the current episode. */
  dismissedPrompt: { recap?: boolean; intro?: boolean; next?: boolean };
  playing: boolean;
  pos: number;
  /** The server's playback status while a session runs; null without a server. */
  live: PlayerStatus | null;
  /** A position (fraction of the duration) the user jumped to and the server has not been told yet. */
  seek: number | null;
  /** Settings screen: the focused row, the values and what the display supports (null until the server answered). */
  setRow: number;
  settingsPage: SettingsPage;
  /** What is typed on the Jellyfin page; the password and the token are cleared once they are sent. */
  form: Record<FormField, string>;
  kb: KbState | null;
  account: AccountData | null;
  /** The result of the last sign-in or sign-out. */
  notice: string;
  /** A sign-in or sign-out the server has not been told yet. */
  act: Act | null;
  settings: SettingsData | null;
  display: DisplayData | null;
  /** The About page: the version of the server and the size of the library, once it has answered. */
  about: { version: string; items: number } | null;
  /** The zone in effect, the box's own zone and the zones to choose from, once the server has sent them. */
  locale: LocaleInfo | null;
  /** A changed setting the server has not been told yet. */
  save: Partial<SettingsData> | null;
};

export const transport = ["stop", "chapters", "back10", "play", "fwd30", "subtitles", "audio", "settings", "moon", "info"] as const;
/** The play/pause button: it has the focus whenever the controls of the player appear. */
const PLAY = transport.indexOf("play");
/** How long the box waits without a key and without playback before it asks who is watching. */
export const USER_IDLE_MS = Number(new URLSearchParams(location.search).get("useridle")) || 30 * 60 * 1000;
/** How long the controls of the player stay without a key. */
export const OSD_IDLE_MS = 10000;

/** A start from the bundled rows: a reference render (`still`), a state given in the address, or the demo. */
const fixtureStart = () => {
  const q = new URLSearchParams(location.search);
  return Boolean(q.get("still") || q.get("state") || q.get("stateFrom") || q.get("demo"));
};

export const initialState = (): State => ({
  route: "home", dialog: null, powerRow: 0, powerActions: null, powerChosen: "", itemMenu: null, watchReq: null, fromStart: false, detail: null, playId: "", ratings: null,
  // the screen waits for the server's rows on the tabs, so that the settings and the power button can be reached meanwhile;
  // the bundled rows are for the reference renders and the demo only
  ...(fixtureStart() ? { zone: "rows" as const, rows: homeRows, tabLoad: null, cols: homeRows.map(() => 0) } : { zone: "tabs" as const, rows: [], tabLoad: { tab: "home" as const, q: "" }, cols: [] }),
  activeTab: 0, search: "", tabNote: "", tab: 0, row: 0,
  detailId: "", detailZone: "button", castIdx: 0, detailBtn: 0, season: null, seasonTab: 0, ep: 0,
  osd: true, pzone: "transport", pidx: 3, menu: null, menuIdx: 0, playerCmd: null, playItem: null, nextEpisode: null, dismissedPrompt: {}, playing: true, pos: 0.0006, live: null, seek: null,
  setRow: 0, settingsPage: "menu", form: { url: "", user: "", password: "", token: "", omdbKey: "", search: "", seerrUrl: "", seerrKey: "" }, kb: null, account: null, notice: "", act: null,
  settings: null, display: null, about: null, locale: null, save: null, mdblist: null, users: null, userIdx: 0, userSwitch: null, usersError: "",
  seerr: null, seerrDlg: null, seerrTargets: null, seerrAction: null,
});

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

export type Action = { type: "key"; key: string } | { type: "text"; text: string } | { type: "idle" } | { type: "tick"; dt: number } | { type: "set"; patch: Partial<State> } | { type: "watched"; id: string; watched: boolean } | { type: "rows"; rows: Row[] };

export function reducer(s: State, a: Action): State {
  if (a.type === "set") return syncPromptFocus({ ...s, ...a.patch });
  // no key for a while: the controls of the player go, unless a window of the player is open
  if (a.type === "idle") return s.route === "player" && s.osd && !s.menu ? { ...s, osd: false, pzone: "transport", pidx: PLAY } : s;
  if (a.type === "watched") return markWatched(s, a.id, a.watched);
  if (a.type === "rows") return refreshRows(s, a.rows);
  // the phone remote sets the whole text of the open entry; Enter then finishes it, as after a physical keyboard
  if (a.type === "text") return s.kb ? { ...s, kb: { ...s.kb, text: a.text, physical: true } } : s;
  // with a live session the position comes from the server
  if (a.type === "tick") return s.route === "player" && s.playing && !s.live ? syncPromptFocus({ ...s, pos: Math.min(1, s.pos + a.dt / 3600) }) : s;
  const k = a.key;
  if (s.kb) return keyboardStep(s, k);
  if (s.dialog === "seerr") return seerrDialogKey(s, k);
  if (s.dialog === "users") return usersKey(s, k);
  if (s.dialog === "power") return powerKey(s, k);
  if (s.dialog === "item") return itemMenuKey(s, k);
  if (s.dialog === "settings") return settingsKey(s, k);
  if (s.route === "home") return homeKey(s, k);
  if (s.route === "detail") return detailKey(s, k);
  return playerKey(s, k);
}

/** The buttons after the tabs, at the right of the header: the user switch (only where it can switch) and the power button. */
export const userTab = tabs.length;
export const powerTab = tabs.length + 1;
const canSwitchUser = (s: State) => Boolean(s.users?.available);

/** Opens the user switch with the focus on the user the box acts as. */
export function openUsers(s: State): State {
  const current = s.users?.users.findIndex((u) => u.id === s.users?.current) ?? -1;
  return { ...s, dialog: "users", userIdx: Math.max(0, current), usersError: "" };
}

/** The user switch: left and right choose, Select takes the user (the same one closes it and everything goes on), Back closes. */
function usersKey(s: State, k: string): State {
  const users = s.users?.users ?? [];
  if (s.userSwitch) return s;
  if (k === "Escape" || k === "Backspace") return { ...s, dialog: null };
  if (k === "ArrowLeft") return { ...s, userIdx: clamp(s.userIdx - 1, 0, users.length - 1) };
  if (k === "ArrowRight") return { ...s, userIdx: clamp(s.userIdx + 1, 0, users.length - 1) };
  if (k === "Enter") {
    const chosen = users[s.userIdx];
    if (!chosen || chosen.id === s.users?.current) return { ...s, dialog: null };
    return { ...s, userSwitch: chosen.id, usersError: "" };
  }
  return s;
}

export const powerRows = (s: State) => choicesFor(s.powerActions);

function powerKey(s: State, k: string): State {
  const step = powerStep(s.powerRow, s.powerChosen, s.powerActions, k);
  return step.close ? { ...s, dialog: null } : { ...s, powerRow: step.row, powerChosen: step.chosen };
}

/** The watched flag of an item changed on the server: the rows and the details show it at once. */
function markWatched(s: State, id: string, watched: boolean): State {
  const patch = (item: Item): Item => (item.id === id ? withWatched(item, watched) : item);
  return {
    ...s,
    rows: s.rows.map((r) => ({ ...r, items: r.items.map(patch) })),
    detail: s.detail ? { item: patch(s.detail.item), episodes: s.detail.episodes.map(patch) } : s.detail,
  };
}

/** Newer rows for the tab that is shown: the focus stays where it is, as far as the rows still reach. */
export function refreshRows(s: State, rows: Row[]): State {
  if (!rows.length) return s;
  const cols = rows.map((r, i) => clamp(s.cols[i] ?? 0, 0, Math.max(0, r.items.length - 1)));
  return { ...s, rows, cols, row: clamp(s.row, 0, rows.length - 1), tabNote: "" };
}

/** Opens the context menu for an item, when it has one. */
function openItemMenu(s: State, item: Item | undefined, detailId: string, playId: string, seerrActionIds?: SeerrActionId[]): State {
  if (!item) return s;
  const menuItem = item.seerr ? { ...item, seerrActions: seerrActionIds ?? cardActions(item.seerr) } : item;
  if (!hasItemMenu(menuItem)) return s;
  return { ...s, dialog: "item", itemMenu: { item: menuItem, detailId, playId, row: 0 } };
}

function itemMenuKey(s: State, k: string): State {
  const menu = s.itemMenu;
  if (!menu) return { ...s, dialog: null };
  const rows = itemMenuRows(menu.item);
  const step = itemMenuStep(rows, menu.row, k);
  const closed: State = { ...s, dialog: null, itemMenu: null };
  if (!step.close) return { ...s, itemMenu: { ...menu, row: step.row } };
  if (step.choice?.startsWith("seerr:")) return { ...closed, route: "detail", detailId: menu.detailId, ...(s.route === "detail" ? {} : { detailZone: "button" as const, castIdx: 0, detailBtn: 0, detail: null }), seerrAction: step.choice.slice(6) as SeerrActionId };
  if (step.choice === "fromStart") return { ...startPlayer(closed, menu.playId), detailId: menu.detailId, fromStart: true };
  if (step.choice === "watched" || step.choice === "unwatched") return { ...closed, watchReq: { id: menu.item.id, watched: step.choice === "watched" } };
  return closed;
}

/** A key in the text entry (the settings pages and the search): Done stores the text in its field. */
function keyboardStep(s: State, k: string): State {
  const result = keyboardKey(s.kb!, k);
  if (result === "close") return { ...s, kb: null };
  if (!result.done) return { ...s, kb: result.kb };
  const text = result.kb.text;
  const target = s.kb!.target as FormField;
  if (target === "search") {
    // a search shows its results in the rows of the home screen
    const searchTab = tabs.indexOf("Search");
    return { ...s, kb: null, search: text, form: { ...s.form, search: text }, tab: searchTab, activeTab: searchTab, tabLoad: { tab: "search", q: text }, zone: "tabs" };
  }
  return { ...s, form: { ...s.form, [target]: text }, kb: null };
}

function homeKey(s: State, k: string): State {
  if (s.zone === "tabs") {
    // the user switch is skipped where it cannot switch
    if (k === "ArrowLeft") { const tab = s.tab - 1 === userTab && !canSwitchUser(s) ? s.tab - 2 : s.tab - 1; return { ...s, tab: clamp(tab, 0, powerTab) }; }
    if (k === "ArrowRight") { const tab = s.tab + 1 === userTab && !canSwitchUser(s) ? s.tab + 2 : s.tab + 1; return { ...s, tab: clamp(tab, 0, powerTab) }; }
    if (k === "Enter" && s.tab === userTab && canSwitchUser(s)) return openUsers(s);
    if (k === "ArrowDown") return s.rows.length ? { ...s, zone: "rows" } : s;
    if (k === "Enter" && s.tab === powerTab) return { ...s, dialog: "power", powerRow: 0, powerChosen: "" };
    if (k === "Enter" && tabs[s.tab] === "Settings") return { ...s, dialog: "settings", settingsPage: "menu", setRow: 0, notice: "" };
    if (k === "Enter" && tabs[s.tab] === "Search") return { ...s, kb: newKeyboard(t("Search"), "search", s.search, false) };
    if (k === "Enter" && s.tab < tabIds.length) return { ...s, activeTab: s.tab, tabLoad: { tab: tabIds[s.tab], q: "" } };
    return s;
  }
  // rows that are still loading (a new tab, a new user) take no keys
  if (!s.rows[s.row]) return s;
  const len = s.rows[s.row].items.length;
  const cols = s.cols.slice();
  if (k === "ArrowLeft") { cols[s.row] = clamp(cols[s.row] - 1, 0, len - 1); return { ...s, cols }; }
  if (k === "ArrowRight") { cols[s.row] = clamp(cols[s.row] + 1, 0, len - 1); return { ...s, cols }; }
  if (k === "ArrowUp") return s.row === 0 ? { ...s, zone: "tabs" } : { ...s, row: s.row - 1 };
  if (k === "ArrowDown") return { ...s, row: clamp(s.row + 1, 0, s.rows.length - 1) };
  if (k === "c") { const item = s.rows[s.row].items[s.cols[s.row]]; return openItemMenu(s, item, item.seriesId ?? item.id, item.id); }
  // an episode (Continue Watching) opens its show, whose main button resumes that episode
  if (k === "Enter") { const item = s.rows[s.row].items[s.cols[s.row]]; return { ...s, route: "detail", detailId: item.kind === "episode" && item.seriesId ? item.seriesId : item.id, detailZone: "button", castIdx: 0, detailBtn: 0, season: null, seasonTab: 0, ep: 0, detail: null }; }
  return s;
}

/** A row of the settings screen. A row the display or the receiver cannot do is shown but locked. */
export type SettingRow =
  | { kind: "link"; id: SettingsPage; label: string; desc: string; value?: string }
  | { kind: "info"; label: string; desc: string; value: string }
  | { kind: "choice"; key: keyof SettingsData; label: string; desc: string; value: string; options: { value: string; label: string }[] }
  | { kind: "pick"; key: keyof SettingsData; label: string; desc: string; value: string; checked: boolean }
  | { kind: "toggle"; key: keyof SettingsData; label: string; desc: string; value: boolean; enabled: boolean }
  | { kind: "number"; key: keyof SettingsData; label: string; desc: string; value: number; min: number; max: number; step: number; unit: string }
  | { kind: "text"; id: FormField; label: string; desc: string; value: string; secret: boolean }
  | { kind: "action"; id: Act; label: string; desc: string; enabled: boolean };

/** The rows of the settings page in the language of the screens. */
export function settingRows(s: State): SettingRow[] {
  return settingRowsEn(s).map((r) => ({ ...r, label: t(r.label), desc: t(r.desc) }));
}

function settingRowsEn(s: State): SettingRow[] {
  const v = s.settings ?? defaultSettings;
  const d = s.display ?? defaultDisplay;
  const a = d.audio;
  const toggle = (key: keyof SettingsData, label: string, desc: string, enabled = true): SettingRow => ({ kind: "toggle", key, label, desc, value: v[key] as boolean, enabled });
  const delay = (key: keyof SettingsData, label: string): SettingRow => ({
    kind: "number", key, label, desc: "Move left or right until the sound and the picture agree: a minus shows the picture earlier.", value: v[key] as number, min: -1000, max: 1000, step: 50, unit: "ms",
  });
  // pages that draw their own content
  if (s.settingsPage === "about" || s.settingsPage === "mdblist") return [];
  if (s.settingsPage === "display") return displayCapabilityRows(d);
  if (s.settingsPage === "region") {
    const zone = v.timezone || t("Same as the box ({zone})", { zone: s.locale?.systemTimezone ?? "UTC" });
    return [
      { kind: "choice", key: "language", label: "Language", desc: "The language of the screens.", value: v.language, options: languages.map((l) => ({ value: l, label: languageNames[l] })) },
      { kind: "link", id: "timezone", label: "Time zone", desc: "The zone the clock and the end time are shown in.", value: zone },
      { kind: "choice", key: "timeFormat", label: "Time format", desc: `${formatTime(new Date())}`, value: v.timeFormat, options: [{ value: "12h", label: t("12 hours") }, { value: "24h", label: t("24 hours") }] },
      { kind: "choice", key: "dateFormat", label: "Date format", desc: formatDate("2026-12-09"), value: v.dateFormat, options: dateFormats.map((f) => ({ value: f, label: t(dateFormatNames[f]) })) },
    ];
  }
  if (s.settingsPage === "timezone") {
    const system = s.locale?.systemTimezone ?? "UTC";
    return [
      { kind: "pick", key: "timezone", label: t("Same as the box ({zone})", { zone: system }), desc: "Follows the time zone set on the box.", value: "", checked: v.timezone === "" },
      ...(s.locale?.timezones ?? []).map((z): SettingRow => ({ kind: "pick", key: "timezone", label: z, desc: "", value: z, checked: v.timezone === z })),
    ];
  }
  if (s.settingsPage === "video") {
    return [
      toggle("dolbyVision", "Dolby Vision", d.dolbyVision ? "Output Dolby Vision when the file has it. Off plays the HDR10 layer." : "The display does not support Dolby Vision.", d.dolbyVision),
      toggle("convertDvTo81", "Convert Dolby Vision profile 7 to 8.1", "Drops the enhancement layer (FEL) and converts the metadata. Off keeps both layers.", d.dolbyVision && v.dolbyVision),
      toggle("hdr10Plus", "HDR10+", d.hdr10Plus ? "Output HDR10+ dynamic metadata." : "The display does not support HDR10+.", d.hdr10Plus),
      { kind: "number", key: "glassDim", label: "Glass dimming", desc: glassCapable() ? "How dark the glass is. Lightest keeps the picture behind it bright; more dims it, for glass over glass." : "This screen cannot run the glass shader.", value: v.glassDim, min: 0, max: 100, step: 10, unit: "%" },
      toggle("liquidGlass", "Liquid glass", glassCapable() ? "Glass that bends the picture behind it. Off keeps the simple frosted look." : "This screen cannot run the glass shader; the simple frosted look is used."  , glassCapable()),
    ];
  }
  if (s.settingsPage === "audio") {
    const pass = (ok: boolean, name: string) => (ok ? `Send ${name} to the receiver as it is.` : `The receiver does not accept ${name}.`);
    return [
      toggle("passthroughTruehd", "Dolby TrueHD / Atmos", pass(a.truehd, "Dolby TrueHD and Atmos"), a.truehd),
      toggle("passthroughEac3", "Dolby Digital Plus", pass(a.eac3, "Dolby Digital Plus"), a.eac3),
      toggle("passthroughAc3", "Dolby Digital", pass(a.ac3, "Dolby Digital"), a.ac3),
      toggle("passthroughDtsHd", "DTS-HD / DTS:X", pass(a.dtsHd, "DTS-HD Master Audio and DTS:X"), a.dtsHd),
      toggle("passthroughDts", "DTS", pass(a.dts, "DTS"), a.dts),
      delay("delayAc3Ms", "Dolby Digital delay"),
      delay("delayEac3Ms", "Dolby Digital Plus delay"),
      delay("delayDtsMs", "DTS delay"),
      delay("delayTruehdMs", "Dolby TrueHD delay"),
      toggle("downmixStereo", "Downmix to stereo", "Mix decoded multichannel audio down to two channels."),
      toggle("nightMode", "Night mode", "Compress the dynamic range of decoded audio, for quiet listening."),
    ];
  }
  if (s.settingsPage === "playback") {
    return [{ kind: "number", key: "watchedThresholdPct", label: "Watched when this much is left", desc: "Stopping with this share or less left marks a movie or an episode as watched; 0 only at the very end.", value: v.watchedThresholdPct, min: 0, max: 50, step: 5, unit: "%" }];
  }
  if (s.settingsPage === "cec") {
    return [
      toggle("cecVolumeOsd", "Volume on screen", "Show the receiver's volume on the screen when it changes."),
      toggle("cecOneTouchPlay", "Switch the TV on", "Turn the TV on and select this box as its input when the box starts."),
      toggle("cecStandby", "Switch the TV off", "Put the TV and the receiver to standby when the box is powered off."),
    ];
  }
  if (s.settingsPage === "ratings") {
    const status = s.ratings;
    return [
      { kind: "text", id: "omdbKey", label: "OMDb key", desc: "A free key from omdbapi.com adds the IMDb, Rotten Tomatoes and Metacritic scores.", value: s.form.omdbKey, secret: true },
      { kind: "action", id: "saveKey", label: "Save key", desc: "Checks the key and starts fetching the scores of your library.", enabled: Boolean(s.form.omdbKey) },
      { kind: "action", id: "forgetKey", label: "Forget key", desc: status?.configured ? "Stops fetching scores. The ones fetched stay." : "No key saved.", enabled: Boolean(status?.configured) },
      // MDBList has the Rotten Tomatoes and Metacritic scores of TV shows, which OMDb lacks
      ...(!s.mdblist?.available ? [] : s.mdblist.connected
        ? [{ kind: "action", id: "mdblistLogout", label: "Disconnect MDBList", desc: "Connected: adds the Rotten Tomatoes and Metacritic scores of TV shows. Signs out.", enabled: true } as SettingRow]
        : [{ kind: "action", id: "mdblistLogin", label: "Connect MDBList", desc: "Adds the Rotten Tomatoes and Metacritic scores of TV shows. You sign in on your phone.", enabled: true } as SettingRow]),
    ];
  }
  if (s.settingsPage === "seerr") {
    const f = s.form;
    const address = f.seerrUrl || s.seerr?.url || "";
    const configured = Boolean(s.seerr?.configured);
    return [
      { kind: "text", id: "seerrUrl", label: "Seerr address", desc: "For example https://seerr.example.com or 192.168.1.5:5055", value: address, secret: false },
      { kind: "text", id: "seerrKey", label: "API key", desc: "Seerr > Settings > General > API Key. The box keeps it and never shows it.", value: f.seerrKey, secret: true },
      { kind: "action", id: "seerrSave", label: "Save and connect", desc: "Checks the address and the key, then keeps them in the settings file.", enabled: Boolean(address && f.seerrKey) },
      { kind: "action", id: "seerrTest", label: "Test connection", desc: configured ? "Asks Seerr who the saved key is." : "Nothing saved yet.", enabled: configured },
      { kind: "action", id: "seerrForget", label: "Disconnect", desc: configured ? "Forgets the address and the key. Search stops offering requests." : "Not connected.", enabled: configured },
    ];
  }
  if (s.settingsPage === "jellyfin") {
    const signedIn = s.account?.signedIn ?? false;
    const f = s.form;
    const address = f.url || s.account?.url || "";
    return [
      { kind: "text", id: "url", label: "Server address", desc: "For example https://jellyfin.example.com or 192.168.1.5:8096", value: address, secret: false },
      { kind: "text", id: "user", label: "User name", desc: "The Jellyfin user to sign in as.", value: f.user, secret: false },
      { kind: "text", id: "password", label: "Password", desc: "Sent to the server once to create an access token; it is not kept.", value: f.password, secret: true },
      { kind: "action", id: "login", label: "Sign in", desc: "Creates an access token and keeps it in the settings file.", enabled: Boolean(address && f.user && f.password) },
      { kind: "text", id: "token", label: "Access token", desc: "Or paste a token made under Dashboard > API Keys; the user name above says which user it acts as.", value: f.token, secret: true },
      { kind: "action", id: "token", label: "Sign in with the token", desc: "Checks the token and keeps it in the settings file.", enabled: Boolean(address && f.token) },
      { kind: "action", id: "logout", label: "Sign out", desc: signedIn ? `${t("Signed in as {user}.", { user: s.account?.user ?? "?" })} ${t("Forgets the token.")}` : "Not signed in.", enabled: signedIn },
    ];
  }
  return [
    { kind: "link", id: "video", label: "Video", desc: "Dolby Vision, HDR10+, liquid glass and how profile 7 files play." },
    { kind: "link", id: "audio", label: "Audio", desc: "Passthrough of Dolby and DTS formats, downmix and night mode." },
    { kind: "link", id: "display", label: "Display capabilities", desc: "HDMI link, resolutions, colour depth, HDR, Dolby Vision and audio formats." },
    { kind: "link", id: "playback", label: "Playback", desc: t("A title counts as watched with {n}% or less left.", { n: v.watchedThresholdPct }) },
    { kind: "link", id: "cec", label: "HDMI control", desc: "Volume keys for the receiver, TV on and off over HDMI-CEC." },
    { kind: "link", id: "region", label: "Region", desc: "Language, time zone, time and date formats." },
    { kind: "link", id: "ratings", label: "Ratings", desc: "IMDb, Rotten Tomatoes and Metacritic scores of your titles." },
    { kind: "link", id: "seerr", label: "Seerr", desc: s.seerr?.configured ? t("Connected to {url}.", { url: s.seerr.url ?? "Seerr" }) : "Request movies and shows that are not in your library." },
    { kind: "link", id: "jellyfin", label: "Jellyfin", desc: s.account?.signedIn ? t("Signed in as {user}.", { user: s.account.user ?? "?" }) : "Sign in to play your library." },
    { kind: "link", id: "about", label: "About", desc: "Lumon TV, its version and your library." },
  ];
}

function groupRates(modes: string[], prefix: string): string {
  const rates = modes
    .filter((m) => m.startsWith(prefix) && m.endsWith("hz"))
    .map((m) => Number(m.slice(prefix.length, -2)))
    .filter((n) => Number.isFinite(n) && n > 0)
    .sort((a, b) => a - b);
  return rates.length ? `${rates.join(", ")} Hz` : "—";
}

function formatColorDepths(depths: string[]): string {
  const bySpace: Record<string, number[]> = {};
  for (const entry of depths) {
    const [space, bitsStr] = entry.split(",");
    const bits = Number((bitsStr ?? "").replace("bit", ""));
    if (!space || !Number.isFinite(bits)) continue;
    const label = space === "rgb" ? "RGB" : `YCbCr ${space.slice(0, 1)}:${space.slice(1, 2)}:${space.slice(2, 3)}`;
    (bySpace[label] ??= []).push(bits);
  }
  const order = ["RGB", "YCbCr 4:4:4", "YCbCr 4:2:2", "YCbCr 4:2:0"];
  const parts = order
    .filter((k) => bySpace[k]?.length)
    .map((k) => `${k} ${bySpace[k].sort((a, b) => a - b).join("/")}-bit`);
  return parts.length ? parts.join(" · ") : "—";
}

function formatDvMode(mode: string): string {
  if (mode === "DV_RGB_444_8BIT") return "TV-Led RGB 8-bit";
  if (mode === "DV_YCbCr_422_12BIT") return "Standard YCbCr 4:2:2 12-bit";
  if (mode === "LL_YCbCr_422_12BIT") return "Low-Latency 4:2:2 12-bit";
  if (mode === "LL_RGB_444_10BIT") return "Low-Latency RGB 10-bit";
  if (mode === "LL_RGB_444_12BIT") return "Low-Latency RGB 12-bit";
  return mode;
}

function displayCapabilityRows(d: DisplayData): SettingRow[] {
  const h = d.hdmi;
  const a = d.audio;
  const deviceName = h?.productName ? (h.manufacturer ? `${h.productName} (${h.manufacturer})` : h.productName) : "—";
  const deviceDesc = [h?.sinkType === "repeater" ? "AVR / Repeater" : h?.sinkType ? "Display / Sink" : "", h?.physicalSize ? `${h.physicalSize} mm` : ""].filter(Boolean).join(" · ") || "EDID sink information.";
  const linkVal = h?.maxFrlRate ? `HDMI 2.1 (FRL ${h.maxFrlRate})` : h?.maxTmdsMhz ? `HDMI ${h.maxTmdsMhz >= 594 ? "2.0" : "1.4"} (${h.maxTmdsMhz} MHz)` : "—";
  const linkDesc = h?.allm ? "Auto Low Latency Mode (ALLM) supported." : "TMDS / FRL bandwidth reported by EDID.";
  const hdrList = [d.dolbyVision && "Dolby Vision", d.hdr10 && "HDR10", d.hdr10Plus && "HDR10+", d.hlg && "HLG"].filter(Boolean);
  const dvVal = d.dolbyVision ? [h?.dvVersion, h?.dv4k60 ? "4K60" : null].filter(Boolean).join(" · ") || "Supported" : "Not supported";
  const dvDesc = d.dolbyVision && h?.dvModes.length ? h.dvModes.map(formatDvMode).join(", ") : "Dolby Vision VSVDB capabilities.";
  const uhdRates = groupRates(h?.modes ?? [], "2160p");
  const dciRates = groupRates(h?.modes ?? [], "smpte");
  const hdRates = groupRates(h?.modes ?? [], "1080p");
  const audioList = [
    a.pcmChannels ? `PCM ${a.pcmChannels} ch` : null,
    a.truehd && "TrueHD / Atmos",
    a.eac3 && "DD+ / Atmos",
    a.ac3 && "AC-3",
    a.dtsHd && "DTS-HD",
    a.dts && "DTS",
  ].filter(Boolean);
  return [
    { kind: "info", label: "Connected device", desc: deviceDesc, value: deviceName },
    { kind: "info", label: "Current output", desc: "Active display mode and HDR signalling.", value: [h?.currentMode, h?.currentHdr].filter(Boolean).join(" · ") || "—" },
    { kind: "info", label: "HDMI link", desc: linkDesc, value: linkVal },
    { kind: "info", label: "HDR formats", desc: "Static and dynamic HDR transfer functions supported.", value: hdrList.length ? hdrList.join(", ") : "SDR only" },
    { kind: "info", label: "Dolby Vision", desc: dvDesc, value: dvVal },
    { kind: "info", label: "4K UHD modes", desc: dciRates !== "—" ? `4K DCI (SMPTE): ${dciRates}` : "Supported 3840×2160 refresh rates.", value: uhdRates },
    { kind: "info", label: "1080p modes", desc: "Supported 1920×1080 progressive refresh rates.", value: hdRates },
    // an empty list means the display did not say
    { kind: "info", label: "Colour depth", desc: formatColorDepths(h?.colorDepths ?? []), value: !h?.colorDepths.length ? "—" : h.colorDepths.some((c) => c.includes("12bit")) ? "Up to 12-bit" : h.colorDepths.some((c) => c.includes("10bit")) ? "Up to 10-bit" : "8-bit" },
    { kind: "info", label: "HDMI audio", desc: h?.speakers.length ? t("Speakers: {list}", { list: h.speakers.join(", ") }) : "Audio formats accepted over HDMI.", value: audioList.length ? audioList.join(", ") : "—" },
  ];
}

const pageTitles: Record<SettingsPage, string> = { menu: "", video: "Video", audio: "Audio", display: "Display capabilities", playback: "Playback", cec: "HDMI control", region: "Region", timezone: "Time zone", ratings: "Ratings", mdblist: "MDBList", jellyfin: "Jellyfin", seerr: "Seerr", about: "About" };

/** The line under the list: what the display and the receiver support. */
export function capabilityLine(s: State): string {
  const d = s.display ?? defaultDisplay;
  if (s.settingsPage === "video") {
    const modes = [d.dolbyVision && "Dolby Vision", d.hdr10 && "HDR10", d.hdr10Plus && "HDR10+", d.hlg && "HLG"].filter(Boolean);
    return modes.length ? t("The display supports {modes}.", { modes: modes.join(", ") }) : t("The display supports SDR only.");
  }
  if (s.settingsPage === "audio") {
    const a = d.audio;
    const formats = [a.truehd && "TrueHD/Atmos", a.eac3 && "Dolby Digital Plus", a.ac3 && "Dolby Digital", a.dtsHd && "DTS-HD", a.dts && "DTS"].filter(Boolean);
    const n = a.pcmChannels || 2;
    return formats.length ? t("The receiver takes PCM up to {n} channels and {formats}.", { n, formats: formats.join(", ") }) : t("The receiver takes PCM up to {n} channels.", { n });
  }
  if (s.settingsPage === "mdblist") {
    const login = s.mdblist?.login;
    if (login?.error) return t("The sign-in ended: {reason}. Select starts a new one.", { reason: t(login.error) });
    return login ? t("Waiting for the sign-in on your phone…") : s.notice || t("Asking MDBList for a code…");
  }
  if (s.settingsPage === "seerr") return s.notice || (s.seerr?.configured ? t("Connected to {url}.", { url: s.seerr.url ?? "Seerr" }) : t("Not connected."));
  if (s.settingsPage === "ratings") {
    if (s.notice) return s.notice;
    const r = s.ratings;
    return r?.configured ? t("Scores for {fetched} of {titles} titles so far.", { fetched: r.fetched, titles: r.titles }) : t("Without a key the server's own scores are shown.");
  }
  return s.notice;
}

function settingsKey(s: State, k: string): State {
  if (k === "Escape" || k === "Backspace") {
    // leaving the sign-in ends it
    if (s.settingsPage === "mdblist") return { ...s, settingsPage: "ratings", setRow: 3, notice: "", act: "mdblistCancel" };
    return s.settingsPage === "menu" ? { ...s, dialog: null, zone: "tabs" } : s.settingsPage === "timezone" ? { ...s, settingsPage: "region", setRow: 1 } : { ...s, settingsPage: "menu", setRow: 0, notice: "" };
  }
  if (s.settingsPage === "mdblist") return k === "Enter" && s.mdblist?.login?.error ? { ...s, act: "mdblistLogin", notice: "" } : s;
  const list = settingRows(s);
  if (k === "ArrowUp") return { ...s, setRow: clamp(s.setRow - 1, 0, list.length - 1) };
  if (k === "ArrowDown") return { ...s, setRow: clamp(s.setRow + 1, 0, list.length - 1) };
  if (k === "ArrowLeft" || k === "ArrowRight") {
    const row = list[s.setRow];
    // the long list of zones: left and right jump ten
    if (row?.kind === "pick") return { ...s, setRow: clamp(s.setRow + (k === "ArrowRight" ? 10 : -10), 0, list.length - 1) };
    if (row?.kind === "choice") {
      const at = row.options.findIndex((o) => o.value === row.value);
      const next = row.options[clamp(at + (k === "ArrowRight" ? 1 : -1), 0, row.options.length - 1)];
      const patch = { [row.key]: next.value } as Partial<SettingsData>;
      return { ...s, settings: { ...(s.settings ?? defaultSettings), ...patch }, save: patch };
    }
    if (row?.kind === "number") {
      const value = clamp(row.value + (k === "ArrowRight" ? row.step : -row.step), row.min, row.max);
      const patch = { [row.key]: value } as Partial<SettingsData>;
      return { ...s, settings: { ...(s.settings ?? defaultSettings), ...patch }, save: patch };
    }
    return s;
  }
  if (k === "Enter") {
    const row = list[s.setRow];
    if (!row) return s;
    if (row.kind === "link") return { ...s, settingsPage: row.id, setRow: 0, notice: "" };
    if (row.kind === "choice") {
      // Enter goes to the next choice and round again
      const at = row.options.findIndex((o) => o.value === row.value);
      const patch = { [row.key]: row.options[(at + 1) % row.options.length].value } as Partial<SettingsData>;
      return { ...s, settings: { ...(s.settings ?? defaultSettings), ...patch }, save: patch };
    }
    if (row.kind === "pick") {
      const patch = { [row.key]: row.value } as Partial<SettingsData>;
      return { ...s, settings: { ...(s.settings ?? defaultSettings), ...patch }, save: patch, settingsPage: "region", setRow: 1 };
    }
    if (row.kind === "toggle") {
      if (!row.enabled) return s;
      const patch = { [row.key]: !row.value } as Partial<SettingsData>;
      return { ...s, settings: { ...(s.settings ?? defaultSettings), ...patch }, save: patch };
    }
    if (row.kind === "text") return { ...s, kb: newKeyboard(row.label, row.id, row.value, row.secret) };
    if (row.kind === "action" && row.enabled && row.id === "mdblistLogin") return { ...s, act: row.id, settingsPage: "mdblist", setRow: 0, notice: "" };
    if (row.kind === "action" && row.enabled) return { ...s, act: row.id, notice: row.id === "logout" || row.id === "mdblistLogout" ? "" : "Signing in…" };
  }
  return s;
}

/** What the episode row shows: the episodes of the server, the bundled ones without a server. */
export type EpisodeCard = { key: string; id: string; title: string; subtitle: string; progress?: number; played?: boolean; resumeMs?: number };

const premiereText = formatDate;

export type SeasonChoice = "all" | number;

export function seriesSeasons(s: State): number[] {
  const live = s.detail?.episodes ?? [];
  const set = new Set<number>();
  for (const e of live) set.add(e.season ?? 1);
  return Array.from(set).sort((a, b) => a - b);
}

export function seasonChoices(s: State): SeasonChoice[] {
  const seasons = seriesSeasons(s);
  return seasons.length > 1 ? ["all", ...seasons] : seasons;
}

export function activeSeason(s: State): SeasonChoice | null {
  const choices = seasonChoices(s);
  if (choices.length <= 1) return choices[0] ?? null;
  if (s.season != null && choices.includes(s.season)) return s.season;
  return "all";
}

export function episodeCards(s: State): EpisodeCard[] {
  const live = s.detail?.episodes ?? [];
  if (live.length) {
    const season = activeSeason(s);
    const showAll = seriesSeasons(s).length > 1 && season === "all";
    const filtered = seriesSeasons(s).length > 1 && typeof season === "number" ? live.filter((e) => (e.season ?? 1) === season) : live;
    return filtered.map((e) => ({
      key: e.id,
      id: e.id,
      title: showAll ? [episodeCode(e), e.title].filter(Boolean).join(" · ") : e.episode != null ? `${e.episode}.  ${e.title}` : e.title,
      subtitle: `${fmtRuntime(e.runtimeMin)}  ·  ${premiereText(e.premiere)}`,
      progress: e.progress,
      played: e.played,
      resumeMs: e.resumeMs,
    }));
  }
  return fixtureEpisodes.map((e) => ({ key: String(e.n), id: s.detailId, title: `${e.n}.  ${e.title}`, subtitle: `${e.runtime}  ·  ${e.date}`, progress: e.progress }));
}

/** The line under the logo of the player for a series: season, episode and title of the episode that plays, not the one that
 * is focused on the details page. */
export function playingEpisodeLine(s: State): string {
  const e = s.playItem?.kind === "episode" ? s.playItem : s.detail?.episodes.find((x) => x.id === s.playId);
  return e ? episodeLine(e) : "";
}

/** What the second button of the details page plays from the beginning: the title, or the episode that is resumed,
 * when it was started. `null` when there is nothing to start over. */
export function restartTarget(s: State): string | null {
  const item = s.detail?.item ?? itemById(s.detailId);
  if (!item) return null;
  if (item.kind === "series") {
    const e = resumeItem(s);
    if (e) return (e.resumeMs ?? 0) >= 10000 || (e.progress ?? 0) > 0 ? e.id : null;
    const card = episodeCards(s)[resumeEpisode(s)];
    return card && (card.progress ?? 0) > 0 ? card.id : null;
  }
  return (item.resumeMs ?? 0) >= 10000 ? item.id : null;
}

/** The episode the main button plays, picked over all seasons (see episodes.ts); null without the server's episodes. */
export function resumeItem(s: State): Item | null {
  const all = s.detail?.episodes ?? [];
  return all.length ? all[resumeIndex(all)] : null;
}

/** Where that episode is in the row shown (the chosen season may not hold it: then the first card). */
export function resumeEpisode(s: State): number {
  const cards = episodeCards(s);
  const e = resumeItem(s);
  const at = e ? cards.findIndex((c) => c.id === e.id) : cards.findIndex((c) => (c.progress ?? 0) > 0);
  return Math.max(0, at);
}

/** The page of a title that is not in the library: Left and Right move over its buttons, Select presses one. */
function seerrDetailKey(s: State, k: string): State {
  const cast = s.detail?.item.people ?? [];
  const actions = seerrActions(s.detail?.seerr ?? null);
  if (k === "Escape" || k === "Backspace") return { ...s, route: "home", seerrAction: null };
  if (s.detailZone === "cast") {
    if (k === "ArrowLeft") return { ...s, castIdx: clamp(s.castIdx - 1, 0, cast.length - 1) };
    if (k === "ArrowRight") return { ...s, castIdx: clamp(s.castIdx + 1, 0, cast.length - 1) };
    if (k === "ArrowUp") return { ...s, detailZone: "button" };
    return s;
  }
  const btn = clamp(s.detailBtn, 0, Math.max(0, actions.length - 1));
  if (k === "ArrowLeft") return { ...s, detailBtn: clamp(btn - 1, 0, actions.length - 1) };
  if (k === "ArrowRight") return { ...s, detailBtn: clamp(btn + 1, 0, actions.length - 1) };
  if (k === "ArrowDown" && cast.length) return { ...s, detailZone: "cast", castIdx: clamp(s.castIdx, 0, cast.length - 1) };
  if (k === "c") return openItemMenu(s, s.detail?.item, s.detailId, s.detailId, actions.map((a) => a.id));
  if (k === "Enter" && actions[btn]) return { ...s, seerrAction: actions[btn].id };
  return s;
}

/** An action of the page of a Seerr title, now that the page has been read: a dialog, or the library's own page. */
export function seerrPerform(s: State, action: SeerrActionId): State {
  const d = s.detail?.seerr;
  const base = { ...s, seerrAction: null };
  if (!d) return base;
  if (action === "open") return d.libraryId ? { ...base, detailId: d.libraryId, detail: null, detailZone: "button", detailBtn: 0 } : base;
  if (!seerrActions(d).some((a) => a.id === action)) return base;
  return { ...base, dialog: "seerr", seerrDlg: newDlg(action === "request" ? "request" : action === "cancel" ? "cancel" : "retry", d), seerrTargets: null };
}

/** The dialog that requests, cancels or retries: its rows are in seerr.ts. */
function seerrDialogKey(s: State, k: string): State {
  const dlg = s.seerrDlg;
  if (!dlg) return { ...s, dialog: null };
  const step = dlgStep(dlgRows(s.detail?.seerr ?? null, s.seerrTargets, dlg), s.seerrTargets, dlg, k);
  return step.close ? { ...s, dialog: null, seerrDlg: null } : { ...s, seerrDlg: step.dlg };
}

function detailKey(s: State, k: string): State {
  const item = itemById(s.detailId);
  if (item?.seerr) return seerrDetailKey(s, k);
  const isSeries = item?.kind === "series";
  const choices = seasonChoices(s);
  const hasSeasons = isSeries && choices.length > 1;
  const cards = episodeCards(s);
  const cast = s.detail?.item.people ?? [];
  if (k === "Escape" || k === "Backspace") return { ...s, route: "home" };
  if (s.detailZone === "cast") {
    if (k === "ArrowLeft") return { ...s, castIdx: clamp(s.castIdx - 1, 0, cast.length - 1) };
    if (k === "ArrowRight") return { ...s, castIdx: clamp(s.castIdx + 1, 0, cast.length - 1) };
    if (k === "ArrowUp") return { ...s, detailZone: isSeries ? "episodes" : "button" };
    return s;
  }
  if (s.detailZone === "seasons") {
    const focusIdx = clamp(s.seasonTab, 0, Math.max(0, choices.length - 1));
    if (k === "ArrowLeft") return { ...s, seasonTab: clamp(focusIdx - 1, 0, choices.length - 1) };
    if (k === "ArrowRight") return { ...s, seasonTab: clamp(focusIdx + 1, 0, choices.length - 1) };
    if (k === "ArrowUp") return { ...s, detailZone: "button" };
    if (k === "Enter") {
      const chosen = choices[focusIdx];
      if (chosen === activeSeason(s)) return { ...s, detailZone: "episodes", ep: s.ep || resumeEpisode(s) };
      return { ...s, season: chosen, ep: 0 };
    }
    if (k === "ArrowDown") return { ...s, detailZone: "episodes", ep: clamp(s.ep, 0, Math.max(0, cards.length - 1)) };
    return s;
  }
  if (s.detailZone === "episodes") {
    if (k === "ArrowLeft") return { ...s, ep: clamp(s.ep - 1, 0, cards.length - 1) };
    if (k === "ArrowRight") return { ...s, ep: clamp(s.ep + 1, 0, cards.length - 1) };
    if (k === "ArrowUp") {
      if (!hasSeasons) return { ...s, detailZone: "button" };
      const curIdx = Math.max(0, choices.indexOf(activeSeason(s) ?? "all"));
      return { ...s, detailZone: "seasons", seasonTab: curIdx };
    }
    if (k === "ArrowDown" && cast.length) return { ...s, detailZone: "cast", castIdx: clamp(s.castIdx, 0, cast.length - 1) };
    if (k === "c") { const e = s.detail?.episodes.find((x) => x.id === cards[s.ep]?.id); return openItemMenu(s, e, s.detailId, e?.id ?? s.detailId); }
    if (k === "Enter") return startPlayer(s, cards[s.ep]?.id ?? s.detailId);
    return s;
  }
  if (k === "c" && !isSeries) return openItemMenu(s, s.detail?.item ?? item, s.detailId, s.detailId);
  if (k === "ArrowRight" && s.detailBtn === 0 && restartTarget(s)) return { ...s, detailBtn: 1 };
  if (k === "ArrowLeft" && s.detailBtn === 1) return { ...s, detailBtn: 0 };
  if (k === "Enter" && s.detailBtn === 1) { const id = restartTarget(s); return id ? { ...startPlayer(s, id), fromStart: true } : s; }
  if (k === "ArrowDown" && isSeries) {
    if (hasSeasons) {
      const curIdx = Math.max(0, choices.indexOf(activeSeason(s) ?? "all"));
      return { ...s, detailZone: "seasons", seasonTab: curIdx };
    }
    return { ...s, detailZone: "episodes", ep: s.ep || resumeEpisode(s) };
  }
  if (k === "ArrowDown" && cast.length) return { ...s, detailZone: "cast", castIdx: clamp(s.castIdx, 0, cast.length - 1) };
  if (k === "Enter") return startPlayer(s, isSeries ? resumeItem(s)?.id ?? cards[resumeEpisode(s)]?.id ?? s.detailId : s.detailId);
  return s;
}

const startPlayer = (s: State, playId: string): State => ({ ...s, route: "player", detailBtn: 0, playId, osd: true, pzone: "transport", pidx: PLAY, menu: null, playerCmd: null, playItem: null, nextEpisode: null, dismissedPrompt: {}, playing: true, pos: 0.0006, seek: null });

/** Finds the active in-player prompt ("Skip intro" or "Next episode") for the current playback position, unless dismissed. */
export function currentPrompt(s: State): PlayerPrompt | null {
  if (s.route !== "player") return null;
  const durationMs = s.live?.durationMs ?? 0;
  const positionMs = s.live?.positionMs ?? Math.round(s.pos * durationMs);
  let nextEpisode = s.nextEpisode;
  if (!nextEpisode && s.detail?.episodes?.length) {
    const idx = s.detail.episodes.findIndex((e) => e.id === (s.playId || s.playItem?.id));
    if (idx >= 0 && idx + 1 < s.detail.episodes.length) nextEpisode = s.detail.episodes[idx + 1];
  }
  const prompt = activePlayerPrompt({
    item: s.playItem,
    nextEpisode,
    positionMs,
    durationMs,
    watchedThresholdPct: (s.settings ?? defaultSettings).watchedThresholdPct,
  });
  if (!prompt || s.dismissedPrompt[prompt.kind]) return null;
  return prompt;
}

/** A prompt ("Skip intro", "Next episode") does not take the focus: with the controls hidden it is the only button and
 * Select runs it; with the controls shown it is reached with Up. When it goes, the focus goes back to the controls. */
function syncPromptFocus(next: State): State {
  if (next.route !== "player" || next.menu) return next;
  if (next.pzone === "prompt" && !currentPrompt(next)) return { ...next, pzone: "transport" };
  return next;
}

/** Runs the focused player prompt: skips past a recap or intro, or starts the next episode. */
function activatePrompt(s: State, prompt: PlayerPrompt): State {
  if (prompt.kind === "recap" || prompt.kind === "intro") {
    return { ...s, playerCmd: { type: "seek", ms: prompt.endMs }, dismissedPrompt: { ...s.dismissedPrompt, [prompt.kind]: true }, pzone: "transport" };
  }
  const detailId = prompt.episode.seriesId ?? s.detailId;
  return {
    ...startPlayer({ ...s, detailId }, prompt.episode.id),
    watchReq: s.playItem ? { id: s.playItem.id, watched: true } : null,
  };
}

/** Jumps by a number of seconds: the bar moves at once and the server is asked to follow. */
const jump = (s: State, seconds: number): State => {
  const duration = s.live?.durationMs ? s.live.durationMs / 1000 : 3720;
  const pos = clamp(s.pos + seconds / duration, 0, 1);
  return { ...s, pos, seek: pos };
};

/** What the player menus list: the session's tracks and the item's chapters, the settings they show. */
export function menuContext(s: State): MenuContext {
  const item = s.playItem ?? itemById(s.detailId);
  const settings = s.settings ?? defaultSettings;
  return {
    live: s.live,
    item,
    delays: { delayAc3Ms: settings.delayAc3Ms, delayEac3Ms: settings.delayEac3Ms, delayDtsMs: settings.delayDtsMs, delayTruehdMs: settings.delayTruehdMs },
    subtitleSize: settings.subtitleSize,
  };
}

const menuOfButton: Partial<Record<(typeof transport)[number], MenuKind>> = { audio: "audio", subtitles: "subs", chapters: "chapters", settings: "settings", moon: "sleep", info: "info" };

function playerKey(s: State, k: string): State {
  if (s.menu) {
    const rows = menuRows(s.menu, menuContext(s));
    const step = menuStep(s.menu, rows, s.menuIdx, k);
    let next: State = { ...s, menuIdx: step.idx };
    if (step.close) next = { ...next, menu: null };
    if (step.cmd) {
      next = { ...next, playerCmd: step.cmd };
      // a changed setting shows at once; the server is told by the effect
      if (step.cmd.type === "delay") next = { ...next, settings: { ...(s.settings ?? defaultSettings), [step.cmd.key]: step.cmd.ms } };
      if (step.cmd.type === "subSize") next = { ...next, settings: { ...(s.settings ?? defaultSettings), subtitleSize: step.cmd.size } };
    }
    return next;
  }
  const prompt = currentPrompt(s);
  if (!s.osd) {
    if (prompt) {
      if (k === "Enter") return activatePrompt(s, prompt);
      if (k === "Escape" || k === "Backspace") return { ...s, dismissedPrompt: { ...s.dismissedPrompt, [prompt.kind]: true }, pzone: "transport" };
    }
    if (k === "Escape" || k === "Backspace") return { ...s, route: "detail" };
    // the controls appear with the focus on play/pause; left and right also skip and Select also pauses or plays, as on a remote
    const shown: State = { ...s, osd: true, pzone: "transport", pidx: PLAY };
    if (k === "ArrowLeft") return { ...jump(shown, -10) };
    if (k === "ArrowRight") return { ...jump(shown, 30) };
    if (k === "Enter") return { ...shown, playing: !s.playing };
    return shown;
  }
  if (k === "Escape" || k === "Backspace") return { ...s, osd: false };
  if (s.pzone === "prompt") {
    if (!prompt) return { ...s, pzone: "transport" };
    if (k === "Enter") return activatePrompt(s, prompt);
    if (k === "ArrowDown") return { ...s, pzone: "transport" };
    return s;
  }
  if (s.pzone === "scrub") {
    if (k === "ArrowLeft") return jump(s, -10);
    if (k === "ArrowRight") return jump(s, 30);
    if (k === "ArrowUp" || k === "ArrowDown") return { ...s, pzone: "transport" };
    return s;
  }
  if (k === "ArrowLeft") return { ...s, pidx: clamp(s.pidx - 1, 0, transport.length - 1) };
  if (k === "ArrowRight") return { ...s, pidx: clamp(s.pidx + 1, 0, transport.length - 1) };
  if (k === "ArrowUp") return { ...s, pzone: prompt ? "prompt" : "scrub" };
  if (k === "ArrowDown") return { ...s, pzone: "scrub" };
  if (k === "Enter") {
    const b = transport[s.pidx];
    if (b === "play") return { ...s, playing: !s.playing };
    if (b === "back10") return jump(s, -10);
    if (b === "fwd30") return jump(s, 30);
    if (b === "stop") return { ...s, route: "detail" };
    const kind = menuOfButton[b];
    if (kind) return { ...s, menu: kind, menuIdx: startIndex(menuRows(kind, menuContext(s))) };
  }
  return s;
}

/* ---------------------------------------------------------------- pieces */

const cx = (...c: (string | false | undefined)[]) => c.filter(Boolean).join(" ");

/** The picture behind the home and the detail screen. It stays mounted between them, so opening a title draws nothing anew.
 * A new picture is loaded into the hidden layer and fades in once it is decoded (or after 400 ms, when it is not there yet). */
function Backdrop({ id }: { id: string }) {
  const [layers, setLayers] = useState<[string, string]>([id, id]);
  const [front, setFront] = useState(0);
  const images = useRef<(HTMLImageElement | null)[]>([null, null]);
  useEffect(() => {
    if (layers[front] === id) return;
    const back = 1 - front;
    let done = false;
    const show = () => { if (!done) { done = true; setFront(back); } };
    if (layers[back] !== id) { setLayers(back ? [layers[0], id] : [id, layers[1]]); return; }
    const image = images.current[back];
    const late = setTimeout(show, 400);
    if (image?.decode) void image.decode().then(show, show);
    else setTimeout(show, 30);
    return () => { done = true; clearTimeout(late); };
  }, [id, layers, front]);
  return (
    <div className="backdrop">
      {layers.map((l, i) => (
        <img key={i} ref={(el) => { images.current[i] = el; }} className={cx("layer", i === front && "on")} src={art(l, "backdrop.jpg")} alt="" />
      ))}
      <div className="scrim" />
    </div>
  );
}

/** One mark of the player: text in a frame, or the logo of a trademarked format. */
function MarkView({ mark }: { mark: Mark }) {
  switch (mark.kind) {
    case "text": return <span className="badge">{mark.label}</span>;
    case "dolby-vision": return <DolbyVisionLogo />;
    case "dolby-atmos": return <DolbyAtmosLogo />;
    case "dolby-digital": return <DolbyDigitalLogo />;
    case "dolby-digital-plus": return <DolbyDigitalPlusLogo />;
    case "dolby-truehd": return <DolbyTrueHdLogo />;
    case "dts": return <DtsCoreLogo />;
    case "dts-hd-ma": return <DtsHdMasterAudioLogo />;
    case "dts-hd-hra": return <DtsHdHighResolutionLogo />;
    case "dts-x": return <DtsXLogo />;
    case "auro-3d": return <Auro3dLogo />;
    case "hdr10": return <HdrLogo label="HDR10" />;
    case "hdr10-plus": return <HdrLogo label="HDR10+" />;
    case "hlg": return <HdrLogo label="HLG" />;
  }
}

function Marks({ item }: { item: Item }) {
  return (
    <>
      {detailMarks(item).map((b) =>
        b === "DOLBY VISION" ? <DolbyVisionLogo key={b} /> : b === "ATMOS" ? <DolbyAtmosLogo key={b} /> : b === "AURO-3D" ? <Auro3dLogo key={b} />
          : b === "DTS" ? <DtsCoreLogo key={b} /> : b === "DTS-HD MA" ? <DtsHdMasterAudioLogo key={b} /> : b === "DTS-HD HRA" ? <DtsHdHighResolutionLogo key={b} /> : b === "DTS:X" ? <DtsXLogo key={b} />
          : <span className="badge" key={b}>{b}</span>)}
    </>
  );
}

/** The scores of the other services: IMDb, Rotten Tomatoes and Metacritic. */
function ScoreChips({ item }: { item: Item }) {
  const r = item.ratings;
  if (!r) return null;
  return (
    <>
      {r.imdb != null && <ImdbMark score={r.imdb} />}
      {r.rottenTomatoes != null && <TomatoMark score={r.rottenTomatoes} />}
      {r.metacritic != null && <MetacriticMark score={r.metacritic} />}
    </>
  );
}

/** The lines under the logo of the home screen: the same year, genres, rating, scores and format marks as the details page. */
function Meta({ item }: { item: Item }) {
  return (
    <>
      <div className="meta">
        <span>{metaLine(item)}</span>
        {item.officialRating && <span className="badge">{item.officialRating}</span>}
      </div>
      <div className="meta marks">
        {item.rating != null && !item.ratings?.imdb && <span className="rating"><b>★</b>{item.rating.toFixed(1)}</span>}
        <ScoreChips item={item} />
        <Marks item={item} />
      </div>
    </>
  );
}

/** The title whose artwork an item shows: an episode shows the logo and the backdrop of its show. */
const artOwner = (item: Item) => (item.kind === "episode" && item.seriesId ? item.seriesId : item.id);

/** A logo narrower than this is a thumbnail, not a clearlogo: the title is shown instead. */
const MIN_LOGO_WIDTH = 240;

function Logo({ item, cls }: { item: Item; cls: string }) {
  const owner = artOwner(item);
  const name = item.kind === "episode" && item.seriesTitle ? item.seriesTitle : item.title;
  const [broken, setBroken] = useState<string | null>(null);
  return (
    <div className={cx(cls, broken === owner && "text")}>
      {broken === owner ? <span className="t">{name}</span> : (
        <img src={art(owner, "logo.png")} alt={name} onError={() => setBroken(owner)}
          onLoad={(e) => { if (e.currentTarget.naturalWidth < MIN_LOGO_WIDTH) setBroken(owner); }} />
      )}
    </div>
  );
}

/** `S1 E3 · Title`: the line under the show's logo for an episode. */
const episodeLine = (item: Item) => [item.season != null && item.episode != null ? `S${item.season} E${item.episode}` : "", item.title].filter(Boolean).join("  ·  ");

/** Memoised: a key press changes the focus of two cards, and only those render again. */
const Card = memo(function Card({ item, style, left, focus, past }: { item: Item; style: Row["style"]; left: number; focus: boolean; past?: boolean }) {
  // an episode of Continue Watching names its show and the episode; a poster has room for the year only
  const title = item.kind === "episode" && item.seriesTitle ? item.seriesTitle : item.title;
  const subtitle = item.subtitle ?? (item.kind === "episode" && item.seriesTitle ? [episodeCode(item), item.title].filter(Boolean).join("  ·  ") : style === "poster" ? String(item.year ?? "") : cardSubtitle(item));
  return (
    <div className={cx("card", style, focus && "focus", past && "past")} style={{ left }}>
      <div className="shadow" />
      <div className="face">
        <img src={art(item.id, style === "poster" ? "poster.jpg" : "card.jpg")} alt="" />
        <div className="gloss" />
        {item.played && <div className="seen" aria-label="watched">✓</div>}
        {item.progress != null && <div className="pbar" style={{ ["--p" as string]: item.progress }} />}
        {item.unwatched != null && <div className="count">{item.unwatched}</div>}
        {item.seerr && cardBadge(item.seerr.state) && <div className="sbadge">{t(cardBadge(item.seerr.state)!)}</div>}
      </div>
      <div className="ring" />
      <div className="label">
        <div className="t">{title}</div>
        <div className="s">{subtitle}</div>
      </div>
    </div>
  );
});

function GlassButton({ size, icon, left, top, focused, on, iconSize = 40 }: {
  size: 56 | 72 | 84 | 104; icon: string; left: number; top: number; focused: boolean; on?: boolean; iconSize?: number;
}) {
  const off = (size - iconSize) / 2;
  const mask = `url(/glass/${icon}.png)`;
  const kind = glassKind(glassSupported() ? "" : null, true);
  return (
    <div className={cx("gb", focused && "f", on && "on", kindClass(kind))} style={{ left, top, width: size, height: size }}>
      {kind === "shell" && <LiquidGlass src="" video radius={size / 2} />}
      <div className="glass" />
      <div className="white" />
      <div className="icon" style={{ left: off, top: off, width: iconSize, height: iconSize, WebkitMaskImage: mask, maskImage: mask }} />
    </div>
  );
}

/* ---------------------------------------------------------------- pages */

const clockText = () => formatTime(new Date());

/** Vertical scroll bar shared by all scrollable boxes when their content exceeds the visible height. */
function Scrollbar({ total, visible, offset, top, track, right }: {
  total: number; visible: number; offset: number; top: number; track: number; right?: number;
}) {
  const max = Math.max(0, total - visible);
  if (max <= 0) return null;
  const thumb = Math.max(40, Math.round((track * visible) / total));
  const y = Math.round(((track - thumb) * clamp(offset, 0, max)) / max);
  return (
    <div className="scrollbar" style={{ top, height: track, ...(right != null ? { right } : {}) }}>
      <div className="thumb" style={{ height: thumb, transform: `translate3d(0, ${y}px, 0)` }} />
    </div>
  );
}

/** The information about the playback as lines of text in a window with a scroll bar; down scrolls it smoothly. */
function InfoWindow({ rows, top }: { rows: { id: string; label: string; detail?: string }[]; top: number }) {
  const line = 46;
  const shown = Math.min(INFO_LINES, Math.max(1, rows.length));
  const track = shown * line - 12;
  const kind = glassKind(glassSupported() ? "" : null, true);
  return (
    <div className={cx("menu info", kindClass(kind))} key="info" style={{ height: 84 + shown * line + 20 }}>
      {kind === "shell" && <LiquidGlass src="" video radius={36} tick={shown} />}
      <div className="head">{menuTitle("info")}</div>
      <div className="menu-view" style={{ top: 84, height: shown * line }}>
        <div className="menu-list" style={{ transform: `translate3d(0, ${-top * line}px, 0)` }}>
          {rows.map((r, i) => (
            <div key={r.id} className="info-line" style={{ top: i * line }}>
              <span className="k">{r.label}</span>
              <span className="v">{r.detail}</span>
            </div>
          ))}
        </div>
      </div>
      <Scrollbar total={rows.length} visible={INFO_LINES} offset={top} top={84} track={track} />
    </div>
  );
}

/** The sign-in to MDBList: the code to enter on the phone, the address, and the address with the code as a QR code. */
function MdblistSignIn({ s }: { s: State }) {
  const login = s.mdblist?.login;
  const address = (login?.verificationUri ?? "mdblist.com/oauth/device").replace(/^https?:\/\//, "").replace(/\/$/, "");
  return (
    <div className="signin">
      <div className="signin-steps">
        <p>{t("Scan the code with your phone, or open {address} and enter:", { address })}</p>
        <div className="signin-code">{login && !login.error ? login.userCode : "········"}</div>
        <p>{t("Sign in to MDBList there and allow Lumon TV to read your account.")}</p>
        <p className="signin-hint">{t("The Lumon remote on your phone shows a button that opens the page with the code filled in.")}</p>
      </div>
      {/* the user code in the address makes a new sign-in load a new picture */}
      {login && !login.error && <img className="signin-qr" src={`${import.meta.env.BASE_URL}api/mdblist/qr.svg?code=${encodeURIComponent(login.userCode)}`} alt="" />}
    </div>
  );
}

/** The About page of the settings: the wordmark and a few facts. */
function AboutPage({ s }: { s: State }) {
  const facts: [string, string][] = [
    ["Version", s.about?.version ?? "…"],
    ["Library", s.about ? t("{n} titles", { n: s.about.items }) : "…"],
    ["Jellyfin", s.account?.signedIn ? t("{user} on {url}", { user: s.account.user ?? "?", url: s.account.url ?? "?" }) : "Not signed in"],
    ["Player", "Hardware decoding on the Amlogic SoC, passthrough of Dolby and DTS sound"],
  ];
  return (
    <div className="about">
      <img className="about-logo" src={`${import.meta.env.BASE_URL}lumon-tv.svg`} alt="Lumon TV" />
      {facts.map(([k, v]) => (
        <div className="about-line" key={k}><span className="k">{t(k)}</span><span className="v">{t(v)}</span></div>
      ))}
    </div>
  );
}

/** The boot animation: the mark draws itself, the light appears in its gap and the name is written beside it. */
function Splash({ onDone }: { onDone: () => void }) {
  useEffect(() => {
    const timer = setTimeout(onDone, 3200);
    return () => clearTimeout(timer);
  }, [onDone]);
  return (
    <div className="splash">
      <div className="splash-lockup">
        <div className="splash-mark">
          <svg className="frame" viewBox="0 0 64 64" fill="none" stroke="#fff" strokeWidth="5"><path d="M42 5H20A15 15 0 0 0 5 20V44A15 15 0 0 0 20 59H44A15 15 0 0 0 59 44V32" /></svg>
          <svg className="el" viewBox="0 0 64 64" fill="none" stroke="#fff" strokeWidth="7"><path d="M24 19V45H43" /></svg>
          <svg className="dot" viewBox="0 0 64 64"><circle cx="50" cy="14" r="4.5" fill="#fff" /></svg>
        </div>
        <div className="splash-write">
          <img className="splash-word" src={`${import.meta.env.BASE_URL}lumon-word.svg`} alt="Lumon TV" />
          <i className="splash-cover" />
        </div>
      </div>
    </div>
  );
}

/** The artwork behind a dialog on the home or details screen: what the liquid glass bends. On the player the video lies behind
 * (the page is transparent there and there is nothing to sample) and the result is "", the translucent glass. `null` without
 * WebGL, where the CSS glass stays. */
function glassArt(s: State): string | null {
  if (!glassSupported()) return null;
  const test = new URLSearchParams(location.search).get("glassart");   // development: any image behind the glass
  if (test) return test;
  if (s.route === "player") return "";
  const row = s.zone === "tabs" ? 0 : s.row;
  const item = s.route === "detail" ? itemById(s.detailId) : s.rows[row]?.items[s.cols[row] ?? 0];
  return item ? art(artOwner(item), "backdrop.jpg") : "";
}

/** How an element is made glass: with the CSS filter `lumon-glass()` ("css", css-glass.ts) when the page is set to it and
 * the WebKit knows it, with the glass layers of the page and of the shell ("shell") otherwise; null where the simple frosted look stays. */
function glassKind(glass: string | null, _video = false): "css" | "shell" | null {
  if (glass === null) return null;
  return cssGlassOn() ? "css" : "shell";
}
const kindClass = (kind: "css" | "shell" | null) => (kind === "css" ? "cg" : kind === "shell" ? "gl" : undefined);
const dialogOverVideo = (s: State) => s.route === "player" || Boolean(params.get("videoframe"));

/** The settings, as a dialog over the home screen. A long list scrolls to keep the focused row in view. */
function SettingsDialog({ s }: { s: State }) {
  const glass = glassArt(s);
  const kind = glassKind(glass, dialogOverVideo(s));
  const list = settingRows(s);
  const title = pageTitles[s.settingsPage];
  const pitch = 104;
  const gap = 12;
  const visible = 7;
  const viewHeight = visible * pitch - gap;
  const first = clamp(s.setRow - (visible - 2), 0, Math.max(0, list.length - visible));
  return (
    <div className="dialog-layer">
      <div className="dialog-scrim" />
      {kind === "shell" && <GlassCanvas layer="top" />}
      <div className={cx("dialog settings", kindClass(kind))}>
        {kind === "shell" && <LiquidGlass src={glass!} video={dialogOverVideo(s)} layer="top" />}
        <div className="stitle">{t("Settings")}{title && <span className="sub"> › {t(title)}</span>}</div>
        {s.settingsPage === "about" && <AboutPage s={s} />}
        {s.settingsPage === "mdblist" && <MdblistSignIn s={s} />}
        <div className="sview" style={{ height: viewHeight }}>
          <div className="slist" style={{ transform: `translate3d(0, ${-first * pitch}px, 0)` }}>
            {list.map((r, i) => {
              const locked = r.kind === "toggle" && !r.enabled || r.kind === "action" && !r.enabled;
              return (
                <div key={`${s.settingsPage}-${i}`} className={cx("srow", s.setRow === i && "f", locked && "off", r.kind === "info" && "info", (r.kind === "link" && !r.value || r.kind === "action") && "wide")} style={{ top: i * pitch }}>
                  <div className="slabel">{r.label}</div>
                  <div className="sdesc">{r.desc}</div>
                  {r.kind === "toggle" && <div className={cx("toggle", r.value && r.enabled && "on")}><i /></div>}
                  {r.kind === "number" && <div className="svalue">‹ {r.min < 0 && r.value > 0 ? "+" : ""}{r.value} {r.unit} ›</div>}
                  {r.kind === "text" && <div className="svalue">{r.secret ? "•".repeat(r.value.length) : r.value || "—"}</div>}
                  {r.kind === "info" && <div className="svalue">{t(r.value)}</div>}
                  {r.kind === "link" && r.value && <div className="svalue linkvalue">{r.value}</div>}
                  {r.kind === "link" && <div className="schev">›</div>}
                  {r.kind === "choice" && <div className="svalue">‹ {r.options.find((o) => o.value === r.value)?.label ?? r.value} ›</div>}
                  {r.kind === "pick" && r.checked && <div className="svalue">✓</div>}
                </div>
              );
            })}
          </div>
        </div>
        <div className="sinfo">{t(capabilityLine(s))}</div>
        <Scrollbar total={list.length} visible={visible} offset={first} top={140} track={viewHeight} />
      </div>
      {s.kb && <Keyboard kb={s.kb} />}
    </div>
  );
}

/** The context menu of a movie or an episode. */
function ItemMenuDialog({ s }: { s: State }) {
  const glass = glassArt(s);
  const kind = glassKind(glass, dialogOverVideo(s));
  const menu = s.itemMenu!;
  const rows = itemMenuRows(menu.item);
  const height = 140 + rows.length * 104 - 12 + 48;
  return (
    <div className="dialog-layer">
      <div className="dialog-scrim" />
      {kind === "shell" && <GlassCanvas layer="top" />}
      <div className={cx("dialog item", kindClass(kind))} style={{ height, top: Math.round((1080 - height) / 2) }}>
        {kind === "shell" && <LiquidGlass src={glass!} video={dialogOverVideo(s)} layer="top" />}
        <div className="stitle">{menu.item.kind === "episode" && menu.item.seriesTitle ? `${menu.item.seriesTitle} · ${episodeCode(menu.item) || menu.item.title}` : menu.item.title}</div>
        <div className="plist">
          {rows.map((r, i) => (
            <div key={r.id} className={cx("srow", menu.row === i && "f")} style={{ top: i * 104 }}>
              <div className="slabel">{r.label}</div>
              <div className="sdesc">{r.desc}</div>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

/** Requests a title, takes a request back, or sends a failed one again: the same glass, rows and keys as the other dialogs. */
function SeerrDialog({ s }: { s: State }) {
  const glass = glassArt(s);
  const kind = glassKind(glass, dialogOverVideo(s));
  const dlg = s.seerrDlg!;
  const d = s.detail?.seerr ?? null;
  const rows = dlgRows(d, s.seerrTargets, dlg);
  const pitch = 104;
  const visible = 6;
  const first = clamp(dlg.row - (visible - 2), 0, Math.max(0, rows.length - visible));
  const shown = Math.min(rows.length, visible);
  const note = dlg.busy ? t(dlg.mode === "request" ? "Asking Seerr…" : "Working…") : dlg.error;
  const height = 140 + shown * pitch - 12 + 48 + 70;
  const title = dlg.mode === "request" ? (s.detail?.item.title ?? "") : dlg.mode === "cancel" ? t("Cancel the request?") : t("Try the request again?");
  return (
    <div className="dialog-layer">
      <div className="dialog-scrim" />
      {kind === "shell" && <GlassCanvas layer="top" />}
      <div className={cx("dialog item seerr", kindClass(kind))} style={{ height, top: Math.round((1080 - height) / 2) }}>
        {kind === "shell" && <LiquidGlass src={glass!} video={dialogOverVideo(s)} layer="top" />}
        <div className="stitle">{title}</div>
        <div className="sview" style={{ height: shown * pitch - 12, left: 40, width: 1120 }}>
          <div className="plist" style={{ transform: `translate3d(0, ${-first * pitch}px, 0)`, left: 0, top: 0 }}>
            {rows.map((r, i) => (
              <div key={r.id} className={cx("srow", dlg.row === i && "f", !r.enabled && "off")} style={{ top: i * pitch }}>
                <div className="slabel">{t(r.label)}</div>
                <div className="sdesc">{t(r.desc)}</div>
                {(r.kind === "toggle" || r.kind === "season") && <div className={cx("toggle", r.on && r.enabled && "on")}><i /></div>}
                {r.kind === "choice" && <div className="svalue">‹ {r.value} ›</div>}
              </div>
            ))}
          </div>
        </div>
        <div className={cx("sinfo", dlg.error && !dlg.busy && "bad")}>{note}</div>
      </div>
    </div>
  );
}

/** The user switch: the whole screen under liquid glass, the users as round pictures with their names. */
function UsersDialog({ s }: { s: State }) {
  const glass = glassArt(s);
  const kind = glassKind(glass, dialogOverVideo(s));
  const users = s.users?.users ?? [];
  const switching = users.find((u) => u.id === s.userSwitch);
  return (
    <div className="dialog-layer">
      {/* dimmed under the glass, as under the other dialogs, so that the names read over any picture */}
      <div className="dialog-scrim" />
      {kind === "shell" && <GlassCanvas layer="top" />}
      <div className={cx("dialog users", kindClass(kind))}>
        {kind === "shell" && <LiquidGlass src={glass!} video={dialogOverVideo(s)} layer="top" />}
        <div className="users-title">{t("Who's watching?")}</div>
        <div className="users-row">
          {users.map((u, i) => (
            <div key={u.id} className={cx("user", i === s.userIdx && "f", u.id === s.users?.current && "cur")}>
              <div className="user-face">
                <span className="initials">{initials(u.name)}</span>
                {u.image && <img src={usersApi.avatar(u.id)} alt="" onError={(e) => { e.currentTarget.style.display = "none"; }} />}
              </div>
              <div className="user-ring" />
              {u.id === s.users?.current && <div className="user-check">✓</div>}
              <div className="user-name">{u.name}</div>
            </div>
          ))}
        </div>
        <div className="users-note">{switching ? t("Switching to {name}…", { name: switching.name }) : s.usersError}</div>
      </div>
    </div>
  );
}

/** Power off or restart. */
function PowerDialog({ s }: { s: State }) {
  const glass = glassArt(s);
  const kind = glassKind(glass, dialogOverVideo(s));
  const list = powerRows(s);
  const busy = s.powerChosen ? powerChoices.find((c) => c.id === s.powerChosen) : undefined;
  // as tall as its rows (Back closes it)
  const height = 140 + Math.max(1, list.length) * 104 - 12 + 48 + (busy || !list.length ? 60 : 0);
  const messages: Record<string, string> = { poweroff: t("Shutting down…"), reboot: t("Restarting…") };
  return (
    <div className="dialog-layer">
      <div className="dialog-scrim" />
      {kind === "shell" && <GlassCanvas layer="top" />}
      <div className={cx("dialog power", kindClass(kind))} style={{ height, top: Math.round((1080 - height) / 2) }}>
        {kind === "shell" && <LiquidGlass src={glass!} video={dialogOverVideo(s)} layer="top" />}
        <div className="stitle">{t("Power")}</div>
        {busy ? (
          <div className="pbusy">{messages[busy.id]}</div>
        ) : (
          <div className="plist">
            {list.map((c) => ({ id: c.id as string, label: t(c.label), desc: t(c.desc) })).map((c, i) => (
              <div key={c.id} className={cx("srow", s.powerRow === i && "f")} style={{ top: i * 104 }}>
                <div className="slabel">{c.label}</div>
                <div className="sdesc">{c.desc}</div>
              </div>
            ))}
          </div>
        )}
        <div className="sinfo">{busy ? "" : list.length ? "" : t("The server offers no power actions.")}</div>
      </div>
    </div>
  );
}

/** The item the home screen shows: the focused card, or that of the first row while the focus is on the tabs. */
const homeFocus = (s: State): Item | undefined => {
  const row = s.zone === "tabs" ? 0 : s.row;
  return s.rows[row]?.items[s.cols[row] ?? 0];
};

/** Whose picture is behind the screen; null where there is none. */
function backdropId(s: State): string | null {
  if (s.route === "home") { const item = homeFocus(s); return item ? artOwner(item) : null; }
  if (s.route === "detail") return (s.detail?.item ?? itemById(s.detailId))?.id ?? (s.detailId || null);
  return null;
}

/** The height of a row: title, cards, the focused card's label and the gap to the next title. */
const rowHeight = (style: Row["style"]) => (style === "poster" ? 520 : 440);

function Home({ s }: { s: State }) {
  const glass = glassArt(s);
  useEffect(() => preloadGlassArt(glass), [glass]);
  const rows = s.rows;
  const focusItem = homeFocus(s);
  // a row of posters needs more height than one of landscape cards
  const tops = rows.reduce<number[]>((acc, r, i) => [...acc, i === 0 ? 0 : acc[i - 1] + rowHeight(rows[i - 1].style)], []);
  return (
    <div className="page">
      <div className="tabs">
        {tabs.map((name, i) => <div key={name} className={cx("tab", i === s.activeTab && "cur", i === s.activeTab && kindClass(glassKind(glass)), s.zone === "tabs" && s.tab === i && "focus")}>{i === s.activeTab && glassKind(glass) === "shell" && <LiquidGlass src={glass!} radius={30} />}{t(name)}</div>)}
      </div>
      {canSwitchUser(s) && (
        <div className={cx("power-btn", "user-btn", s.zone === "tabs" && s.tab === userTab && "focus")} aria-label={t("Switch user")}>
          <svg viewBox="0 0 24 24" width="34" height="34" aria-hidden><circle cx="12" cy="8.2" r="3.9" fill="none" stroke="currentColor" strokeWidth="2.2" /><path d="M4.6 20.2a7.4 7.4 0 0 1 14.8 0" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" /></svg>
        </div>
      )}
      <div className={cx("power-btn", s.zone === "tabs" && s.tab === powerTab && "focus")} aria-label="Power">
        <svg viewBox="0 0 24 24" width="34" height="34" aria-hidden><path d="M12 3v8M6.3 6.8a8 8 0 1 0 11.4 0" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" /></svg>
      </div>
      <div className="clock">{clockText()}</div>
      {focusItem ? (
        <div className="hero">
          <div className="hero-in" key={focusItem.id}>
            <Logo item={focusItem} cls={cx("logo", focusItem.kind === "episode" && "with-episode")} />
            {focusItem.kind === "episode" && <div className="ep-line">{episodeLine(focusItem)}</div>}
            <Meta item={focusItem} />
            <div className="plot">{focusItem.plot}</div>
          </div>
        </div>
      ) : (
        s.tabLoad ? (
          <div className="loading"><i className="spinner" />{t(s.activeTab === 0 ? "Loading your library…" : "Loading…")}</div>
        ) : (
          <div className="empty-tab">{t(s.tabNote || "Nothing here yet.")}</div>
        )
      )}
      <div className="rows" style={{ transform: `translate3d(0, ${-(tops[s.row] ?? 0)}px, 0)` }}>
        {rows.map((r, ri) => {
          const pitch = r.style === "poster" ? 240 : 414;
          return (
            <div className={cx("row", s.zone === "rows" && ri < s.row && "gone")} key={`${r.id}-${r.title}`} style={{ top: 600 + tops[ri] }}>
              <div className="row-title">{t(r.title)}</div>
              <div className="track" style={{ transform: `translate3d(${-s.cols[ri] * pitch}px, 0, 0)` }}>
                {r.items.map((it, i) => (
                  <Card key={it.id} item={it} style={r.style} left={i * pitch} focus={s.zone === "rows" && s.row === ri && s.cols[ri] === i} past={i < s.cols[ri]} />
                ))}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** The season selector: the tabs of the main menu in one line. It scrolls only when the focused (else the chosen) tab would
 * leave the line, and then by whole tabs; tabs cut by the right edge are hidden and an arrow says there are more. */
function SeasonTabs({ labels, cur, focus, glass }: { labels: string[]; cur: number; focus: number | null; glass: string | null }) {
  const track = useRef<HTMLDivElement>(null);
  const [view, setView] = useState<{ x: number; shown: boolean[]; more: boolean }>({ x: 0, shown: labels.map(() => true), more: false });
  const anchor = focus ?? cur;
  const key = labels.join("|");
  useLayoutEffect(() => {
    const el = track.current;
    if (!el?.parentElement) return;
    const width = el.parentElement.clientWidth;
    const tabs = Array.from(el.children) as HTMLElement[];
    const edges = tabs.map((t) => [t.offsetLeft, t.offsetLeft + t.offsetWidth] as const);
    const total = edges.length ? edges[edges.length - 1][1] : 0;
    let x = total <= width ? 0 : view.x;
    const [l, r] = edges[anchor] ?? [0, 0];
    if (l < x) x = l;
    // the first tab whose left edge lets the focused one end inside the line
    if (r > x + width) x = edges.find(([left]) => left >= r - width)?.[0] ?? l;
    const shown = edges.map(([left, right]) => left >= x && right <= x + width);
    const more = edges.some(([, right]) => right > x + width);
    if (x !== view.x || more !== view.more || shown.some((v, i) => v !== view.shown[i])) setView({ x, shown, more });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [anchor, key]);
  const kind = glassKind(glass);
  return (
    <>
      {view.x > 0 && <div className="season-more left">‹</div>}
      <div className="season-tabs">
        <div ref={track} className="season-track" style={{ transform: `translate3d(${-view.x}px, 0, 0)` }}>
          {labels.map((label, i) => {
            const isCur = i === cur;
            const isFocus = focus === i;
            return (
              <div key={label} className={cx("tab", isCur && "cur", isCur && kindClass(kind), isFocus && "focus", view.shown[i] === false && "clipped")}>
                {isCur && !isFocus && kind === "shell" && <LiquidGlass src={glass!} radius={26} />}
                {label}
              </div>
            );
          })}
        </div>
      </div>
      {view.more && <div className="season-more right">›</div>}
    </>
  );
}

function Detail({ s }: { s: State }) {
  const glass = glassArt(s);
  useEffect(() => preloadGlassArt(glass), [glass]);
  const base = itemById(s.detailId);
  if (!base) return <div className="page detail" />;
  const item = s.detail?.item ?? base;
  // a title of Seerr's has no episodes to play: its page shows where the request stands
  const isSeerr = Boolean(item.seerr);
  const sd = s.detail?.seerr ?? null;
  const isSeries = item.kind === "series" && !isSeerr;
  const sActions = isSeerr ? seerrActions(sd) : [];
  const sStatus = isSeerr ? seerrStatus(sd, s.detail?.error ? failureText(s.detail.error) : "") : null;
  const s4k = isSeerr ? seerr4kLine(sd) : null;
  const chips = isSeerr ? seasonChips(sd) : [];
  const choices = seasonChoices(s);
  const hasSeasons = isSeries && choices.length > 1;
  const curSeason = activeSeason(s);
  const seasonFocus = clamp(s.seasonTab, 0, Math.max(0, choices.length - 1));
  const cards = episodeCards(s);
  // the episode the main button plays is picked over all seasons, whichever season is chosen
  const resumeEp = resumeItem(s);
  const started = resumeEp ? (resumeEp.progress ?? 0) > 0 || (resumeEp.resumeMs ?? 0) >= 10000 : (cards[resumeEpisode(s)]?.progress ?? 0) > 0;
  const resuming = !isSeries && (item.resumeMs ?? 0) >= 10000;
  const label = isSeries ? [t(started ? "Resume" : "Play"), resumeEp ? episodeCode(resumeEp) : ""].filter(Boolean).join(" ") : resuming ? `${t("Resume")} ${fmtClock(item.resumeMs ?? 0)}` : t("Play");
  const people = s.detail?.item.people ?? [];
  // the cast row: under the buttons, or under the episodes of a series, where the page moves up to show it
  const episodesTop = hasSeasons ? 706 : 636;
  const castTop = isSeries ? episodesTop + 350 : isSeerr ? 800 : 640;
  const lift = s.detailZone === "cast" ? Math.max(0, castTop + CAST_HEIGHT - 1010) : 0;
  return (
    <div className="page detail">
      <div className="clock">{clockText()}</div>
      <div className="page-in" key={item.id}>
        <div className="detail-body" style={{ transform: `translate3d(0, ${-lift}px, 0)` }}>
          <Logo item={item} cls="logo" />
          <div className="meta">
            <span>{isSeries ? `${t("{n} episodes", { n: s.detail?.episodes.length || cards.length })}  ·  ${[item.year, item.genres.slice(0, 2).join(" / ")].filter(Boolean).join("  ·  ")}` : metaLine(item)}</span>
            {item.officialRating && <span className="badge">{item.officialRating}</span>}
          </div>
          <div className="meta marks">
            {item.rating != null && !item.ratings?.imdb && <span className="rating"><b>★</b>{item.rating.toFixed(1)}</span>}
            <ScoreChips item={item} />
            <Marks item={item} />
          </div>
          <div className="plot">{item.plot}</div>
          <div className="pills" style={{ left: 110, top: 516 }}>
            {isSeerr ? sActions.map((a, i) => (
              <div key={a.id} className={cx("pill", kindClass(glassKind(glass)), s.detailZone === "button" && clamp(s.detailBtn, 0, sActions.length - 1) === i && "f")}>{glassKind(glass) === "shell" && <LiquidGlass src={glass!} radius={40} />}{t(a.label)}</div>
            )) : <div className={cx("pill", kindClass(glassKind(glass)), s.detailZone === "button" && s.detailBtn === 0 && "f")}>{glassKind(glass) === "shell" && <LiquidGlass src={glass!} radius={40} />}<span className="tri" />{label}</div>}
            {!isSeerr && restartTarget(s) && <div className={cx("pill", kindClass(glassKind(glass)), s.detailZone === "button" && s.detailBtn === 1 && "f")}>{glassKind(glass) === "shell" && <LiquidGlass src={glass!} radius={40} />}<span className="tri" />{t("Play from the beginning")}</div>}
          </div>
          {isSeerr && sStatus && (
            <div className="seerr-status" style={{ left: 110, top: 626 }}>
              <div className={cx("sline", sStatus.tone)}>{sStatus.text}</div>
              {sStatus.progress != null && <div className="sbar"><i style={{ transform: `scaleX(${sStatus.progress / 100})` }} /></div>}
              {s4k && <div className="sline sub">{s4k}</div>}
              {chips.length > 0 && <div className="schips">{chips.map((c) => <span key={c.label} className={cx("schip", c.state)}>{c.label}{c.state === "available" ? " ✓" : c.state === "none" ? "" : " …"}</span>)}</div>}
            </div>
          )}
          {hasSeasons && (
            <SeasonTabs labels={choices.map((c) => (c === "all" ? t("All seasons") : t("Season {n}", { n: c })))} cur={Math.max(0, choices.indexOf(curSeason ?? "all"))}
              focus={s.detailZone === "seasons" ? seasonFocus : null} glass={glass} />
          )}
          {isSeries && (
            <>
              <div className="rows" style={{ top: 0 }}>
                <div className="row" style={{ top: episodesTop }}>
                  <div className="track" style={{ transform: `translate3d(${-s.ep * 414}px, 0, 0)`, top: 0 }}>
                    {cards.map((e, i) => (
                      <Card key={e.key} style="landscape" left={i * 414} focus={s.detailZone === "episodes" && s.ep === i} past={i < s.ep}
                        item={{ ...item, id: e.id === s.detailId ? item.id : e.id, title: e.title, progress: e.progress, played: e.played, unwatched: undefined, genres: [], year: null, plot: "", badges: [], rating: null, runtimeMin: null,
                          kind: "episode", subtitle: e.subtitle } as Item & { subtitle: string }} />
                    ))}
                  </div>
                </div>
              </div>
            </>
          )}
          {people.length > 0 && <CastRow people={people} top={castTop} index={clamp(s.castIdx, 0, people.length - 1)} focused={s.detailZone === "cast"} />}
        </div>
      </div>
    </div>
  );
}

/** The cast row: its height from the title to the role under the pictures, and the room of one person. */
const CAST_HEIGHT = 303;
const CAST_PITCH = 200;
/** People that fit between the margins (1700 px) before the row moves. */
const CAST_VISIBLE = 8;

/** What a person did: the character of an actor, the job of a director or a producer. */
export function personRole(p: Person): string {
  if (p.kind === "director") return t("Director");
  if (p.kind === "producer") return t(p.role || "Producer");
  return p.role || t(p.kind === "gueststar" ? "Guest star" : "Actor");
}

const initials = (name: string) => name.split(/\s+/).filter(Boolean).map((w) => w[0]).filter((_, i, all) => i === 0 || i === all.length - 1).join("").toUpperCase();

/** Cast and crew as round pictures with name and role; the row moves only when the focus would leave it, like the season tabs. */
function CastRow({ people, top, index, focused }: { people: Person[]; top: number; index: number; focused: boolean }) {
  const first = clamp(index - (CAST_VISIBLE - 1), 0, Math.max(0, people.length - CAST_VISIBLE));
  return (
    <div className="cast" style={{ top }}>
      <div className="row-title">{t("Cast & Crew")}</div>
      <div className="cast-track" style={{ transform: `translate3d(${-first * CAST_PITCH}px, 0, 0)` }}>
        {people.map((p, i) => (
          <div key={`${p.kind}-${p.id}`} className={cx("person", focused && i === index && "focus", i < first && "past")} style={{ left: i * CAST_PITCH }}>
            <div className="person-face">
              <span className="initials">{initials(p.name)}</span>
              {p.image && <img src={art(p.id, "person.jpg")} alt="" onError={(e) => { e.currentTarget.style.display = "none"; }} />}
            </div>
            <div className="person-ring" />
            <div className="person-name">{p.name}</div>
            <div className="person-role">{personRole(p)}</div>
          </div>
        ))}
      </div>
    </div>
  );
}

/** How far a picture subtitle (PGS, VobSub) moves up so that it ends above the prompt and the controls, as the text subtitles
 * do: their lowest line is 640 with the controls and a prompt, 750 with the controls, 870 with a prompt. A picture higher up stays. */
export function pictureLift(image: { y: number; height: number; canvasH: number }, osd: boolean, prompt: boolean): number {
  const bottom = ((image.y + image.height) / image.canvasH) * 1080;
  const limit = osd ? (prompt ? 630 : 740) : prompt ? 870 : Infinity;
  return Math.max(0, Math.ceil(bottom - limit));
}

const hms = (sec: number) => {
  const t = Math.max(0, Math.round(sec));
  const h = Math.floor(t / 3600), m = Math.floor((t % 3600) / 60), x = t % 60;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}:${String(x).padStart(2, "0")}`;
};

function Player({ s }: { s: State }) {
  const item = itemById(s.detailId) ?? { id: s.detailId, kind: "movie", title: "", year: null, rating: null, runtimeMin: null, genres: [], plot: "", badges: [] } as Item;
  const live = s.live;
  const total = live?.durationMs ? live.durationMs / 1000 : 3720;
  const stateLabel = live
    ? t({ idle: "", loading: "Loading…", playing: "Playing", paused: "Paused", ended: "Ended", error: live.message ?? "Error" }[live.state])
    : s.playing ? "Playing" : "Paused";
  const endsAt = formatTime(new Date(Date.now() + (1 - s.pos) * total * 1000));
  const iconOf: Record<string, string> = { stop: "stop", chapters: "chapters", back10: "back10", play: s.playing ? "pause" : "play", fwd30: "fwd30", subtitles: "subtitles", audio: "audio", settings: "settings", moon: "moon", info: "info" };
  const geo: Record<string, { size: 72 | 84 | 104; left: number; top: number }> = {
    stop: { size: 72, left: 110, top: 768 }, chapters: { size: 72, left: 196, top: 768 },
    back10: { size: 84, left: 798, top: 762 }, play: { size: 104, left: 908, top: 752 }, fwd30: { size: 84, left: 1038, top: 762 },
    // the last button ends at 1810, where the progress bar and the time end (110 from the right edge)
    subtitles: { size: 72, left: 1394, top: 768 }, audio: { size: 72, left: 1480, top: 768 }, settings: { size: 72, left: 1566, top: 768 },
    moon: { size: 72, left: 1652, top: 768 }, info: { size: 72, left: 1738, top: 768 },
  };
  const menuList = s.menu ? menuRows(s.menu, menuContext(s)) : [];
  const visibleRows = 5;
  const menuPitch = 96;
  const menuGap = 12;
  const menuFirst = clamp(s.menuIdx - (visibleRows - 2), 0, Math.max(0, menuList.length - visibleRows));
  const shownRows = Math.max(1, Math.min(visibleRows, menuList.length));
  const menuViewHeight = shownRows * menuPitch - menuGap;
  const menuScrollable = menuList.length > visibleRows;
  const prompt = currentPrompt(s);
  // the language of the sound that plays, as the file names it (GER, ENG)
  const playingLanguage = live?.audioTracks?.find((a) => a.id === live.audioTrack)?.language;
  const audioLanguage = playingLanguage && playingLanguage !== "und" ? playingLanguage.toUpperCase() : null;
  return (
    <div className="page player">
      {!params.get("video") && (
        <div className="backdrop"><img className="layer on" src={art(item.id, "backdrop.jpg")} alt="" /><div className="dim" /></div>
      )}
      {live?.note && (
        <div className="note">
          <div className="word">{live.note}</div>
          <div className="swatches">{["#ff0000", "#ff8000", "#ffff00", "#00ff00", "#00ffff", "#0000ff", "#ff00ff", "#ffffff", "#808080"].map((c) => <i key={c} style={{ background: c }} />)}</div>
        </div>
      )}
      {live?.subtitle && (
        <div className={cx("subtitle-line", `size-${(s.settings ?? defaultSettings).subtitleSize}`, s.osd && "raised", Boolean(prompt) && !s.menu && "prompted")}>
          {live.subtitle.split("\n").map((line, i) => <div key={i}>{line}</div>)}
        </div>
      )}
      {live?.subtitleImage && (
        <div className="subtitle-picture" style={{ transform: `translate3d(0, ${-pictureLift(live.subtitleImage, s.osd, Boolean(prompt) && !s.menu)}px, 0)` }}>
          <img
            key={live.subtitleImage.id}
            src={`/api/player/subtitle/${live.subtitleImage.id}`}
            alt=""
            style={{
              left: `${(live.subtitleImage.x / live.subtitleImage.canvasW) * 100}%`,
              top: `${(live.subtitleImage.y / live.subtitleImage.canvasH) * 100}%`,
              width: `${(live.subtitleImage.width / live.subtitleImage.canvasW) * 100}%`,
              height: `${(live.subtitleImage.height / live.subtitleImage.canvasH) * 100}%`,
            }}
          />
        </div>
      )}
      {prompt && !s.menu && (() => {
        const kind = glassKind(glassSupported() ? "" : null, true);
        const focused = !s.osd || s.pzone === "prompt";
        return (
          <div className={cx("pill", "player-prompt", s.osd && "raised", kindClass(kind), focused && "f")}>
            {kind === "shell" && !focused && <LiquidGlass src="" video radius={40} />}
            <span className="tri" />
            {t(prompt.label)}
          </div>
        );
      })()}
      <div className={cx("osd", !s.osd && "hidden")}>
        <div className="scrim-top" style={{ height: 320 }} />
        <div className="scrim-bottom" style={{ top: 640, height: 440 }} />
        <div className="top">
          <Logo item={item} cls="title-logo" />
          <div className="subtitle">{item.kind === "series" ? playingEpisodeLine(s) : metaLine(item)}</div>
          <div className="clock">{clockText()}</div>
          <div className="endtime">{t("Ends at")} {endsAt}</div>
        </div>
        <div className="bottom">
          {transport.map((b, i) => {
            const g = geo[b];
            return <GlassButton key={b} size={g.size} left={g.left} top={g.top} icon={iconOf[b]} iconSize={b === "play" ? 48 : 40}
              focused={s.pzone === "transport" && s.pidx === i} />;
          })}
          <div className="state"><span className="tri" style={{ width: 38, height: 38, margin: "0 -8px", background: "var(--text)", WebkitMask: "url(/glass/play.png) center / 38px no-repeat", mask: "url(/glass/play.png) center / 38px no-repeat" }} />{stateLabel}</div>
          <div className="badges">
            {playerMarks(live, s.playItem ?? item, item.badges.length ? item.badges : ["4K", "HDR10", "EAC3 ATMOS 5.1"]).map((m, i) => <MarkView key={i} mark={m} />)}
            {audioLanguage && <span className="badge">{audioLanguage}</span>}
          </div>
          <div className={cx("bar", s.pzone === "scrub" && "f")} style={{ ["--p" as string]: s.pos, ["--c" as string]: Math.min(1, s.pos + 0.06), ["--tr" as string]: live?.state === "playing" ? "500ms" : "260ms" }}>
            <div className="cache" /><div className="fill" /><div className="nib" style={{ transform: `translate3d(${s.pos * 1700}px, 0, 0)` }} />
          </div>
          <div className="times" style={{ left: 110 }}>{hms(s.pos * total)}</div>
          <div className="times" style={{ right: 110 }}>-{hms((1 - s.pos) * total)}</div>
        </div>
        {s.menu === "info" && <InfoWindow rows={menuList} top={s.menuIdx} />}
        {s.menu && s.menu !== "info" && (() => {
          const kind = glassKind(glassSupported() ? "" : null, true);
          return (
          <div className={cx("menu", menuScrollable && "scrollable", kindClass(kind))} key={s.menu} style={{ height: 84 + menuViewHeight + 24 }}>
            {kind === "shell" && <LiquidGlass src="" video radius={36} tick={shownRows} />}
            <div className="head">{menuTitle(s.menu)}</div>
            {menuList.length === 0 && <div className="empty">{t(s.menu === "chapters" ? "This file has no chapters." : "Nothing to show.")}</div>}
            <div className="menu-view" style={{ top: 84, height: menuViewHeight }}>
              <div className="menu-list" style={{ transform: `translate3d(0, ${-menuFirst * menuPitch}px, 0)` }}>
                {menuList.map((r, i) => (
                  <div key={r.id} className={cx("row-item", s.menuIdx === i && "f", r.check && "checked", !r.detail && "solo", !r.enabled && !r.adjust && "off")} style={{ top: i * menuPitch }}>
                    <div className="lang">{r.label}</div>
                    {r.detail && <div className="detail-t">{r.detail}</div>}
                    {r.check && <div className="check" />}
                  </div>
                ))}
              </div>
            </div>
            <Scrollbar total={menuList.length} visible={visibleRows} offset={menuFirst} top={84} track={menuViewHeight} />
          </div>
          );
        })()}
      </div>
    </div>
  );
}

/* ---------------------------------------------------------------- app */

const params = new URLSearchParams(location.search);

/** Deterministic key sequence for screenshots and the on-device measurement (`?demo=1`). */
const demoKeys = ["ArrowRight", "ArrowRight", "ArrowDown", "ArrowRight", "ArrowDown", "ArrowRight", "ArrowUp", "ArrowUp", "ArrowLeft",
  "ArrowDown", "Enter", "ArrowDown", "ArrowRight", "ArrowRight", "ArrowUp", "Enter", "ArrowRight", "ArrowRight", "ArrowRight", "Enter", "Enter",
  "ArrowRight", "Enter", "Enter", "Escape", "Escape", "Escape", "Escape", "Escape"];

/** A state to start in, given by ?stateFrom= (see main.tsx); ?state= gives one in the address. */
let startState: Partial<State> | null = null;
export function setStartState(state: Partial<State>) {
  startState = state;
}

/** The volume keys go to the receiver or the TV over HDMI-CEC (the server sends them); the screens leave them alone, so that
 * they neither bring up the player controls nor count as a key that keeps them. */
export const isVolumeKey = (key: string) => /^(Audio)?Volume(Up|Down|Mute)$/.test(key);

/** When the last key reached the page: the latency probe measures from it to the second frame after a dialog is on the page (?probe=1). */
let keyAt = 0;

export function App() {
  const [s, dispatch] = useReducer(reducer, undefined, () => {
    const start = params.get("state");
    if (startState) return { ...initialState(), ...startState };
    return start ? { ...initialState(), ...JSON.parse(decodeURIComponent(start)) } : initialState();
  });
  const [scale, setScale] = useState(1);
  /** Counts the keys, so that the time the controls of the player stay starts again with each. */
  const [keySeq, setKeySeq] = useState(0);
  /** The receiver's volume, shown for two seconds after it changes (HDMI-CEC "Volume on screen"). */
  const [volume, setVolume] = useState<{ level: number; muted: boolean } | null>(null);
  const volumeTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  // ?probe=1: the state is posted to /telemetry at most every 300 ms while it changes (the player changes it several times a
  // second), so that a test can render the same state elsewhere (tools/wpe/render_check.py)
  const probe = useRef<{ seq: number; timer: ReturnType<typeof setTimeout> | null }>({ seq: 0, timer: null });
  useEffect(() => {
    if (!params.get("probe") || probe.current.timer) return;
    probe.current.timer = setTimeout(() => {
      probe.current.timer = null;
      probe.current.seq += 1;
      void fetch("/telemetry", { method: "POST", body: JSON.stringify({ probe: probe.current.seq, state: stateRef.current }) }).catch(() => {});
    }, 300);
  }, [s]);

  // the boot animation plays when the page is opened fresh, not when it is reloaded for a display mode or in a test
  const [splash, setSplash] = useState(() => !params.get("state") && !params.get("stateFrom") && !params.get("still") && !params.get("demo") && !params.get("nosplash"));
  const demoIdx = useRef(0);
  const delayTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const stateRef = useRef(s);
  stateRef.current = s;

  // the clocks are drawn when the screen is drawn: a screen that waits (a pause, an idle home) is drawn again every 15 seconds
  const [, setBeat] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => setBeat((n) => n + 1), 15000);
    return () => clearInterval(timer);
  }, []);

  // the screens are drawn in the language, zone and formats of the settings (the zone of the box until they are chosen)
  const chosen = s.settings ?? defaultSettings;
  setLocale({ language: chosen.language, timezone: chosen.timezone || s.locale?.systemTimezone || "", timeFormat: chosen.timeFormat, dateFormat: chosen.dateFormat });

  // the settings and the zones are read when the page opens, so that the first screen is already in the right language
  useEffect(() => {
    let cancelled = false;
    void Promise.all([settingsApi.get(), settingsApi.locale()]).then(([settings, locale]) => {
      if (cancelled) return;
      dispatch({ type: "set", patch: { locale, ...(settings && !stateRef.current.settings ? { settings } : {}) } });
    });
    return () => { cancelled = true; };
  }, []);

  useEffect(() => {
    const fit = () => setScale(Math.min(innerWidth / 1920, innerHeight / 1080));
    fit();
    addEventListener("resize", fit);
    const key = (e: KeyboardEvent) => { if (isVolumeKey(e.key)) return; keyAt = performance.now(); setKeySeq((n) => n + 1); dispatch({ type: "key", key: e.key }); e.preventDefault(); };
    addEventListener("keydown", key);
    // game controllers: the server reads them and streams their keys
    const pad = params.get("still") ? null : new EventSource(`${import.meta.env.BASE_URL}api/input`);
    if (pad) pad.onmessage = (e) => { if (isVolumeKey(e.data)) return; keyAt = performance.now(); setKeySeq((n) => n + 1); dispatch({ type: "key", key: e.data }); };
    pad?.addEventListener("text", (e) => { try { dispatch({ type: "text", text: JSON.parse((e as MessageEvent<string>).data) as string }); } catch { /* not a text */ } });
    pad?.addEventListener("volume", (e) => {
      try {
        const v = JSON.parse((e as MessageEvent<string>).data) as { level: number; muted: boolean };
        setVolume(v);
        if (volumeTimer.current) clearTimeout(volumeTimer.current);
        volumeTimer.current = setTimeout(() => setVolume(null), 2000);
      } catch { /* not a volume */ }
    });
    // the playback position moves four times a second; a transition on the bar smooths it
    let last = performance.now();
    const clock = setInterval(() => { const now = performance.now(); dispatch({ type: "tick", dt: (now - last) / 1000 }); last = now; }, 250);
    return () => { removeEventListener("resize", fit); removeEventListener("keydown", key); pad?.close(); clearInterval(clock); };
  }, []);

  // the phone remote follows the text entry: it opens its own field while this one is open, and raises its keyboard from the
  // tap that opens one (iOS only focuses a field from a touch). A secret reports no text.
  const kbLabel = s.kb?.label, kbText = s.kb?.text, kbSecret = s.kb?.secret;
  const entryNext = !s.kb && reducer(s, { type: "key", key: "Enter" }).kb !== null;
  // a page the phone should open: the MDBList sign-in while it waits
  const pendingLogin = s.dialog === "settings" && s.settingsPage === "mdblist" ? s.mdblist?.login : null;
  const handoffUrl = pendingLogin && !pendingLogin.error ? pendingLogin.verificationUriComplete : null;
  useEffect(() => {
    if (params.get("still")) return;
    const kb = kbLabel === undefined ? null : { label: kbLabel, text: kbSecret ? "" : kbText ?? "", secret: !!kbSecret };
    const link = handoffUrl ? { label: t("Sign in to MDBList"), url: handoffUrl } : null;
    void fetch(`${import.meta.env.BASE_URL}api/ui`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ kb, entryNext, link }) }).catch(() => undefined);
  }, [kbLabel, kbText, kbSecret, entryNext, handoffUrl]);

  // Play starts a session on the server; the screen follows its status and leaving it stops the session. A still page (a
  // reference render of a state, see tools/wpe/render_check.py) shows the status it was given and starts nothing.
  useEffect(() => {
    if (s.route !== "player" || params.get("still")) return;
    let cancelled = false;
    const fromStart = stateRef.current.fromStart;
    if (fromStart) dispatch({ type: "set", patch: { fromStart: false } });
    void api.play(s.playId || s.detailId, s.detailId, fromStart).then((status) => {
      if (!cancelled && status) dispatch({ type: "set", patch: { live: status } });
    });
    const poll = setInterval(async () => {
      const status = await api.player();
      if (cancelled || !status) return;
      // the session is gone (the sleep timer stopped it): back to the details
      if (status.state === "idle") {
        if (stateRef.current.live && stateRef.current.live.state !== "idle") dispatch({ type: "set", patch: { route: "detail", live: null } });
        return;
      }
      // the file is over: back to the detail screen, which also stops the session
      if (status.state === "ended") { dispatch({ type: "set", patch: { route: "detail" } }); return; }
      dispatch({ type: "set", patch: { live: status, pos: status.durationMs ? Math.min(1, (status.positionMs ?? 0) / status.durationMs) : 0 } });
    }, 300);
    return () => {
      cancelled = true;
      clearInterval(poll);
      // when advancing to the next episode while staying on the player route, api.play() replaces the session atomically
      if (stateRef.current.route !== "player") void api.stop();
      dispatch({ type: "set", patch: { live: null } });
    };
  }, [s.route, s.detailId, s.playId]);

  // the controls of the player go ten seconds after the last key, unless a window of the player is open
  useEffect(() => {
    if (s.route !== "player" || !s.osd || s.menu || params.get("still")) return;
    const timer = setTimeout(() => dispatch({ type: "idle" }), OSD_IDLE_MS);
    return () => clearTimeout(timer);
  }, [s.route, s.osd, s.menu, keySeq]);

  // whether the user switch can switch: read when the page opens, each time the switch opens, and again and again, because
  // at boot the page asks before the server reaches Jellyfin (every 20 seconds until it can, then every 5 minutes)
  const canSwitch = Boolean(s.users?.available);
  useEffect(() => {
    if (params.get("still")) return;
    let cancelled = false;
    const load = () => void usersApi.status().then((users) => { if (!cancelled && users) dispatch({ type: "set", patch: { users } }); });
    load();
    const timer = setInterval(load, canSwitch ? 300000 : 20000);
    return () => { cancelled = true; clearInterval(timer); };
  }, [s.dialog === "users", canSwitch]);

  // a chosen user is sent to the server, which answers once that user's library is there; the home screen then starts anew
  useEffect(() => {
    const id = s.userSwitch;
    if (!id) return;
    void usersApi.switchTo(id).then((result) => {
      if (!result.ok) { dispatch({ type: "set", patch: { userSwitch: null, usersError: result.error } }); return; }
      dispatch({ type: "set", patch: {
        users: result.data, userSwitch: null, dialog: null, route: "home", detail: null, detailId: "",
        rows: [], cols: [], row: 0, tab: 0, activeTab: 0, zone: "tabs", search: "", tabLoad: { tab: "home", q: "" },
      } });
    });
  }, [s.userSwitch]);

  // after half an hour without a key and without playback the user switch opens by itself
  useEffect(() => {
    if (!s.users?.available || s.route === "player" || s.dialog !== null || s.kb || params.get("still") || params.get("demo")) return;
    const timer = setTimeout(() => dispatch({ type: "set", patch: openUsers(stateRef.current) }), USER_IDLE_MS);
    return () => clearTimeout(timer);
  }, [keySeq, s.route, s.dialog, s.kb, s.users?.available]);

  // the settings dialog reads the settings, the capabilities of the display and the receiver, the account and the scores when it opens
  useEffect(() => {
    if (s.dialog !== "settings") return;
    let cancelled = false;
    const health = fetch(`${import.meta.env.BASE_URL}api/health`).then((r) => r.json() as Promise<{ version?: string; items?: number }>).catch(() => null);
    void Promise.all([settingsApi.get(), settingsApi.display(), accountApi.status(), ratingsApi.status(), health, mdblistApi.status(), seerrApi.status()]).then(([settings, display, account, ratings, h, mdblist, seerr]) => {
      if (!cancelled) dispatch({ type: "set", patch: { settings: settings ?? s.settings ?? defaultSettings, display: display ?? defaultDisplay, account, ratings, mdblist, seerr, about: h?.version ? { version: h.version, items: h.items ?? 0 } : null } });
    });
    return () => { cancelled = true; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s.dialog]);

  // the home screen shows the rows as the server has them now: after leaving a title and every half minute
  const hasRows = s.rows.length > 0;
  useEffect(() => {
    if (s.route !== "home") return;
    let cancelled = false;
    const reload = () => {
      const now = stateRef.current;
      if (now.tabLoad || now.dialog || now.kb || now.activeTab >= tabIds.length) return;
      const tab = now.activeTab;
      void loadTabRows(tabIds[tab], tabIds[tab] === "search" ? now.search : "").then((loaded) => {
        // a tab chosen meanwhile, or no answer because the server is away, leaves the rows as they are
        if (!cancelled && loaded && stateRef.current.activeTab === tab && !stateRef.current.tabLoad) dispatch({ type: "rows", rows: loaded });
      });
    };
    reload();
    // while the screen has no rows yet it asks every five seconds
    const timer = setInterval(reload, hasRows ? 30000 : 5000);
    return () => { cancelled = true; clearInterval(timer); };
  }, [s.route, hasRows]);

  // a tab asks the server for its rows; an empty answer leaves the focus on the tabs and says why
  useEffect(() => {
    if (!s.tabLoad) return;
    let cancelled = false;
    let retry: ReturnType<typeof setTimeout> | undefined;
    const { tab, q } = s.tabLoad;
    void loadTabRows(tab, q).then((loaded) => {
      if (cancelled) return;
      // the server cannot answer yet (after a boot): the screen keeps loading and asks again
      if (loaded === null) {
        retry = setTimeout(() => { if (stateRef.current.tabLoad) dispatch({ type: "set", patch: { tabLoad: { tab, q } } }); }, 3000);
        return;
      }
      // the focus moves into the rows only when it is still on the tab that loads; a user who went elsewhere keeps it
      const now = stateRef.current;
      const stillOnTabs = now.zone === "tabs" && now.tab === now.activeTab && now.route === "home" && now.dialog === null;
      dispatch({ type: "set", patch: {
        rows: loaded, row: 0, cols: loaded.map(() => 0), tabLoad: null,
        zone: loaded.length && stillOnTabs ? "rows" : stateRef.current.zone,
        tabNote: loaded.length ? "" : tab === "search" ? t("No titles match “{q}”.", { q }) : tab === "favourites" ? "No favourites yet." : "Nothing here yet.",
      } });
    });
    return () => { cancelled = true; clearTimeout(retry); };
  }, [s.tabLoad]);

  // the power dialog asks the server which actions it offers
  useEffect(() => {
    if (s.dialog !== "power") return;
    let cancelled = false;
    void powerApi.actions().then((actions) => { if (!cancelled) dispatch({ type: "set", patch: { powerActions: actions } }); });
    return () => { cancelled = true; };
  }, [s.dialog]);

  // a watched flag chosen in the context menu is sent once; the screen shows it at once
  useEffect(() => {
    const req = s.watchReq;
    if (!req) return;
    dispatch({ type: "set", patch: { watchReq: null } });
    dispatch({ type: "watched", id: req.id, watched: req.watched });
    void api.watched(req.id, req.watched);
  }, [s.watchReq]);

  // an action chosen in the power dialog is sent once; the dialog stays up with its message while the box goes down
  useEffect(() => {
    if (!s.powerChosen) return;
    void powerApi.run(s.powerChosen).then((result) => {
      if (!result.ok) dispatch({ type: "set", patch: { powerChosen: "", dialog: null } });
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s.powerChosen]);

  // the details screen asks the server for the tracks, the scores and the episodes of its title
  useEffect(() => {
    if (s.route !== "detail" || !s.detailId) return;
    let cancelled = false;
    const load = () => void loadDetail(s.detailId).then((detail) => {
      if (cancelled || !detail) return;
      // a Seerr title that the library has opens the library's own page: the same Play and Resume as any title of it
      if (detail.libraryId) dispatch({ type: "set", patch: { detailId: detail.libraryId, detail: null, detailZone: "button", detailBtn: 0 } });
      else dispatch({ type: "set", patch: { detail } });
    });
    load();
    // a title that is on its way shows how far it is: read again every fifteen seconds
    const timer = isSeerrId(s.detailId) ? setInterval(() => { if (!stateRef.current.dialog) load(); }, 15000) : undefined;
    return () => { cancelled = true; clearInterval(timer); };
  }, [s.route === "detail", s.detailId]);

  // what the page of a Seerr title was asked to do (a button, the menu) waits for the page to be read
  useEffect(() => {
    if (!s.seerrAction || s.route !== "detail") return;
    if (s.detail?.seerr && seerrId(s.detail.seerr.kind, s.detail.seerr.tmdbId) === s.detailId) dispatch({ type: "set", patch: seerrPerform(stateRef.current, s.seerrAction) });
  }, [s.seerrAction, s.detail, s.route, s.detailId]);

  // the request dialog reads the servers Seerr sends requests to: whether there is a 4K one, and the profiles to choose from
  const dlgKind = s.dialog === "seerr" && s.seerrDlg?.mode === "request" ? s.detail?.seerr?.kind ?? null : null;
  useEffect(() => {
    if (!dlgKind) return;
    let cancelled = false;
    void seerrApi.targets(dlgKind).then((result) => { if (!cancelled && result.ok) dispatch({ type: "set", patch: { seerrTargets: result.data } }); });
    return () => { cancelled = true; };
  }, [dlgKind]);

  // a request, a cancel or a retry that was chosen is sent once; the page is read again for what Seerr made of it
  const dlgBusy = s.dialog === "seerr" && s.seerrDlg?.busy === true;
  useEffect(() => {
    const now = stateRef.current;
    const dlg = now.seerrDlg;
    const d = now.detail?.seerr;
    if (!dlgBusy || !dlg || !d) return;
    const target = dlg.mode === "request" ? null : requestFor(d, dlg.mode);
    const call = dlg.mode === "request" ? seerrApi.request(requestBody(d, dlg)) : target ? (dlg.mode === "cancel" ? seerrApi.cancel(target.id) : seerrApi.retry(target.id)) : null;
    if (!call) { dispatch({ type: "set", patch: { seerrDlg: { ...dlg, busy: false, error: t("That request is gone.") } } }); return; }
    void call.then((result) => {
      if (!result.ok) { dispatch({ type: "set", patch: { seerrDlg: { ...dlg, busy: false, error: failureText(result.error) } } }); return; }
      forgetSeerrSearches();
      dispatch({ type: "set", patch: { dialog: null, seerrDlg: null } });
      void loadDetail(stateRef.current.detailId).then((detail) => { if (detail) dispatch({ type: "set", patch: { detail } }); });
    });
  }, [dlgBusy]);

  // a sign-in or sign-out is sent to the server once; the password and the token are cleared as soon as they are sent
  useEffect(() => {
    if (!s.act) return;
    const act = s.act;
    // the MDBList account: the answer is the new state of the account
    if (act === "seerrSave" || act === "seerrTest" || act === "seerrForget") {
      const st = stateRef.current;
      dispatch({ type: "set", patch: { act: null, notice: act === "seerrForget" ? "" : t("Connecting…"), ...(act === "seerrSave" ? { form: { ...st.form, seerrKey: "" } } : {}) } });
      const call = act === "seerrSave" ? seerrApi.setKey(st.form.seerrUrl || st.seerr?.url || "", st.form.seerrKey) : act === "seerrTest" ? seerrApi.test() : seerrApi.forget();
      void call.then((result) => {
        forgetSeerrSearches();
        if (!result.ok) { dispatch({ type: "set", patch: { notice: failureText(result.error) } }); return; }
        const data = result.data;
        dispatch({ type: "set", patch: { seerr: data, notice: act === "seerrForget" ? t("Disconnected from Seerr.") : t("Connected as {user}.", { user: data.user ?? "?" }) } });
      });
      return;
    }
    if (act === "mdblistLogin" || act === "mdblistCancel" || act === "mdblistLogout") {
      dispatch({ type: "set", patch: { act: null } });
      const call = act === "mdblistLogin" ? mdblistApi.login() : act === "mdblistCancel" ? mdblistApi.cancel() : mdblistApi.logout();
      void call.then((result) => {
        if (result.ok) dispatch({ type: "set", patch: { mdblist: result.data, ...(act === "mdblistLogout" ? { notice: t("Disconnected from MDBList.") } : {}) } });
        else dispatch({ type: "set", patch: { notice: result.error } });
      });
      return;
    }
    const address = s.form.url || s.account?.url || "";
    const request =
      act === "login" ? accountApi.login(address, s.form.user, s.form.password)
      : act === "token" ? accountApi.token(address, s.form.token, s.form.user)
      : act === "saveKey" ? ratingsApi.setKey(s.form.omdbKey)
      : act === "forgetKey" ? ratingsApi.forget()
      : accountApi.logout();
    dispatch({ type: "set", patch: { act: null, form: { ...s.form, password: "", token: "", omdbKey: "" } } });
    void request.then((result) => {
      if (act === "saveKey" || act === "forgetKey") {
        if (result.ok) dispatch({ type: "set", patch: { ratings: result.data as RatingsStatus, notice: act === "saveKey" ? "Key saved. The scores are being fetched." : "Key forgotten." } });
        else dispatch({ type: "set", patch: { notice: result.error } });
        return;
      }
      const account = result as { ok: true; data: AccountData } | { ok: false; error: string };
      if (account.ok) dispatch({ type: "set", patch: { account: account.data, notice: act === "logout" ? t("Signed out.") : t("Signed in as {user}.", { user: account.data.user ?? "?" }) } });
      else dispatch({ type: "set", patch: { notice: account.error } });
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s.act]);

  // while the MDBList sign-in waits, its state is read every two seconds; once signed in, the ratings page shows again
  const signingIn = s.dialog === "settings" && s.settingsPage === "mdblist";
  useEffect(() => {
    if (!signingIn) return;
    const timer = setInterval(() => {
      void mdblistApi.status().then((mdblist) => {
        if (!mdblist || stateRef.current.settingsPage !== "mdblist") return;
        if (mdblist.connected) dispatch({ type: "set", patch: { mdblist, settingsPage: "ratings", setRow: 3, notice: t("Connected to MDBList. The scores of TV shows come when you open them.") } });
        else dispatch({ type: "set", patch: { mdblist } });
      });
    }, 2000);
    return () => clearInterval(timer);
  }, [signingIn]);

  // a changed setting is sent to the server once
  useEffect(() => {
    if (!s.save) return;
    void settingsApi.set(s.save);
    dispatch({ type: "set", patch: { save: null } });
  }, [s.save]);

  // the player screen reads the settings its menus show and the details of what plays (chapters, tracks)
  useEffect(() => {
    if (s.route !== "player") return;
    let cancelled = false;
    void settingsApi.get().then((settings) => { if (!cancelled && settings) dispatch({ type: "set", patch: { settings } }); });
    const id = s.playId || s.detailId;
    void loadDetail(id).then((detail) => { if (!cancelled && detail) dispatch({ type: "set", patch: { playItem: detail.item, nextEpisode: detail.nextEpisode ?? null } }); });
    return () => { cancelled = true; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s.route, s.playId]);

  // a choice in a player menu is sent to the server once
  useEffect(() => {
    const cmd = s.playerCmd;
    if (!cmd) return;
    dispatch({ type: "set", patch: { playerCmd: null } });
    const apply = (status: PlayerStatus | null) => { if (status) dispatch({ type: "set", patch: { live: { ...(stateRef.current.live ?? { state: "playing" }), ...status } } }); };
    if (cmd.type === "audio") void api.audio(cmd.id).then(apply);
    else if (cmd.type === "subtitle") void api.subtitle(cmd.id).then(apply);
    else if (cmd.type === "sleep") void api.sleep(cmd.minutes);
    else if (cmd.type === "seek") {
      const duration = stateRef.current.live?.durationMs;
      void api.seek(cmd.ms);
      if (duration) dispatch({ type: "set", patch: { pos: Math.min(1, cmd.ms / duration) } });
    } else if (cmd.type === "delay") {
      // each step restarts the sound: the steps of a quick series are sent as one change, in order
      if (delayTimer.current) clearTimeout(delayTimer.current);
      delayTimer.current = setTimeout(() => void settingsApi.set({ [cmd.key satisfies DelayKey]: cmd.ms }), 450);
    }
    else if (cmd.type === "subSize") void settingsApi.set({ subtitleSize: cmd.size satisfies SubtitleSize });
  }, [s.playerCmd]);

  // a jump on the bar is sent to the server once
  useEffect(() => {
    if (s.seek === null) return;
    const duration = s.live?.durationMs;
    if (duration) void api.seek(Math.round(s.seek * duration));
    dispatch({ type: "set", patch: { seek: null } });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s.seek]);

  // the play/pause button pauses the session
  useEffect(() => {
    if (s.route === "player" && s.live) void api.pause(!s.playing);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s.playing]);

  // ?demo=play opens the focused item and presses Play, as a remote would
  useEffect(() => {
    if (params.get("demo") !== "play" || s.route !== "home") return;
    const first = setTimeout(() => dispatch({ type: "key", key: "Enter" }), 1500);
    const second = setTimeout(() => dispatch({ type: "key", key: "Enter" }), 3500);
    return () => { clearTimeout(first); clearTimeout(second); };
  }, []);

  useEffect(() => {
    if (!params.get("demo") || params.get("demo") === "play") return;
    const id = setInterval(() => {
      const key = demoKeys[demoIdx.current % demoKeys.length];
      markFrames(`${key} @${stateRef.current.route}`);
      dispatch({ type: "key", key });
      demoIdx.current += 1;
    }, 650);
    return () => clearInterval(id);
  }, []);

  // the setting of the liquid glass is read by the elements while they render
  setGlassEnabled((s.settings ?? defaultSettings).liquidGlass);
  setGlassDim((s.settings ?? defaultSettings).glassDim);
  setCssGlassDim((s.settings ?? defaultSettings).glassDim);
  const backdrop = backdropId(s);
  // a dialog over the home or details screen opens when the shell has taken a snapshot of the screen beneath it
  const dialogOpen = s.route !== "player" && (s.dialog === "settings" || s.dialog === "seerr" || s.dialog === "power" || s.dialog === "users" || (s.dialog === "item" && s.itemMenu !== null));
  const dialogReady = useSnapshotGate(dialogOpen);
  const dialogShown = dialogOpen && dialogReady;
  useEffect(() => {
    if (!dialogShown || !params.get("probe") || !keyAt) return;
    const from = keyAt;
    requestAnimationFrame(() => requestAnimationFrame(() => {
      void fetch("/telemetry", { method: "POST", body: JSON.stringify({ dialogOpenMs: Math.round(performance.now() - from), dialog: stateRef.current.dialog, glass: cssGlassOn() ? "css" : "old" }) }).catch(() => {});
    }));
  }, [dialogShown]);
  return (
    <div id="stage" className={cx(params.get("still") ? "still" : undefined, Boolean(params.get("video")) && s.route === "player" && "on-video")} style={{ transform: `scale(${scale})` }}>
      <div className="scene">
        {backdrop && <Backdrop id={backdrop} />}
        {glassSupported() && <GlassCanvas layer="base" />}
        {s.route === "home" && <Home s={s} />}
        {s.route === "home" && s.dialog === null && s.kb && <Keyboard kb={s.kb} />}
        {s.route === "detail" && <Detail s={s} />}
        {s.route === "player" && <Player s={s} />}
      </div>
      {dialogReady && s.route === "home" && s.dialog === "settings" && <SettingsDialog s={s} />}
      {dialogReady && s.route === "home" && s.dialog === "power" && <PowerDialog s={s} />}
      {dialogReady && s.route !== "player" && s.dialog === "users" && <UsersDialog s={s} />}
      {dialogReady && s.dialog === "item" && s.itemMenu && <ItemMenuDialog s={s} />}
      {dialogReady && s.route === "detail" && s.dialog === "seerr" && s.seerrDlg && <SeerrDialog s={s} />}
      {volume && (
        <div className="volume-osd glass-fallback" role="status">
          <span className="volume-label">{volume.muted ? t("Muted") : t("Volume")}</span>
          <div className="volume-bar"><div className="volume-fill" style={{ width: `${volume.muted ? 0 : volume.level}%` }} /></div>
          <span className="volume-level">{volume.muted ? "—" : volume.level}</span>
        </div>
      )}
      {splash && <Splash onDone={() => setSplash(false)} />}
    </div>
  );
}
