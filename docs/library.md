# Library, artwork, scores and power

The server talks to Jellyfin itself.

## Account

Sign in under Settings > Jellyfin with the address, a user name and a password (the server
creates an access token and forgets the password) or with an access token from the Jellyfin
dashboard (an API key belongs to no user: the user name field says which user it acts as, else the first administrator is used). The token is kept in the settings file (`LUMON_SETTINGS`, mode 0600) and is never
returned by the API or written to a log. `JELLYFIN_URL`, `JELLYFIN_TOKEN` and `JELLYFIN_USER`
work as a fallback.

## Sync

`crates/jellyfin` keeps a local copy of the movies and series (`LUMON_CACHE`). Each round asks for
the items saved since the last round (`MinDateLastSaved`) and removes what is gone from the
server's id list. A sign-in starts a round at once; otherwise it runs every minute. Each item
carries the fields the screens show:

- title, year, runtime, genres, plot, age rating and tagline,
- the community score, the critic score (Rotten Tomatoes as far as the server has it) and the IMDb id,
- the tracks of the file: video codec, resolution and range (SDR, HDR10, HDR10+, HLG, Dolby Vision
  with its profile), the audio tracks with language, format, channels and Dolby Atmos or DTS:X, the
  subtitle tracks with forced and SDH flags,
- for episodes the series, season, episode number and premiere date.

`GET /api/item/:id` returns one title with these fields; for a series it also lists the episodes
in order of season and number. `GET /api/rows` builds the home rows (the resume points are read
live).

## Artwork

`GET /art/:id/:file` serves `poster.jpg`, `card.jpg`, `backdrop.jpg` and `logo.png`. They are
fetched from Jellyfin on first use (`Primary`; `Thumb`, else `Backdrop`, else `Primary`;
`Backdrop`, else `Primary`; `Logo`) into `LUMON_ART/<id>/` and served from there afterwards. When the
item changes on the server its folder is emptied. An image the server does not have is not asked for
again for a day, and the art that comes with the UI (`ui/public/art`) stands in for it. The folders keep to 128 MiB
together: before a new image is written the folders of the items unused for longest are removed, and an image that
cannot be written is served without being kept. Without
`LUMON_ART` or without an account only the bundled art is served.

## Scores

IMDb, Rotten Tomatoes and Metacritic scores come from OMDb (`crates/ratings`), which is asked by
IMDb id and needs a free key from <https://www.omdbapi.com>. Enter it under Settings > Ratings; the
server checks it against a known title, keeps it in the settings file and fetches the scores of the
library in the background (at most 300 titles per round; the free key allows 1000 a day). Answers
are kept in `LUMON_RATINGS` and asked for again after two weeks. A title OMDb does not know is
kept as an empty answer. The key does not appear in any error. Without a key the details page
shows the server's own community score and, where the server has one, its critic score as the
Rotten Tomatoes score.

OMDb has no Rotten Tomatoes or Metacritic scores of TV shows. MDBList (<https://mdblist.com>) has them, and fills in what
OMDb lacks, for shows and for movies:

- The box signs in as an app registered at mdblist.com/developer (`LUMON_MDBLIST_CLIENT_ID`, the NixOS option
  `services.lumon.mdblistClientId`); without it the settings offer no sign-in. No API key is built in, and the requests
  count against the user's own MDBList account (1000 a day on the free plan).
- Settings > Ratings > Connect MDBList starts the OAuth device-code sign-in: the TV shows a code, the address and a QR
  code, the phone remote shows a button that opens the page with the code filled in, and the user approves Lumon TV
  there. The server asks every five seconds until they did (`/api/mdblist`, `/api/mdblist/login`, `/cancel`,
  `/logout`, `/qr.svg`). Only reading is asked for.
- The access and refresh tokens are kept in the settings file and never sent to the page. The access token lasts 30
  days and is renewed a day before it ends, or when MDBList refuses it; a refresh that MDBList refuses signs the box out.
- MDBList is asked when a details page opens, as its rules for household use ask, and only when OMDb's answer lacks
  Rotten Tomatoes or Metacritic. Its answers are kept apart from OMDb's in `LUMON_RATINGS`, at most seven days, and
  OMDb's own scores stay first.

## Users

With an administrator's sign-in (or an API key), the box can act as any user of the Jellyfin server, as on a shared TV:
no password of the other user is asked for.

- The user button in the header, left of the power button, opens the user switch: the whole screen under glass, the
  users as round pictures (Jellyfin's user picture, else the initials) with their names. Jellyfin keeps no full name, so
  the user name is shown. Disabled users and users hidden from the sign-in screen are left out. The button shows only
  when the account may list the users and there is more than one (`GET /api/users`).
- After half an hour without a key and without playback the user switch opens by itself, over the home screen or a
  details page. Choosing the user who was watching closes it, and everything goes on where it was.
- Choosing another user (`POST /api/users/switch`) syncs that user's library first and then takes it over: the home
  screen starts anew with the user's rows, watched flags and resume points. The choice is kept in the settings file.
- Resume points and watched flags are written for the user the box acts as. Playback is reported to Jellyfin's sessions
  only while the box acts as the user the token belongs to, because Jellyfin records a reported playback for that user.
  Pushed user data (the WebSocket) is applied only for the user the box acts as.

## Watched and resume

The watched flag and the resume point are the ones of the Jellyfin user, read with each item and written back, so other
Jellyfin clients see them.

- Playing an item that has a resume point starts there (a point under 10 seconds in is ignored). The details page then
  shows `Resume 20:09`. The context menu offers Play from the beginning, which clears the point first.
- The position is written when playback stops, when another item replaces it and every 20 seconds
  (`POST /UserItems/{id}/UserData`). An item with `watchedThresholdPct` percent of its runtime or less left (default 10,
  Settings > Playback, 0 to 50), or whose file ends, is marked as watched (`POST /UserPlayedItems/{id}`), which drops its
  resume point. A start that stopped within 10 seconds leaves no point.
- `c`, the menu key of a remote or the north or west button of a controller opens the context menu of a movie or an
  episode (in the rows and on the details page): Mark as watched or Mark as not seen (`POST /api/watched
  {"id", "watched"}`), Play from the beginning. A watched title shows a check on its card.
- The library kept here is updated in place after a change; the details of a movie or an episode are read from the server
  again each time they open. Changes made in other clients reach the rows with the next full sync.

## Power

The power button at the right of the home header opens a dialog with Power off and Restart.
`POST /api/power {"action": "poweroff" | "reboot"}` runs the command of
`LUMON_POWER_OFF` (default `systemctl poweroff`) or `LUMON_POWER_REBOOT` (`systemctl reboot`) a moment after the answer. A running playback is
stopped first. An empty command removes the action from the dialog.

## Running the server and the UI without Jellyfin

`tools/mock-services.py` answers as Jellyfin (port 18096) and OMDb (port 18097, key `MOCKKEY`) with
the fixture library, so that the whole path can be tried on a development machine:

```sh
tools/mock-services.py &
JELLYFIN_URL=http://127.0.0.1:18096 JELLYFIN_TOKEN=t JELLYFIN_USER=u LUMON_ART=/tmp/art \
  LUMON_RATINGS=/tmp/ratings.json LUMON_SETTINGS=/tmp/settings.json LUMON_OMDB_BASE=http://127.0.0.1:18097 \
  target/debug/lumon-server
```
