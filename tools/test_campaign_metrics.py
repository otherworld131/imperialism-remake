from copy import deepcopy
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from campaign_metrics import compare_campaigns, economy_metrics, read_campaigns, top_two_margin
from campaign_replay import manifest


def trace_for(runs, resolved=1):
    recorded_manifest = manifest(runs, resolved)
    for run, seed in runs:
        start = dict(manifest=recorded_manifest, start_turn=dict(turn=1, year=1815, quarter=1),
                     nations=[[7, "Power"], [9, "Minor"]], powers=[[7, "Power", "Economic"]])
        yield dict(version=1, kind="start", run_id=run, seed=seed, data=start)
        for number in range(1, resolved + 1):
            turn = {
                "comparison": dict(turn=number, year=1815, q=number, sea=0, council=None,
                                   trades=1, wars=[], war_ends=[], changes=[[9, 7]], incorporated=0),
                "diplomacy": {"state_diff": {"relation_changes": []}},
                "economy": {
                    "market": [{"commodity": "Fabric", "opening_quote_cents": 100,
                                "closing_quote_cents": 100, "tick": None,
                                "executions": [{"buyer_id": 7, "seller_id": 9, "quantity": 10}]}],
                    "nations": [{"nation_id": 7, "present_closing": True, "stockpiles": [],
                                 "industry": [{"building_type": "TextileMill", "closing_active": 4,
                                               "actual_output": 4}]}],
                },
                "naval_battles": [],
            }
            yield dict(version=1, kind="turn", run_id=run, seed=seed, data=turn)
        end = {"end": dict(resolved_turns=resolved, reason="turn_cap", game_over=False)}
        yield dict(version=1, kind="end", run_id=run, seed=seed, data=end)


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
            trace = [record("start", {"powers": [], "nations": [], "start_turn": {"turn": 1}})]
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

    def compare(self, baseline, candidate, prefix=""):
        with TemporaryDirectory() as directory:
            paths = [Path(directory) / f"{n}.jsonl" for n in ("baseline", "candidate")]
            for path, trace in zip(paths, (baseline, candidate)):
                path.write_text("".join(json.dumps(record) + "\n" for record in trace))
            return compare_campaigns(*paths, prefix)

    def test_impact_pairs_runs_independently_of_trace_order(self):
        baseline = list(trace_for([("fresh-01", "one"), ("fresh-02", "two")]))
        candidate = list(trace_for([("fresh-02", "two"), ("fresh-01", "one")]))
        turn = candidate[4]["data"]
        turn["economy"]["market"][0]["executions"][0]["quantity"] = 6
        turn["economy"]["nations"][0]["industry"][0]["actual_output"] = 2
        turn["comparison"]["changes"] = [[7, 9]]
        report = self.compare(baseline, candidate)
        run = report["runs"][0]
        self.assertEqual((run["run"], run["seed"]), ("fresh-01", "one"))
        self.assertEqual(run["metrics"]["traded_units"], dict(baseline=10, candidate=6, delta=-4))
        self.assertEqual(run["metrics"]["output_by_building.TextileMill"]["delta"], -2)
        self.assertEqual(run["market"]["by_commodity"][0]["delta"], -4)
        self.assertEqual(run["market"]["by_trade_pair"][0]["delta"], -4)
        self.assertEqual(run["ownership"]["net_by_nation"][0]["delta"], -2)
        self.assertEqual(report["cohort"]["paired_delta"]["traded_units"]["median"], -2)
        self.assertEqual(report["cohort"]["totals"]["traded_units"]["change_pct"], -20)

    def test_impact_requires_same_manifest_seed_and_complete_selected_runs(self):
        baseline = list(trace_for([("fresh-01", "one"), ("fresh-02", "two")]))
        changed_seed = list(trace_for([("fresh-01", "one"), ("fresh-02", "another")]))
        with self.assertRaisesRegex(ValueError, "manifests differ"):
            self.compare(baseline, changed_seed)
        wrong_seed = deepcopy(baseline)
        for record in wrong_seed[3:]:
            record["seed"] = "wrong"
        with self.assertRaisesRegex(ValueError, "not in the recorded manifest"):
            self.compare(baseline, wrong_seed)
        with self.assertRaisesRegex(ValueError, "missing manifest runs"):
            self.compare(baseline, baseline[:3])
        with self.assertRaisesRegex(ValueError, "duplicate run"):
            self.compare(baseline, baseline[:3] + baseline)
        [run] = self.compare(baseline, baseline[:3], prefix="fresh-01")["runs"]
        self.assertEqual(run["seed"], "one")

    def test_impact_rejects_different_observed_or_opening_windows(self):
        baseline = list(trace_for([("run", "seed")], resolved=2))
        earlier = deepcopy(baseline)
        earlier.pop(2)
        earlier[-1]["data"]["end"]["resolved_turns"] = 1
        with self.assertRaisesRegex(ValueError, "observation windows differ"):
            self.compare(baseline, earlier)
        wrong_quarter = deepcopy(baseline)
        wrong_quarter[1]["data"]["comparison"]["q"] = 2
        with self.assertRaisesRegex(ValueError, "observation windows differ"):
            self.compare(baseline, wrong_quarter)
        changed_opening = deepcopy(baseline)
        changed_opening[0]["data"]["opening_blake3"] = "a" * 64
        with self.assertRaisesRegex(ValueError, "openings differ"):
            self.compare(baseline, changed_opening)

    def test_impact_accepts_resolved_turns_counted_from_a_checkpoint(self):
        trace = list(trace_for([("run", "seed")], resolved=2))
        trace[0]["data"].update(start_turn=dict(turn=197, year=1864, quarter=1), opening_blake3="a" * 64)
        for n, record in enumerate(trace[1:-1]):
            record["data"]["comparison"].update(turn=197 + n, year=1864)
        [run] = self.compare(trace, trace)["runs"]
        self.assertEqual(run["start_turn"]["turn"], 197)
        self.assertEqual(run["metrics"]["turns_in_window"]["candidate"], 2)
