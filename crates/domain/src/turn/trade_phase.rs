use crate::economy::trade::{self, PreparedTradeSession};
use crate::events::TreatyType;
use crate::game_state::GameState;
use crate::turn::processor::TurnReport;
use crate::types::*;

/// Build the frozen trade-offer pool for this turn (card #494): Minor Nation
/// offers (with the withholding roll), the human player's resource sell
/// offers, and every GP's manufactured surplus. Called at the end of
/// `begin_turn` so the interactive trade session shows the exact offers that
/// `finish_turn`'s resolution will consume; the atomic path builds it at the
/// same pipeline position via the `PreparedTradeSession` fallback.
pub(super) fn build_offer_pool(game: &mut GameState) -> Vec<trade::TradeOffer> {
    let human_id = game.human_player_nation;

    // Minor Nation offers (with optional random withholding).
    let minor_offer_seed = game.next_rng_u64();
    let withhold_chance = game
        .game_data
        .game_config
        .minor_resource_skip_chance
        .min(100);
    let mut offers = trade::generate_minor_nation_offers_with_seed(
        &game.world.nations,
        &game.world.provinces,
        &game.world.hex_map,
        withhold_chance,
        minor_offer_seed,
        &game.world.market_state,
    );

    // Human player's resource sell offers join the pool.
    if let Some(human) = game.get_nation(human_id) {
        let sell_orders: Vec<trade::PlayerSellOrder> = human.diplomacy.player_sell_orders.clone();
        for order in &sell_orders {
            if human.resource_amount(order.resource) >= order.quantity && order.quantity > 0 {
                offers.push(trade::TradeOffer {
                    seller: human_id,
                    commodity: trade::Commodity::Resource(order.resource),
                    quantity: order.quantity,
                    price_per_unit: game
                        .world
                        .market_state
                        .current_price(trade::Commodity::Resource(order.resource)),
                });
            }
        }
    }

    // Each GP offers its manufactured-commodity surplus (stock − reserve)
    // at the current market price. Deterministic ordering: by GP id, then
    // commodity enum order.
    let gp_ids: Vec<NationId> = game
        .world
        .nations
        .iter()
        .filter(|n| n.is_great_power() && !n.diplomacy.is_in_anarchy)
        .map(|n| n.id)
        .collect();
    for gp_id in &gp_ids {
        // The human player can disable auto-trade with minors entirely.
        if *gp_id == human_id {
            let allow = game
                .get_nation(human_id)
                .map(|n| n.economy.auto_trade_with_minors)
                .unwrap_or(true);
            if !allow {
                continue;
            }
        }
        let reserves = gp_trade_reserves(game, *gp_id);
        let Some(nation) = game.get_nation(*gp_id) else {
            continue;
        };
        for &commodity in trade::ALL_MANUFACTURED {
            let (stock, reserve) = match commodity {
                trade::ManufacturedCommodity::Material(m) => {
                    let stock = nation.economy.materials.get(&m).copied().unwrap_or(0);
                    (stock, reserves.for_material(m))
                }
                trade::ManufacturedCommodity::Goods(g) => {
                    let stock = nation.economy.goods.get(&g).copied().unwrap_or(0);
                    (stock, reserves.for_goods(g))
                }
            };
            let surplus = stock.saturating_sub(reserve);
            if surplus > 0 {
                let unified = match commodity {
                    trade::ManufacturedCommodity::Material(m) => trade::Commodity::Material(m),
                    trade::ManufacturedCommodity::Goods(g) => trade::Commodity::Goods(g),
                };
                offers.push(trade::TradeOffer {
                    seller: *gp_id,
                    commodity: unified,
                    quantity: surplus,
                    price_per_unit: game.world.market_state.current_price(unified),
                });
            }
        }
    }

    offers
}

/// Wishlist auto-bids for the human seat on non-interactive paths (skip
/// runs, batch): bid for everything on offer per wishlisted resource, capped
/// by cargo, at 120% of market price (mirroring `generate_smart_bids`).
pub(super) fn human_wishlist_auto_bids(
    game: &GameState,
    human_id: NationId,
    offers: &[trade::TradeOffer],
    cargo_capacity: u32,
) -> Vec<trade::TradeBid> {
    let Some(human) = game.get_nation(human_id) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut bids = Vec::new();
    let mut remaining_cargo = cargo_capacity;
    for &resource in &human.diplomacy.buy_wishlist {
        if remaining_cargo == 0 {
            break;
        }
        if !seen.insert(resource) {
            continue;
        }
        let commodity = trade::Commodity::Resource(resource);
        let available: u32 = offers
            .iter()
            .filter(|o| o.commodity == commodity && o.seller != human_id)
            .map(|o| o.quantity)
            .sum();
        if available == 0 {
            continue;
        }
        let bp = game.world.market_state.current_price(commodity);
        if bp == Money::ZERO {
            continue;
        }
        let quantity = available.min(remaining_cargo);
        bids.push(trade::TradeBid {
            buyer: human_id,
            commodity,
            quantity,
            max_price_per_unit: Money::dollars(bp.as_dollars() * 120 / 100),
        });
        remaining_cargo -= quantity;
    }
    bids
}

/// Per-GP stock reserves the trade phase holds back from sale, shared by
/// the surplus-offer half (`build_offer_pool`) and the material-bid half of
/// the resolution so both see identical numbers.
struct GpTradeReserves {
    lumber: u32,
    steel: u32,
    fabric: u32,
    canned_food: u32,
    paper: u32,
    arms: u32,
    clothing: u32,
    furniture: u32,
}

impl GpTradeReserves {
    fn for_material(&self, m: MaterialType) -> u32 {
        match m {
            MaterialType::Lumber => self.lumber,
            MaterialType::Steel => self.steel,
            MaterialType::Fabric => self.fabric,
            MaterialType::CannedFood => self.canned_food,
            MaterialType::Paper => self.paper,
        }
    }

    fn for_goods(&self, g: GoodsType) -> u32 {
        match g {
            GoodsType::Arms => self.arms,
            GoodsType::Clothing => self.clothing,
            GoodsType::Furniture => self.furniture,
            GoodsType::Hardware => 0,
        }
    }
}

fn gp_trade_reserves(game: &GameState, gp_id: NationId) -> GpTradeReserves {
    let human_id = game.human_player_nation;
    let personality = crate::ai::common::get_personality(game, gp_id);
    // Human doesn't have a personality — use Balanced as the most
    // conservative preset for human reserves.
    let reserve_personality = if gp_id == human_id {
        crate::ai::common::AiPersonality::Balanced
    } else {
        personality
    };
    let per_turn = crate::ai::economy::expansions_per_turn_target(game, reserve_personality);
    let buildings_factor =
        crate::ai::economy::expansion_reserve_buildings_factor(game, reserve_personality);
    let (lumber_reserve, steel_reserve) =
        crate::ai::economy::reserve_for_expansion(game, gp_id, per_turn, buildings_factor);
    let (m_fabric_reserve, m_lumber_reserve, m_steel_reserve, _m_coal) =
        crate::ai::naval::merchant_navy_material_reserve(game, gp_id);
    let arms_reserve_total: u32 = {
        let pending = game
            .get_nation(gp_id)
            .map(|n| n.pending_recruits_arms_cost())
            .unwrap_or(0);
        pending.saturating_add(crate::ai::economy::arms_sell_reserve(
            game,
            reserve_personality,
        ))
    };

    let Some(nation) = game.get_nation(gp_id) else {
        return GpTradeReserves {
            lumber: 0,
            steel: 0,
            fabric: 0,
            canned_food: 0,
            paper: 0,
            arms: 0,
            clothing: 0,
            furniture: 0,
        };
    };

    // Hold back the goods queued immigration this turn will consume.
    let cfg_immig = &game.game_data.game_config;
    let pending_immig = nation.economy.pending_immigration;
    let immig_canned_food_reserve = pending_immig.saturating_mul(cfg_immig.immigration_canned_food);
    let immig_clothing_reserve = pending_immig.saturating_mul(cfg_immig.immigration_clothing);
    let immig_furniture_reserve = pending_immig.saturating_mul(cfg_immig.immigration_furniture);

    // Physical-capacity floors: reserve 2× the factory's per-turn ceiling
    // so the AI keeps a one-turn buffer instead of liquidating finished
    // goods the moment production catches up. The "real demand"
    // (immigration / training) numbers above are tiny in the early game
    // and were getting drained immediately, blocking worker growth.
    let cap_of = |bt: crate::economy::BuildingType| -> u32 {
        nation
            .economy
            .buildings
            .iter()
            .find(|b| b.building_type == bt)
            .map(|b| b.effective_capacity())
            .unwrap_or(0)
    };
    let furniture_cap_floor = cap_of(crate::economy::BuildingType::FurnitureFactory) * 2;
    let clothing_cap_floor = cap_of(crate::economy::BuildingType::ClothingFactory) * 2;
    let armory_cap_floor = cap_of(crate::economy::BuildingType::Armory) * 2;
    let paper_cap_floor = cap_of(crate::economy::BuildingType::PaperFactory) * 2;

    // AI stockpile target for canned food: held back from sale on top
    // of immigration demand so the cannery isn't liquidated the moment
    // production catches up. Production-side aim lives in
    // `ai_set_production_targets`; without mirroring it here, the
    // surplus is offered to minors as soon as a single unit lands.
    let canned_food_stockpile_target: u32 =
        crate::ai::lua_bridge::get_personality_config(game, reserve_personality)
            .as_ref()
            .and_then(|c| c.canned_food_stockpile_target)
            .unwrap_or(20);
    let canned_food_reserve_total =
        immig_canned_food_reserve.saturating_add(canned_food_stockpile_target);

    // Paper reserve: queued worker training + strategic floor for
    // tech research and emergency training, with a 2× factory-cap
    // floor so the chain has a one-turn buffer to back training.
    let pending_train_paper = nation
        .economy
        .pending_train_to_trained
        .saturating_mul(cfg_immig.train_to_trained_paper_cost)
        .saturating_add(
            nation
                .economy
                .pending_train_to_expert
                .saturating_mul(cfg_immig.train_to_expert_paper_cost),
        );
    let paper_reserve = pending_train_paper
        .saturating_add(cfg_immig.strategic_paper_reserve)
        .max(paper_cap_floor);

    // Chain-input reserve for Fabric: protect next turn's Clothing
    // Factory feed so we don't liquidate Fabric and stall the chain.
    // Sized to the planned ClothingFactory output × materials_per_good,
    // but clamped by the factory's physical capacity — a target of 8
    // with capacity 1 can never actually consume more than 2 fabric,
    // so reserving 16 would falsely flag stock as undersupplied.
    let clothing_cap = nation
        .economy
        .buildings
        .iter()
        .find(|b| b.building_type == crate::economy::BuildingType::ClothingFactory)
        .map(|b| b.effective_capacity())
        .unwrap_or(0);
    let fabric_chain_reserve = nation
        .economy
        .chain_targets
        .garment_factory
        .min(clothing_cap)
        .saturating_mul(cfg_immig.materials_per_good);

    GpTradeReserves {
        lumber: lumber_reserve.saturating_add(m_lumber_reserve),
        steel: steel_reserve.saturating_add(m_steel_reserve),
        fabric: m_fabric_reserve.saturating_add(fabric_chain_reserve),
        canned_food: canned_food_reserve_total,
        paper: paper_reserve,
        arms: arms_reserve_total.max(armory_cap_floor),
        clothing: immig_clothing_reserve.max(clothing_cap_floor),
        furniture: immig_furniture_reserve.max(furniture_cap_floor),
    }
}

/// Resolve a trade session: consume the frozen offer pool (built by
/// `begin_turn`, or here as a fallback), execute the player's interactively
/// accepted trades first, generate AI bids, resolve the remaining pool with
/// seller preference, and apply results.
pub(super) fn resolve_trade_session(
    game: &mut GameState,
    report: &mut TurnReport,
    blockade_capacity: &std::collections::HashMap<NationId, u32>,
) {
    let human_id = game.human_player_nation;

    // The frozen pool + player decisions from the interactive session; the
    // atomic path (no session ran) builds the pool here instead — the same
    // pipeline position, so RNG order and offer content are identical.
    let prepared = match game.transient.trade_session.take() {
        Some(prepared) => prepared,
        None => PreparedTradeSession {
            offers: build_offer_pool(game),
            accepted: Vec::new(),
            interactive: false,
        },
    };
    let mut offers = prepared.offers;
    offers.retain(|offer| {
        game.get_nation(offer.seller)
            .is_some_and(|seller| seller.is_great_power() || is_independent_minor(seller))
    });

    // 0. Deduct subsidy costs from Great Powers (skip anarchic nations)
    let gp_ids: Vec<NationId> = game
        .world
        .nations
        .iter()
        .filter(|n| n.is_great_power() && !n.diplomacy.is_in_anarchy)
        .map(|n| n.id)
        .collect();

    for gp_id in &gp_ids {
        let subsidies: Vec<(NationId, Money)> = game
            .get_nation(*gp_id)
            .map(|n| {
                n.diplomacy
                    .trade_subsidies
                    .iter()
                    .map(|(k, v)| (*k, *v))
                    .collect()
            })
            .unwrap_or_default();
        for (target_id, cost) in subsidies {
            if cost != Money::ZERO {
                if let Some(nation) = game.get_nation_mut(*gp_id) {
                    nation.economy.treasury -= cost;
                }
                report.subsidy_costs.push((*gp_id, target_id, cost));
            }
        }
    }

    let current_turn = game.turn;

    // 0b. Execute the player's session-accepted trades first (card #494):
    // seller-pinned, at the offer's listed price, clamped to the offer's
    // remaining quantity. AI bids then compete for what is left.
    let mut pool = offers.clone();
    let mut player_transactions: Vec<trade::TradeTransaction> = Vec::new();
    for pick in &prepared.accepted {
        let commodity = trade::Commodity::Resource(pick.resource);
        let mut wanted = pick.quantity;
        for offer in pool
            .iter_mut()
            .filter(|o| o.seller == pick.seller && o.commodity == commodity)
        {
            if wanted == 0 {
                break;
            }
            let take = wanted.min(offer.quantity);
            if take == 0 {
                continue;
            }
            offer.quantity -= take;
            wanted -= take;
            player_transactions.push(trade::TradeTransaction {
                buyer: human_id,
                seller: pick.seller,
                commodity,
                quantity: take,
                price_per_unit: pick.price_per_unit,
                total_cost: pick.price_per_unit * i64::from(take),
            });
        }
    }
    pool.retain(|o| o.quantity > 0);

    // 2. Generate bids: AI GPs use need-based auto-bids; the human seat uses
    //    the interactive session's picks (already executed above) or, on
    //    non-interactive paths, wishlist auto-bids. In observer mode the
    //    human seat is a viewpoint only — its nation is AI-controlled, so it
    //    must also use auto-bids (otherwise it never imports anything).
    let mut all_bids = Vec::new();

    for gp_id in &gp_ids {
        if *gp_id == human_id && !game.observer_mode {
            if !prepared.interactive {
                let cargo_capacity = blockade_capacity.get(gp_id).copied().unwrap_or_else(|| {
                    game.get_nation(*gp_id)
                        .map(|n| n.total_cargo_capacity(&game.game_data))
                        .unwrap_or(0)
                });
                all_bids.extend(human_wishlist_auto_bids(
                    game,
                    human_id,
                    &pool,
                    cargo_capacity,
                ));
            }
            continue;
        }
        if let Some(nation) = game.get_nation(*gp_id) {
            // Use blockade-adjusted cargo capacity instead of raw capacity
            let cargo_capacity = blockade_capacity
                .get(gp_id)
                .copied()
                .unwrap_or_else(|| nation.total_cargo_capacity(&game.game_data));
            // Need-based bids drive AI buying (Trello card [3/6]):
            //   * project chain consumption × buffer_turns to compute gaps;
            //   * rank by import urgency (gap not coverable from own provinces)
            //     so resources without local supply bid first under cargo scarcity;
            //   * stop bidding when treasury would drop below the floor;
            //   * honor `auto_trade_with_minors` (skip minor offers when off).
            let personality = crate::ai::common::get_personality(game, *gp_id);
            let treasury_floor = crate::ai::economy::trade_buy_treasury_floor(game, personality);
            let buffer_turns = crate::ai::economy::trade_buy_buffer_turns(game, personality);
            // Per-turn own-province yield (local + remote, ungated by transport
            // — the buy-side is asking "what *can* my map supply", not "what
            // gets delivered this turn").
            let (local, remote) = crate::economy::current_collectable_resources(game, *gp_id);
            let mut own_yield: std::collections::BTreeMap<ResourceType, u32> =
                std::collections::BTreeMap::new();
            for (r, q) in local.into_iter().chain(remote.into_iter()) {
                *own_yield.entry(r).or_insert(0) += q;
            }
            let own_yield_vec: Vec<(ResourceType, u32)> = own_yield.into_iter().collect();
            let bids = trade::generate_need_based_bids(
                nation,
                &game.world.nations,
                &pool,
                &own_yield_vec,
                cargo_capacity,
                Money::dollars(treasury_floor),
                buffer_turns,
                &game.world.market_state,
            );

            if game.ai_debug {
                let needs = trade::projected_resource_needs(nation);
                let total_offer_qty: u32 = pool.iter().map(|o| o.quantity).sum();
                let yield_for = |r: ResourceType| -> u32 {
                    own_yield_vec
                        .iter()
                        .find(|(rr, _)| *rr == r)
                        .map(|(_, q)| *q)
                        .unwrap_or(0)
                };
                let gap_summary: Vec<String> = needs
                    .iter()
                    .filter_map(|(r, per_turn)| {
                        let target = per_turn.saturating_mul(buffer_turns);
                        let stock = nation.resource_amount(*r);
                        let gap = target.saturating_sub(stock);
                        if gap == 0 {
                            None
                        } else {
                            let urgency = per_turn.saturating_sub(yield_for(*r));
                            let avail: u32 = pool
                                .iter()
                                .filter(|o| {
                                    o.commodity == trade::Commodity::Resource(*r)
                                        && o.seller != nation.id
                                })
                                .map(|o| o.quantity)
                                .sum();
                            Some(format!(
                                "{:?}(need={} stock={} gap={} urgency={} offer_qty={})",
                                r, per_turn, stock, gap, urgency, avail
                            ))
                        }
                    })
                    .collect();
                eprintln!(
                    "[TRADE:{}] turn={} cargo={} treasury=${} floor=${} buf={} \
                     offers_total={} bids={} | gaps: {}",
                    nation.name,
                    game.turn.0,
                    cargo_capacity,
                    nation.economy.treasury.as_dollars(),
                    treasury_floor,
                    buffer_turns,
                    total_offer_qty,
                    bids.len(),
                    if gap_summary.is_empty() {
                        "<none>".to_string()
                    } else {
                        gap_summary.join(", ")
                    }
                );
            }

            all_bids.extend(bids);
        }
    }

    // 2b. AI GP BUY bids for the 5 intermediate materials each is short of —
    // sequenced after its resource bids so the shared cargo capacity and
    // treasury floor are respected. (The matching surplus OFFERS were placed
    // into the frozen pool by `build_offer_pool`.)
    {
        for gp_id in &gp_ids {
            // The human-controlled (non-observer) seat buys only via the
            // trade session / wishlist — same condition as the resource-bid
            // loop.
            if *gp_id == human_id && !game.observer_mode {
                continue;
            }
            let reserves = gp_trade_reserves(game, *gp_id);
            let nation = match game.get_nation(*gp_id) {
                Some(n) => n,
                None => continue,
            };
            // Cargo + treasury floor are SHARED with this GP's resource bids:
            // sequence material bids after the resource bids already pushed in
            // §2 so the combined projected spend respects the floor.
            let cargo_capacity = blockade_capacity
                .get(gp_id)
                .copied()
                .unwrap_or_else(|| nation.total_cargo_capacity(&game.game_data));
            let resource_bid_qty: u32 = all_bids
                .iter()
                .filter(|b| b.buyer == *gp_id)
                .map(|b| b.quantity)
                .sum();
            let remaining_cargo = cargo_capacity.saturating_sub(resource_bid_qty);
            // Estimate the resource bids' spend at current market price — the
            // price minor offers actually clear at — rather than their
            // 120%-of-base max, so the shared budget isn't over-stated and
            // material bids aren't suppressed unnecessarily.
            let resource_bid_spend: i64 = all_bids
                .iter()
                .filter(|b| b.buyer == *gp_id)
                .map(|b| {
                    let unit = match b.commodity {
                        trade::Commodity::Resource(_) => {
                            game.world.market_state.current_price(b.commodity)
                        }
                        _ => b.max_price_per_unit,
                    };
                    unit.as_dollars() * b.quantity as i64
                })
                .sum();
            let treasury_floor = {
                let p = crate::ai::common::get_personality(game, *gp_id);
                crate::ai::economy::trade_buy_treasury_floor(game, p)
            };
            let cash_available =
                nation.economy.treasury.as_dollars() - treasury_floor - resource_bid_spend;
            // gap = reserve − stock. Trade runs after production, so `stock`
            // already reflects this turn's mill + town output.
            let materials: Vec<(MaterialType, u32, u32)> = [
                MaterialType::Lumber,
                MaterialType::Steel,
                MaterialType::Fabric,
                MaterialType::Paper,
                MaterialType::CannedFood,
            ]
            .into_iter()
            .map(|m| {
                let stock = nation.economy.materials.get(&m).copied().unwrap_or(0);
                (m, reserves.for_material(m), stock)
            })
            .collect();
            all_bids.extend(material_buy_bids(
                *gp_id,
                &materials,
                remaining_cargo,
                cash_available,
                &game.world.market_state,
            ));
        }
    }

    let minor_bid_seed = game.next_rng_u64();
    all_bids.extend(generate_minor_manufactured_bids(
        game,
        &pool,
        minor_bid_seed,
    ));
    report.incorporated_minor_markets = incorporated_minor_markets(game);

    if offers.is_empty() && all_bids.is_empty() && player_transactions.is_empty() {
        // Clear player sell orders and return (the buy wishlist persists).
        if let Some(human) = game.get_nation_mut(human_id) {
            human.diplomacy.player_sell_orders.clear();
        }
        return;
    }

    // 3. Build relationship scores and subsidies maps for preference-based resolution
    let mut relationship_scores: std::collections::HashMap<(NationId, NationId), i32> =
        std::collections::HashMap::new();
    let mut subsidies_map: std::collections::HashMap<(NationId, NationId), Money> =
        std::collections::HashMap::new();

    // Subsidies are a Great-Power-only lever.
    for gp_id in &gp_ids {
        if let Some(nation) = game.get_nation(*gp_id) {
            for (target_id, amount) in &nation.diplomacy.trade_subsidies {
                subsidies_map.insert((*gp_id, *target_id), *amount);
            }
        }
    }
    // Relationship scores must cover EVERY bidder — Great Powers and minor
    // nations alike — so contested offers resolve by diplomacy for all buyers,
    // not just GPs (otherwise minor bids fall back to score 0).
    for bid in &all_bids {
        for offer in &offers {
            if bid.buyer == offer.seller {
                continue;
            }
            let key = (bid.buyer, offer.seller);
            if relationship_scores.contains_key(&key) {
                continue;
            }
            if let Some(rel) = game.world.diplomacy.get_relation(bid.buyer, offer.seller) {
                relationship_scores.insert(key, rel.score);
            }
        }
    }

    // 4. Resolve trades with preference system on the post-pick pool; the
    //    player's session-accepted transactions come first.
    let mut transactions = player_transactions;
    transactions.extend(trade::match_trade_offers(
        &mut pool,
        &all_bids,
        &relationship_scores,
        &subsidies_map,
        |_, _| true,
    ));
    let ordinary_trade_count = transactions.len();
    // Resolve former minor demand against the stock left by ordinary buyers.
    let markets = &report.incorporated_minor_markets;
    let eligible = |buyer, seller| {
        markets
            .get(&buyer)
            .is_some_and(|&owner| can_supply_minor_market(game, owner, seller))
    };
    let subject_bids = generate_manufactured_bids(
        game,
        &pool,
        minor_bid_seed,
        markets.keys().copied(),
        eligible,
    );
    transactions.extend(trade::match_trade_offers(
        &mut pool,
        &subject_bids,
        &relationship_scores,
        &subsidies_map,
        eligible,
    ));
    all_bids.extend(subject_bids);

    // 5. Apply transactions. Treasury delta + stockpile changes are uniform
    //    across resources, materials, and goods; cash-flow reporting is handled
    //    downstream by `finalize_cash_flow` reading `report.trade_transactions`
    //    (TradeExportRevenue for the seller, TradePurchase for the buyer).
    for txn in &transactions {
        // Purchases for a former minor are consumed instead of entering a usable stockpile.
        if let Some(buyer) = game.get_nation_mut(txn.buyer) {
            buyer.economy.treasury -= txn.total_cost;
            if !report.incorporated_minor_markets.contains_key(&txn.buyer) {
                buyer.add_commodity(txn.commodity, txn.quantity);
            }
        }
        // Seller earns money and loses stock. For resource trades the only GP
        // sellers are the human (via player_sell_orders); for material/goods
        // trades any GP can be the seller — so deduct from every GP seller.
        if let Some(seller) = game.get_nation_mut(txn.seller) {
            seller.economy.treasury += txn.total_cost;
            let deduct = match txn.commodity {
                trade::Commodity::Resource(_) => txn.seller == human_id,
                trade::Commodity::Material(_) | trade::Commodity::Goods(_) => {
                    seller.is_great_power()
                }
            };
            if deduct {
                seller.remove_commodity(txn.commodity, txn.quantity);
            }
            if matches!(
                txn.commodity,
                trade::Commodity::Material(_) | trade::Commodity::Goods(_)
            ) && seller.is_great_power()
            {
                seller.archives.goods_sales_revenue_dollars += txn.total_cost.as_dollars();
            }
        }
    }

    // 5c. Record trade history for each nation involved.
    for txn in &transactions {
        let label = txn.commodity.to_string();
        // Record for buyer (partner is seller)
        if let Some(buyer) = game.get_nation_mut(txn.buyer) {
            buyer.archives.trade_history.push(trade::TradeHistoryEntry {
                turn: current_turn,
                partner: txn.seller,
                resource: match txn.commodity {
                    trade::Commodity::Resource(r) => r,
                    _ => ResourceType::Timber, // sentinel; commodity_label is authoritative
                },
                commodity_label: label.clone(),
                quantity: txn.quantity,
                total_cost: txn.total_cost,
                bought: true,
            });
        }
        // Record for seller (partner is buyer)
        if let Some(seller) = game.get_nation_mut(txn.seller) {
            seller
                .archives
                .trade_history
                .push(trade::TradeHistoryEntry {
                    turn: current_turn,
                    partner: txn.buyer,
                    resource: match txn.commodity {
                        trade::Commodity::Resource(r) => r,
                        _ => ResourceType::Timber,
                    },
                    commodity_label: label.clone(),
                    quantity: txn.quantity,
                    total_cost: txn.total_cost,
                    bought: false,
                });
        }
    }

    // 6. Diplomatic impact: +1 score per distinct commodity type traded per partner pair
    let mut trade_pairs: std::collections::BTreeMap<
        (NationId, NationId),
        std::collections::BTreeSet<trade::Commodity>,
    > = std::collections::BTreeMap::new();
    for txn in &transactions[..ordinary_trade_count] {
        trade_pairs
            .entry((txn.buyer, txn.seller))
            .or_default()
            .insert(txn.commodity);
    }
    // Cap + interval sourced from scripts/config/game.lua — unscaled improvement
    // let minors voluntarily join an empire in only ~5 years of passive trade.
    let trade_cap = game.game_data.game_config.trade_relation_improvement_cap;
    let trade_per_resource = game
        .game_data
        .game_config
        .trade_relation_improvement_per_resource;
    let trade_interval = game.game_data.game_config.trade_relation_turn_interval;
    let apply_trade_improvement = trade_interval > 0 && game.turn.0.is_multiple_of(trade_interval);
    if apply_trade_improvement {
        for ((buyer, seller), resources) in &trade_pairs {
            // Only improve relations if a trade consulate exists between the nations.
            if game.world.diplomacy.has_consulate(*buyer, *seller) {
                let improvement = (resources.len() as i32 * trade_per_resource).min(trade_cap);
                let rel = game.world.diplomacy.ensure_relation(*buyer, *seller);
                rel.improve_score(improvement);
                report.trade_diplomacy.push((*buyer, *seller, improvement));
            }
        }
    }

    // 7. Record trade balance per nation
    let mut spent: std::collections::HashMap<NationId, Money> = std::collections::HashMap::new();
    let mut earned: std::collections::HashMap<NationId, Money> = std::collections::HashMap::new();
    for txn in &transactions {
        *spent.entry(txn.buyer).or_insert(Money::ZERO) += txn.total_cost;
        *earned.entry(txn.seller).or_insert(Money::ZERO) += txn.total_cost;
    }
    let all_ids: std::collections::HashSet<NationId> =
        spent.keys().chain(earned.keys()).copied().collect();
    for nid in all_ids {
        report.trade_balance.push((
            nid,
            *spent.get(&nid).unwrap_or(&Money::ZERO),
            *earned.get(&nid).unwrap_or(&Money::ZERO),
        ));
    }

    // 8. Record in report
    report.trade_transactions = transactions;
    let transactions = &report.trade_transactions;

    // 8a. Archive per-turn market activity for the "Historical Market" UI:
    //     every offer (seller × resource) plus the per-buyer fills it received.
    //     Bounded to the last MARKET_ARCHIVE_DEPTH turns to keep saves small.
    {
        use crate::game_state::{
            MARKET_ARCHIVE_DEPTH, MarketFillRecord, MarketOfferRecord, MarketTurnRecord,
        };
        // Aggregate offers by (seller, commodity). Multiple offers from the
        // same seller for the same commodity collapse into one row so the UI
        // shows one line per supplier.
        type OfferKey = (NationId, trade::Commodity);
        let mut offer_rows: std::collections::BTreeMap<OfferKey, MarketOfferRecord> =
            std::collections::BTreeMap::new();
        for offer in &offers {
            let entry = offer_rows
                .entry((offer.seller, offer.commodity))
                .or_insert_with(|| MarketOfferRecord {
                    seller: offer.seller,
                    commodity: offer.commodity,
                    commodity_label: offer.commodity.to_string(),
                    offered: 0,
                    price_per_unit: offer.price_per_unit,
                    fills: Vec::new(),
                });
            entry.offered = entry.offered.saturating_add(offer.quantity);
        }
        for txn in transactions {
            // Aggregate fills per buyer per offer-row.
            let entry = offer_rows
                .entry((txn.seller, txn.commodity))
                .or_insert_with(|| MarketOfferRecord {
                    seller: txn.seller,
                    commodity: txn.commodity,
                    commodity_label: txn.commodity.to_string(),
                    offered: 0,
                    price_per_unit: txn.price_per_unit,
                    fills: Vec::new(),
                });
            if let Some(fill) = entry.fills.iter_mut().find(|f| f.buyer == txn.buyer) {
                fill.quantity = fill.quantity.saturating_add(txn.quantity);
            } else {
                entry.fills.push(MarketFillRecord {
                    buyer: txn.buyer,
                    quantity: txn.quantity,
                    price_per_unit: txn.price_per_unit,
                });
            }
        }
        let all_rows: Vec<MarketOfferRecord> = offer_rows.into_values().collect();
        if !all_rows.is_empty() {
            let record = MarketTurnRecord { offers: all_rows };
            game.archive.market_archive.push((current_turn, record));
            // Bound to MARKET_ARCHIVE_DEPTH most recent turns.
            let len = game.archive.market_archive.len();
            if len > MARKET_ARCHIVE_DEPTH {
                game.archive
                    .market_archive
                    .drain(0..len - MARKET_ARCHIVE_DEPTH);
            }
        }
    }

    // 8b. Update persistent market state (#164): record per-commodity supply,
    //     demand, sold — now spanning resources, materials, and goods.
    {
        use trade::Commodity;
        let mut supply_map: std::collections::BTreeMap<Commodity, u32> =
            std::collections::BTreeMap::new();
        let mut demand_map: std::collections::BTreeMap<Commodity, u32> =
            std::collections::BTreeMap::new();
        let mut sold_map: std::collections::BTreeMap<Commodity, u32> =
            std::collections::BTreeMap::new();
        let mut price_sum_map: std::collections::BTreeMap<Commodity, (i64, u32)> =
            std::collections::BTreeMap::new(); // (total_price * qty, total_qty)

        for offer in &offers {
            *supply_map.entry(offer.commodity).or_insert(0) += offer.quantity;
        }
        for bid in &all_bids {
            *demand_map.entry(bid.commodity).or_insert(0) += bid.quantity;
        }
        // The player's session-accepted trades are demand too — without them
        // sold could exceed demand in the market ticks.
        for pick in &prepared.accepted {
            let commodity = trade::Commodity::Resource(pick.resource);
            if offers
                .iter()
                .any(|offer| offer.seller == pick.seller && offer.commodity == commodity)
            {
                *demand_map.entry(commodity).or_insert(0) += pick.quantity;
            }
        }
        for txn in transactions {
            *sold_map.entry(txn.commodity).or_insert(0) += txn.quantity;
            let (ps, pq) = price_sum_map.entry(txn.commodity).or_insert((0, 0));
            *ps += txn.price_per_unit.as_dollars() * txn.quantity as i64;
            *pq += txn.quantity;
        }

        // Union all commodities that appeared in offers or bids this turn
        let mut all_commodities: std::collections::BTreeSet<Commodity> =
            std::collections::BTreeSet::new();
        all_commodities.extend(supply_map.keys().copied());
        all_commodities.extend(demand_map.keys().copied());

        for commodity in &all_commodities {
            let supply = supply_map.get(commodity).copied().unwrap_or(0);
            let demand = demand_map.get(commodity).copied().unwrap_or(0);
            let sold = sold_map.get(commodity).copied().unwrap_or(0);
            let price = if let Some(&(ps, pq)) = price_sum_map.get(commodity)
                && pq > 0
            {
                Money::dollars(ps / pq as i64)
            } else {
                game.world.market_state.current_price(*commodity)
            };
            game.world.market_state.record_tick(
                *commodity,
                current_turn,
                price,
                supply,
                demand,
                sold,
            );
        }

        // 8c. Apply per-turn price drift for EVERY commodity, not just those
        //     that traded — idle ones mean-revert toward tier base.
        let all_commodities_for_drift: Vec<Commodity> = game
            .world
            .market_state
            .commodities_with_price()
            .map(|(c, _)| c)
            .collect();
        let config = &game.game_data.game_config;
        for commodity in all_commodities_for_drift {
            game.world
                .market_state
                .apply_drift(commodity, current_turn, config);
        }
    }

    // 9. Clear player sell orders for next turn (the buy wishlist persists
    //    until the player unticks it — card #494).
    if let Some(human) = game.get_nation_mut(human_id) {
        human.diplomacy.player_sell_orders.clear();
    }
}

/// Compute a Great Power's material buy bids for the trade phase.
///
/// For each importable material (in the fixed deterministic order given by
/// `materials`), bid `reserve − stock` units — trade resolves after the
/// production phase, so `stock` already reflects this turn's mill + town
/// output. Bids are capped by the shared remaining cargo capacity and the
/// available cash budget; once either is exhausted no further bids are made.
///
/// `materials` holds `(material, reserve, stock)` triples. Pure (no
/// `GameState` access) so the gap/budget arithmetic is unit-testable.
fn material_buy_bids(
    buyer: NationId,
    materials: &[(MaterialType, u32, u32)],
    mut remaining_cargo: u32,
    mut cash_available: i64,
    market: &crate::economy::market::MarketState,
) -> Vec<trade::TradeBid> {
    let mut bids = Vec::new();
    for &(m, reserve, stock) in materials {
        if remaining_cargo == 0 || cash_available <= 0 {
            break;
        }
        let gap = reserve.saturating_sub(stock);
        if gap == 0 {
            continue;
        }
        let buy_price = market.current_price(trade::Commodity::Material(m));
        let unit_price = buy_price.as_dollars().max(1);
        let affordable = (cash_available / unit_price).clamp(0, u32::MAX as i64) as u32;
        let qty = gap.min(remaining_cargo).min(affordable);
        if qty == 0 {
            continue;
        }
        bids.push(trade::TradeBid {
            buyer,
            commodity: trade::Commodity::Material(m),
            quantity: qty,
            max_price_per_unit: buy_price,
        });
        remaining_cargo -= qty;
        cash_available -= unit_price * qty as i64;
    }
    bids
}

/// Build buy bids for Minor Nations against the manufactured-commodity offers
/// (materials + goods) currently on the market.
///
/// This is a self-contained replacement for the legacy "skip-roll" resolution
/// loop: instead of resolving each offer directly to a minor, every eligible
/// minor places a `TradeBid` for the full offered quantity of each manufactured
/// commodity, and the unified `resolve_trades_with_preference` matcher decides
/// the winner by buyer↔seller relationship. The legacy per-(minor, commodity)
/// skip roll is preserved: a "skip" means the minor places no bid for that
/// commodity this turn. Keeping it self-contained makes the old behavior easy
/// to restore.
///
/// `buyer` is the minor's `NationId`, which preserves minor-vs-GP identity for
/// downstream code (recoverable via `Nation::is_great_power`).
fn generate_minor_manufactured_bids(
    game: &GameState,
    offers: &[trade::TradeOffer],
    seed: u64,
) -> Vec<trade::TradeBid> {
    let human_id = game.human_player_nation;
    let human_allows_minors = game
        .get_nation(human_id)
        .is_some_and(|nation| nation.economy.auto_trade_with_minors);
    let minor_ids = game
        .world
        .nations
        .iter()
        .filter(|nation| is_independent_minor(nation))
        .map(|nation| nation.id);
    generate_manufactured_bids(game, offers, seed, minor_ids, |_, seller| {
        seller != human_id || human_allows_minors
    })
}

fn is_independent_minor(nation: &crate::nation::Nation) -> bool {
    !nation.is_great_power()
        && !nation.diplomacy.is_in_anarchy
        && nation.diplomacy.integrated_by.is_none()
}

fn incorporated_minor_markets(game: &GameState) -> std::collections::BTreeMap<NationId, NationId> {
    game.world
        .nations
        .iter()
        .filter(|nation| !nation.is_great_power() && !is_independent_minor(nation))
        .filter_map(|minor| {
            // Province ownership follows the old capital through partition and reconquest.
            let owner = game.get_province(minor.capital_province_id)?.owner;
            let power = game.get_nation(owner)?;
            (power.is_great_power() && !power.diplomacy.is_in_anarchy).then_some((minor.id, owner))
        })
        .collect()
}

fn can_supply_minor_market(game: &GameState, owner: NationId, seller: NationId) -> bool {
    let Some(power) = game.get_nation(seller) else {
        return false;
    };
    if !power.is_great_power()
        || power.diplomacy.is_in_anarchy
        || power.province_ids.is_empty()
        || (seller == game.human_player_nation && !power.economy.auto_trade_with_minors)
    {
        return false;
    }
    let diplomacy = &game.world.diplomacy;
    owner == seller
        || (diplomacy.has_treaty(owner, seller, TreatyType::Alliance)
            && !diplomacy.is_at_war(owner, seller))
}

fn generate_manufactured_bids(
    game: &GameState,
    offers: &[trade::TradeOffer],
    seed: u64,
    minor_ids: impl IntoIterator<Item = NationId>,
    eligible: impl Fn(NationId, NationId) -> bool,
) -> Vec<trade::TradeBid> {
    let skip_chance = game.game_data.game_config.minor_goods_skip_chance.min(100);

    // Only manufactured (material/goods) offers are bid on by minors.
    let manufactured: Vec<&trade::TradeOffer> = offers
        .iter()
        .filter(|o| {
            o.quantity > 0
                && matches!(
                    o.commodity,
                    trade::Commodity::Material(_) | trade::Commodity::Goods(_)
                )
        })
        .collect();

    let mut bids = Vec::new();
    let mut rng_state = seed.max(1);
    // Deterministic iteration: minors (already in nation order) × offers (in
    // the order they were pushed — GP id, then commodity).
    //
    // Per-turn budget: a minor buys at most ONE manufactured commodity per
    // turn. The per-(minor, commodity) skip roll first narrows the candidate
    // pool; the minor then picks one survivor uniformly at random. This
    // shapes demand the way real wholesale markets work — small economies
    // can only absorb so much per turn — and lets manufactured prices
    // breathe rather than monotonically climbing.
    for mid in minor_ids {
        let mut candidates: Vec<&trade::TradeOffer> = Vec::new();
        for offer in &manufactured {
            if !eligible(mid, offer.seller) {
                continue;
            }
            // xorshift64 step for the deterministic per-(minor, commodity) skip.
            rng_state ^= rng_state << 13;
            rng_state ^= rng_state >> 7;
            rng_state ^= rng_state << 17;
            let roll = (rng_state >> 32) as u32 % 100;
            if roll < skip_chance {
                continue; // minor skips this commodity this turn
            }
            candidates.push(*offer);
        }
        if candidates.is_empty() {
            continue;
        }
        // Pick one candidate uniformly using the same RNG stream so the
        // choice is deterministic and seed-driven.
        rng_state ^= rng_state << 13;
        rng_state ^= rng_state >> 7;
        rng_state ^= rng_state << 17;
        let idx = ((rng_state >> 32) as usize) % candidates.len();
        let chosen = candidates[idx];
        bids.push(trade::TradeBid {
            buyer: mid,
            commodity: chosen.commodity,
            quantity: chosen.quantity,
            max_price_per_unit: chosen.price_per_unit,
        });
    }
    bids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diplomacy::DiplomacyState;
    use crate::game_state::GameState;
    use crate::hex::HexCoord;
    use crate::map::tile::Tile;
    use crate::map::{HexMap, Province};
    use crate::nation::{Nation, NationColor};

    /// Minimal game: one Great Power (id 1, human seat) and one Minor (id 10).
    fn game_with_gp_and_minor(skip_chance: u32) -> GameState {
        let coord = HexCoord::new(0, 0);
        let mut hex_map = HexMap::new(10, 10);
        let tile = Tile::with_province(TerrainType::Grassland, ProvinceId(1));
        hex_map.set_tile(coord, tile);

        let province = Province::new(
            ProvinceId(1),
            "Homeland".to_string(),
            NationId(1),
            coord,
            vec![coord],
            4,
        );

        let gp = Nation::new(
            NationId(1),
            "Testlandia".to_string(),
            NationColor::Blue,
            NationType::GreatPower,
            ProvinceId(1),
        );
        let minor = Nation::new(
            NationId(10),
            "Smallville".to_string(),
            NationColor::Gray,
            NationType::MinorNation,
            ProvinceId(2),
        );

        let mut game_data = crate::data::test_game_data();
        game_data.game_config.minor_goods_skip_chance = skip_chance;

        crate::test_game_state! {
        turn: TurnNumber::new(1),
        difficulty: Difficulty::Normal,
        map_key: "test".to_string(),
        hex_map: hex_map,
        provinces: vec![province],
        nations: vec![gp, minor],
        human_player_nation: NationId(1),
        events: Vec::new(),
        game_data: game_data,
        diplomacy: DiplomacyState::new(),
        pending_attacks: Vec::new(),
        pending_moves: Vec::new(),
        pending_landings: Vec::new(),
        history: Vec::new(),
        high_scores: Vec::new(),
        newspaper_archive: Vec::new(),
        battle_archive: Vec::new(),
        political_archive: Vec::new(),
        ai_debug: false,
        observer_mode: false,
        last_cash_flow: std::collections::HashMap::new(),
        last_resource_flow: std::collections::HashMap::new(),
        pending_ai_cash_spending: Vec::new(),
        pending_ai_cash_income: Vec::new(),
        next_unit_id: 6_000_000,}
    }

    #[test]
    fn minor_bids_for_at_most_one_manufactured_offer_per_turn() {
        // Per-turn budget: a minor buys at most ONE manufactured commodity
        // per turn. With skip_chance=0 (never skips), the candidate pool
        // covers every offer, and the minor picks exactly one of them.
        let game = game_with_gp_and_minor(0);
        let offers = vec![
            trade::TradeOffer {
                seller: NationId(1),
                commodity: trade::Commodity::Material(MaterialType::Steel),
                quantity: 4,
                price_per_unit: Money::dollars(150),
            },
            trade::TradeOffer {
                seller: NationId(1),
                commodity: trade::Commodity::Goods(GoodsType::Arms),
                quantity: 2,
                price_per_unit: Money::dollars(150),
            },
        ];
        let bids = generate_minor_manufactured_bids(&game, &offers, 12345);
        assert_eq!(bids.len(), 1, "minor must bid for at most one commodity");
        let bid = &bids[0];
        assert_eq!(bid.buyer, NationId(10));
        // The chosen commodity is one of the two offered, at its full quantity.
        let matched_offer = offers
            .iter()
            .find(|o| o.commodity == bid.commodity)
            .expect("bid commodity must match one of the offers");
        assert_eq!(bid.quantity, matched_offer.quantity);
    }

    #[test]
    fn minor_picks_different_commodities_across_seeds() {
        // The one-per-turn pick is uniformly random across surviving
        // candidates, so different seeds should surface different choices.
        let game = game_with_gp_and_minor(0);
        let offers = vec![
            trade::TradeOffer {
                seller: NationId(1),
                commodity: trade::Commodity::Material(MaterialType::Steel),
                quantity: 4,
                price_per_unit: Money::dollars(150),
            },
            trade::TradeOffer {
                seller: NationId(1),
                commodity: trade::Commodity::Goods(GoodsType::Arms),
                quantity: 2,
                price_per_unit: Money::dollars(150),
            },
        ];
        let mut saw_steel = false;
        let mut saw_arms = false;
        for seed in 1..50u64 {
            let bids = generate_minor_manufactured_bids(&game, &offers, seed);
            if bids.len() != 1 {
                continue;
            }
            match bids[0].commodity {
                trade::Commodity::Material(MaterialType::Steel) => saw_steel = true,
                trade::Commodity::Goods(GoodsType::Arms) => saw_arms = true,
                _ => {}
            }
        }
        assert!(
            saw_steel && saw_arms,
            "both commodities should be picked across seeds"
        );
    }

    #[test]
    fn minor_bids_ignore_raw_resource_offers() {
        let game = game_with_gp_and_minor(0);
        // A raw-resource offer must never produce a minor manufactured bid.
        let offers = vec![trade::TradeOffer {
            seller: NationId(1),
            commodity: trade::Commodity::Resource(ResourceType::Coal),
            quantity: 5,
            price_per_unit: Money::dollars(75),
        }];
        let bids = generate_minor_manufactured_bids(&game, &offers, 99);
        assert!(bids.is_empty());
    }

    #[test]
    fn minor_bids_resolve_against_a_gp_manufactured_offer() {
        // End-to-end on the matcher: a minor bid generated by the helper
        // matches a GP's material offer in `resolve_trades`.
        let game = game_with_gp_and_minor(0);
        let offers = vec![trade::TradeOffer {
            seller: NationId(1),
            commodity: trade::Commodity::Material(MaterialType::Lumber),
            quantity: 3,
            price_per_unit: Money::dollars(150),
        }];
        let bids = generate_minor_manufactured_bids(&game, &offers, 7);
        let txns = trade::resolve_trades(&offers, &bids);
        assert_eq!(txns.len(), 1);
        assert_eq!(txns[0].buyer, NationId(10));
        assert_eq!(txns[0].seller, NationId(1));
        assert_eq!(
            txns[0].commodity,
            trade::Commodity::Material(MaterialType::Lumber)
        );
        assert_eq!(txns[0].quantity, 3);
    }

    #[test]
    fn minor_does_not_bid_on_human_offers_when_auto_trade_disabled() {
        let mut game = game_with_gp_and_minor(0);
        // NationId(1) is the human seat; disabling auto_trade_with_minors
        // must stop minors bidding on its manufactured offers.
        game.world.nations[0].economy.auto_trade_with_minors = false;
        let offers = vec![trade::TradeOffer {
            seller: NationId(1),
            commodity: trade::Commodity::Material(MaterialType::Steel),
            quantity: 4,
            price_per_unit: Money::dollars(150),
        }];
        let bids = generate_minor_manufactured_bids(&game, &offers, 55);
        assert!(bids.is_empty());
    }

    fn partitioned_minor() -> GameState {
        let mut game = game_with_gp_and_minor(0);
        for (id, name) in [(2, "Ally"), (3, "Rival")] {
            game.world.nations.push(Nation::new(
                NationId(id),
                name.to_string(),
                NationColor::Blue,
                NationType::GreatPower,
                ProvinceId(id + 1),
            ));
        }

        let capital = Province::new(
            ProvinceId(2),
            "Minor capital".to_string(),
            NationId(1),
            HexCoord::new(2, 0),
            vec![],
            1,
        );
        game.world.provinces.push(capital);
        game.get_nation_mut(NationId(1))
            .unwrap()
            .add_province(ProvinceId(2));
        let mut conquered_province = Province::new(
            ProvinceId(4),
            "Partitioned province".to_string(),
            NationId(3),
            HexCoord::new(4, 0),
            vec![],
            1,
        );
        conquered_province.conquest_origin = Some(NationId(10));
        game.world.provinces.push(conquered_province);
        let minor = game.get_nation_mut(NationId(10)).unwrap();
        minor.diplomacy.is_in_anarchy = true;
        minor.province_ids.clear();
        game.world
            .diplomacy
            .ensure_relation(NationId(1), NationId(2))
            .add_treaty(TreatyType::Alliance);
        game
    }

    fn settle_lumber_offers(game: &mut GameState) -> TurnReport {
        let commodity = trade::Commodity::Material(MaterialType::Lumber);
        let offers = [(1, 15), (2, 12), (3, 10)]
            .into_iter()
            .map(|(seller, price)| {
                let seller = NationId(seller);
                game.get_nation_mut(seller)
                    .unwrap()
                    .add_commodity(commodity, 1);
                trade::TradeOffer {
                    seller,
                    commodity,
                    quantity: 1,
                    price_per_unit: Money::dollars(price),
                }
            })
            .collect();
        game.transient.trade_session = Some(PreparedTradeSession {
            offers,
            accepted: vec![],
            interactive: true,
        });
        let mut report = TurnReport::empty();
        resolve_trade_session(game, &mut report, &std::collections::HashMap::new());
        report
    }

    #[test]
    fn partitioned_minor_buys_from_eligible_ally_even_with_negative_treasury() {
        let mut game = partitioned_minor();
        let minor = NationId(10);
        let ally = NationId(2);
        let opening_balance = Money::dollars(-500);
        let buyer = game.get_nation_mut(minor).unwrap();
        buyer.economy.treasury = opening_balance;
        game.get_nation_mut(NationId(1))
            .unwrap()
            .economy
            .auto_trade_with_minors = false;

        let report = settle_lumber_offers(&mut game);
        assert_eq!(report.incorporated_minor_markets[&minor], NationId(1));
        let [purchase] = report.trade_transactions.as_slice() else {
            panic!("expected exactly one manufactured purchase");
        };
        assert_eq!((purchase.buyer, purchase.seller), (minor, ally));
        let buyer = game.get_nation(minor).unwrap();
        let seller = game.get_nation(ally).unwrap();
        assert_eq!(
            buyer.economy.treasury,
            opening_balance - purchase.total_cost
        );
        assert_eq!(seller.economy.treasury, purchase.total_cost);
        assert_eq!(buyer.commodity_amount(purchase.commodity), 0);
        assert_eq!(seller.commodity_amount(purchase.commodity), 0);
        assert_eq!(
            game.get_nation(NationId(3))
                .unwrap()
                .commodity_amount(purchase.commodity),
            1
        );
    }

    #[test]
    fn former_minor_cannot_buy_from_a_wartime_ally() {
        let mut game = partitioned_minor();
        let owner = NationId(1);
        let ally = NationId(2);
        game.world.diplomacy.declare_war(owner, ally);
        game.world.diplomacy.declare_war(owner, NationId(10));
        let report = settle_lumber_offers(&mut game);
        assert_eq!(report.trade_transactions.len(), 1);
        assert_eq!(report.trade_transactions[0].seller, owner);
    }

    #[test]
    fn capital_transfer_replaces_supplier_set_and_liberation_restores_independent_buyer() {
        let mut game = partitioned_minor();
        let minor = NationId(10);
        let capital = ProvinceId(2);
        game.get_nation_mut(minor).unwrap().diplomacy.integrated_by = Some(NationId(1));
        game.get_province_mut(capital).unwrap().owner = NationId(3);
        let report = settle_lumber_offers(&mut game);
        assert_eq!(report.incorporated_minor_markets[&minor], NationId(3));
        assert_eq!(report.trade_transactions.len(), 1);
        assert_eq!(report.trade_transactions[0].seller, NationId(3));

        let restored_capital = ProvinceId(5);
        let nation = game.get_nation_mut(minor).unwrap();
        nation.diplomacy.integrated_by = None;
        nation.diplomacy.is_in_anarchy = false;
        nation.capital_province_id = restored_capital;
        nation.province_ids.push(restored_capital);
        let report = settle_lumber_offers(&mut game);
        assert!(!report.incorporated_minor_markets.contains_key(&minor));
        assert_eq!(report.trade_transactions.len(), 1);
        assert_eq!(report.trade_transactions[0].buyer, minor);
        assert_eq!(
            game.get_nation(minor)
                .unwrap()
                .commodity_amount(report.trade_transactions[0].commodity),
            1
        );
    }

    #[test]
    fn trade_settlement_skips_a_frozen_raw_offer_from_an_absorbed_minor() {
        let mut game = partitioned_minor();
        let pick = trade::AcceptedTrade {
            seller: NationId(10),
            resource: ResourceType::Timber,
            quantity: 4,
            price_per_unit: Money::dollars(100),
        };
        game.transient.trade_session = Some(PreparedTradeSession {
            offers: vec![trade::TradeOffer {
                seller: pick.seller,
                commodity: trade::Commodity::Resource(pick.resource),
                quantity: pick.quantity,
                price_per_unit: pick.price_per_unit,
            }],
            accepted: vec![pick],
            interactive: true,
        });
        let mut report = TurnReport::empty();
        resolve_trade_session(&mut game, &mut report, &std::collections::HashMap::new());
        assert!(report.trade_transactions.is_empty());
        assert_eq!(
            game.get_nation(NationId(10)).unwrap().economy.treasury,
            Money::ZERO
        );
    }

    // ── material_buy_bids ───────────────────────────────────────────

    /// Default-config MarketState — every Material price equals
    /// `market_material_base_price` ($150), matching the legacy `&test_market()`
    /// constant these tests were written against.
    fn test_market() -> crate::economy::market::MarketState {
        crate::economy::market::MarketState::with_config(&crate::data::GameConfig::default())
    }

    #[test]
    fn material_buy_bids_no_bid_when_stock_meets_reserve() {
        // stock >= reserve for every material → gap is 0 → no bids.
        let materials = vec![
            (MaterialType::Lumber, 20, 20),
            (MaterialType::Steel, 20, 25),
            (MaterialType::Fabric, 10, 10),
        ];
        let bids = material_buy_bids(NationId(1), &materials, 999, 1_000_000, &test_market());
        assert!(bids.is_empty());
    }

    #[test]
    fn material_buy_bids_bids_exact_gap_when_unconstrained() {
        let materials = vec![
            (MaterialType::Steel, 20, 5),  // gap 15
            (MaterialType::Paper, 8, 8),   // gap 0 — skipped
            (MaterialType::Fabric, 12, 9), // gap 3
        ];
        let bids = material_buy_bids(NationId(1), &materials, 999, 1_000_000, &test_market());
        assert_eq!(bids.len(), 2);
        assert_eq!(
            bids[0].commodity,
            trade::Commodity::Material(MaterialType::Steel)
        );
        assert_eq!(bids[0].quantity, 15);
        assert_eq!(bids[0].buyer, NationId(1));
        assert_eq!(
            bids[1].commodity,
            trade::Commodity::Material(MaterialType::Fabric)
        );
        assert_eq!(bids[1].quantity, 3);
    }

    #[test]
    fn material_buy_bids_capped_by_remaining_cargo() {
        // First material's gap (15) exceeds the 10 units of cargo left, so it
        // takes all of it and nothing remains for the second.
        let materials = vec![(MaterialType::Steel, 20, 5), (MaterialType::Fabric, 12, 0)];
        let bids = material_buy_bids(NationId(1), &materials, 10, 1_000_000, &test_market());
        assert_eq!(bids.len(), 1);
        assert_eq!(bids[0].quantity, 10);
    }

    #[test]
    fn material_buy_bids_capped_by_available_cash() {
        // Budget only affords 2 units at the material tier base ($300).
        let materials = vec![(MaterialType::Steel, 20, 5)];
        let bids = material_buy_bids(NationId(1), &materials, 999, 600, &test_market());
        assert_eq!(bids.len(), 1);
        assert_eq!(bids[0].quantity, 2);
    }

    #[test]
    fn material_buy_bids_no_bid_when_budget_nonpositive() {
        let materials = vec![(MaterialType::Steel, 20, 0)];
        let bids = material_buy_bids(NationId(1), &materials, 999, 0, &test_market());
        assert!(bids.is_empty());
    }

    #[test]
    fn minor_bids_resolve_deterministically_across_multiple_sellers() {
        // Two GP sellers offer the same commodity. The minor is now
        // capped at one bid per turn — it picks one of the two offers
        // and the matcher fills that bid from one or both sellers.
        // Determinism: same seed must yield identical results.
        let game = game_with_gp_and_minor(0);
        let offers = vec![
            trade::TradeOffer {
                seller: NationId(11),
                commodity: trade::Commodity::Material(MaterialType::Steel),
                quantity: 4,
                price_per_unit: Money::dollars(150),
            },
            trade::TradeOffer {
                seller: NationId(12),
                commodity: trade::Commodity::Material(MaterialType::Steel),
                quantity: 3,
                price_per_unit: Money::dollars(150),
            },
        ];
        let bids = generate_minor_manufactured_bids(&game, &offers, 42);
        // One-per-turn budget: a single bid from the lone minor.
        assert_eq!(bids.len(), 1);
        assert_eq!(bids[0].buyer, NationId(10));
        assert_eq!(
            bids[0].commodity,
            trade::Commodity::Material(MaterialType::Steel)
        );

        // Same seed → identical bid (determinism).
        let bids_again = generate_minor_manufactured_bids(&game, &offers, 42);
        assert_eq!(bids.len(), bids_again.len());
        assert_eq!(bids[0].quantity, bids_again[0].quantity);

        // Resolution: the bid fills against one or both sellers up to its
        // own quantity, never over-allocating.
        let rel = std::collections::HashMap::new();
        let subs = std::collections::HashMap::new();
        let txns = trade::resolve_trades_with_preference(&offers, &bids, &rel, &subs);
        let total: u32 = txns.iter().map(|t| t.quantity).sum();
        assert_eq!(total, bids[0].quantity);
        assert!(txns.iter().all(|t| t.buyer == NationId(10)));
    }
}
