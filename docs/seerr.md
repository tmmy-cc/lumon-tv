# Seerr: requests from the TV

Find a movie or a show that is not in the library, request it, and see how the requests are going, as in Seerr's web
interface. Seerr (<https://github.com/seerr-team/seerr>, the successor of Overseerr and Jellyseerr) sits next to Jellyfin,
Radarr and Sonarr; it decides, per user, what may be requested, passes approved requests to Radarr and Sonarr and learns from
Jellyfin when a title arrives.

Status: the server module and the UI's data layer exist (below); the screens do not, and wait for the decisions at the end.

## What Seerr offers

Facts are from Seerr's OpenAPI document (`seerr-api.yml` in the repository, served by an instance at `/api-docs` when enabled)
and its source (`server/middleware/auth.ts`, `server/constants/media.ts`), read in December 2026 against the `develop` branch.
The instance of the user (`https://seerr.net.tmmy.cc`) answers `GET /api/v1/status` without a key, from the development
machine and from the box, with `version: develop-324893f…`, `updateAvailable: false`: it is reachable from the box and runs the
current development version, which is what the document describes. Nothing else was asked of it.

### Authentication

| Option | How | For the box |
|--------|-----|-------------|
| API key | `X-Api-Key: <key>` header; the key is in Seerr under Settings > General | **Chosen.** A fixed secret, no cookie to renew, no password on the box |
| Cookie | `POST /auth/jellyfin` (or `/auth/local`, `/auth/plex`) sets `connect.sid` | Needs a user's password on the box, and the cookie expires |

With a key Seerr acts as its **first administrator** (user 1) unless the request names another user in **`X-Api-User: <id>`**
(`server/middleware/auth.ts`: "If a User ID is provided, we will act on that user's behalf"). So everything the box does
is done as that user: requests appear under their name, and they are approved at once when that user has `AUTO_APPROVE`
(an administrator has). `GET /request` lists all requests for an administrator or `MANAGE_REQUESTS`, otherwise only the
user's own. The box therefore offers an optional Seerr user id; see the decisions.

### Endpoints the UI needs

| Need | Seerr | Notes |
|------|-------|-------|
| Check the key | `GET /auth/me` | the user the key acts as |
| Discover | `GET /discover/trending`, `/discover/movies`, `/discover/tv`, `/discover/movies/upcoming`, `/discover/tv/upcoming` | `?page=&language=`; results are `MovieResult`/`TvResult` (`id` is the TMDB id, `mediaType`, `title`/`name`, `posterPath`, `backdropPath`, `voteAverage`, `releaseDate`/`firstAirDate`, `overview`, and `mediaInfo` when Seerr knows the title) |
| Search | `GET /search?query=&page=&language=` | movies, shows and people mixed; people are dropped |
| A title | `GET /movie/{tmdbId}`, `GET /tv/{tmdbId}` | adds runtime, genres, tagline, `seasons[]`, and `mediaInfo` with `status`, `status4k`, `requests[]` and per-season `seasons[].status` |
| Requests | `GET /request?take=&skip=&filter=&sort=added&sortDirection=desc` | `filter`: `all`, `pending`, `approved`, `available`, `processing`, `unavailable`, `failed`, `deleted`, `completed`; an entry has `media.{mediaType,tmdbId,status}` but **no title**, so a title is looked up by TMDB id |
| Request | `POST /request` `{mediaType: "movie"\|"tv", mediaId: <tmdbId>, seasons: [n,…]\|"all", is4k}` | `201` with the `MediaRequest`; duplicates are refused (`409`), a user without permission or over quota gets `403` with a message |
| Pictures | `https://image.tmdb.org/t/p/{size}{posterPath}` | TMDB's CDN, no key; sizes `w92`…`w1280`, `original` |

Numbers: `MediaStatus` is 1 unknown, 2 pending, 3 processing, 4 partially available, 5 available, 6 blocklisted, 7 deleted (the
document's text still says 6 = deleted; the source's `server/constants/media.ts` is taken). `MediaRequestStatus` is 1 pending
approval, 2 approved, 3 declined, 4 failed, 5 completed.

Not verified: the answers of this instance (no key). The mapping is written against the document's schemas and reads
every field tolerantly (a missing field is empty, not an error). The first run with a real key should be compared with
the sample answers in `crates/server/src/seerr.rs`.

## What the user provides

1. **The address** of Seerr (`https://seerr.net.tmmy.cc`).
2. **An API key**: Seerr > Settings > General > API Key. It belongs to the box, can be regenerated in Seerr to revoke it,
   and gives the power of an administrator when no Seerr user is named. A Seerr user with only the `REQUEST` permission,
   named by id, limits what the box can do to what that user may.
3. Optionally the **Seerr user id** the box acts as (Seerr > Users, the number in the address of a user).

They are entered under Settings > Seerr (address and key with the TV's text entry, which the phone remote follows; the key
is a secret entry, so the phone sends it but the TV page never reports its text) or set with `SEERR_URL` and `SEERR_KEY`
as a fallback, like `JELLYFIN_URL`.

Where it lives on the box: **in the settings file** `/var/lib/lumon/settings.json` (mode 0600, written by
`crates/server/src/settings.rs`) as `seerr: {url, key, user_id}`, next to the Jellyfin token and the OMDb key. It is not
part of the image: it belongs to the user, so nothing goes into `~/Development/lumon-tv-private` and the key is not in the
Nix store. The key never leaves the server: the page asks `/api/seerr/...`, the server adds the header; `Debug` of the
account prints `<hidden>`, errors are written from Seerr's status and message, never from the request, and
`/api/seerr` returns the address, never the key.

## Design

### Where it lives

A new tab **Requests / Anfragen** after Search, shown only when an account is set up (a box without Seerr looks as before),
and **Search** gets a second row, "Not in your library" / "Nicht in deiner Mediathek", filled from `GET /api/seerr/search`
when Seerr is set up. Both open the same title page.

Why both: browsing ("what is popular, what is coming") is the Requests tab; the moment of need ("I want X and it is not
here") is the search, where an empty result is the natural place to offer a request.

### Screens

1. **Requests tab**: rows of cards in the style of Home: *Your requests* (the five newest with their state, a "Show all"
   card), *Trending*, *Popular movies*, *Popular TV shows*, *Upcoming movies*, *Upcoming TV shows*. A card is the poster,
   the title and a state badge (nothing for a title that can be requested; "Available", "Waiting for approval",
   "Requested, on its way", "Partly available"). Titles already in the Jellyfin library show "Available" (Seerr knows them
   from its own Jellyfin sync) and the card opens the Jellyfin detail page instead when the library has the title.
2. **Title page** (backdrop, poster, title, year, runtime, score, genres, plot, as the Jellyfin details page): the main
   button depends on the state (`requestAction` in `ui/src/seerr.ts`):
   - movie, state none: **Request**; pressing it asks once ("Request {title}?" Request / Cancel) and posts; the button
     turns into "Waiting for approval" or "Requested, on its way" from the answer;
   - show with seasons left: **Request** opens the season choice; otherwise a disabled state button;
   - already requested, available, blocklisted: a disabled button showing the state, and below it the open requests
     ("Anna, Season 1–2, waiting for approval").
3. **Season choice** (glass dialog): the seasons as a list of toggles, all that can still be requested selected; seasons
   that are available or in an open request are shown with their state and cannot be selected. Buttons: Request (n seasons),
   Cancel. 4K is not offered in this version (see the decisions).
4. **Request list** ("Show all"): filter chips All / Waiting / Approved / Available / Failed over a list: poster, title,
   seasons, state, who, how long ago. Select opens the title page. Twenty at a time, more on scrolling past the end.
5. **Settings > Seerr**: address, API key, optional user id, Connect / Disconnect, and a line with the state ("Connected as
   Admin on https://seerr…").

### D-pad

The same rules as Home and Search: left and right move through a row, up and down between rows, Select opens, Back goes up one
level (dialog, title page, tab). On the title page the focus starts on the main button. In the season choice Up/Down move,
Select toggles, and the focus goes to Request, then Cancel; Back cancels. The context key ("c") on a card of the request
list offers **Cancel request** for a request of the user that is still pending (`DELETE /request/{id}`; not built yet).
Search takes its text with the Apple-TV-style keyboard that the phone remote follows, as the Jellyfin search does; the
remote needs nothing new.

### Language and strings

Seerr is asked with `language=` the screens' language, so titles and plots come in German or English like the rest.
Texts are English keys with German in `ui/src/i18n-de.ts`; the ones the data layer uses are in `ui/src/seerr.ts`
(`stateLabel`, `requestStateLabel`, `requestAction`), the German wording is added with the screens:

| English | Deutsch |
|---------|---------|
| Requests | Anfragen |
| Request | Anfragen |
| Request more seasons | Weitere Staffeln anfragen |
| Not in the library | Nicht in der Mediathek |
| Waiting for approval | Wartet auf Freigabe |
| Requested, on its way | Angefragt, unterwegs |
| Partly available | Teilweise verfügbar |
| Available | Verfügbar |
| Not available | Nicht verfügbar |
| Approved / Declined / Failed / Completed | Freigegeben / Abgelehnt / Fehlgeschlagen / Abgeschlossen |
| Seerr does not answer | Seerr antwortet nicht |
| Seerr refused the API key | Seerr hat den API-Schlüssel abgelehnt |

### What is cached

- Discover lists: ten minutes in the server's memory, per list, page and language, dropped on a new request and a new key.
- Titles of the request list: until the server restarts, by kind and TMDB id (a request carries only the id).
- Pictures: on first use, in `LUMON_ART/seerr/<size>/<file>` (`GET /api/seerr/img/:size/:file`, sizes and names checked),
  served with a week of browser cache. The page never contacts `image.tmdb.org`.
- Not cached: search, a title page and the request list, because the state is what they are for.

### Failure modes

| Case | What the TV shows |
|------|-------------------|
| No account | no Requests tab; the Settings > Seerr line says "Not connected" |
| Seerr down, no network | "Seerr does not answer" in place of the rows, with Retry; the rest of Lumon is untouched (every call has a 15 s limit and runs on a blocking thread) |
| Key refused or regenerated (401) | "Seerr refused the API key", with a button to the settings; the key is kept until replaced |
| Title already requested or available (409) | the page is read again and shows the state; nobody sees an error |
| A request needs approval | the answer's state is `pending`: "Waiting for approval", not "on its way" |
| No permission or over quota (403) | Seerr's own message ("Request quota exceeded") in a dialog |
| Seerr up, Radarr or Sonarr down | nothing the box can see: the request stays "approved" / "on its way" |
| A title Seerr cannot look up | a request-list line keeps its place with `TMDB {id}` as its title |
| A request that is declined or failed | shown in the list with that state; for a show its seasons can be requested again |

## Built

- `crates/server/src/seerr.rs`: the account, a blocking client (`X-Api-Key`, `X-Api-User`), the mapping of Seerr's answers
  to `Card`, `Detail`, `RequestItem`, and the routes `GET /api/seerr`, `POST /api/seerr/key`, `POST /api/seerr/forget`,
  `GET /api/seerr/discover?list=trending|movies|shows|upcomingMovies|upcomingShows&page=`, `/search?q=&page=`,
  `/title/:kind/:tmdbId` (`kind` is `movie` or `show`), `/requests?filter=&skip=`, `POST /request`
  `{kind, tmdbId, seasons?, is4k?}` and `GET /img/:size/:file`. Settings: `seerr` in the settings file, `SEERR_URL`,
  `SEERR_KEY`. The routes are on the loopback listener only, not on the phone remote's.
- Tests against a mock Seerr (the mock-server style of `mdblist.rs`): the mapping, the states, the key being checked and kept
  and never returned, no key in an error, discover kept and in the screens' language, search escaped, a request for shows
  with and without seasons, refusals (409, 403, 404), the requests list with its title lookups, pictures checked and kept.
- `ui/src/seerr.ts` with `seerrApi` in `ui/src/data.ts`: types, the rules of the main button and the season choice, the
  request body, picture addresses; tested in `ui/src/seerr.test.ts`.

## Decisions for the user

1. **Which Seerr user does the box act as?** The key alone is the first administrator: everything is auto-approved and the
   requests carry that name. Options: (a) the administrator (simplest); (b) one fixed user id for the box; (c) the Seerr user
   that matches the Jellyfin user chosen in the user switch (Seerr users imported from Jellyfin know their Jellyfin id;
   `GET /user` lists them, so the box can map them). (c) is the right one for a household and costs one more call per
   user switch; it is not built.
2. **Should a request need confirmation on the TV, and may anyone in front of the TV request?** The design asks once; with
   an administrator key there is no approval step behind it.
3. **4K requests.** Seerr has separate 4K servers; a title has `status4k`. Offer a "4K" toggle only when the instance has a
   4K Radarr/Sonarr (`GET /settings/radarr` needs the admin permission), or never?
4. **Tab or search only?** The design has both; the cheapest first version is the Search row and the title page, with the
   Requests tab following.
5. **Hidden titles.** Titles already in the Jellyfin library: hide them from the discover rows, or show them as "Available"?
6. **Cancelling a request** from the TV (`DELETE /request/{id}`) and the other write actions (retry a failed one) are left out.
