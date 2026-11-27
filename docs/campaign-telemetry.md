# Headless campaign telemetry

```sh
cargo build --release --bin imperialism
target/release/imperialism --batch 1 --batch-seed batch_0 --batch-max-turns 20 \
  --batch-trace smoke.jsonl > smoke-summary.json
jq .manifest smoke-summary.json > smoke-manifest.json
target/release/imperialism --batch-manifest smoke-manifest.json > replay-summary.json
cmp smoke-summary.json replay-summary.json
```

`--batch N` generates `batch_0` through `batch_(N-1)` unless exactly N
`--batch-seed` values are supplied. Setup is the native procedural observer
constructor and personalities derive from the map key, not position in the
batch. This replaces the old headless-only personality assignment: legacy CLI
campaigns with the same `batch_N` key aren't necessarily comparable. Record the
source revision and build alongside the manifest when comparing across builds.

Version 1 manifests record explicit run IDs, map keys, difficulty (native 0–4,
Normal = 2), dimensions, nation counts, flavor key (empty = derive from map
key), the native default terrain preset, and a resolved-turn cap (`null` =
no cap). Replay by passing the extracted manifest, not the whole summary.
`IMP_NUM_GP` / `IMP_NUM_MN` are only read when constructing a new manifest from
`--batch`; their effective values are then saved. Repeated map keys are valid
but run IDs must be unique. A zero cap creates the starting world and resolves
no turns. If the last allowed turn also ends the campaign, `calendar_end`
takes precedence over `turn_cap`.

The existing JSON summary remains on stdout; progress and errors go to stderr.
`winner` and the aggregate `win_rate` are legacy **score-leader** statistics;
`score_leader` spells this out. `last_council_vote` is the last resolved election
(if any), and `final_council_winner` is the numeric winner from an actually
resolved final vote, otherwise null. A leader in a capped run is not a winner
of the campaign. Interim elections are recorded, not an additional runner stop
condition. `end` records resolved count, last resolved calendar or null, next
calendar, reason, and the engine's game-over flag.

## Stream format (v1)

`--batch-trace PATH` opens a **new** file (will not overwrite) and writes
newline-delimited JSON incrementally. A run begins with `start`, has zero or
more `turn` records, and ends with `end`. Each record has `version`, `kind`,
`run_id`, `seed`, and `data`. Only runs with an `end` record should be treated
as complete. The writer uses bounded I/O buffering; it does not accumulate turns.

- `start`: manifest, opening calendar, Great Power identities and assigned
  personalities (`powers`), and all nation IDs/names (`nations`).
- `turn`: `comparison` preserves the archived probe's fields, including its
  dollar-denominated `cash`, ordered owner-pair changes, and count of trade
  transactions (not quantity). `turn/year/q` describe the turn actually
  resolved. `naval_battles` gives participants, winner side and losses in ships.
  `economy` reports the market book, trades, stockpile endpoints/flows and
  industry capacity/output; quantities are units and quotes are cents per unit.
  `diplomacy` reports typed events, net relation/treaty changes, observed
  pending-offer diffs and Council details. The two diplomatic event streams can
  overlap; neither missing typed history nor a removed offer proves an outcome.
- `end`: same end calendar/reason and separate Council and score results as
  the summary.

`tools/campaign_replay.py` builds manifests from archived `seeds.json` or
records explicitly drawn fresh keys, and checks every captured probe field on
every turn. Pass the directory with the extracted baseline archive.

```sh
python3 tools/campaign_replay.py manifest --seeds "$baseline/seeds.json" --cap 400 > manifest.json
target/release/imperialism --batch-manifest manifest.json --batch-trace replay.jsonl > replay.json
python3 tools/campaign_replay.py compare "$baseline" replay.jsonl > parity.jsonl
```

After the final-Council boundary fix use a cap of 401, and check with
`compare --after-fix`: it verifies turns 1–400 against the old probe and checks
the additional resolved 1915 Q1 final vote separately.

## Cohort analysis

Run `python3 tools/campaign_metrics.py replay.jsonl --prefix random-` on the
post-fix replay and `--prefix fresh-` on a separately drawn cohort. Draw and
save the fresh manifest before starting any games:

```sh
python3 tools/campaign_replay.py manifest --fresh 8 --cap 401 > fresh-manifest.json
target/release/imperialism --batch-manifest fresh-manifest.json --batch-trace fresh.jsonl > fresh-summary.json
python3 tools/campaign_metrics.py fresh.jsonl --prefix fresh- > fresh-metrics.json
```

The reporter computes per-campaign metrics on turns 1–400 and presents the
median, available sample count, and named minimum/maximum across campaigns.
Use turns 1–400 for a common economic and diplomatic window, and evaluate
the final Council election separately on turn 401. Do not pool fixed repeats
with the random draws. Book fill rates use summed sold/demand and sold/supply
on observed market ticks; they do not measure unobserved AI demand. Price
movement is mean absolute open-to-close change relative to a positive opening
quote. Stockouts are zero closing inventory, not necessarily unmet demand;
recovery is the next positive closing inventory and unrecovered spells are
censored. Capacity and gross output cover mapped production buildings and are
reported separately, not as utilization. Partner concentration is measured on
executed units using the top directed pair share and the sum of squared pair
shares (HHI). Treaty shifts are net recorded additions/removals rather than
proof of intentional treaty breaks. Council margins use the top-two difference
as a share of all governors, not only votes cast.

### Fight at sea

```sh
python3 tools/campaign_metrics.py replay.jsonl --min-naval-battles 5 > naval-activity.json
jq '.runs[] | {seed, naval_activity}' naval-activity.json
```

Use an explicit minimum of 5 to flag finished campaigns with four or fewer
naval battles. The check counts all resolved naval battles, including
zero-sinking encounters and battles on the final Council turn. Capped runs
show their observed count with status `incomplete_campaign`. Low activity
is a report-only indicator. The existing fleet-loss metrics give context on
how much attrition the battles caused.

### Stagnation alerts

```sh
python3 tools/campaign_metrics.py replay.jsonl --stagnation-quarters 40 > alerts.json
jq '.runs[] | {seed, stagnation_alerts}' alerts.json
```

These opt-in diagnostics do not affect the game, cohort metrics, or exit status.
The threshold is an explicit number of consecutive quarters (40 is a ten-year
starting point, not a gameplay target). Windows include their start and end.

- **Territory:** no observed province ownership change anywhere. Quiet periods
  are informational unless at least the configured number of quarters in the
  spell had an active war. The report counts land and naval battles separately.
- **War:** an individual pair remains at war without a province transfer
  between them or a lost ship in an engagement between them. Naval battles
  with no ships lost do not break the spell. V1 has no pair-level land casualty
  data, so any land battle conservatively breaks all such spells that quarter.
- **Resource:** a Great Power's lumber or steel mill has active capacity at
  both endpoints but reports zero output, and a recipe input (timber, coal, or
  iron) has zero inventory at both endpoints. Market-wide unmet demand is
  corroborating evidence, not a nation-specific unfilled order. An unchanged
  stockpile with ongoing production is not an alert.

Treat alerts as leads for investigation, not proof that the AI is stuck. A war
can be strategically quiet, and labor, orders, or other bottlenecks can leave a
mill idle. A spell ending on the last resolved turn is bounded by the trace,
not evidence that the situation recovered.
