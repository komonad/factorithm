from unittest import TestCase

from channels import activity, inspect


def pipe(x, kind="ee-infinity-pipe", heading=0):
    return [x, 0.5, 1, 1, heading, kind, "", "", "", "normal", ["water"]]


def inlet(x, heading):
    return [x, 0.5, heading, "water", True]


class ChannelTests(TestCase):
    def setUp(self):
        self.layout = dict(
            entities=[pipe(0.5), pipe(5.5, "pipe-to-ground", 12), pipe(11.5, "pipe-to-ground", 4)],
            links=[[5.5, 0.5, 11.5, 0.5, 1]],
            fluid_ports=[inlet(0.5, 12), inlet(5.5, 4), inlet(11.5, 12), inlet(16.5, 4)],
            fluid_boxes=[[0, 1], [2, 3]], bidirectional_ports=[0, 1, 2, 3])

    def audit(self):
        result, = inspect(self.layout, {"water": 1})
        return result

    def test_return_pipe_reaches_the_external_sink_through_an_output_box(self):
        for p in self.layout["fluid_ports"]:
            p[4] = False
        self.assertFalse(inspect(self.layout, {"water": 1}))
        result, = inspect(self.layout, {"water": 1}, inlet=False)
        self.assertEqual(result["supplied"], 2)
        self.assertEqual(result["dependent"], 1)
        self.assertEqual(result["active"], 1)

    def test_exposed_ends_match_the_contact_normal(self):
        result = self.audit()
        self.assertEqual(result["supplied"], 2)
        self.assertEqual(result["dependent"], 1)
        self.assertEqual(result["lost"], [2])
        self.assertEqual(result["active"], 1)
        self.assertEqual(result["length"], 7)
        self.layout["entities"][2][4] = 0
        self.assertEqual(self.audit()["supplied"], 1)

    def test_one_way_mouth_cannot_form_a_relay(self):
        self.layout["bidirectional_ports"] = [0, 2, 3]
        result = self.audit()
        self.assertEqual(result["boxes"], 1)
        self.assertEqual(result["supplied"], 0)
        self.assertEqual(result["dependent"], 0)
        self.assertEqual(result["lost"], [])

    def test_only_the_shared_input_contributes_to_activity(self):
        records = [dict(name="electromagnetic-plant", recipe=recipe, segments=[5], crafts=3)
                   for recipe in ("supercapacitor", "electromagnetic-science-pack", "electrolyte")]
        stats = activity(dict(fluid_segments={"5": "electrolyte"}, machines=records), "electrolyte")
        self.assertEqual(stats["machines"], 1)
        self.assertEqual(stats["running"], 1)

    def test_two_open_faces_can_have_independent_supplies(self):
        self.layout["entities"].append(pipe(16.5))
        result = self.audit()
        self.assertEqual(result["active"], 2)
        self.assertEqual(result["dependent"], 0)

    def test_adjacent_machines_join_at_their_shared_face(self):
        self.layout["entities"] = [pipe(0.5)]
        self.layout["links"] = []
        self.layout["fluid_ports"][2:] = [inlet(4.5, 12), inlet(9.5, 4)]
        self.assertEqual(self.audit()["dependent"], 1)
        self.layout["fluid_ports"][2][1] = 1.5
        self.assertEqual(self.audit()["dependent"], 0)
