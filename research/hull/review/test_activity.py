import hashlib
import unittest

from activity import bind, output_hands, summarize


class Activity(unittest.TestCase):
    def test_commissioned_fixture_is_bound_to_both_digests(self):
        base = {"levels": {}, "blueprint": "test", "construction_blueprint": "construction"}
        installed = {"blueprint": "tapped", "construction_sha256": hashlib.sha256(b"construction").hexdigest()}
        case = {"blueprint_sha256": hashlib.sha256(b"tapped").hexdigest()}
        report = {"levels": {}, "cases": [case]}
        self.assertIs(bind(base, installed, report), case)
        for key in ("blueprint", "construction_sha256"):
            with self.assertRaises(ValueError):
                bind(base, {**installed, key: "other"}, report)

    def test_final_recipe_cannot_reclassify_a_mixed_station(self):
        machine = {"name": "recycler", "position": {"x": 0, "y": 0}, "speed": 1.1,
                   "recipe": "stone-recycling", "crafts": 2, "beacons": 0,
                   "states": {"working": 33, "full_output": 27},
                   "completions": {"stone-recycling": 1, "ice-recycling": 1}}
        layout = {"layout": {"entities": [[4, 5, 4, 2, 0, "recycler", ""]]},
                  "recovery": {"intakes": [{"x": 4, "y": 5}]}}
        activity, = summarize(layout, {"machines": [machine]}, 1)
        self.assertEqual((activity["index"], activity["recipe"]), (0, "intake"))
        self.assertEqual(len(activity["mix"]), 2)
        with self.assertRaises(ValueError):
            summarize(layout, {"machines": [machine]}, 2)

    def test_a_transfer_in_progress_has_independent_tallies(self):
        hand = {"position": {"x": 1.5, "y": 0.5}, "source": {"x": 0, "y": 0},
                "source_name": "recycler", "name": "bulk-inserter", "items": {"ice": 3},
                "moved": 3, "transfers": 2, "occupied_ticks": 54}
        data = {"ticks": 120, "samples": 2, "counts": [{"ice": 4}],
                "activity": [{"center": [1.5, 0.5], "stock_sum": 6, "stock_max": 4,
                              "states": {"working": 90, "waiting_for_space_in_destination": 30}}]}
        case = {"hands": [hand], "machines": [
            {"position": {"x": 0, "y": 0}, "recovery": {"extraction": data}}]}
        entities = [[2.5, 1.5, 1, 1, 0, "bulk-inserter", ""]]
        record, = output_hands(entities, case, 2, (1, 1))
        self.assertEqual((record["rate"], record["cycles"], record["avg_stock"]), (1.5, 1., 3.))
        self.assertEqual(record["states"]["working"], 0.75)
        with self.assertRaises(ValueError):
            output_hands(entities, case, 1, (1, 1))
