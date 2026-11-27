#!/usr/bin/env python3
"""Compute campaign-level measurements and cohort medians with named extrema."""

import argparse
from collections import Counter
import json
from pathlib import Path
from statistics import median

from campaign_replay import records
from campaign_stagnation import stagnation_alerts


def top_two_margin(vote):
    ordered = sorted((count for _, count in vote["votes"]), reverse=True)
    if len(ordered) < 2 or not vote["total"]:
        return None
    return 100 * (ordered[0] - ordered[1]) / vote["total"]


def economy_metrics(turns, gp_ids):
    moves = []
    demand = supply = bid_sold = ask_sold = 0
    pairs = Counter()
    capacity = Counter()
    output = Counter()
    shortage = Counter()
    samples = Counter()
    spells = Counter()
    recovered = []
    censored = []
    # Timber, Coal, Iron are stable trace-v1 resource IDs.
    inputs = {1: "timber", 2: "coal", 3: "iron"}
    for turn in turns:
        economy = turn["economy"]
        for market in economy["market"]:
            opening, closing = market["opening_quote_cents"], market["closing_quote_cents"]
            if opening is not None and opening > 0 and closing is not None:
                moves.append(abs(closing - opening) / opening)
            tick = market["tick"]
            if tick:
                demand += tick["demand"]
                supply += tick["supply"]
                bid_sold += tick["sold"] if tick["demand"] else 0
                ask_sold += tick["sold"] if tick["supply"] else 0
            for fill in market["executions"]:
                pairs[fill["buyer_id"], fill["seller_id"]] += fill["quantity"]
        present = set()
        for nation in economy["nations"]:
            nid = nation["nation_id"]
            if nid not in gp_ids or not nation["present_closing"]:
                continue
            present.add(nid)
            by_id = {row["commodity_id"]: row["closing"] for row in nation["stockpiles"]}
            for cid in inputs:
                key = nid, cid
                samples[cid] += 1
                if by_id.get(cid, 0) == 0:
                    shortage[cid] += 1
                    spells[key] += 1
                elif key in spells:
                    recovered.append(spells.pop(key))
            for building in nation["industry"]:
                if building["actual_output"] is not None:
                    name = building["building_type"]
                    capacity[name] += building["closing_active"]
                    output[name] += building["actual_output"]
        for key in list(spells):
            if key[0] not in present:
                censored.append(spells.pop(key))
    censored.extend(spells.values())
    volume = pairs.total()
    return dict(
        price_move_pct=100 * sum(moves) / len(moves) if moves else None,
        observed_bid_fill_pct=100 * bid_sold / demand if demand else None,
        observed_offer_fill_pct=100 * ask_sold / supply if supply else None,
        **{f"{name}_zero_stock_pct": 100 * shortage[cid] / samples[cid] if samples[cid] else None
           for cid, name in inputs.items()},
        recovered_spells=len(recovered), censored_spells=len(censored),
        recovery_median_quarters=median(recovered) if recovered else None,
        longest_stockout_quarters=max(recovered + censored, default=0),
        mapped_capacity_per_quarter=capacity.total() / len(turns) if turns else None,
        mapped_output_per_quarter=output.total() / len(turns) if turns else None,
        capacity_by_building=dict(capacity), output_by_building=dict(output),
        traded_units=volume,
        top_pair_share_pct=100 * max(pairs.values()) / volume if volume else None,
        pair_hhi=sum((qty / volume) ** 2 for qty in pairs.values()) if volume else None,
        top_trade_pairs=[[list(pair), qty] for pair, qty in pairs.most_common(3)],
    )


def campaign(start, turns):
    obs = [t for t in turns if t["comparison"]["turn"] <= 400]
    comparison = [t["comparison"] for t in obs]
    finals = [t["comparison"]["council"] for t in turns
              if t["comparison"]["council"] and t["comparison"]["council"]["is_final"]]
    final = finals[-1] if finals else None
    late = [t for t in comparison if t["turn"] >= 121]
    sea = [t for t in comparison if t["sea"]]
    no_sea = [t for t in comparison if not t["sea"]]
    naval = Counter()
    lost = Counter()
    treaties_added = treaties_removed = 0
    relation_steps = []
    for turn in obs:
        for relation in turn["diplomacy"]["state_diff"]["relation_changes"]:
            treaties_added += len(relation["treaties_added"])
            treaties_removed += len(relation["treaties_removed"])
            if relation["score_delta_points"] is not None:
                relation_steps.append(abs(relation["score_delta_points"]))
        for battle in turn["naval_battles"]:
            a, b = battle["attacker"], battle["defender"]
            naval[tuple(sorted((a, b)))] += 1
            lost[a] += battle["attacker_ships_lost"]
            lost[b] += battle["defender_ships_lost"]

    return {
        **economy_metrics(obs, {nation[0] for nation in start["powers"]}),
        "turns_in_window": len(obs),
        "trades_median": median(t["trades"] for t in comparison) if comparison else None,
        "late_trades_median": median(t["trades"] for t in late) if late else None,
        "sea_battles": sum(t["sea"] for t in comparison),
        "sea_quarters": len(sea),
        "sea_quarter_trades_median": median(t["trades"] for t in sea) if sea else None,
        "no_sea_quarter_trades_median": median(t["trades"] for t in no_sea) if no_sea else None,
        "war_starts": sum(len(t["wars"]) for t in comparison),
        "war_ends": sum(len(t["war_ends"]) for t in comparison),
        "incorporations": sum(t["incorporated"] for t in comparison),
        "treaties_added": treaties_added,
        "treaties_removed": treaties_removed,
        "relation_abs_points_total": sum(relation_steps),
        "relation_shift_pairs": len([delta for delta in relation_steps if delta]),
        "council_margins_pp": [[t["year"], top_two_margin(t["council"])]
                               for t in comparison if t["council"]],
        "final_margin_pp": top_two_margin(final) if final else None,
        "final_vote": final,
        "naval_pairs": [[list(pair), count] for pair, count in naval.most_common()],
        "ships_lost": dict(sorted(lost.items())),
        "nations": dict(start["nations"]),
    }


def summarize(runs):
    summary = {}
    for key in sorted(set().union(*(r["metrics"].keys() for r in runs))):
        vals = sorted((r["metrics"][key], r["run"], r["seed"]) for r in runs
                      if isinstance(r["metrics"].get(key), (int, float)))
        if vals:
            summary[key] = dict(n=len(vals), median=median(val[0] for val in vals),
                                minimum=vals[0], maximum=vals[-1])
    return summary


def read_campaigns(path, stagnation_quarters=None, min_naval_battles=None):
    head = None
    turns = []
    for record in records(path):
        if record["version"] != 1:
            raise ValueError("expected trace version 1")
        ident = (record["run_id"], record["seed"])
        kind = record["kind"]
        if kind == "start" and head is None:
            head = record
        elif head is None or ident != (head["run_id"], head["seed"]):
            raise ValueError(f"unexpected trace record: {kind} {ident}")
        elif kind == "turn":
            turns.append(record["data"])
        elif kind == "end":
            end = record["data"]["end"]
            if [t["comparison"]["turn"] for t in turns] != list(range(1, end["resolved_turns"] + 1)):
                raise ValueError(f"incomplete turn sequence: {ident}")
            run = dict(run=ident[0], seed=ident[1], metrics=campaign(head["data"], turns))
            if stagnation_quarters is not None:
                gp_ids = {nation[0] for nation in head["data"]["powers"]}
                run["stagnation_alerts"] = stagnation_alerts(turns, gp_ids, stagnation_quarters)
            if min_naval_battles is not None:
                battles = sum(turn["comparison"]["sea"] for turn in turns)
                status = "incomplete_campaign"
                if end["game_over"]:
                    status = "below_minimum" if battles < min_naval_battles else "meets_minimum"
                run["naval_activity"] = dict(battles=battles, status=status)
            yield run
            head, turns = None, []
        else:
            raise ValueError(f"unexpected record kind: {kind}")
    if head is not None:
        raise ValueError(f"missing end record for {head['run_id']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    parser.add_argument("--prefix", default="", help="include only run IDs with this prefix")
    parser.add_argument("--stagnation-quarters", type=int, metavar="N",
                        help="report observed stagnation spells lasting at least N quarters")
    parser.add_argument("--min-naval-battles", type=int, metavar="N",
                        help="flag finished campaigns with fewer than N naval battles")
    args = parser.parse_args()
    if args.stagnation_quarters is not None and args.stagnation_quarters < 1:
        parser.error("--stagnation-quarters must be positive")
    if args.min_naval_battles is not None and args.min_naval_battles < 1:
        parser.error("--min-naval-battles must be positive")
    runs = [run for run in read_campaigns(args.trace, args.stagnation_quarters, args.min_naval_battles)
            if run["run"].startswith(args.prefix)]
    if not runs:
        parser.error("no matching complete runs")
    report = dict(runs=runs, cohort=summarize(runs))
    if args.stagnation_quarters is not None:
        report["stagnation_min_quarters"] = args.stagnation_quarters
    if args.min_naval_battles is not None:
        report["min_naval_battles"] = args.min_naval_battles
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
