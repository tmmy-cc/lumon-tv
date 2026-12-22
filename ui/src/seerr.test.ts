import assert from "node:assert/strict";
import { test } from "node:test";
import { afterRequest, cardBadge, requestAction, requestableSeasons, requestBody, seerrImage, type SeerrDetail } from "./seerr.ts";

const show = (extra: Partial<SeerrDetail> = {}): SeerrDetail => ({
  kind: "show", tmdbId: 1396, title: "Breaking Bad", year: 2008, overview: "", poster: "/bb.jpg", backdrop: null, score: 8.9, state: "none",
  tagline: null, runtimeMin: 47, genres: [], state4k: "none",
  seasons: [1, 2, 3].map((n) => ({ number: n, name: `Season ${n}`, episodes: 10, state: "none" as const })), requests: [], ...extra,
});

test("a movie that is not there is requested with one press, one that is there or on its way is not", () => {
  const movie = { ...show(), kind: "movie" as const, seasons: [] };
  assert.deepEqual(requestAction(movie), { kind: "request", label: "Request" });
  assert.equal(requestAction({ ...movie, state: "pending" }).kind, "none");
  assert.equal(requestAction({ ...movie, state: "available" }).label, "Available");
  assert.equal(requestAction({ ...movie, state: "blocklisted" }).kind, "none");
});

test("a show offers the seasons that are neither there nor in an open request", () => {
  const detail = show({
    state: "partial",
    seasons: [1, 2, 3].map((n) => ({ number: n, name: "", episodes: 8, state: n === 1 ? ("available" as const) : ("none" as const) })),
    requests: [
      { id: 1, state: "approved", is4k: false, by: null, seasons: [2] },
      { id: 2, state: "declined", is4k: false, by: null, seasons: [3] },
    ],
  });
  assert.deepEqual(requestableSeasons(detail).map((s) => s.number), [3], "a declined request leaves its season open");
  assert.deepEqual(requestAction(detail), { kind: "choose-seasons", label: "Request more seasons" });
  const done = show({ state: "processing", seasons: detail.seasons.map((s) => ({ ...s, state: "processing" as const })) });
  assert.equal(requestAction(done).kind, "none");
  assert.equal(requestAction(done).label, "Requested, on its way");
});

test("a request names the seasons in order, once each, and a movie none", () => {
  assert.deepEqual(requestBody(show(), [3, 1, 3]), { kind: "show", tmdbId: 1396, seasons: [1, 3], is4k: false });
  assert.deepEqual(requestBody({ kind: "movie", tmdbId: 603 }, [1], true), { kind: "movie", tmdbId: 603, is4k: true });
});

test("pictures go through the server and only for names that cannot leave its folder", () => {
  assert.equal(seerrImage("/", "w342", "/abc.jpg"), "/api/seerr/img/w342/abc.jpg");
  assert.equal(seerrImage("/", "w342", null), null);
  assert.equal(seerrImage("/", "w342", "/../x.jpg"), null);
  assert.equal(seerrImage("/", "w342", "/a/b.jpg"), null);
});

test("a card shows a badge for what is known about the title and a request that needs approval stays pending", () => {
  assert.equal(cardBadge("none"), null);
  assert.equal(cardBadge("available"), "Available");
  assert.equal(afterRequest({ state: "pending" }), "pending");
  assert.equal(afterRequest({ state: "approved" }), "processing");
});
