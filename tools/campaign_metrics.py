#!/usr/bin/env python3
"""Summarize campaign traces or compare paired runs from a recorded manifest."""

import argparse
from collections import Counter
import json
from pathlib import Path
from statistics import median

from campaign_replay import records
from campaign_stagnation import stagnation_alerts


def economic_window(turns):
    return [turn for turn in turns if turn["comparison"]["turn"] <= 400]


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
    obs = economic_window(turns)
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


def trace_campaigns(path):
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
            start = head["data"]
            first = start["start_turn"]["turn"]
            if [t["comparison"]["turn"] for t in turns] != list(range(first, first + end["resolved_turns"])):
                raise ValueError(f"incomplete turn sequence: {ident}")
            yield ident, start, turns, end
            head, turns = None, []
        else:
            raise ValueError(f"unexpected record kind: {kind}")
    if head is not None:
        raise ValueError(f"missing end record for {head['run_id']}")


def read_campaigns(path, stagnation_quarters=None, min_naval_battles=None):
    for (run_id, seed), start, turns, end in trace_campaigns(path):
        run = dict(run=run_id, seed=seed, metrics=campaign(start, turns))
        if stagnation_quarters is not None:
            gp_ids = {nation[0] for nation in start["powers"]}
            run["stagnation_alerts"] = stagnation_alerts(turns, gp_ids, stagnation_quarters)
        if min_naval_battles is not None:
            battles = sum(turn["comparison"]["sea"] for turn in turns)
            status = "incomplete_campaign"
            if end["game_over"]:
                status = "below_minimum" if battles < min_naval_battles else "meets_minimum"
            run["naval_activity"] = dict(battles=battles, status=status)
        yield run


def ownership_and_market(turns):
    transfers, net, commodities, partners = Counter(), Counter(), Counter(), Counter()
    for turn in economic_window(turns):
        for previous, current in turn["comparison"]["changes"]:
            transfers[previous, current] += 1
            net[previous,] -= 1
            net[current,] += 1
        for market in turn["economy"]["market"]:
            for fill in market["executions"]:
                commodities[market["commodity"],] += fill["quantity"]
                partners[fill["buyer_id"], fill["seller_id"]] += fill["quantity"]
    return dict(transfers=transfers, net_by_nation=net,
                by_commodity=commodities, by_trade_pair=partners)


def impact_runs(path, prefix):
    recorded_manifest = None
    expected = {}
    runs = {}
    seen = set()
    for (run_id, seed), start, turns, end in trace_campaigns(path):
        manifest = start["manifest"]
        manifest = dict(manifest, runs=sorted(manifest["runs"], key=lambda run: run["id"]))
        if recorded_manifest is None:
            recorded_manifest = manifest
            expected = {run["id"]: run["seed"] for run in manifest["runs"]}
            if len(expected) != len(manifest["runs"]):
                raise ValueError(f"{path}: duplicate run ID in manifest")
        if manifest != recorded_manifest:
            raise ValueError(f"{path}: recorded manifest changes at {run_id}")
        if run_id not in expected or expected[run_id] != seed:
            raise ValueError(f"{path}: {run_id} / {seed} is not in the recorded manifest")
        if run_id in seen:
            raise ValueError(f"{path}: duplicate run {run_id}")
        seen.add(run_id)
        if run_id.startswith(prefix):
            timeline = [tuple(t["comparison"][key] for key in ("turn", "year", "q")) for t in turns]
            runs[run_id] = dict(seed=seed, start=start, end=end, timeline=timeline,
                                metrics=campaign(start, turns), shifts=ownership_and_market(turns))
    missing = sorted(run_id for run_id in expected.keys() - runs.keys() if run_id.startswith(prefix))
    if missing:
        raise ValueError(f"{path}: missing manifest runs {', '.join(missing)}")
    if not runs:
        raise ValueError(f"{path}: no matching complete runs")
    return recorded_manifest, runs


def measurement(before, after):
    delta = after - before if before is not None and after is not None else None
    return dict(baseline=before, candidate=after, delta=delta)


def shift_rows(before, after, *labels):
    return [dict(zip(labels, key, strict=True), **measurement(before[key], after[key]))
            for key in sorted(before.keys() | after.keys()) if before[key] != after[key]]


def compare_campaigns(baseline_path, candidate_path, prefix=""):
    manifest, baseline = impact_runs(baseline_path, prefix)
    candidate_manifest, candidate = impact_runs(candidate_path, prefix)
    if manifest != candidate_manifest:
        raise ValueError("recorded manifests differ in setup, turn cap or run IDs and seeds")

    buildings = sorted({name for run in (*baseline.values(), *candidate.values())
                        for name in run["metrics"]["output_by_building"]})
    runs = []
    for run_id, before in baseline.items():
        after = candidate[run_id]
        opening_fields = ("start_turn", "opening_blake3", "powers", "nations")
        if any(before["start"].get(key) != after["start"].get(key) for key in opening_fields):
            raise ValueError(f"{run_id}: campaign openings differ")
        if before["timeline"] != after["timeline"] or before["end"] != after["end"]:
            raise ValueError(f"{run_id}: observation windows differ")

        baseline_metrics, candidate_metrics = before["metrics"], after["metrics"]
        metrics = {key: measurement(baseline_metrics.get(key), candidate_metrics.get(key))
                   for key in baseline_metrics.keys() | candidate_metrics.keys()
                   if isinstance(baseline_metrics.get(key), (int, float))
                   or isinstance(candidate_metrics.get(key), (int, float))}
        for key in ("capacity_by_building", "output_by_building"):
            for name in buildings:
                metrics[f"{key}.{name}"] = measurement(baseline_metrics[key].get(name, 0),
                                                       candidate_metrics[key].get(name, 0))

        start = before["start"]
        old, new = before["shifts"], after["shifts"]
        runs.append(dict(
            run=run_id, seed=before["seed"], nations=dict(start["nations"]), metrics=metrics,
            start_turn=start["start_turn"], end=before["end"],
            final_vote=dict(baseline=baseline_metrics["final_vote"], candidate=candidate_metrics["final_vote"]),
            ownership=dict(
                net_by_nation=shift_rows(old["net_by_nation"], new["net_by_nation"], "nation_id"),
                transfers=shift_rows(old["transfers"], new["transfers"], "previous_owner_id", "new_owner_id"),
            ),
            market=dict(
                by_commodity=shift_rows(old["by_commodity"], new["by_commodity"], "commodity"),
                by_trade_pair=shift_rows(old["by_trade_pair"], new["by_trade_pair"], "buyer_id", "seller_id"),
            ),
        ))

    runs.sort(key=lambda run: run["run"])
    cohort = {}
    for label, column in (("baseline", "baseline"), ("candidate", "candidate"), ("paired_delta", "delta")):
        cohort[label] = summarize([dict(run, metrics={key: row[column] for key, row in run["metrics"].items()})
                                   for run in runs])
    totals = {}
    for key in ("traded_units", *(f"output_by_building.{name}" for name in buildings)):
        before = sum(run["metrics"][key]["baseline"] for run in runs)
        after = sum(run["metrics"][key]["candidate"] for run in runs)
        totals[key] = dict(measurement(before, after), change_pct=100 * (after - before) / before if before else None)
    cohort["totals"] = totals
    return dict(manifest=manifest, runs=runs, cohort=cohort)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    parser.add_argument("--compare", type=Path, metavar="CANDIDATE_TRACE",
                        help="report candidate-minus-baseline changes for paired manifest runs")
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
    if args.compare is not None:
        if args.stagnation_quarters is not None or args.min_naval_battles is not None:
            parser.error("--compare cannot be combined with single-trace alerts")
        try:
            report = compare_campaigns(args.trace, args.compare, args.prefix)
        except (OSError, ValueError, KeyError) as error:
            parser.error(str(error))
        print(json.dumps(report, indent=2, sort_keys=True))
        return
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
