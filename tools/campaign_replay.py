#!/usr/bin/env python3
"""Make a native-observer manifest and verify campaign traces against the archived probe."""

import argparse
from collections import Counter
import copy
import json
from pathlib import Path
import secrets


def records(path):
    with path.open() as stream:
        for line in stream:
            yield json.loads(line)


def manifest(entries, cap):
    return {
        "version": 1,
        "setup": dict(difficulty=2, width=80, height=50, great_powers=7,
                      minor_nations=16, flavor_key="", terrain="native_default"),
        "max_turns": cap,
        "runs": [dict(id=label, seed=key) for label, key in entries],
    }


def compare(baseline, trace, after_fix):
    entries = json.loads((baseline / "seeds.json").read_text())
    stream = iter(records(trace))
    failures = 0
    for label, seed in entries:
        reference = list(records(baseline / f"{label}.jsonl"))
        mismatches = Counter()
        first = {}

        def check(field, actual, expected, at):
            if actual != expected:
                mismatches[field] += 1
                first.setdefault(field, dict(at=at, actual=actual, expected=expected))

        def data(record, kind):
            expected = dict(kind=kind, run_id=label, seed=seed, version=1)
            actual = {k: record[k] for k in expected}
            if actual != expected:
                raise ValueError(f"expected {expected}, got {actual}")
            return record["data"]

        start = data(next(stream), "start")
        check("powers", start["powers"], reference[0]["powers"], "start")
        expected_setup = manifest(entries, 401 if after_fix else 400)
        check("manifest", start["manifest"], expected_setup, "start")
        # Preserve the first non-turn record to validate end-of-run metadata.
        turns = []
        for record in stream:
            if record["kind"] != "turn":
                break
            turns.append(data(record, "turn")["comparison"])
        else:
            raise ValueError(f"missing end record for {label}")
        end_data = data(record, "end")
        end = end_data["end"]
        expected_turns = len(reference) - 2 + int(after_fix)
        check("trace_length", len(turns), expected_turns, "end")
        check("resolved_turns", end["resolved_turns"], expected_turns, "end")
        check("game_over", end["game_over"], reference[-1]["game_over"], "end")
        check("stop_turn", end["next_turn"]["turn"], reference[-1]["stop_turn"] + int(after_fix), "end")
        check("stop_reason", end["reason"], "calendar_end", "end")
        for actual, expected in zip(turns, reference[1:-1]):
            actual = copy.deepcopy(actual)
            if actual["council"] is not None:
                check("interim_council_final", actual["council"].pop("is_final"), False, expected["turn"])
            for field in sorted(actual.keys() | expected.keys()):
                check(field, actual.get(field), expected.get(field), expected["turn"])
        if after_fix and len(turns) == expected_turns:
            last = turns[-1]
            vote = last["council"] or {}
            check("final_calendar", [last[k] for k in ("turn", "year", "q")], [401, 1915, 1], "end")
            check("final_flag", vote.get("is_final"), True, "end")
            check("final_winner", vote.get("winner") is not None, True, "end")
            check("final_winner_summary", end_data["final_council_winner"], vote.get("winner"), "end")
        else:
            vote = None
        failures += bool(mismatches)
        print(json.dumps(dict(run=label, seed=seed, turns=len(turns), mismatches=mismatches,
                              first=first, final_vote=vote), sort_keys=True))
    if next(stream, None) is not None:
        raise ValueError("extra records after last manifest run")
    return int(failures > 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="mode", required=True)
    make = sub.add_parser("manifest")
    keys = make.add_mutually_exclusive_group(required=True)
    keys.add_argument("--seeds", type=Path, help="baseline seeds.json: list of [run ID, map key]")
    keys.add_argument("--fresh", type=int, help="number of randomly drawn keys to record before play")
    make.add_argument("--cap", type=int, required=True)
    verify = sub.add_parser("compare")
    verify.add_argument("baseline", type=Path)
    verify.add_argument("trace", type=Path)
    verify.add_argument("--after-fix", action="store_true")
    args = parser.parse_args()
    if args.mode == "compare":
        return compare(args.baseline, args.trace, args.after_fix)
    if args.cap < 0 or (args.fresh is not None and args.fresh < 1):
        parser.error("cap must be nonnegative and fresh cohort must be positive")
    entries = (json.loads(args.seeds.read_text()) if args.seeds else
               [(f"fresh-{i:02}", f"fun-{secrets.token_hex(6)}") for i in range(args.fresh)])
    print(json.dumps(manifest(entries, args.cap), indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
