# Phone remote

A page that turns an iPhone (or any phone browser) into a remote for Lumon TV: a swipe area, Back, Select and Options buttons, and a text field that appears when the TV opens a text entry. It is a buildless page in `ui/public/remote/` (HTML, CSS, JavaScript, a web app manifest and icons) that `lumon-server` serves at `/remote/`; it is a progressive web app without a service worker, because a remote has nothing to show without the TV.

## Install on the phone

Open `http://<box>:8100/remote/` in Safari, choose Share, Add to Home Screen. The page then starts full-screen as "Lumon". The address needs an IP or a name the phone resolves (`coreelec.local` works through mDNS).

## Controls

| Control | Sends |
|---------|-------|
| Swipe on the pad | An arrow key for every 44 px of finger travel; a longer drag repeats, and a turn needs a new run-up |
| Tap on the pad, Select | `Enter` |
| Back | `Escape` |
| Options | `c`, which opens the context menu of a title or episode |

The dot at the top is green while the remote reaches the server and red when it does not; the event stream reconnects by itself.

## Text entry

While the TV shows its text entry (the search, the server address, the Jellyfin sign-in, the OMDb key) the page slides up a field with the entry's label and a Done button.

- The field sends its whole content with every change (`POST /api/text`), so autocorrection, paste, dictation and the iOS keyboard's own Backspace work. The TV takes it as typed text; Done, or the keyboard's Done key, sends `Enter`, which finishes the entry. Cancel clears the text and sends `Escape`, which closes an empty entry.
- The text on the TV is followed back into the field, so a change from a controller shows up on the phone.
- The TV reports in `POST /api/ui` whether `Enter` would open an entry. When it would, the remote focuses its field inside the tap that selects, because iOS raises the keyboard only for a focus that a touch causes. The keyboard then rises together with the entry. If the TV opens an entry another way (a controller), the sheet slides up and one tap on its field raises the keyboard.
- A secret field (a password, a token, the OMDb key) is reported without its text: the TV page sends an empty string and the server drops the text of any entry marked secret. The field on the phone is a password field.

## Sign-ins handed to the phone

While the TV shows a sign-in that happens on a website (the MDBList sign-in of Settings › Ratings), the page reports it as
`link` (`{"label","url"}`) and the remote shows a button above the swipe area that opens the address, with the code filled
in. Only `https` addresses are opened.

## Protocol

| Route | Content |
|-------|---------|
| `POST /api/key` `{"key"}` | A key of the UI: an arrow, `Enter`, `Escape`, or one printable character |
| `POST /api/text` `{"text"}` | The whole text of the open entry, at most 512 characters, without control characters |
| `GET /api/remote` | Server-sent events, one JSON state per message (the current one first): `{"kb":null,"entryNext":false,"link":null}`, with `kb` as `{"label","text","secret"}` while an entry is open and `link` as `{"label","url"}` while a sign-in waits |
| `POST /api/ui` | The page of the TV reports that state; only on the loopback listener |
| `GET /api/input` | The keys of controllers, keyboards and remotes for the page of the TV; a text arrives as the named event `text` with the JSON string as data |

## Network

`LUMON_BIND` stays on the loopback address and carries the whole API, which has no sign-in. `LUMON_REMOTE_BIND` (for example `[::]:8100`, IPv6 and IPv4 on one socket) opens a second listener that serves only `/remote/`, `/api/key`, `/api/text` and `/api/remote`. Settings, the Jellyfin account, playback and power are not reachable there, and a page of another site cannot press keys (a POST that names an origin must come from the listener's own address). Anyone on the network can press keys and type into an open entry, as with any network remote. `tools/box/lumon.service` sets `[::]:8100`; the NixOS module has `services.lumon.remotePort` (null by default). The listener takes IPv6 as well, because a phone tries the IPv6 addresses of the box's name first.

## Checks

`tools/remote-check.py` drives a WebKit page as the TV and an iPhone-sized WebKit page as the remote against a running server: swipes to the Search tab, selects, cancels, selects again, types, finishes, and checks the result (instructions in its header; it needs the fixture library). `cargo test -p lumon-server` covers the routes, including that the network listener serves nothing else.
