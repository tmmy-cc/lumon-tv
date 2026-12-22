# Seerr: requests from the TV

Find a movie or a show that is not in the library, request it, and see how the requests are going, as in Seerr's web
interface. Seerr (<https://github.com/seerr-team/seerr>, the successor of Overseerr and Jellyseerr) sits next to Jellyfin,
Radarr and Sonarr; it decides, per user, what may be requested, passes approved requests to Radarr and Sonarr and learns from
Jellyfin when a title arrives.

Status: the server proxy, the Search row, the title page, the request dialog, cancel and retry, and Settings > Seerr exist. The
Requests tab and the discover rows are not built; everything below them is meant to be reused for them.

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
| Request | `POST /request` `{mediaType: "movie"\|"tv", mediaId: <tmdbId>, seasons: [n,…]\|"all", is4k, serverId, profileId, rootFolder}` | `201` with the `MediaRequest`; duplicates are refused (`409`), a user without permission or over quota gets `403` with a message; `serverId`, `profileId` and `rootFolder` need `MANAGE_REQUESTS` (an administrator) |
| Take back | `DELETE /request/{id}` | `204`; `MANAGE_REQUESTS` may remove any request, anyone else only their own pending one (`server/routes/request.ts`; the refusal is a `401`) |
| Retry | `POST /request/{id}/retry` | `MANAGE_REQUESTS`; **failed requests only** (`409` "Only failed requests can be retried"): it sets the request back to approved and Seerr sends it to Radarr/Sonarr again. A declined request cannot be retried; it is requested anew |
| Download progress | `mediaInfo.downloadStatus[]` and `downloadStatus4k[]` of `GET /movie/{id}`, `/tv/{id}` | per item `size`, `sizeLeft` (bytes), `timeLeft` (`HH:MM:SS`), `estimatedCompletionTime`, `status`, and for a show the `episode`; filled by Seerr's download tracker from the Radarr/Sonarr queue (`server/lib/downloadtracker.ts`, `server/entity/Media.ts`) |
| The Jellyfin item | `mediaInfo.jellyfinMediaId` (and `jellyfinMediaId4k`) | the id in Jellyfin; null until Seerr's Jellyfin scan has seen the title |
| Servers for 4K and profiles | `GET /service/radarr`, `/service/sonarr` and `GET /service/radarr/{id}` | `id`, `name`, `is4k`, `isDefault`, `activeProfileId`, `activeDirectory`; the second adds `profiles[{id,name}]` and `rootFolders`. These routes carry no API keys of the servers, unlike `/settings/radarr` |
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

- **Search**: below the library's own results, a row **Not in your library / Nicht in deiner Mediathek** with what Seerr
  finds (movies and shows, no people) that the library does not have. It shows only when an account is set up, and a
  failure of Seerr never hides the library's results (the row is simply absent). A search is kept five minutes, so that the
  half-minute refresh of the screen does not ask Seerr again.
- **Not built yet**: the Requests tab with the discover rows (trending, popular, upcoming) and the list of requests. The code
  below is made to be reused for them: `seerrItem` turns any card of Seerr's into an item, rows take items, the title page and
  the dialog work for any id.

### One set of components

A title of Seerr's is mapped to the `Item` the library screens draw (`seerrItem` in `ui/src/seerr.ts`): id `seerr:movie:603`,
title, year, TMDB score as the star rating, overview, genres, runtime, tagline, cast and director, and `item.seerr`
(`{kind, tmdbId, state, libraryId}`), the flag that says "not in the library". The posters, cards and backdrops are TMDB's,
fetched and kept by the server (`/api/seerr/img/:size/:file`); a logo is not there, so the title is shown as text, as for a
library title without a clearlogo. The existing rows, cards, focus rules, item menu, backdrop, cast row and detail page
draw it; the places that would play look at the flag:

- a **card** has a badge with the state (Requested, On its way, Partly there);
- the **detail page** has no Play: the pills are the actions below, under them the status line, the progress, the 4K line
  and the seasons;
- the **item menu** (`c`, Options) of a card offers Request where a request can be made from the state alone, and on the
  page it offers what the buttons offer.

### The title page

Seerr is asked each time the page opens and again every fifteen seconds while it is open (so that the download moves).

| What Seerr says | Buttons | Status line |
|---|---|---|
| not in Seerr / nothing requested | **Request** | Not in the library |
| a request waits for approval | **Cancel request** | Waiting for approval · requested by Admin |
| approved, nothing downloading yet | **Cancel request** | Approved, waiting for the download |
| downloading | **Cancel request** | Downloading 42 % · 13 min left, with a bar (`scaleX`, no repaint) |
| Seerr says available, Jellyfin has not got it | none | Downloaded, waiting for Jellyfin to add it |
| failed | **Retry**, **Remove request** | The request failed |
| show, partly available or requested | **Request more seasons** (if seasons are left), **Cancel request**, **Open in your library** (if Jellyfin has part of it) | Partly available, chips `S1 ✓  S2 …  S3` |
| available and in Jellyfin | the library's own page, Play / Resume exactly as before | |
| blocklisted | none | Not available |

"Available and in Jellyfin" is decided by the server: Seerr's `jellyfinMediaId` is believed only when the library has that
id, else the title is found by its IMDb id; a movie the library has, or a show that is all there, opens the library's page
(the page replaces itself, Back goes to where it came from). A title that Seerr calls available and the library lacks counts as
processing. The 4K state, when there is one, is a second line ("4K: Waiting for approval").

### The dialog

One dialog, in the glass style of the item menu, Back closes it (not while a call is out), up and down move, left and right
change a choice, Select toggles or presses:

- **Request** (movie): `4K` toggle (only when Seerr has a 4K server, and locked with its state when the title has a 4K
  version already), `Quality` (only when the chosen server has two or more profiles), **Request**, **Cancel**.
- **Request** (show): a toggle per season (seasons that are there or in an open request are locked with their state; all that can
  be requested start on), then the same rows; the button counts the seasons, and is locked at none.
- **Cancel the request?** and **Try the request again?**: one confirmation and Keep it / Cancel.
- While a call is out the dialog says so and ignores keys; a refusal stays in the dialog in red with Seerr's reason, and the
  choices are kept so that it can be tried again.

Failures in words: Seerr down ("Seerr does not answer."), key refused ("Seerr refused the API key. Enter it again under
Settings > Seerr."), already requested, quota used up; other messages are Seerr's own.

### Settings > Seerr

Address and API key (the on-screen keyboard, which the phone remote follows; the key is a secret entry, so the TV page
never reports its text), **Save and connect** (checks `GET /auth/me`, then keeps both), **Test connection** (asks the saved
account who it is), **Disconnect**. The line under the list says "Connected to https://…". The key is cleared from the page
as soon as it is sent and is never read back.

### Who acts

Seerr's administrator, through the API key. The settings file can hold a map `users` (Jellyfin user id to Seerr user id) in the
`seerr` section; it is empty and has no screen. When the box acts as a Jellyfin user that is in it, `X-Api-User` is sent
with that Seerr id; otherwise it is not sent (a fixed `user_id`, if set, applies to all).

### What is cached

- Discover lists (not used by a screen yet): ten minutes in the server's memory.
- Titles of the request list (not used by a screen yet): until the server restarts.
- Pictures: on first use in `LUMON_ART/seerr/<size>/<file>`, a week of browser cache; the page never contacts `image.tmdb.org`.
- Searches: five minutes in the page. Not cached: a title page, which is read when it opens and every fifteen seconds.

## 4K: the options

The user kept 4K out of normal requests by restricting a quality profile in Radarr/Sonarr. There are three better ways, and
Seerr has a place for each:

| Option | How it works | Needs | Verdict |
|---|---|---|---|
| **A. A second server for 4K** (Seerr's own way) | Radarr/Sonarr each get a second instance (or Seerr is given a second entry for the same kind) marked "4K Server" in Seerr > Settings. A request with `is4k: true` goes to it, with its own profile, folder and state (`status4k`); a normal request never goes there. Both versions of a title can exist side by side | a second Radarr and a second Sonarr, with their own root folders (usually `/movies4k`, `/tv4k`) | the clean separation; costs a second instance of each |
| **B. One server, a profile per request** | the dialog offers the profiles of the server (`Quality`), `POST /request` carries `serverId`, `profileId` and `rootFolder`; a "UHD" profile in the same Radarr then fetches the 4K release, a normal request keeps the default profile | an administrator's key; at least two profiles | no second instance; but 4K and HD cannot both exist (one file per title in Radarr), and a title's state is one |
| **C. The profile restriction as today** | the default profile excludes 4K; an administrator changes the profile in Seerr/Radarr per title | nothing | works, but not from the TV |

**Built:** A and B both, because they cost one row each and do not exclude each other: the `4K` toggle appears only when
`GET /service/radarr` (or `/service/sonarr`) lists a server with `is4k`, and goes to that server's defaults; the `Quality` row
appears when the server the request would go to (the 4K one when the toggle is on) has two or more profiles, and sends
`serverId`, `profileId` and the server's `rootFolder` together (Seerr wants them together). The server refuses a 4K request
when Seerr has no 4K server, and a profile that is not on the server, before anything reaches Seerr.

**Recommendation:** A for anything you want in both qualities, as Seerr intends it: the toggle then means "also in 4K" and
the normal request stays untouched, so the restricted profile can stay restricted. Use B only where a second instance is too
much. The Sonarr language profile (Sonarr v3) is not sent; Sonarr v4 has none.

## Built

- `crates/server/src/seerr.rs`: the account (address, key, optional `user_id` and a `users` map per Jellyfin user), a blocking
  client (`X-Api-Key`, `X-Api-User` only when set; the key is taken out of any message Seerr echoes), the mapping of Seerr's
  answers, and the routes: `GET /api/seerr`, `POST /api/seerr/key|forget|test`, `GET /api/seerr/discover|search|requests`,
  `GET /api/seerr/title/:kind/:tmdbId` (with `libraryId`, `download`, `people`, `syncing`), `GET /api/seerr/targets?kind=`,
  `POST /api/seerr/request` (`kind`, `tmdbId`, `seasons`, `is4k`, `profileId`), `POST /api/seerr/request/:id/cancel|retry`,
  `GET /api/seerr/img/:size/:file`. All are on the loopback listener only. 25 tests against a mock Seerr.
- `ui/src/seerr.ts`: types, `seerrItem`, the actions and the status of a page, the dialog's rows and keys, request bodies,
  failure texts; `ui/src/seerr.test.ts` (17 tests). `seerrApi` and the search row in `ui/src/data.ts`; the dialog, the page, the card
  badge, the item menu and Settings > Seerr in `ui/src/app.tsx`; German in `ui/src/i18n-de.ts`.
- `tools/seerr-check.py`: drives the screens in WebKit against a fake of the server and Seerr that remembers a request, with the
  keyboard only (see its header). It checks the search row, each state of the page, the dialog with and without 4K and
  with a quality, season choice, cancel, retry, the item menu, a failing request, a title the library has, Settings > Seerr
  including the keyboard, German and English, and that Back closes everything.

## The first run with the real instance

Compare what the box shows with Seerr's web interface, once, with the key entered under Settings > Seerr:

1. **Connect**: Save and connect answers "Connected as <your Seerr user>". If it says the key was refused, check the key and that
   the address is Seerr's own (not behind a login proxy that answers HTML).
2. **Search**: a title you know is not in the library appears under "Not in your library" with its poster; one you do have does not.
   A title Seerr lists as available is left out of the row (see Open).
3. **A request**: request a movie; the page says "Waiting for approval" or, with an administrator's key, "Approved, waiting for the
   download", and Seerr's web interface shows the same request under the administrator's name.
4. **Progress**: while Radarr downloads, the page shows a percentage and a time. This is the least certain field: if it shows no
   progress while Seerr's web interface does, compare `mediaInfo.downloadStatus` in `GET /api/v1/movie/<id>`.
5. **Library link**: when Jellyfin has scanned it, the same title opens the library's page with Play. If a title that Jellyfin has
   keeps showing the Seerr page, compare `mediaInfo.jellyfinMediaId` with the item's id in Jellyfin.
6. **4K**: the toggle shows only if Seerr's Settings list a server marked 4K; check Seerr > Settings > Radarr.
7. **Cancel / Retry**: cancel the request again; the title returns to "Request". A failed one (stop Radarr, request, start it, press Retry) is the
   only way to see Retry for real.

## Open

- The Requests tab with the discover rows and the list of requests (the server routes exist: `discover`, `requests`).
- A Seerr user per Jellyfin user has no screen; fill `users` in the settings file by hand if wanted.
- 4K and quality are sent for movies and shows alike; a Sonarr v3 language profile is not.
- A title that Seerr calls available but that Jellyfin has not scanned is missing from the search row (it is dropped as
  "available"); it appears as soon as the library has it.
