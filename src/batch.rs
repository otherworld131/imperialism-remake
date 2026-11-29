mod diplomacy_telemetry;
mod economy_telemetry;
mod manifest;
mod trace;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, Write};

use ::infrastructure::{data_loader, persistence};
use domain::economy::buildings::{Building, BuildingType};
use domain::game_state::GameState;
use domain::hex::HexCoord;
use domain::map::infrastructure;
use domain::nation::Nation;
use domain::turn::{calculate_score, process_turn};
use domain::types::*;
use serde_json::{Value, json};

use crate::cli::CliArgs;
use manifest::Manifest;
use trace::{Calendar, Trace};

// ── Batch mode data structures ───────────────────────────────────

#[derive(serde::Serialize)]
pub(crate) struct BatchReport {
    num_games: usize,
    difficulty: String,
    manifest: Manifest,
    games: Vec<GameReport>,
    aggregate: AggregateReport,
}

#[derive(serde::Serialize)]
pub(crate) struct GameReport {
    run_id: String,
    seed: String,
    personalities: BTreeMap<String, String>,
    snapshots: BTreeMap<u32, BTreeMap<String, NationSnapshot>>,
    final_scores: BTreeMap<String, u32>,
    wars_declared: BTreeMap<String, u32>,
    winner: Option<String>,
    score_leader: Option<String>,
    last_council_vote: Option<Value>,
    final_council_winner: Option<u32>,
    end: RunEnd,
    /// Populated only when `--batch-verbose-cashflow` is set. Per-turn cash
    /// income/expense breakdown for every GP, keyed by turn number.
    #[serde(skip_serializing_if = "Option::is_none")]
    per_turn_cash_flow: Option<Vec<PerTurnCashFlowEntry>>,
}

#[derive(serde::Serialize)]
struct RunEnd {
    resolved_turns: u32,
    last_resolved: Option<Calendar>,
    next_turn: Calendar,
    reason: StopReason,
    game_over: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum StopReason {
    TurnCap,
    CalendarEnd,
}

#[derive(serde::Serialize)]
pub(crate) struct PerTurnCashFlowEntry {
    turn: u32,
    year: u32,
    quarter: u32,
    /// Per-nation snapshot of the cash flow closed at this turn. Keyed by
    /// nation name for human readability in the JSON.
    by_nation: BTreeMap<String, NationCashFlowSnapshot>,
}

#[derive(serde::Serialize)]
pub(crate) struct NationCashFlowSnapshot {
    opening_treasury: i64,
    closing_treasury: i64,
    total_income: i64,
    total_expense: i64,
    reconciliation_mismatch: i64,
    income_by_source: BTreeMap<String, i64>,
    expense_by_sink: BTreeMap<String, i64>,
}

#[derive(serde::Serialize)]
pub(crate) struct NationSnapshot {
    treasury: i64,
    provinces: usize,
    army_size: usize,
    worker_count: u32,
    mills: usize,
    factories: usize,
    total_mill_capacity: u32,
    total_factory_capacity: u32,
    other_buildings: usize,
    warships: usize,
    warships_built: u32,
    warships_lost: u32,
    merchant_ships: usize,
    freight_cars: u32,
    tech_count: usize,
    depots: u32,
    railroads: u32,
    forts: u32,
    alliances: usize,
    naps: usize,
    active_wars: usize,
    provinces_gained: i32,
    // Material stockpiles for naval debug (fabric+lumber+arms needed to build a frigate;
    // steel can be converted to arms so it's included too).
    fabric: u32,
    lumber: u32,
    arms: u32,
    steel: u32,
    // Full material warehouse (Lumber/Steel/Fabric/Paper/Arms/CannedFood) —
    // captured here so debug tooling can verify e.g. that the paper chain is
    // producing, which the legacy fields above don't expose.
    materials: BTreeMap<String, u32>,
    // Raw-resource warehouse — every tradeable type, so you can see at a
    // glance which inputs the AI is starving on or hoarding.
    warehouse: BTreeMap<String, u32>,
    // Recent trade activity: last `RECENT_TRADE_WINDOW` turns of
    // `archives.trade_history`, grouped by `(direction, commodity)` →
    // total quantity. Direction is "bought" or "sold".
    recent_trades: BTreeMap<String, u32>,
    // Cumulative per-source cash flow totals (dollars) — for tracing AI
    // money-in / money-out evolution across a game. Source/sink keys are the
    // enum variant names (e.g. "GoldGemsConversion", "ArmyMaintenance").
    cash_income_totals: BTreeMap<String, i64>,
    cash_expense_totals: BTreeMap<String, i64>,
}

const RECENT_TRADE_WINDOW: u32 = 4;

#[derive(serde::Serialize)]
pub(crate) struct AggregateReport {
    by_personality: BTreeMap<String, PersonalityStats>,
}

#[derive(serde::Serialize)]
pub(crate) struct PersonalityStats {
    games_played: u32,
    avg_final_score: f64,
    stddev: f64,
    win_rate: f64,
}

// ── Snapshot & helpers ───────────────────────────────────────────

fn human_player(game: &GameState) -> Option<&Nation> {
    match game.get_nation(game.human_player_nation) {
        Some(player) => Some(player),
        None => {
            eprintln!("Internal error: human player nation is missing from game state.");
            None
        }
    }
}

fn take_snapshot(
    game: &GameState,
    starting_provinces: &HashMap<NationId, usize>,
) -> BTreeMap<String, NationSnapshot> {
    let mut snapshots = BTreeMap::new();
    for nation in game.great_powers() {
        let mut depots = 0u32;
        let mut railroads = 0u32;
        let mut forts = 0u32;
        // Only count depots that are actually producing yield (connected to
        // the national rail/port network, or sitting on a country-capital
        // tile which is an implicit hub). Orphan depots inherited from
        // conquered capitals without a rail connection are *not* counted.
        let connected = domain::turn::connected_provinces(game, nation.id);
        for &pid in &nation.province_ids {
            if let Some(province) = game.get_province(pid) {
                for &coord in &province.tiles {
                    if let Some(tile) = game.world.hex_map.get_tile(coord) {
                        if tile.infrastructure.has_depot {
                            let counts = pid == nation.capital_province_id
                                || tile.is_country_capital
                                || connected.contains(&pid);
                            if counts {
                                depots += 1;
                            }
                        }
                        if tile.infrastructure.has_fort {
                            forts += 1;
                        }
                    }
                }
            }
        }

        // Rail metric: count of rail-link edges with both endpoints owned by
        // this nation (physical infrastructure that this nation controls).
        let owned_hexes: std::collections::HashSet<domain::hex::HexCoord> = nation
            .province_ids
            .iter()
            .filter_map(|pid| game.get_province(*pid))
            .flat_map(|p| p.tiles.iter().copied())
            .collect();
        for (a, b) in game.world.hex_map.rail_links() {
            if owned_hexes.contains(&a) && owned_hexes.contains(&b) {
                railroads += 1;
            }
        }

        let mill_buildings: Vec<&Building> = nation
            .economy
            .buildings
            .iter()
            .filter(|b| {
                matches!(
                    b.building_type,
                    BuildingType::LumberMill | BuildingType::SteelMill | BuildingType::TextileMill
                )
            })
            .collect();
        let factory_buildings: Vec<&Building> = nation
            .economy
            .buildings
            .iter()
            .filter(|b| {
                matches!(
                    b.building_type,
                    BuildingType::FurnitureFactory
                        | BuildingType::HardwareFactory
                        | BuildingType::ClothingFactory
                )
            })
            .collect();
        let mills = mill_buildings.len();
        let total_mill_capacity: u32 = mill_buildings.iter().map(|b| b.effective_capacity()).sum();
        let factories = factory_buildings.len();
        let total_factory_capacity: u32 = factory_buildings
            .iter()
            .map(|b| b.effective_capacity())
            .sum();
        let other_buildings = nation.economy.buildings.len() - mills - factories;

        let mut alliances = 0usize;
        let mut naps = 0usize;
        let mut active_wars = 0usize;
        for other in &game.world.nations {
            if other.id == nation.id {
                continue;
            }
            if game.world.diplomacy.has_treaty(
                nation.id,
                other.id,
                domain::events::TreatyType::Alliance,
            ) {
                alliances += 1;
            }
            if game.world.diplomacy.has_treaty(
                nation.id,
                other.id,
                domain::events::TreatyType::NonAggressionPact,
            ) {
                naps += 1;
            }
            if let Some(rel) = game.world.diplomacy.get_relation(nation.id, other.id)
                && rel.at_war
            {
                active_wars += 1;
            }
        }

        snapshots.insert(
            nation.name.clone(),
            NationSnapshot {
                treasury: nation.economy.treasury.as_dollars(),
                provinces: nation.province_count(),
                army_size: nation.military.army.len(),
                worker_count: nation.economy.labor.total_workers(),
                mills,
                factories,
                total_mill_capacity,
                total_factory_capacity,
                other_buildings,
                warships: nation.military.warships.len(),
                warships_built: nation.military.warships_built,
                warships_lost: nation.military.warships_lost,
                merchant_ships: nation.military.merchant_fleet.len(),
                freight_cars: nation.economy.transport.freight_cars,
                tech_count: nation.researched_techs.len(),
                depots,
                railroads,
                forts,
                alliances,
                naps,
                active_wars,
                provinces_gained: nation.province_count() as i32
                    - *starting_provinces.get(&nation.id).unwrap_or(&0) as i32,
                fabric: nation.material_amount(domain::types::MaterialType::Fabric),
                lumber: nation.material_amount(domain::types::MaterialType::Lumber),
                arms: nation.goods_amount(domain::types::GoodsType::Arms),
                steel: nation.material_amount(domain::types::MaterialType::Steel),
                materials: {
                    use domain::types::MaterialType::*;
                    let mut m = BTreeMap::new();
                    for mat in [Lumber, Steel, Fabric, Paper, CannedFood] {
                        let qty = nation.material_amount(mat);
                        if qty > 0 {
                            m.insert(format!("{mat:?}"), qty);
                        }
                    }
                    let arms_qty = nation.goods_amount(domain::types::GoodsType::Arms);
                    if arms_qty > 0 {
                        m.insert("Arms".to_string(), arms_qty);
                    }
                    m
                },
                warehouse: {
                    use domain::types::ResourceType::*;
                    let mut w = BTreeMap::new();
                    for r in [
                        Timber, Coal, Iron, Cotton, Wool, Grain, Fruit, Livestock, Horses, Oil,
                        Fish, Gold, Gems,
                    ] {
                        let qty = nation.resource_amount(r);
                        if qty > 0 {
                            w.insert(format!("{r:?}"), qty);
                        }
                    }
                    w
                },
                recent_trades: {
                    let cutoff = game.turn.0.saturating_sub(RECENT_TRADE_WINDOW);
                    let mut m: BTreeMap<String, u32> = BTreeMap::new();
                    for entry in &nation.archives.trade_history {
                        if entry.turn.0 < cutoff {
                            continue;
                        }
                        let dir = if entry.bought { "bought" } else { "sold" };
                        let key = format!("{}:{}", dir, entry.commodity_label);
                        *m.entry(key).or_insert(0) += entry.quantity;
                    }
                    m
                },
                cash_income_totals: nation
                    .archives
                    .cash_income_totals
                    .iter()
                    .map(|(k, v)| (format!("{:?}", k), *v))
                    .collect(),
                cash_expense_totals: nation
                    .archives
                    .cash_expense_totals
                    .iter()
                    .map(|(k, v)| (format!("{:?}", k), *v))
                    .collect(),
            },
        );
    }
    snapshots
}

fn get_war_pairs(game: &GameState) -> BTreeSet<(u32, u32)> {
    let mut pairs = BTreeSet::new();
    for a in &game.world.nations {
        for b in &game.world.nations {
            if a.id.0 < b.id.0
                && let Some(rel) = game.world.diplomacy.get_relation(a.id, b.id)
                && rel.at_war
            {
                pairs.insert((a.id.0, b.id.0));
            }
        }
    }
    pairs
}

fn compute_aggregate(games: &[GameReport]) -> AggregateReport {
    let personality_types = ["Aggressive", "Diplomatic", "Economic", "Balanced"];
    let mut by_personality = BTreeMap::new();

    for ptype in &personality_types {
        let mut scores: Vec<f64> = Vec::new();
        let mut wins = 0u32;

        for game in games {
            for (nation_name, personality) in &game.personalities {
                if personality == *ptype {
                    if let Some(&score) = game.final_scores.get(nation_name) {
                        scores.push(score as f64);
                    }
                    if game.winner.as_deref() == Some(nation_name.as_str()) {
                        wins += 1;
                    }
                }
            }
        }

        let count = scores.len();
        if count == 0 {
            by_personality.insert(
                ptype.to_string(),
                PersonalityStats {
                    games_played: 0,
                    avg_final_score: 0.0,
                    stddev: 0.0,
                    win_rate: 0.0,
                },
            );
            continue;
        }

        let mean = scores.iter().sum::<f64>() / count as f64;
        let variance = scores.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / count as f64;
        let stddev = variance.sqrt();
        let win_rate = wins as f64 / count as f64;

        by_personality.insert(
            ptype.to_string(),
            PersonalityStats {
                games_played: count as u32,
                avg_final_score: (mean * 10.0).round() / 10.0,
                stddev: (stddev * 10.0).round() / 10.0,
                win_rate: (win_rate * 1000.0).round() / 1000.0,
            },
        );
    }

    AggregateReport { by_personality }
}

// ── Batch run ────────────────────────────────────────────────────

pub(crate) fn run_batch(args: &CliArgs) -> Result<(), Box<dyn std::error::Error>> {
    let manifest = Manifest::from_args(args)?;
    if (args.batch_opening.is_some() || args.batch_save_opening.is_some())
        && manifest.runs.len() != 1
    {
        return Err("batch openings require exactly one run".into());
    }
    if let Some(path) = &args.batch_save_opening {
        if manifest.max_turns.is_none() {
            return Err("saving an opening requires a batch turn cap".into());
        }
        match path.symlink_metadata() {
            Ok(_) => return Err(format!("opening {} already exists", path.display()).into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(format!("opening {}: {error}", path.display()).into()),
        }
    }
    let (mut opening, opening_blake3) = if let Some(path) = &args.batch_opening {
        let bytes =
            std::fs::read(path).map_err(|error| format!("opening {}: {error}", path.display()))?;
        let data = data_loader::load_embedded_game_data();
        let game = persistence::decode_game_with_data(&bytes, data)
            .map_err(|error| format!("opening {}: {error}", path.display()))?;
        manifest.validate_opening(&game, &manifest.runs[0])?;
        (Some(game), Some(blake3::hash(&bytes).to_hex().to_string()))
    } else {
        (None, None)
    };
    let mut trace = args.batch_trace.as_deref().map(Trace::create).transpose()?;
    let verbose_cashflow = args.batch_verbose_cashflow;
    let n = manifest.runs.len();
    let snapshot_years: &[u32] = &[1815, 1830, 1845, 1860, 1875, 1890, 1915];
    let mut games_data: Vec<GameReport> = Vec::with_capacity(n);

    for (game_idx, run) in manifest.runs.iter().enumerate() {
        let mut game = opening.take().unwrap_or_else(|| manifest.start(run));
        game.ai_debug = args.ai_debug;
        if let Some(trace) = &mut trace {
            let powers: Vec<_> = game
                .great_powers()
                .iter()
                .map(|n| (n.id.0, &n.name, format!("{:?}", n.diplomacy.ai_personality)))
                .collect();
            let nations: Vec<_> = game
                .world
                .nations
                .iter()
                .map(|n| (n.id.0, &n.name))
                .collect();
            let mut start = json!({
                "manifest": manifest, "powers": powers, "nations": nations,
                "start_turn": Calendar::from(game.turn),
            });
            if let Some(digest) = &opening_blake3 {
                start["opening_blake3"] = json!(digest);
            }
            trace.write("start", run, start)?;
        }

        // Record personality assignments
        let mut personalities = BTreeMap::new();
        for nation in game.great_powers() {
            if let Some(p) = nation.diplomacy.ai_personality {
                personalities.insert(nation.name.clone(), p.to_string());
            } else {
                personalities.insert(nation.name.clone(), "Human".to_string());
            }
        }

        let starting_provinces: HashMap<NationId, usize> = game
            .great_powers()
            .iter()
            .map(|n| (n.id, n.province_count()))
            .collect();

        let mut snapshots = BTreeMap::new();

        // Track war declarations by diffing diplomacy state
        let mut wars_declared: BTreeMap<String, u32> = BTreeMap::new();

        // Per-turn cash-flow firehose (only recorded when verbose flag is set).
        let mut per_turn_cash_flow: Vec<PerTurnCashFlowEntry> = Vec::new();

        let mut resolved_turns = 0;
        let mut last_resolved = None;
        let mut last_council_vote = None;
        let mut final_council_winner = None;
        let reason = loop {
            if game.is_game_over() {
                break StopReason::CalendarEnd;
            }
            if manifest.max_turns == Some(resolved_turns) {
                break StopReason::TurnCap;
            }
            let year = game.turn.year();
            let quarter = game.turn.quarter();

            // Snapshot at Q1 of key years
            if snapshot_years.contains(&year) && quarter == 1 && !snapshots.contains_key(&year) {
                snapshots.insert(year, take_snapshot(&game, &starting_provinces));
            }

            // Record current war state before processing
            let current_wars = get_war_pairs(&game);

            let owners = trace
                .as_ref()
                .map(|_| game.world.provinces.iter().map(|p| p.owner).collect());
            let telemetry = trace.as_ref().map(|_| {
                (
                    economy_telemetry::Opening::capture(&game),
                    diplomacy_telemetry::Opening::capture(&game),
                )
            });
            if args.batch_decisions {
                game.transient.decision_trace = Some(Default::default());
            }
            let report = process_turn(&mut game);
            resolved_turns += 1;
            last_resolved = Some(report.turn.into());
            if let Some(vote) = &report.council_vote {
                last_council_vote = Some(
                    json!({"calendar": Calendar::from(report.turn), "result": trace::council(&report)}),
                );
                if vote.is_final {
                    final_council_winner = vote.winner.map(|id| id.0);
                }
            }

            if verbose_cashflow {
                let mut by_nation: BTreeMap<String, NationCashFlowSnapshot> = BTreeMap::new();
                for nation in game.great_powers() {
                    if let Some(flow) = report.cash_flow.get(&nation.id) {
                        let income_by_source: BTreeMap<String, i64> = flow
                            .income_totals_by_source()
                            .into_iter()
                            .map(|(k, v)| (k.label().to_string(), v))
                            .collect();
                        let expense_by_sink: BTreeMap<String, i64> = flow
                            .expense_totals_by_sink()
                            .into_iter()
                            .map(|(k, v)| (k.label().to_string(), v))
                            .collect();
                        by_nation.insert(
                            nation.name.clone(),
                            NationCashFlowSnapshot {
                                opening_treasury: flow.opening_treasury.as_dollars(),
                                closing_treasury: flow.closing_treasury.as_dollars(),
                                total_income: flow.total_income().as_dollars(),
                                total_expense: flow.total_expense().as_dollars(),
                                reconciliation_mismatch: flow
                                    .reconciliation_mismatch()
                                    .as_dollars(),
                                income_by_source,
                                expense_by_sink,
                            },
                        );
                    }
                }
                per_turn_cash_flow.push(PerTurnCashFlowEntry {
                    turn: report.turn.0,
                    year: report.year,
                    quarter: report.quarter,
                    by_nation,
                });
            }

            // Detect new wars
            let new_wars = get_war_pairs(&game);
            if let (Some(trace), Some(owners), Some((economy, diplomacy))) =
                (&mut trace, owners, telemetry)
            {
                let mut turn = json!({
                    "comparison": trace::comparison(&game, &report, owners, &current_wars, &new_wars),
                    "naval_battles": trace::naval(&report),
                    "economy": economy.finish(&game, &report),
                    "diplomacy": diplomacy.finish(&game, &report),
                });
                if args.batch_decisions {
                    turn["land_battles"] = json!(report.battles.iter().map(|battle| {
                        json!({
                            "attacker": battle.attacker.0,
                            "defender": battle.defender.0,
                            "province": battle.province.0,
                            "attacker_won": battle.attacker_won,
                            "final_owner": game.get_province(battle.province).map(|p| p.owner.0),
                            "attacker_retreated": battle.retreated,
                            "defender_retreated": battle.defender_retreated,
                        })
                    }).collect::<Vec<_>>());
                }
                if let Some(decisions) = game.transient.decision_trace.take() {
                    turn["decisions"] = serde_json::to_value(decisions)?;
                }
                trace.write("turn", run, turn)?;
            }
            for pair in &new_wars {
                if !current_wars.contains(pair) {
                    if let Some(n) = game.get_nation(NationId(pair.0)) {
                        *wars_declared.entry(n.name.clone()).or_insert(0) += 1;
                    }
                    if let Some(n) = game.get_nation(NationId(pair.1)) {
                        *wars_declared.entry(n.name.clone()).or_insert(0) += 1;
                    }
                }
            }
        };

        if let Some(path) = &args.batch_save_opening {
            if game.is_game_over() {
                return Err("cannot save an opening after the campaign ends".into());
            }
            persistence::create_game_checkpoint(&game, path)
                .map_err(|error| format!("opening {}: {error}", path.display()))?;
        }

        // Final snapshot
        let final_year = game.turn.year();
        snapshots.insert(final_year, take_snapshot(&game, &starting_provinces));

        // Final scores + winner
        let mut final_scores = BTreeMap::new();
        let mut best_name = None;
        let mut best_score = 0u32;
        for nation in game.great_powers() {
            let score = calculate_score(nation, &game.game_data);
            final_scores.insert(nation.name.clone(), score.total);
            if best_name.is_none() || score.total > best_score {
                best_score = score.total;
                best_name = Some(nation.name.clone());
            }
        }

        let end = RunEnd {
            resolved_turns,
            last_resolved,
            next_turn: game.turn.into(),
            reason,
            game_over: game.is_game_over(),
        };
        let game_report = GameReport {
            run_id: run.id.clone(),
            seed: run.seed.clone(),
            personalities,
            snapshots,
            final_scores,
            wars_declared,
            winner: best_name.clone(),
            score_leader: best_name,
            last_council_vote,
            final_council_winner,
            end,
            per_turn_cash_flow: if verbose_cashflow {
                Some(per_turn_cash_flow)
            } else {
                None
            },
        };
        if let Some(trace) = &mut trace {
            trace.write(
                "end",
                run,
                json!({
                    "end": game_report.end,
                    "final_council_winner": game_report.final_council_winner,
                    "score_leader": game_report.score_leader,
                    "last_council_vote": game_report.last_council_vote,
                }),
            )?;
            trace.flush()?;
        }
        games_data.push(game_report);

        eprintln!(
            "Game {}/{} complete ({})",
            game_idx + 1,
            n,
            game.turn.year()
        );
    }

    // Aggregate
    let aggregate = compute_aggregate(&games_data);

    let report = BatchReport {
        num_games: n,
        difficulty: manifest.difficulty(),
        manifest,
        games: games_data,
        aggregate,
    };

    let mut stdout = io::BufWriter::new(io::stdout().lock());
    serde_json::to_writer_pretty(&mut stdout, &report)?;
    stdout.write_all(b"\n")?;
    stdout.flush()?;
    Ok(())
}

// ── Auto management ──────────────────────────────────────────────

/// Basic economic automation for the human player during auto-play.
///
/// This gives the human player minimal management so they don't fall behind
/// while fast-forwarding: free tech research and bootstrap mills (same logic
/// the AI gets in `ai_research_tech` / `ai_build_infrastructure`).
pub(crate) fn auto_manage_human(game: &mut GameState) {
    let player_id = game.human_player_nation;

    // Auto-sell excess resources for income (same as AI trade logic).
    // Snapshot prices first so we can take the mutable nation borrow without
    // a borrow-checker conflict with `game.world.market_state`.
    let tradeable = [
        ResourceType::Timber,
        ResourceType::Coal,
        ResourceType::Iron,
        ResourceType::Cotton,
        ResourceType::Wool,
        ResourceType::Fruit,
        ResourceType::Livestock,
        ResourceType::Oil,
    ];
    let prices: Vec<(ResourceType, Money)> = tradeable
        .iter()
        .map(|&r| {
            (
                r,
                game.world
                    .market_state
                    .current_price(domain::economy::trade::Commodity::Resource(r)),
            )
        })
        .collect();
    if let Some(nation) = game.get_nation_mut(player_id) {
        for (resource, price) in prices {
            let amount = nation.resource_amount(resource);
            if amount > 10 && price != Money::ZERO {
                let excess = amount - 10;
                let revenue = price * excess as i64;
                nation.remove_resource(resource, excess);
                nation.economy.treasury += revenue;
            }
        }
    }

    // Auto-research techs: free ones always, affordable ones when treasury allows
    let researched: Vec<_> = match game.get_nation(player_id) {
        Some(n) => n.researched_techs.clone(),
        None => return,
    };
    let treasury = game
        .get_nation(player_id)
        .map(|n| n.economy.treasury)
        .unwrap_or(Money::ZERO);
    let available = game
        .game_data
        .tech_tree
        .available_techs(&researched, game.turn.year());
    // Pick cheapest affordable tech
    let mut affordable_techs: Vec<_> = available
        .iter()
        .filter(|t| treasury.checked_sub(t.cost).is_some())
        .collect();
    affordable_techs.sort_by_key(|t| t.cost.as_dollars());
    if let Some(tech) = affordable_techs.first() {
        let tech_id = tech.id;
        let cost = tech.cost;
        if let Some(nation) = game.get_nation_mut(player_id) {
            nation.economy.treasury -= cost;
            nation.research_tech(tech_id);
        }
    }

    // Auto-build depot on capital and railroads (same as AI)
    {
        let Some(capital_pid) = game.get_nation(player_id).map(|n| n.capital_province_id) else {
            return;
        };
        let capital_tiles: Vec<HexCoord> = game
            .get_province(capital_pid)
            .map(|p| p.tiles.clone())
            .unwrap_or_default();
        // Build railroads first, then depot (depot now requires railroad or capital tile)
        let provinces_snapshot = game.world.provinces.clone();
        let cfg_snapshot = game.game_data.game_config.clone();
        let researched: Vec<domain::events::TechId> = game
            .get_nation(player_id)
            .map(|n| n.researched_techs.clone())
            .unwrap_or_default();
        for &a in &capital_tiles {
            // Lay a link from `a` to an adjacent capital-province land tile that
            // isn't linked yet, so the capital province gains a rail network.
            let Some(b) = a.neighbors().into_iter().find(|b| {
                capital_tiles.contains(b)
                    && game
                        .world
                        .hex_map
                        .get_tile(*b)
                        .is_some_and(|t| t.terrain().is_land())
                    && !game.world.hex_map.has_rail_link(a, *b)
            }) else {
                continue;
            };
            let (Some(ta), Some(tb)) = (
                game.world.hex_map.get_tile(a).map(|t| t.terrain()),
                game.world.hex_map.get_tile(b).map(|t| t.terrain()),
            ) else {
                continue;
            };
            let rr_cost = match infrastructure::rail_link_cost(ta, tb, &cfg_snapshot) {
                Some(c) => c,
                None => continue,
            };
            // Verify funds BEFORE mutating the map.
            let can_afford = game
                .get_nation(player_id)
                .is_some_and(|n| n.economy.treasury.checked_sub(rr_cost).is_some());
            if !can_afford {
                continue;
            }
            if let Ok(cost) = infrastructure::build_rail_link(
                &mut game.world.hex_map,
                a,
                b,
                player_id,
                &researched,
                &provinces_snapshot,
                &game.game_data,
                &cfg_snapshot,
            ) && let Some(nation) = game.get_nation_mut(player_id)
            {
                nation.economy.treasury -= cost;
            }
        }
        // Build depot on first capital tile if affordable
        if let Some(&tile_coord) = capital_tiles.first() {
            let has_depot = game
                .world
                .hex_map
                .get_tile(tile_coord)
                .is_some_and(|t| t.infrastructure.has_depot);
            let depot_cost = Money::dollars(cfg_snapshot.depot_cost);
            let can_afford = game
                .get_nation(player_id)
                .is_some_and(|n| n.economy.treasury >= depot_cost);
            if !has_depot
                && can_afford
                && let Ok(cost) = infrastructure::build_depot(
                    &mut game.world.hex_map,
                    tile_coord,
                    player_id,
                    &provinces_snapshot,
                    &cfg_snapshot,
                )
                && let Some(nation) = game.get_nation_mut(player_id)
            {
                nation.economy.treasury -= cost;
            }
        }
    }

    // Auto-build depots and railroads on non-capital provinces (expand infrastructure)
    {
        let province_ids: Vec<ProvinceId> = game
            .get_nation(player_id)
            .map(|n| n.province_ids.clone())
            .unwrap_or_default();
        let Some(capital_pid) = game.get_nation(player_id).map(|n| n.capital_province_id) else {
            return;
        };

        for &pid in &province_ids {
            if pid == capital_pid {
                continue;
            }
            let cfg_snapshot = game.game_data.game_config.clone();
            // Gate on the cheapest railroad cost (grassland/forest) to decide if
            // we should keep trying for this province. Using the grassland cost
            // as the floor — if we can't afford that, we can't afford any.
            let floor_cost = Money::dollars(cfg_snapshot.railroad_cost_grassland);
            let can_afford = game
                .get_nation(player_id)
                .is_some_and(|n| n.economy.treasury >= floor_cost);
            if !can_afford {
                break;
            }
            let tiles: Vec<HexCoord> = game
                .get_province(pid)
                .map(|p| p.tiles.clone())
                .unwrap_or_default();
            let provinces_snapshot = game.world.provinces.clone();
            let researched: Vec<domain::events::TechId> = game
                .get_nation(player_id)
                .map(|n| n.researched_techs.clone())
                .unwrap_or_default();
            // Build rail links between adjacent owned land tiles (depot needs a
            // linked hex now).
            for &a in &tiles {
                let Some(b) = a.neighbors().into_iter().find(|b| {
                    tiles.contains(b)
                        && game
                            .world
                            .hex_map
                            .get_tile(*b)
                            .is_some_and(|t| t.terrain().is_land())
                        && !game.world.hex_map.has_rail_link(a, *b)
                }) else {
                    continue;
                };
                let (Some(ta), Some(tb)) = (
                    game.world.hex_map.get_tile(a).map(|t| t.terrain()),
                    game.world.hex_map.get_tile(b).map(|t| t.terrain()),
                ) else {
                    continue;
                };
                let rr_cost = match infrastructure::rail_link_cost(ta, tb, &cfg_snapshot) {
                    Some(c) => c,
                    None => continue,
                };
                let can_afford_rr = game
                    .get_nation(player_id)
                    .is_some_and(|n| n.economy.treasury >= rr_cost);
                if !can_afford_rr {
                    continue;
                }
                if let Ok(cost) = infrastructure::build_rail_link(
                    &mut game.world.hex_map,
                    a,
                    b,
                    player_id,
                    &researched,
                    &provinces_snapshot,
                    &game.game_data,
                    &cfg_snapshot,
                ) && let Some(nation) = game.get_nation_mut(player_id)
                    && let Some(remaining) = nation.economy.treasury.checked_sub(cost)
                {
                    nation.economy.treasury = remaining;
                }
            }
            // Build depot on first tile
            if let Some(&tile_coord) = tiles.first() {
                let has_depot = game
                    .world
                    .hex_map
                    .get_tile(tile_coord)
                    .is_some_and(|t| t.infrastructure.has_depot);
                let depot_cost = Money::dollars(cfg_snapshot.depot_cost);
                let depot_affordable = game
                    .get_nation(player_id)
                    .is_some_and(|n| n.economy.treasury >= depot_cost);
                if !has_depot
                    && depot_affordable
                    && let Ok(cost) = infrastructure::build_depot(
                        &mut game.world.hex_map,
                        tile_coord,
                        player_id,
                        &provinces_snapshot,
                        &cfg_snapshot,
                    )
                    && let Some(nation) = game.get_nation_mut(player_id)
                {
                    nation.economy.treasury -= cost;
                }
            }
        }
    }

    // Auto-build first mills (free bootstrap, same as AI)
    let Some(player) = game.get_nation(player_id) else {
        return;
    };
    let needs_lumber_mill = !player.has_building(BuildingType::LumberMill);
    let needs_steel_mill = !player.has_building(BuildingType::SteelMill);
    let needs_textile_mill = !player.has_building(BuildingType::TextileMill);

    if let Some(nation) = game.get_nation_mut(player_id) {
        if needs_lumber_mill {
            nation
                .economy
                .buildings
                .push(Building::new(BuildingType::LumberMill, 2));
        }
        if needs_steel_mill {
            nation
                .economy
                .buildings
                .push(Building::new(BuildingType::SteelMill, 2));
        }
        if needs_textile_mill {
            nation
                .economy
                .buildings
                .push(Building::new(BuildingType::TextileMill, 2));
        }
    }

    // Auto-build factories: first one of each type is free (same bootstrap as mills)
    {
        let Some(nation_ref) = game.get_nation(player_id) else {
            return;
        };
        let has_lumber_mill = nation_ref.has_building(BuildingType::LumberMill);
        let has_steel_mill = nation_ref.has_building(BuildingType::SteelMill);
        let has_textile_mill = nation_ref.has_building(BuildingType::TextileMill);
        let needs_furniture =
            has_lumber_mill && !nation_ref.has_building(BuildingType::FurnitureFactory);
        let needs_hardware =
            has_steel_mill && !nation_ref.has_building(BuildingType::HardwareFactory);
        let needs_clothing =
            has_textile_mill && !nation_ref.has_building(BuildingType::ClothingFactory);

        if let Some(nation) = game.get_nation_mut(player_id) {
            if needs_furniture {
                nation
                    .economy
                    .buildings
                    .push(Building::new(BuildingType::FurnitureFactory, 1));
            }
            if needs_hardware {
                nation
                    .economy
                    .buildings
                    .push(Building::new(BuildingType::HardwareFactory, 1));
            }
            if needs_clothing {
                nation
                    .economy
                    .buildings
                    .push(Building::new(BuildingType::ClothingFactory, 1));
            }
        }
    }

    // Auto-build freight cars: target province_count.max(5), up to 2 per turn
    if let Some(nation) = game.get_nation_mut(player_id) {
        let target_cars = (nation.province_count() as u32).max(5);
        if nation.economy.transport.freight_cars < target_cars {
            let lumber_avail = nation.material_amount(MaterialType::Lumber);
            let steel_avail = nation.material_amount(MaterialType::Steel);
            let cars_to_build = (target_cars - nation.economy.transport.freight_cars).min(2);
            let affordable = cars_to_build.min(lumber_avail).min(steel_avail);
            if affordable > 0 {
                nation.consume_material(MaterialType::Lumber, affordable);
                nation.consume_material(MaterialType::Steel, affordable);
                nation.economy.transport.build_freight_cars(affordable);
            }
        }
    }
}

// ── Auto command ─────────────────────────────────────────────────

pub(crate) fn cmd_auto(game: &mut GameState, turns: u32) {
    println!("  Auto-playing {} turns...", turns);

    let mut game_ended = false;

    for i in 1..=turns {
        if game.is_game_over() {
            println!("  Game already ended at turn {}.", game.turn.0);
            game_ended = true;
            break;
        }
        if !game.observer_mode {
            auto_manage_human(game);
        }
        process_turn(game);

        if i % 10 == 0 || i == turns || game.is_game_over() {
            println!(
                "  ...turn {} ({} Q{})",
                i,
                game.turn.year(),
                game.turn.quarter()
            );
        }

        if game.is_game_over() {
            game_ended = true;
            break;
        }
    }

    if game_ended && game.is_game_over() {
        // Record high scores
        let date_str = format!("{} Q{}", game.turn.year(), game.turn.quarter());
        let gp_scores: Vec<(String, u32)> = game
            .great_powers()
            .iter()
            .map(|gp| (gp.name.clone(), calculate_score(gp, &game.game_data).total))
            .collect();
        for (name, total) in gp_scores {
            game.archive
                .high_scores
                .push((name, total, date_str.clone()));
        }
        game.archive.high_scores.sort_by(|a, b| b.1.cmp(&a.1));

        println!();
        println!("  ══════════════════════════════════════");
        println!("  The game has ended!");
        println!("  ══════════════════════════════════════");
        println!();

        // Show final summary: scores, winner, and human ranking
        crate::display::print_game_end_summary(game, None);
        return;
    }

    let Some(player) = human_player(game) else {
        return;
    };
    let score = calculate_score(player, &game.game_data);
    let mut all_scores: Vec<_> = game
        .great_powers()
        .iter()
        .map(|n| (n.id, calculate_score(n, &game.game_data).total))
        .collect();
    all_scores.sort_by(|a, b| b.1.cmp(&a.1));
    let rank = all_scores
        .iter()
        .position(|(nid, _)| *nid == game.human_player_nation)
        .map(|i| i + 1)
        .unwrap_or(0);

    println!();
    println!(
        "  Done. Now at {} Q{}, Treasury: ${}, Score: {} (#{})",
        game.turn.year(),
        game.turn.quarter(),
        player.economy.treasury,
        crate::display::format_number(score.total),
        rank
    );
}
