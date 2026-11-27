import unittest
from unittest.mock import patch

from campaign_metrics import economy_metrics, read_campaigns, top_two_margin


class CampaignMetricsTests(unittest.TestCase):
    def test_book_denominators_missing_rows_and_stockout_censoring(self):
        def turn(timber, ticks):
            stockpiles = [] if timber == 0 else [{"commodity_id": 1, "closing": timber}]
            return {"economy": {
                "market": ticks,
                "nations": [{"nation_id": 7, "present_closing": True, "stockpiles": stockpiles,
                             "industry": [{"building_type": "example", "closing_active": 4,
                                           "actual_output": 1}]}],
            }}

        market = {"opening_quote_cents": 100, "closing_quote_cents": 110,
                  "tick": {"demand": 20, "supply": 10, "sold": 5},
                  "executions": [{"buyer_id": 7, "seller_id": 9, "quantity": 5}]}
        result = economy_metrics([turn(0, [market]), turn(3, []), turn(0, [])], {7})
        self.assertAlmostEqual(result["price_move_pct"], 10)
        self.assertEqual(result["observed_bid_fill_pct"], 25)
        self.assertEqual(result["observed_offer_fill_pct"], 50)
        self.assertEqual(result["pair_hhi"], 1)
        self.assertEqual(result["mapped_capacity_per_quarter"], 4)
        self.assertEqual(result["mapped_output_per_quarter"], 1)
        self.assertEqual(result["recovery_median_quarters"], 1)
        self.assertEqual(result["recovered_spells"], 1)
        self.assertEqual(result["censored_spells"], 3)
        self.assertEqual(result["longest_stockout_quarters"], 3)

    def test_council_margin_uses_governors_not_only_cast_votes(self):
        self.assertEqual(top_two_margin({"total": 120, "votes": [[2, 18], [3, 30]]}), 10)

    def test_naval_activity_counts_final_turn_and_only_assesses_finished_campaigns(self):
        def record(kind, data):
            return dict(version=1, kind=kind, run_id="run", seed="seed", data=data)

        battle = dict(attacker=0, defender=1, attacker_ships_lost=0, defender_ships_lost=0)
        for resolved, game_over, expected in (
            (400, False, {"battles": 4, "status": "incomplete_campaign"}),
            (401, True, {"battles": 5, "status": "meets_minimum"}),
        ):
            trace = [record("start", {"powers": [], "nations": []})]
            for number in range(1, resolved + 1):
                battles = [battle] if number <= 4 or number == 401 else []
                trace.append(record("turn", {
                    "comparison": dict(turn=number, sea=len(battles), council=None,
                                       trades=0, wars=[], war_ends=[], incorporated=0),
                    "diplomacy": {"state_diff": {"relation_changes": []}},
                    "economy": {"market": [], "nations": []},
                    "naval_battles": battles,
                }))
            trace.append(record("end", {"end": dict(resolved_turns=resolved, game_over=game_over)}))
            with self.subTest(resolved=resolved), patch("campaign_metrics.records", return_value=trace):
                [run] = list(read_campaigns(None, min_naval_battles=5))
                self.assertEqual(run["naval_activity"], expected)
                self.assertEqual(run["metrics"]["sea_battles"], 4)
                if game_over:
                    [run] = list(read_campaigns(None, min_naval_battles=6))
                    self.assertEqual(run["naval_activity"], dict(battles=5, status="below_minimum"))
