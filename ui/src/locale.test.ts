import assert from "node:assert/strict";
import { test } from "node:test";
import { formatDate, formatRuntime, formatTime, setLocale, t } from "./locale.ts";

const noon = new Date("2026-12-10T11:02:44Z");

test("the time is shown in the chosen zone and format", () => {
  setLocale({ timezone: "Europe/Berlin", timeFormat: "24h" });
  assert.equal(formatTime(noon), "12:02");
  setLocale({ timezone: "Europe/Berlin", timeFormat: "12h" });
  assert.match(formatTime(noon), /^12:02\s?PM$/);
  setLocale({ timezone: "America/New_York", timeFormat: "24h" });
  assert.equal(formatTime(noon), "06:02");
  setLocale({ timezone: "UTC", timeFormat: "24h" });
  assert.equal(formatTime(noon), "11:02");
});

test("an unknown zone falls back to the zone of the runtime instead of failing", () => {
  setLocale({ timezone: "Nowhere/Atlantis", timeFormat: "24h" });
  assert.match(formatTime(noon), /^\d{2}:\d{2}$/);
});

test("dates follow the chosen order and nothing is shown for a missing one", () => {
  setLocale({ dateFormat: "mdy" });
  assert.equal(formatDate("2026-12-09"), "12/09/2026");
  setLocale({ dateFormat: "dmy" });
  assert.equal(formatDate("2026-12-09"), "09.12.2026");
  setLocale({ dateFormat: "ymd" });
  assert.equal(formatDate("2026-12-09T10:00:00Z"), "2026-12-09");
  assert.equal(formatDate(undefined), "");
});

test("texts come in the chosen language and stay English where there is no translation", () => {
  setLocale({ language: "de" });
  assert.equal(t("Settings"), "Einstellungen");
  assert.equal(t("No such text"), "No such text");
  assert.equal(t("{n} episodes", { n: 8 }), "8 Folgen");
  assert.equal(formatRuntime(128), "2 Std. 8 Min.");
  setLocale({ language: "en" });
  assert.equal(t("Settings"), "Settings");
  assert.equal(formatRuntime(128), "2h 8m");
  assert.equal(formatRuntime(45), "45m");
});
