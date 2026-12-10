/** Language, time zone and the formats of times and dates. The settings (`/api/settings`) choose them; every screen
 * formats through here. Texts are looked up by their English wording: what has no entry stays English. */

import { de } from "./i18n-de.ts";

export type Language = "en" | "de";
export type TimeFormat = "12h" | "24h";
export type DateFormat = "mdy" | "dmy" | "ymd";
export type LocaleSettings = { language: Language; timezone: string; timeFormat: TimeFormat; dateFormat: DateFormat };

export const defaultLocale: LocaleSettings = { language: "en", timezone: "", timeFormat: "12h", dateFormat: "mdy" };

export const languageNames: Record<Language, string> = { en: "English", de: "Deutsch" };
export const languages = Object.keys(languageNames) as Language[];
export const dateFormats: DateFormat[] = ["mdy", "dmy", "ymd"];
export const dateFormatNames: Record<DateFormat, string> = { mdy: "Month/Day/Year", dmy: "Day.Month.Year", ymd: "Year-Month-Day" };

let current: LocaleSettings = defaultLocale;

/** Takes the settings the screens are drawn with from now on. */
export function setLocale(next: Partial<LocaleSettings>): void {
  current = { ...defaultLocale, ...next };
}

export const getLocale = (): LocaleSettings => current;

const dictionaries: Record<Language, Record<string, string>> = { en: {}, de };

/** The text in the language of the screens; `{name}` parts are filled from `vars`. */
export function t(text: string, vars?: Record<string, string | number>): string {
  let out = dictionaries[current.language][text] ?? text;
  if (vars) for (const [k, v] of Object.entries(vars)) out = out.split(`{${k}}`).join(String(v));
  return out;
}

/** A zone name the runtime knows, else `undefined` (the runtime's own zone). */
function knownZone(zone: string): string | undefined {
  if (!zone) return undefined;
  try {
    new Intl.DateTimeFormat("en", { timeZone: zone });
    return zone;
  } catch {
    return undefined;
  }
}

/** `1:05 PM` or `13:05` in the chosen zone. */
export function formatTime(date: Date): string {
  const h12 = current.timeFormat === "12h";
  try {
    return new Intl.DateTimeFormat(current.language === "de" ? "de-DE" : "en-US", { hour: h12 ? "numeric" : "2-digit", minute: "2-digit", hourCycle: h12 ? "h12" : "h23", timeZone: knownZone(current.timezone) }).format(date);
  } catch {
    return date.toISOString().slice(11, 16);
  }
}

/** A date given as `2026-12-09` in the order the settings chose: `12/09/2026`, `09.12.2026` or `2026-12-09`. */
export function formatDate(iso: string | undefined): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(iso ?? "");
  if (!m) return "";
  const [, y, mo, d] = m;
  switch (current.dateFormat) {
    case "dmy": return `${d}.${mo}.${y}`;
    case "ymd": return `${y}-${mo}-${d}`;
    default: return `${mo}/${d}/${y}`;
  }
}

/** `2h 8m` or `2 Std. 8 Min.` */
export function formatRuntime(min: number | null | undefined): string {
  if (min == null) return "";
  if (current.language === "de") return min >= 60 ? `${Math.floor(min / 60)} Std. ${min % 60} Min.` : `${min} Min.`;
  return min >= 60 ? `${Math.floor(min / 60)}h ${min % 60}m` : `${min}m`;
}
