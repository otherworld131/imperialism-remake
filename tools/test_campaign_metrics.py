import unittest

from campaign_metrics import economy_metrics, top_two_margin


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
