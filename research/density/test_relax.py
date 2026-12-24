"""Compare translation costs with integer geometry and check the routed search inputs."""

import os
import unittest

import numpy as np
from relax import RADIUS, masks, penalties, proposals, select


def block(x, y):
    return {
        "occupied": [[0, 0], [0, 1], [1, 1]],
        "reserved": [[2, 1]],
        "at": [x, y],
        "fluids": {"water": [[0, 0]]},
        "in": [["ore", 1, 0, 0, 1]],
        "out": [["plate", 1, 1, 1, 1]],
    }


class Selection(unittest.TestCase):
    def test_repeated_placements_share_one_slot(self):
        rows = np.array([[0, 1, 1, 1, 1, 0], [0, 1, 1, 1, 1, 0], [0, 1, 1, 1, -1, 0]])
        actual = np.array(list(select(rows, 4)))
        self.assertEqual(len(actual), 2)
        np.testing.assert_array_equal(actual, list(select(rows[::-1], 4)))

    def test_contacts_include_input_approaches_and_output_landings(self):
        fixed, access, bounds = masks(block(3, 1))
        self.assertEqual(bounds[:4], [2, 5, 1, 2])
        self.assertIn((2, 1), fixed)
        self.assertIn((5, 2), fixed)
        self.assertGreater(access[3, 0], access[3, -1])


@unittest.skipUnless(os.getenv("FACTORITHM_CUDA_TEST"), "requires CuPy and CUDA")
class Cuda(unittest.TestCase):
    def test_displacement_table_matches_pairwise_overlap(self):
        shapes = [masks(block(4, 1)), masks(block(13, 4))]
        table = penalties(shapes).get()
        a, ap, _ = shapes[0]
        b, bp, _ = shapes[1]
        for y in range(-RADIUS, RADIUS + 1):
            for x in range(-RADIUS, RADIUS + 1):
                moved = {(i + x, j + y) for i, j in a}
                weight = sum(bp.get(q, 0) for q in moved) + sum(
                    ap.get((i - x, j - y), 0) for i, j in b
                )
                value = (len(b & moved) << 16) + weight
                self.assertEqual(table[0, 1, RADIUS + y, RADIUS + x], value)
                self.assertEqual(table[1, 0, RADIUS - y, RADIUS - x], value)

    def test_proposals_fit_and_leave_the_interface_clear(self):
        f = {
            "blocks": [block(4, 1), block(11, 4)],
            "size": [17, 9],
            "order": [1, 0],
            "paths": [[[0, 0], [1, 0], 1, False]],
        }
        result = proposals(f, 123, 1024, 16, [4, 2])
        self.assertEqual(result, proposals(f, 123, 1024, 16, [4, 2]))
        _, jobs = result
        self.assertTrue(jobs)
        for job in jobs:
            occupied = set()
            moves = {k: (x, y) for k, x, y in job["moves"]}
            for i, b in enumerate(f["blocks"]):
                dx, dy = moves.get(i, (0, 0))
                for x, y in masks(b)[0]:
                    self.assertTrue(1 <= x + dx < 12 and 0 <= y + dy < 7)
                    self.assertNotIn((x + dx, y + dy), occupied)
                    occupied.add((x + dx, y + dy))


if __name__ == "__main__":
    unittest.main()
