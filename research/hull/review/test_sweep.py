import json
import tempfile
import unittest
from pathlib import Path

from sweep import frontier, scan


class Sweep(unittest.TestCase):
    def test_native_choices_preserve_omitted_caps_and_shared_replays(self):
        layout = {"blueprint": "factory", "ports": [], "processes": [], "layout": {},
                  "metrics": {"interface_width": 9, "depth": 5}, "search": {"attempts": 2}}
        sweep = {"axis": "max_depth", "entries": [{"layout": layout, "probe": 6}],
                 "choices": [{"choice": None, "limit": 4}, {"choice": 0, "limit": 5},
                             {"choice": 0, "limit": 6}], "probes": [6], "candidates": 3, "job": {}}
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "sweep.json"
            path.write_text(json.dumps(sweep), encoding="utf8")
            data = scan(path, direct=True)
            key, = data["solutions"]
            self.assertEqual(data["samples"], {"d": [[5, key], [6, key]], "w": []})
            self.assertEqual(data["frontier"]["unavailable"], [4])
            self.assertEqual(data["frontier"]["sources"][key], ["d", 6, 2])

    def test_pool_respects_production_and_orders_opposite_span(self):
        def batch(key, depth, width, bound, status=None):
            solution = {"metrics": dict(depth=depth, interface_width=width, pattern_score=95,
                                        routing_tiles=20), "verified": status}
            return dict(solutions={key: solution}, samples={"d": [[bound, key]], "w": []},
                        task=dict(per_min={"iron-plate": 60}, constraints={}))

        data = batch("narrow", 5, 8, 4)
        frontier(data, [batch("deep", 7, 6, 8), batch("failed", 3, 2, 5, "failed")])
        self.assertEqual(data["samples"]["d"], [[4, "narrow"], [5, "narrow"], [6, "narrow"],
                                                 [7, "deep"], [8, "deep"]])
        other = batch("different", 2, 1, 7)
        other["task"]["per_min"]["iron-plate"] = 600
        with self.assertRaises(ValueError):
            frontier(data, [other])
