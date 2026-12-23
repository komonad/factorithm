"""Check tile conflicts and compare CUDA merge prices with a scalar reference."""

import heapq
import os
import unittest

import numpy as np
from outlets import Device, Graph, Route, pack, read, resources


def tiny():
    def belt(x, y, d):
        return [
            x + 0.5,
            y + 0.5,
            1,
            1,
            d * 4,
            "turbo-transport-belt",
            "",
            "",
            "",
            "normal",
            ["gear"],
        ]

    ents = [
        belt(x, y, 1 if x < 7 else d) for y, d in [(1, 2), (3, 0)] for x in range(1, 8)
    ]
    ents.append(belt(7, 2, 1))
    return {
        "layout": {"entities": ents, "links": [], "wires": [], "width": 9, "height": 5},
        "ports": [{"x": 8.5, "y": 2.5, "item": "gear", "role": "output"}],
    }


def scalar(g, root, reverse, cost):
    adj = [[] for _ in g.keys]
    for i, (a, b, *_) in enumerate(g.edges):
        x, y = (b, a) if reverse else (a, b)
        adj[x].append((y, cost[i]))
    dist = [0x1FFFFFFF] * g.n
    dist[root] = 0
    queue = [(0, root)]
    while queue:
        p, node = heapq.heappop(queue)
        if p != dist[node]:
            continue
        for v, w in adj[node]:
            if dist[v] > p + w:
                dist[v] = p + w
                heapq.heappush(queue, (dist[v], v))
    return dist


class Outlets(unittest.TestCase):
    def test_unproven_source_keeps_two_opposite_feeds(self):
        doc = tiny()
        board = read(doc)
        self.assertEqual(board[3][0].pin, ((1, 1), (1, 3)))
        self.assertEqual(board[4], {(1, 1): None, (1, 3): None})
        g = Graph(doc, 6, board[3], board)
        for _, a, _, b, m in g.meets[0]:
            self.assertEqual(g.keys[a][1] ^ 2, g.keys[b][1])
            self.assertNotEqual(g.keys[a][1] % 2, g.keys[m][1] % 2)
        doc["layout"]["wires"].append([7.5, 2.5, 6.5, 1.5, 1])
        self.assertFalse(read(doc)[3])

    def test_underground_resources_distinguish_axes_and_mouths(self):
        def usage(t):
            return set(resources([t]))

        a = usage((1, 3, 1, 5))
        self.assertTrue(a.isdisjoint(usage((3, 2, 2, 3))))
        self.assertTrue(a.isdisjoint(usage((2, 3, 1, 0))))
        self.assertFalse(a.isdisjoint(usage((4, 3, 3, 2))))
        self.assertFalse(a.isdisjoint(usage((6, 3, 2, 3))))

    def test_joint_solution_can_reject_both_locally_shortest_routes(self):
        def r(i, xs):
            tracks = tuple((x, 0, 1, 0) for x in xs)
            return Route(i, 0, tracks, frozenset(resources(tracks)), 0, ())

        a, b = r(0, [1]), r(0, [2, 3])
        c, d = r(1, [1]), r(1, [4, 5])
        p = r(2, [1, 6])
        sol, _ = pack([{0: a, 1: b}, {0: c, 1: d}, {0: p}], 100)
        self.assertEqual(sol, [b, d, p])
        self.assertIsNone(pack([{0: a}, {0: c}], 100)[0])

    @unittest.skipUnless(os.getenv("FACTORITHM_CUDA_TEST"), "requires CuPy and CUDA")
    def test_directed_distance_fields_match_dijkstra(self):
        doc = tiny()
        board = read(doc)
        g = Graph(doc, 6, board[3], board)
        device = Device(g)
        cost = [
            10 * (1 + r) + b * 5 + int(r > 0) * 2 for _, _, (_, _, _, r), b in g.edges
        ]
        price = np.full(g.n, 10, dtype=np.int32)
        _, scores = device.run(cost, price, len(g.meets[0]))
        dist = [scalar(g, i, False, cost) for i in range(len(g.roots))]
        for root, ranked in zip(g.exits, scores[0]):
            rev = scalar(g, root, True, cost)
            m = g.meets[0]
            reference = sorted(
                (dist[a][u] + dist[b][v] + rev[z] + 10) * len(m) + j
                for j, (a, u, b, v, z) in enumerate(m)
            )
            self.assertEqual(reference, ranked.tolist())


if __name__ == "__main__":
    unittest.main()
