import assert from "node:assert/strict";
import { test } from "node:test";
import { hasItemMenu, itemMenuRows, itemMenuStep } from "./item-menu.ts";
import { setLocale, t } from "./locale.ts";
import {
  stateLabel, cardActions, cardBadge, dlgRows, dlgStep, etaText, failureText, newDlg, notInLibrary, parseSeerrId, profileChoices, requestableSeasons, requestBody, requestFor,
  seasonChips, seerr4kLine, seerrActions, seerrArt, seerrId, seerrImage, seerrItem, seerrStatus, targetServer,
  type SeerrCard, type SeerrDetail, type SeerrRequestInfo, type SeerrTargets,
} from "./seerr.ts";

setLocale({ language: "en" });

const card = (extra: Partial<SeerrCard> = {}): SeerrCard => ({
  kind: "movie", tmdbId: 603, title: "The Matrix", year: 1999, overview: "A hacker.", poster: "/p.jpg", backdrop: "/b.jpg", score: 8.2, state: "none", libraryId: null, ...extra,
});
const detail = (extra: Partial<SeerrDetail> = {}): SeerrDetail => ({
  ...card(), tagline: null, runtimeMin: 136, genres: ["Action"], state4k: "none", seasons: [], requests: [], download: null, download4k: null, people: [], imdbId: null, ...extra,
});
const show = (extra: Partial<SeerrDetail> = {}): SeerrDetail =>
  detail({ kind: "show", tmdbId: 1396, title: "Breaking Bad", seasons: [1, 2, 3].map((n) => ({ number: n, name: `Season ${n}`, episodes: 10, state: "none" as const })), ...extra });
const req = (extra: Partial<SeerrRequestInfo> = {}): SeerrRequestInfo => ({ id: 1, state: "pending", is4k: false, by: "Tom", seasons: [], ...extra });
const targets: SeerrTargets = {
  fourK: true,
  servers: [
    { id: 0, name: "Radarr", is4k: false, isDefault: true, activeProfileId: 4, rootFolder: "/m", profiles: [{ id: 4, name: "HD-1080p" }, { id: 5, name: "Any" }] },
    { id: 1, name: "Radarr 4K", is4k: true, isDefault: true, activeProfileId: 9, rootFolder: "/m4", profiles: [{ id: 9, name: "Ultra-HD" }] },
  ],
};

test("a Seerr title becomes an item the library screens draw, with a flag that says it is not in the library", () => {
  const item = seerrItem(detail({ tagline: "Free your mind", people: [{ id: "6384", name: "Keanu Reeves", role: "Neo", kind: "actor", image: "/k.jpg" }] }));
  assert.equal(item.id, "seerr:movie:603");
  assert.deepEqual([item.kind, item.title, item.year, item.rating, item.plot, item.genres, item.runtimeMin, item.tagline], ["movie", "The Matrix", 1999, 8.2, "A hacker.", ["Action"], 136, "Free your mind"]);
  assert.deepEqual(item.seerr, { kind: "movie", tmdbId: 603, state: "none", libraryId: null });
  assert.equal(item.people?.[0].image, true);
  assert.equal(seerrItem(show()).kind, "series");
  assert.deepEqual(parseSeerrId(seerrId("show", 1396)), { kind: "show", tmdbId: 1396 });
  assert.equal(parseSeerrId("abc123"), null);
});

test("the pictures of a Seerr item come from TMDB through the server, and a logo is not there", () => {
  const item = seerrItem(card({ tmdbId: 7, poster: "/pp.jpg", backdrop: "/bb.jpg" }));
  assert.equal(seerrArt(item.id, "poster.jpg", "/"), "/api/seerr/img/w342/pp.jpg");
  assert.equal(seerrArt(item.id, "card.jpg", "/"), "/api/seerr/img/w780/bb.jpg");
  assert.equal(seerrArt(item.id, "backdrop.jpg", "/"), "/api/seerr/img/w1280/bb.jpg");
  assert.equal(seerrArt(item.id, "logo.png", "/"), "/api/seerr/img/none/logo.png");
  assert.equal(seerrArt("seerr-p:k.jpg", "person.jpg", "/"), "/api/seerr/img/w185/k.jpg");
  assert.equal(seerrImage("/", "w342", "/../x.jpg"), null);
  assert.equal(seerrImage("/", "w342", null), null);
});

test("the search row keeps what the library does not have: not the available, not the blocked, not what Jellyfin links", () => {
  const page = { page: 1, totalPages: 1, results: [card(), card({ tmdbId: 2, state: "available" }), card({ tmdbId: 3, state: "pending" }), card({ tmdbId: 4, libraryId: "x" }), card({ tmdbId: 5, state: "blocklisted" }), card({ tmdbId: 6, state: "partial", kind: "show" })] };
  assert.deepEqual(notInLibrary(page).map((c) => c.tmdbId), [603, 3, 6]);
  assert.equal(cardBadge("none"), null);
  assert.equal(cardBadge("pending"), "Requested");
});

test("a movie that is not there is requested, one on its way is taken back, a failed one tried again", () => {
  assert.deepEqual(seerrActions(detail()).map((a) => a.id), ["request"]);
  assert.deepEqual(seerrActions(detail({ state: "pending", requests: [req()] })).map((a) => [a.id, a.label]), [["cancel", "Cancel request"]]);
  assert.deepEqual(seerrActions(detail({ state: "processing", requests: [req({ state: "approved" })] })).map((a) => a.id), ["cancel"]);
  assert.deepEqual(seerrActions(detail({ state: "none", requests: [req({ state: "failed" })] })).map((a) => [a.id, a.label]), [["retry", "Retry"], ["cancel", "Remove request"]]);
  assert.deepEqual(seerrActions(detail({ state: "none", requests: [req({ state: "declined" })] })).map((a) => a.id), ["request"], "a declined request can be made again");
  assert.deepEqual(seerrActions(detail({ state: "blocklisted" })), []);
  assert.deepEqual(seerrActions(null), [], "nothing while the page loads");
  assert.deepEqual(seerrActions(detail({ libraryId: "lib", state: "processing" })).map((a) => a.id), ["open"]);
});

test("a show offers the seasons that are neither there nor in an open request", () => {
  const d = show({
    state: "partial",
    seasons: [1, 2, 3].map((n) => ({ number: n, name: "", episodes: 8, state: n === 1 ? ("available" as const) : ("none" as const) })),
    requests: [req({ state: "approved", seasons: [2] }), req({ id: 2, state: "declined", seasons: [3] })],
  });
  assert.deepEqual(requestableSeasons(d).map((s) => s.number), [3], "a declined request leaves its season open");
  assert.deepEqual(seerrActions(d).map((a) => [a.id, a.label]), [["request", "Request more seasons"], ["cancel", "Cancel request"]]);
  const done = show({ state: "processing", seasons: d.seasons.map((s) => ({ ...s, state: "processing" as const })), requests: [req({ state: "approved", seasons: [1, 2, 3] })] });
  assert.deepEqual(seerrActions(done).map((a) => a.id), ["cancel"]);
  assert.equal(seasonChips(show()).length, 3);
  assert.equal(seasonChips(detail()).length, 0);
});

test("the status says where a title stands: waiting, downloading with the share and the time, partly, failed", () => {
  assert.equal(seerrStatus(null).text, "Loading…");
  assert.equal(seerrStatus(detail()).text, "Not in the library");
  assert.deepEqual(seerrStatus(detail({ state: "pending", requests: [req()] })), { text: "Waiting for approval · requested by Tom", progress: null, tone: "work" });
  assert.equal(seerrStatus(detail({ state: "processing", requests: [req({ state: "approved" })] })).text, "Approved, waiting for the download");
  assert.deepEqual(seerrStatus(detail({ state: "processing", download: { percent: 42, etaSeconds: 754, items: 1 } })), { text: "Downloading 42 % · 13 min left", progress: 42, tone: "work" });
  assert.equal(seerrStatus(detail({ state: "processing", syncing: true })).text, "Downloaded, waiting for Jellyfin to add it");
  assert.equal(seerrStatus(show({ state: "partial" })).tone, "good");
  assert.deepEqual(seerrStatus(detail({ requests: [req({ state: "failed" })] })).tone, "bad");
  assert.equal(seerrStatus(detail(), "Seerr does not answer.").tone, "bad");
  assert.equal(seerr4kLine(detail()), null);
  assert.equal(seerr4kLine(detail({ state4k: "pending" })), "4K: Waiting for approval");
  assert.equal(seerr4kLine(detail({ state4k: "processing", download4k: { percent: 5, etaSeconds: null, items: 1 } })), "4K: Downloading 5 %");
});

test("the time left is said in minutes and hours", () => {
  assert.equal(etaText(20), "less than a minute");
  assert.equal(etaText(600), "10 min");
  assert.equal(etaText(3600 + 5 * 60), "1 h 05 min");
});

test("the request dialog for a movie has a 4K toggle only where Seerr has a 4K server, and a quality row only with a choice", () => {
  const d = detail();
  const dlg = newDlg("request", d);
  assert.deepEqual(dlgRows(d, null, dlg).map((r) => r.id), ["confirm", "close"]);
  assert.deepEqual(dlgRows(d, { fourK: false, servers: targets.servers.slice(0, 1) }, dlg).map((r) => r.id), ["profile", "confirm", "close"]);
  assert.deepEqual(dlgRows(d, targets, dlg).map((r) => r.id), ["4k", "profile", "confirm", "close"]);
  // the 4K server has one profile only: no choice there
  assert.deepEqual(dlgRows(d, targets, { ...dlg, is4k: true }).map((r) => r.id), ["4k", "confirm", "close"]);
  assert.equal(targetServer(targets, true)?.name, "Radarr 4K");
  assert.deepEqual(profileChoices(targets, false).map((c) => c.name), ["Default (HD-1080p)", "HD-1080p", "Any"]);
});

test("a title whose 4K version is already requested shows the 4K row locked", () => {
  const rows = dlgRows(detail({ state4k: "available" }), targets, newDlg("request", detail()));
  const row = rows.find((r) => r.id === "4k");
  assert.ok(row && !row.enabled && row.desc === "Available");
});

test("keys in the dialog: Down and Select toggle 4K, Left and Right change the quality, Select on Request sends, Back closes", () => {
  const d = detail();
  let dlg = newDlg("request", d);
  const press = (k: string) => { const step = dlgStep(dlgRows(d, targets, dlg), targets, dlg, k); dlg = step.dlg; return step; };
  press("Enter");
  assert.equal(dlg.is4k, true);
  press("Enter");
  assert.equal(dlg.is4k, false);
  press("ArrowDown");
  press("ArrowRight");
  assert.equal(dlg.profile, 4, "the first step leaves the default for the first profile");
  press("ArrowRight");
  assert.equal(dlg.profile, 5);
  press("ArrowRight");
  assert.equal(dlg.profile, null, "round again");
  press("ArrowLeft");
  assert.equal(dlg.profile, 5);
  press("ArrowDown");
  const sent = press("Enter");
  assert.deepEqual([sent.send, dlg.busy], [true, true]);
  assert.deepEqual(press("Escape"), { dlg, close: false, send: false }, "a sent request locks the dialog");
  assert.equal(dlgStep(dlgRows(d, targets, newDlg("request", d)), targets, newDlg("request", d), "Escape").close, true);
  assert.deepEqual(requestBody(d, { seasons: [], is4k: false, profile: 5 }), { kind: "movie", tmdbId: 603, is4k: false, profileId: 5 });
});

test("switching 4K drops a profile of the other server", () => {
  const d = detail();
  const dlg = { ...newDlg("request", d), profile: 5 };
  const step = dlgStep(dlgRows(d, targets, dlg), targets, dlg, "Enter");
  assert.deepEqual([step.dlg.is4k, step.dlg.profile], [true, null]);
});

test("the season choice starts with every season that can be requested and sends them in order", () => {
  const d = show({ seasons: [1, 2, 3].map((n) => ({ number: n, name: "", episodes: 6, state: n === 2 ? ("available" as const) : ("none" as const) })) });
  let dlg = newDlg("request", d);
  assert.deepEqual(dlg.seasons, [1, 3]);
  const rows = dlgRows(d, null, dlg);
  assert.deepEqual(rows.map((r) => r.id), ["season:1", "season:2", "season:3", "confirm", "close"]);
  assert.equal(rows[1].enabled, false);
  const press = (k: string) => { const step = dlgStep(dlgRows(d, null, dlg), null, dlg, k); dlg = step.dlg; return step; };
  press("ArrowDown"); press("Enter");
  assert.deepEqual(dlg.seasons, [1, 3], "a season that is there cannot be chosen");
  press("ArrowUp"); press("Enter");
  assert.deepEqual(dlg.seasons, [3]);
  press("ArrowDown"); press("ArrowDown"); press("ArrowDown");
  assert.equal(dlgRows(d, null, dlg)[3].label, "Request 1 season");
  press("ArrowUp"); press("ArrowUp"); press("ArrowUp"); press("Enter");
  assert.deepEqual(dlg.seasons, [1, 3], "a season chosen again joins in order");
  assert.deepEqual(requestBody(d, { ...dlg, seasons: [3, 1, 3] }), { kind: "show", tmdbId: 1396, is4k: false, seasons: [1, 3] });
});

test("with no season chosen the request cannot be sent", () => {
  const d = show();
  const dlg = { ...newDlg("request", d), seasons: [] };
  const rows = dlgRows(d, null, dlg);
  const confirm = rows.find((r) => r.id === "confirm")!;
  assert.equal(confirm.enabled, false);
  assert.equal(dlgStep(rows, null, { ...dlg, row: rows.length - 2 }, "Enter").send, false);
});

test("cancel and retry ask once and act on the right request", () => {
  const d = detail({ state: "processing", requests: [req({ id: 9, state: "approved" }), req({ id: 4, state: "failed" }), req({ id: 3, state: "pending" })] });
  assert.equal(requestFor(d, "cancel")?.id, 3, "the oldest open request");
  assert.equal(requestFor(d, "retry")?.id, 4);
  assert.equal(requestFor(detail(), "cancel"), null);
  const dlg = newDlg("cancel", d);
  assert.deepEqual(dlgRows(d, null, dlg).map((r) => r.label), ["Cancel the request", "Keep it"]);
  assert.equal(dlgStep(dlgRows(d, null, dlg), null, dlg, "Enter").send, true);
  assert.equal(dlgStep(dlgRows(d, null, dlg), null, { ...dlg, row: 1 }, "Enter").close, true);
});

test("the item menu of a Seerr title offers what the buttons offer, from a card only a request", () => {
  const item = seerrItem(card());
  assert.equal(hasItemMenu(item), true);
  assert.deepEqual(cardActions(item.seerr!), ["request"]);
  assert.deepEqual(itemMenuRows({ ...item }).map((r) => r.id), ["seerr:request", "cancel"]);
  assert.equal(hasItemMenu(seerrItem(card({ state: "pending" }))), false, "a card says nothing more than its state");
  const withActions = { ...seerrItem(card({ state: "pending" })), seerrActions: ["cancel" as const] };
  assert.equal(hasItemMenu(withActions), true);
  const rows = itemMenuRows(withActions);
  assert.deepEqual(rows.map((r) => r.id), ["seerr:cancel", "cancel"]);
  assert.deepEqual(itemMenuStep(rows, 0, "Enter"), { row: 0, close: true, choice: "seerr:cancel" });
});

test("a failure is put in words the TV can show", () => {
  assert.equal(failureText("Seerr does not answer"), "Seerr does not answer.");
  assert.equal(failureText("Request for this media already exists."), "That title has already been requested.");
  assert.equal(failureText("Request quota exceeded"), "The request quota is used up.");
  assert.equal(failureText("Seerr refused the API key"), "Seerr refused the API key. Enter it again under Settings > Seerr.");
  assert.equal(failureText("Something else"), "Something else");
});

test("every text the Seerr screens show has its German wording", () => {
  const states = ["none", "pending", "processing", "partial", "available", "blocklisted"] as const;
  const texts = new Set<string>();
  for (const s of states) {
    texts.add(stateLabel(s));
    const badge = cardBadge(s);
    if (badge) texts.add(badge);
  }
  for (const d of [detail(), detail({ state: "pending", requests: [req()] }), detail({ requests: [req({ state: "failed" })] }), show({ state: "partial", libraryId: "x" })]) for (const a of seerrActions(d)) texts.add(a.label);
  const dlg = newDlg("request", detail());
  for (const d of [detail(), show()]) for (const mode of ["request", "cancel", "retry"] as const) for (const r of dlgRows(d, targets, { ...newDlg(mode, d), mode })) { texts.add(r.label); texts.add(r.desc); }
  void dlg;
  for (const r of itemMenuRows({ id: "a", kind: "movie", title: "A", seerr: { kind: "movie", tmdbId: 1, state: "none" }, seerrActions: ["request", "cancel", "retry", "open"] })) { texts.add(r.label); texts.add(r.desc); }
  setLocale({ language: "de" });
  const missing = [...texts].filter((x) => t(x) === x && !["4K", "Seerr"].includes(x) && !/\d/.test(x));
  setLocale({ language: "en" });
  assert.deepEqual(missing, []);
});
