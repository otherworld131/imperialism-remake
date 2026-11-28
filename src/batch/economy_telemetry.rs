//! Read-only evidence from one atomic campaign turn.

use std::collections::{BTreeMap, BTreeSet};

use domain::economy::buildings::BuildingType;
use domain::economy::ledger::{ResourceIn, ResourceOut, Stockpile};
use domain::economy::market::MarketState;
use domain::economy::trade::{Commodity, TradeTransaction};
use domain::game_state::GameState;
use domain::nation::Nation;
use domain::turn::TurnReport;
use domain::types::{GoodsType, MaterialType, Money, NationId, ResourceType};
use serde_json::{Value, json};

macro_rules! commodities {
    ($($tier:ident($ty:ident::$item:ident) = $id:literal),+ $(,)?) => {
        const COMMODITIES: &[Commodity] = &[$(Commodity::$tier($ty::$item)),+];
        fn commodity_fields(c: Commodity) -> (u32, &'static str, &'static str) {
            match c {
                $(Commodity::$tier($ty::$item) => ($id, stringify!($tier), stringify!($item))),+
            }
        }
    };
}

// Trace IDs are explicit rather than tied to domain enum discriminants.
commodities! {
    Resource(ResourceType::Timber) = 1, Resource(ResourceType::Coal) = 2,
    Resource(ResourceType::Iron) = 3, Resource(ResourceType::Cotton) = 4,
    Resource(ResourceType::Wool) = 5, Resource(ResourceType::Grain) = 6,
    Resource(ResourceType::Fruit) = 7, Resource(ResourceType::Livestock) = 8,
    Resource(ResourceType::Horses) = 9, Resource(ResourceType::Oil) = 10,
    Resource(ResourceType::Gold) = 11, Resource(ResourceType::Gems) = 12,
    Resource(ResourceType::Fish) = 13,
    Material(MaterialType::Lumber) = 101, Material(MaterialType::Steel) = 102,
    Material(MaterialType::Fabric) = 103, Material(MaterialType::Paper) = 104,
    Material(MaterialType::CannedFood) = 105,
    Goods(GoodsType::Furniture) = 201, Goods(GoodsType::Clothing) = 202,
    Goods(GoodsType::Hardware) = 203, Goods(GoodsType::Arms) = 204,
}

fn building_id(kind: BuildingType) -> u32 {
    use BuildingType::*;
    match kind {
        Armory => 1,
        Capitol => 2,
        FoodProcessing => 3,
        Railyard => 4,
        Shipyard => 5,
        TradeSchool => 6,
        University => 7,
        Warehouse => 8,
        LumberMill => 9,
        SteelMill => 10,
        TextileMill => 11,
        FurnitureFactory => 12,
        HardwareFactory => 13,
        ClothingFactory => 14,
        PaperFactory => 15,
        OilRefinery => 16,
        PowerPlant => 17,
        AdvancedTextileMill => 18,
        ChemicalPlant => 19,
    }
}

// Map only the distinct products emitted by the capital production phase.
const BUILDING_OUTPUTS: &[(BuildingType, Commodity)] = &[
    (
        BuildingType::LumberMill,
        Commodity::Material(MaterialType::Lumber),
    ),
    (
        BuildingType::SteelMill,
        Commodity::Material(MaterialType::Steel),
    ),
    (
        BuildingType::TextileMill,
        Commodity::Material(MaterialType::Fabric),
    ),
    (
        BuildingType::PaperFactory,
        Commodity::Material(MaterialType::Paper),
    ),
    (
        BuildingType::FoodProcessing,
        Commodity::Material(MaterialType::CannedFood),
    ),
    (
        BuildingType::FurnitureFactory,
        Commodity::Goods(GoodsType::Furniture),
    ),
    (
        BuildingType::ClothingFactory,
        Commodity::Goods(GoodsType::Clothing),
    ),
    (
        BuildingType::HardwareFactory,
        Commodity::Goods(GoodsType::Hardware),
    ),
    (BuildingType::Armory, Commodity::Goods(GoodsType::Arms)),
];

#[derive(Clone, Copy, Default)]
struct Capacity {
    active: i64,
    pending: i64,
}

fn capacities(nation: &Nation) -> BTreeMap<u32, (BuildingType, Capacity)> {
    let mut result = BTreeMap::new();
    for building in &nation.economy.buildings {
        let kind = building.building_type;
        let (_, cap) = result
            .entry(building_id(kind))
            .or_insert((kind, Capacity::default()));
        cap.active += i64::from(building.effective_capacity());
        cap.pending += i64::from(building.pending_capacity);
    }
    result
}

struct NationOpening {
    stock: BTreeMap<Commodity, u32>,
    capacities: BTreeMap<u32, (BuildingType, Capacity)>,
}

pub(crate) struct Opening {
    quotes: BTreeMap<Commodity, Money>,
    nations: BTreeMap<NationId, NationOpening>,
}

impl Opening {
    pub(crate) fn capture(game: &GameState) -> Self {
        Self {
            quotes: game.world.market_state.commodities_with_price().collect(),
            nations: game
                .world
                .nations
                .iter()
                .map(|nation| {
                    (
                        nation.id,
                        NationOpening {
                            stock: nation.economy.iter_all().collect(),
                            capacities: capacities(nation),
                        },
                    )
                })
                .collect(),
        }
    }

    pub(crate) fn finish(self, game: &GameState, report: &TurnReport) -> Value {
        let turn = report.turn;
        let market = &game.world.market_state;
        let closing_quotes: BTreeMap<_, _> = market.commodities_with_price().collect();
        let mut offers: BTreeMap<Commodity, Vec<_>> = BTreeMap::new();
        if let Some((_, record)) = game
            .archive
            .market_archive
            .last()
            .filter(|(t, _)| *t == turn)
        {
            for offer in record.offers.iter().filter(|row| row.offered > 0) {
                offers.entry(offer.commodity).or_default().push((
                    offer.seller.0,
                    offer.price_per_unit.cents(),
                    offer.offered,
                ));
            }
        }
        let mut fills: BTreeMap<Commodity, Vec<&TradeTransaction>> = BTreeMap::new();
        let mut trade: BTreeMap<NationId, BTreeMap<Commodity, TradeVolumes>> = BTreeMap::new();
        let closing: BTreeMap<_, _> = game.world.nations.iter().map(|n| (n.id, n)).collect();
        for fill in &report.trade_transactions {
            fills.entry(fill.commodity).or_default().push(fill);
            let quantity = i64::from(fill.quantity);
            trade
                .entry(fill.buyer)
                .or_default()
                .entry(fill.commodity)
                .or_default()
                .imports += quantity;
            let seller = trade
                .entry(fill.seller)
                .or_default()
                .entry(fill.commodity)
                .or_default();
            seller.exports += quantity;
            // Some offers represent direct supply, not warehouse debits. The
            // domain ledger includes all transactions as exports regardless.
            let debits_stock = match fill.commodity {
                Commodity::Resource(_) => fill.seller == game.human_player_nation,
                _ => closing
                    .get(&fill.seller)
                    .is_some_and(|n| n.is_great_power()),
            };
            if !debits_stock {
                seller.off_stockpile_exports += quantity;
            }
        }

        let market_rows: Vec<_> = COMMODITIES
            .iter()
            .map(|&c| {
                let (id, tier, label) = commodity_fields(c);
                let tick = latest_tick(market, c)
                    .filter(|tick| tick.turn == turn)
                    .map(|t| {
                        json!({
                            "supply": t.supply, "demand": t.demand, "sold": t.sold,
                            "unmet_demand": t.unmet_demand, "recorded_price_cents": t.price.cents(),
                        })
                    });
                let mut posted = offers.remove(&c).unwrap_or_default();
                posted.sort_unstable();
                let mut executions = fills.remove(&c).unwrap_or_default();
                executions
                    .sort_by_key(|f| (f.seller.0, f.buyer.0, f.price_per_unit.cents(), f.quantity));
                let volume: u64 = executions.iter().map(|f| u64::from(f.quantity)).sum();
                let value: i128 = executions
                    .iter()
                    .map(|f| i128::from(f.price_per_unit.cents()) * i128::from(f.quantity))
                    .sum();
                json!({
                    "commodity_id": id, "tier": tier, "commodity": label,
                    "opening_quote_cents": self.quotes.get(&c).map(|p| p.cents()),
                    "closing_quote_cents": closing_quotes.get(&c).map(|p| p.cents()),
                    "offers": posted.into_iter().map(|(seller, price, quantity)| json!({
                        "seller_id": seller, "ask_cents": price, "quantity": quantity,
                    })).collect::<Vec<_>>(),
                    "tick": tick,
                    "executions": executions.iter().map(|f| json!({
                        "buyer_id": f.buyer.0, "seller_id": f.seller.0,
                        "unit_price_cents": f.price_per_unit.cents(), "quantity": f.quantity,
                    })).collect::<Vec<_>>(),
                    "executed_volume": volume,
                    "vwap_cents": (volume != 0).then(|| value as f64 / volume as f64),
                })
            })
            .collect();

        let mut industrial_output = industrial_output(report);
        let nations: BTreeSet<_> = self
            .nations
            .keys()
            .chain(closing.keys())
            .chain(trade.keys())
            .chain(report.resource_flow.keys())
            .chain(industrial_output.keys())
            .copied()
            .collect();
        let nation_rows: Vec<_> = nations.into_iter().map(|id| {
            let opening = self.nations.get(&id);
            let closing = closing.get(&id).copied();
            let flow = report.resource_flow.get(&id);
            let output = industrial_output.remove(&id).unwrap_or_default();
            let stockpiles = stockpile_rows(opening, closing, flow, trade.remove(&id).unwrap_or_default(), &output);
            json!({
                "nation_id": id.0, "present_opening": opening.is_some(), "present_closing": closing.is_some(),
                "stockpiles": stockpiles, "resource_ledger_available": flow.is_some(),
                "industry": industry_rows(opening, closing, &output),
            })
        }).collect();
        json!({
            "market": market_rows,
            "nations": nation_rows,
            "incorporated_minor_markets": report.incorporated_minor_markets.iter()
                .map(|(minor, owner)| (minor.0, owner.0))
                .collect::<Vec<_>>(),
        })
    }
}

fn latest_tick(market: &MarketState, c: Commodity) -> Option<&domain::economy::market::MarketTick> {
    match c {
        Commodity::Resource(r) => market.resource_history.get(&r),
        Commodity::Material(m) => market.material_history.get(&m),
        Commodity::Goods(g) => market.goods_history.get(&g),
    }?
    .back()
}

fn commodity(stockpile: Stockpile) -> Commodity {
    match stockpile {
        Stockpile::Resource(r) => Commodity::Resource(r),
        Stockpile::Material(m) => Commodity::Material(m),
        Stockpile::Goods(g) => Commodity::Goods(g),
    }
}

#[derive(Default)]
struct TradeVolumes {
    imports: i64,
    exports: i64,
    off_stockpile_exports: i64,
}

#[derive(Default)]
struct StockpileFlow {
    production: BTreeMap<&'static str, i64>,
    uses: BTreeMap<&'static str, i64>,
    stockpile_trade_in: i64,
    stockpile_trade_out: i64,
    transport_overflow: i64,
    disconnected_loss: i64,
}

fn stockpile_rows(
    opening: Option<&NationOpening>,
    closing: Option<&Nation>,
    ledger: Option<&domain::economy::ledger::ResourceFlow>,
    trade: BTreeMap<Commodity, TradeVolumes>,
    output: &BTreeMap<Commodity, i64>,
) -> Vec<Value> {
    let mut observed: BTreeMap<Commodity, StockpileFlow> = BTreeMap::new();
    if let Some(ledger) = ledger {
        for entry in &ledger.inflow {
            let flow = observed.entry(commodity(entry.stockpile)).or_default();
            let amount = i64::from(entry.amount);
            match entry.source {
                ResourceIn::TradeImport => flow.stockpile_trade_in += amount,
                source => *flow.production.entry(source.label()).or_default() += amount,
            }
        }
        for entry in &ledger.outflow {
            let flow = observed.entry(commodity(entry.stockpile)).or_default();
            let amount = i64::from(entry.amount);
            match entry.sink {
                ResourceOut::TradeExport => flow.stockpile_trade_out += amount,
                ResourceOut::TransportOverflow => flow.transport_overflow += amount,
                ResourceOut::DisconnectedLoss => flow.disconnected_loss += amount,
                sink => *flow.uses.entry(sink.label()).or_default() += amount,
            }
        }
        // These two capital output paths report production but do not write
        // stockpile flow entries. Other capital paths already appear in the ledger.
        for c in [
            Commodity::Material(MaterialType::Paper),
            Commodity::Goods(GoodsType::Arms),
        ] {
            if let Some(&amount) = output.get(&c) {
                *observed
                    .entry(c)
                    .or_default()
                    .production
                    .entry("Capital production")
                    .or_default() += amount;
            }
        }
    }

    let mut keys: BTreeSet<_> = observed.keys().chain(trade.keys()).copied().collect();
    if let Some(o) = opening {
        keys.extend(o.stock.keys().copied());
    }
    if let Some(n) = closing {
        keys.extend(n.economy.iter_all().map(|(c, _)| c));
    }
    keys.into_iter().map(|c| {
        let (id, _, _) = commodity_fields(c);
        let before = opening.map(|n| n.stock.get(&c).copied().unwrap_or(0));
        let after = closing.map(|n| n.commodity_amount(c));
        let t = trade.get(&c);
        let off_stockpile_exports = t.map_or(0, |t| t.off_stockpile_exports);
        let flow = ledger.map(|_| {
            let mut flow = observed.remove(&c).unwrap_or_default();
            flow.stockpile_trade_out -= off_stockpile_exports;
            flow
        });
        let accounting_gap = before.zip(after).zip(flow.as_ref()).map(|((before, after), flow)| {
            // Disconnected yield was never credited to inventory; only
            // transport overflow was removed after collection.
            let accounted = flow.production.values().sum::<i64>() + flow.stockpile_trade_in
                - flow.uses.values().sum::<i64>() - flow.stockpile_trade_out - flow.transport_overflow;
            i64::from(after) - i64::from(before) - accounted
        });
        json!({
            "commodity_id": id, "opening": before, "closing": after,
            "imports": t.map_or(0, |t| t.imports), "exports": t.map_or(0, |t| t.exports),
            "off_stockpile_exports": off_stockpile_exports,
            "observed_flow": flow.map(|f| json!({
                "production": f.production, "uses": f.uses,
                "stockpile_trade_in": f.stockpile_trade_in, "stockpile_trade_out": f.stockpile_trade_out,
                "transport_overflow": f.transport_overflow, "disconnected_loss": f.disconnected_loss,
            })),
            "accounting_gap": accounting_gap,
        })
    }).collect()
}

fn industrial_output(report: &TurnReport) -> BTreeMap<NationId, BTreeMap<Commodity, i64>> {
    let mut output: BTreeMap<NationId, BTreeMap<Commodity, i64>> = BTreeMap::new();
    for (nation, item, amount) in &report.production_output {
        if let Some(&(_, c)) = BUILDING_OUTPUTS
            .iter()
            .find(|&&(_, c)| commodity_fields(c).2 == item)
        {
            *output.entry(*nation).or_default().entry(c).or_default() += i64::from(*amount);
        }
    }
    output
}

fn industry_rows(
    opening: Option<&NationOpening>,
    closing: Option<&Nation>,
    output: &BTreeMap<Commodity, i64>,
) -> Vec<Value> {
    let closing_caps = closing.map(capacities).unwrap_or_default();
    let mut kinds: BTreeMap<_, _> = closing_caps
        .iter()
        .map(|(&id, &(kind, _))| (id, kind))
        .collect();
    if let Some(n) = opening {
        kinds.extend(n.capacities.iter().map(|(&id, &(kind, _))| (id, kind)));
    }
    for &(kind, c) in BUILDING_OUTPUTS {
        if output.contains_key(&c) {
            kinds.insert(building_id(kind), kind);
        }
    }
    kinds.into_iter().map(|(id, kind)| {
        let before = opening.map(|n| n.capacities.get(&id).map(|v| v.1).unwrap_or_default());
        let after = closing.map(|_| closing_caps.get(&id).map(|v| v.1).unwrap_or_default());
        let output_commodity = BUILDING_OUTPUTS.iter().find(|&&(k, _)| k == kind).map(|&(_, c)| c);
        json!({
            "building_type_id": id, "building_type": format!("{kind:?}"),
            "opening_active": before.map(|cap| cap.active), "opening_pending": before.map(|cap| cap.pending),
            "closing_active": after.map(|cap| cap.active), "closing_pending": after.map(|cap| cap.pending),
            "active_delta": before.zip(after).map(|(a, b)| b.active - a.active),
            "pending_delta": before.zip(after).map(|(a, b)| b.pending - a.pending),
            "output_commodity_id": output_commodity.map(|c| commodity_fields(c).0),
            "actual_output": output_commodity.map(|c| output.get(&c).copied().unwrap_or(0)),
        })
    }).collect()
}
