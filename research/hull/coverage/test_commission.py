from copy import deepcopy
from unittest import TestCase

from commission import shield_adapters
from progression import heating_settings


def entity(name, x, y):
    return dict(name=name, position=dict(x=x, y=y))


class TestShield(TestCase):
    def test_extra_rods_only_protect_exterior_measurement_ports(self):
        units = [entity("lightning-rod", 15.5, 4.5), entity("pipe", 0.5, 4.5),
                 entity("ee-infinity-pipe", -0.5, 4.5), entity("ee-infinity-loader", -0.5, 3.5)]
        before = deepcopy(units)
        self.assertEqual(shield_adapters(units, 2, 15, 0, 12), 1)
        self.assertEqual(units[:4], before)
        self.assertEqual(units[4], dict(entity("lightning-rod", 0.5, -0.5), entity_number=5))

    def test_central_port_uses_a_free_site_without_obstructing_a_neighbour(self):
        units = [entity("lightning-rod", 15.5, 21.5), entity("pipe", 0.5, 22.5),
                 entity("transport-belt", 0.5, 21.5), entity("ee-infinity-pipe", -0.5, 22.5)]
        before = deepcopy(units)
        self.assertEqual(shield_adapters(units, 3, 15.5, 0, 44), 1)
        self.assertEqual(units[:4], before)
        self.assertEqual(units[-1]["position"], {"x": 0.5, "y": 23.5})

    def test_unprotected_construction_cannot_be_covered_by_test_equipment(self):
        units = [entity("lightning-rod", 15.5, 3.5), entity("pipe", 0.5, 4.5),
                 entity("ee-infinity-pipe", -0.5, 4.5)]
        with self.assertRaises(ValueError):
            shield_adapters(units, 2, 15, 0, 12)
        self.assertEqual(len(units), 3)

    def test_protected_adapters_do_not_add_entities(self):
        units = [entity("lightning-rod", 14.5, 4.5), entity("pipe", 0.5, 4.5),
                 entity("ee-infinity-pipe", -0.5, 4.5)]
        self.assertEqual(shield_adapters(units, 2, 15, 0, 12), 0)
        self.assertEqual(len(units), 3)

class TestHeaterAdapter(TestCase):
    def test_tower_charge_must_use_a_fueled_slot_and_match_the_inlet(self):
        request = dict(id=dict(name="solid-fuel", quality="normal"),
                       items=dict(in_inventory=[dict(stack=0, inventory=1, count=12)]))
        row = entity("heating-tower", 3.5, 2.5)
        built = dict(row, items=[request])
        with self.assertRaises(ValueError):
            heating_settings(row, built, {"coal"})
        heating_settings(row, built, {"solid-fuel"})
        self.assertEqual(row, built)
        request["items"]["in_inventory"][0]["inventory"] = 2
        self.assertNotEqual(row, built)

    def test_heater_adaptation_changes_only_the_temperature(self):
        threshold = dict(first_signal=dict(type="virtual", name="signal-T"), constant=120, comparator="<")
        row = dict(name="burner-inserter", control_behavior=dict(circuit_condition=threshold))
        built = deepcopy(row)
        built["control_behavior"]["circuit_condition"]["constant"] = 130
        heating_settings(row, built, {"solid-fuel"})
        self.assertEqual(row, built)
        built["control_behavior"]["circuit_condition"]["constant"] = 100
        with self.assertRaises(ValueError):
            heating_settings(row, built, {"solid-fuel"})
