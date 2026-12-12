import unittest

from soak_logic import capture_matches, frozen, holes_judged, visible


class SoakLogic(unittest.TestCase):
    def test_position_is_not_visible(self):
        a = {"route": "player", "osd": False, "pos": 0.1, "playing": True}
        b = dict(a, pos=0.2)
        self.assertEqual(visible(a), visible(b))

    def test_focus_is_visible(self):
        a = {"route": "home", "row": 1, "cols": [0, 2]}
        self.assertNotEqual(visible(a), visible(dict(a, row=2)))
        self.assertNotEqual(visible(a), visible(dict(a, cols=[0, 3])))

    def test_item_menu_row_is_visible(self):
        a = {"route": "home", "dialog": "item", "itemMenu": {"row": 0}}
        self.assertNotEqual(visible(a), visible({"route": "home", "dialog": "item", "itemMenu": {"row": 1}}))

    def test_frozen_needs_two_visible_changes_and_no_flips(self):
        self.assertTrue(frozen(2, 100, 100))
        self.assertFalse(frozen(1, 100, 100))
        self.assertFalse(frozen(5, 100, 101))
        self.assertFalse(frozen(0, 100, 100))

    def test_capture_across_a_screen_change_is_not_judged(self):
        before = {"route": "detail", "detailId": "x"}
        after = {"route": "player", "detailId": "x"}
        self.assertFalse(holes_judged(before, after))
        self.assertTrue(holes_judged(before, dict(before, pos=0.5)))

    def test_player_is_never_judged_for_holes(self):
        player = {"route": "player", "osd": True}
        self.assertFalse(holes_judged(player, player))
        self.assertFalse(holes_judged(None, None))
        self.assertTrue(capture_matches(None, None))


if __name__ == "__main__":
    unittest.main()
