import unittest

from campaign_stagnation import stagnation_alerts


def turn(number, *, wars=(), changes=(), ships=0, land=0, stock=3, output=1):
    return {
        "comparison": {"turn": number, "active_wars": wars, "changes": changes, "land": land},
        "naval_battles": [dict(attacker=2, defender=1, attacker_ships_lost=ships,
                               defender_ships_lost=0)],
        "economy": {
            "market": [{"commodity_id": 1, "tick": {"unmet_demand": 2}}],
            "nations": [dict(nation_id=1, present_opening=True, present_closing=True,
                             stockpiles=[dict(commodity_id=1, opening=stock, closing=stock)],
                             industry=[dict(building_type_id=9, opening_active=3,
                                            closing_active=3, actual_output=output)])],
        },
    }


class StagnationTests(unittest.TestCase):
    def test_quiet_peace_is_informational_and_active_output_is_not_a_shortage(self):
        result = stagnation_alerts([turn(n, stock=0) for n in range(1, 4)], {1}, 3)
        self.assertEqual([(r["kind"], r["severity"]) for r in result], [("territory", "info")])

    def test_zero_loss_engagements_do_not_hide_a_stalled_war(self):
        turns = [turn(n, wars=[[1, 2]]) for n in range(1, 6)]
        turns[2] = turn(3, wars=[[1, 2]], ships=1, changes=[[3, 4]])
        result = stagnation_alerts(turns, {1, 2}, 2)
        war = [r for r in result if r["kind"] == "war"]
        self.assertEqual([(r["start_turn"], r["end_turn"], r["quarters"]) for r in war],
                         [(1, 2, 2), (4, 5, 2)])
        self.assertEqual(war[0]["nation_ids"], [1, 2])
        self.assertEqual(war[0]["evidence"]["naval_battles"], 2)

    def test_land_combat_transfer_and_peace_reset_war_window(self):
        turns = [turn(1, wars=[[1, 2]]), turn(2, wars=[[1, 2]], land=1),
                 turn(3, wars=[[1, 2]]), turn(4, wars=[[1, 2]], changes=[[2, 1]]),
                 turn(5, wars=[[1, 2]]), turn(6), turn(7, wars=[[1, 2]])]
        self.assertFalse(any(r["kind"] == "war" for r in stagnation_alerts(turns, {1}, 2)))

    def test_depleted_input_with_idle_capacity_warns_and_counts_market_evidence(self):
        depleted = [turn(n, stock=0, output=0) for n in range(1, 4)]
        depleted[1]["economy"]["nations"][0]["stockpiles"] = []  # Sparse zero endpoints.
        result = stagnation_alerts(depleted + [turn(4)], {1}, 3)
        resource, = (r for r in result if r["kind"] == "resource")
        self.assertEqual((resource["start_turn"], resource["end_turn"], resource["severity"]),
                         (1, 3, "warning"))
        self.assertEqual(resource["commodity_id"], 1)
        self.assertEqual(resource["evidence"]["market_unmet_demand_quarters"], 3)
