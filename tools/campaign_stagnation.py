"""Report long spells without observable progress in version-1 campaign traces."""

from collections import Counter


# Trace-v1 IDs for the raw inputs to lumber and steel production.
MILL_INPUTS = {9: (1,), 10: (2, 3)}


def stagnation_alerts(turns, gp_ids, min_quarters):
    """Return maximal, inclusive spells; all results are diagnostic, not verdicts."""
    active = {}
    alerts = []

    def finish(key):
        start, end, evidence = active.pop(key)
        if end - start + 1 < min_quarters:
            return
        kind, *identity = key
        alert = dict(kind=kind, severity="warning", start_turn=start, end_turn=end,
                     quarters=end - start + 1, evidence=dict(evidence))
        if kind == "territory" and evidence["active_war_quarters"] < min_quarters:
            alert["severity"] = "info"
        elif kind == "war":
            alert["nation_ids"] = identity
        elif kind == "resource":
            alert["nation_ids"] = identity[:1]
            alert["building_type_id"], alert["commodity_id"] = identity[1:]
        alerts.append(alert)

    for turn in turns:
        comparison = turn["comparison"]
        number = comparison["turn"]
        wars = {tuple(sorted(pair)) for pair in comparison["active_wars"]}
        transfers = {tuple(sorted(pair)) for pair in comparison["changes"]}
        observations = {}
        if not transfers:
            observations[("territory",)] = dict(active_war_quarters=int(bool(wars)),
                                                land_battles=comparison["land"],
                                                naval_battles=len(turn["naval_battles"]))

        naval = Counter()
        naval_losses = set()
        for battle in turn["naval_battles"]:
            pair = tuple(sorted((battle["attacker"], battle["defender"])))
            naval[pair] += 1
            if battle["attacker_ships_lost"] or battle["defender_ships_lost"]:
                naval_losses.add(pair)
        # V1 cannot attribute land casualties to a pair. Conservatively break
        # all war spells on land combat rather than claiming no losses.
        if not comparison["land"]:
            for pair in wars - transfers - naval_losses:
                observations[("war", *pair)] = dict(naval_battles=naval[pair])

        economy = turn["economy"]
        unmet = {row["commodity_id"] for row in economy["market"]
                 if row["tick"] and row["tick"]["unmet_demand"] > 0}
        for nation in economy["nations"]:
            nid = nation["nation_id"]
            if nid not in gp_ids or not (nation["present_opening"] and nation["present_closing"]):
                continue
            stock = {row["commodity_id"]: (row["opening"], row["closing"])
                     for row in nation["stockpiles"]}
            for building in nation["industry"]:
                bid = building["building_type_id"]
                if bid not in MILL_INPUTS or building["actual_output"] != 0:
                    continue
                if not (building["opening_active"] > 0 and building["closing_active"] > 0):
                    continue
                for cid in MILL_INPUTS[bid]:
                    # Missing row means both endpoints zero for a present nation.
                    if cid not in stock or stock[cid] == (0, 0):
                        observations[("resource", nid, bid, cid)] = dict(
                            market_unmet_demand_quarters=int(cid in unmet))

        for key in list(active):
            if key not in observations:
                finish(key)
        for key, sample in observations.items():
            start, _, evidence = active.get(key, (number, number, Counter()))
            evidence.update(sample)
            active[key] = start, number, evidence

    for key in list(active):
        finish(key)
    return sorted(alerts, key=lambda a: (-a["quarters"], a["start_turn"], a["kind"],
                                         a.get("nation_ids", []), a.get("commodity_id", 0)))
