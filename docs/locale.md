# Language, time zone and formats

Settings > Region sets four things; they are kept in the settings file and apply at once.

- **Language** (`language`): `en` or `de`. Texts are looked up by their English wording in `ui/src/i18n-de.ts`; a text without an entry stays
  English, so new screens work before they are translated. Menus, tabs, row titles, the details page, the settings and the dialogs are
  translated; the sentences of the settings pages that are built from several parts and the titles and plots from Jellyfin are not.
- **Time zone** (`timezone`): a zone from the box's `zone1970.tab`, or empty for the box's own. The browser runs on UTC, so the
  server takes the box's zone from `LUMON_TIMEZONE`, else `TZ`, else UTC; the page asks
  `/api/locale` for it and formats every time itself. The setting changes only what Lumon TV shows, not the clock of the box.
- **Time format** (`timeFormat`): `12h` or `24h`. **Date format** (`dateFormat`): `mdy`, `dmy` or `ymd`.

`GET /api/locale` answers the zone in effect, the zone of the box and the list of zones. The server refuses values that are not in these lists.
