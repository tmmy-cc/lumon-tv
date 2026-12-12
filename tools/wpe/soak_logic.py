"""The pure parts of the soak check in render_check.py: what the user can see of the page's state, when a picture counts as frozen
and when a capture may be judged against the screen the probe named."""

# The fields of the page's state that change what is drawn. The playback position, the server's status, the ratings and the
# like change all the time without a visible effect (the player with its controls hidden shows only the video), so they are not here.
VISIBLE_KEYS = ("route", "dialog", "settingsPage", "menu", "menuIdx", "zone", "row", "cols", "tab", "activeTab", "detailId",
                "detailZone", "detailBtn", "ep", "osd", "pzone", "pidx", "powerRow", "search")


def visible(state):
    """The part of the state that decides the picture, as something comparable."""
    state = state or {}
    item_menu = state.get("itemMenu")
    keyboard = state.get("kb")
    return (tuple(repr(state.get(key)) for key in VISIBLE_KEYS),
            item_menu.get("row") if isinstance(item_menu, dict) else None,
            bool(keyboard))


def frozen(visible_changes, flips_before, flips_after):
    """A frozen picture: the page changed what it shows at least twice and no frame reached the display."""
    return visible_changes >= 2 and flips_after == flips_before


def capture_matches(before, after):
    """Whether the screen was the same before and after a capture, so that a count of transparent pixels belongs to it."""
    return visible(before) == visible(after)


def holes_judged(before, after):
    """Transparent pixels count as holes only off the player and only when the screen did not change during the capture."""
    return capture_matches(before, after) and (before or {}).get("route") not in (None, "player")
