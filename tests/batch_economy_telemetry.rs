#[path = "../src/batch/economy_telemetry.rs"]
mod economy_telemetry;

use domain::economy::buildings::{Building, BuildingType};
use domain::economy::ledger::{ResourceIn, ResourceOut, Stockpile};
use domain::economy::trade::{Commodity, TradeTransaction};
use domain::game_state::{MarketOfferRecord, MarketTurnRecord, new_game, new_observer_game};
use domain::turn::{TurnReport, process_turn};
use domain::types::{Difficulty, GoodsType, MaterialType, Money, ResourceType, TurnNumber};
use economy_telemetry::Opening;
use serde_json::Value;

fn row<'a>(rows: &'a Value, key: &str, value: impl Into<Value>) -> &'a Value {
    let value = value.into();
    rows.as_array()
        .unwrap()
        .iter()
        .find(|row| row[key] == value)
        .unwrap_or_else(|| panic!("missing {key}={value}"))
}

#[test]
fn unfilled_offer_is_not_an_idle_market_or_a_bid_without_offers() {
    let mut game = new_observer_game("telemetry-market", Difficulty::Normal);
    game.turn = TurnNumber::new(2);
    let coal = Commodity::Resource(ResourceType::Coal);
    let steel = Commodity::Material(MaterialType::Steel);
    let turn = game.turn;
    let seller = game.world.nations[0].id;
    let opening = Opening::capture(&game);
    let price = Money::from_cents(305);
    let market = &mut game.world.market_state;
    market.record_tick(coal, turn, price, 4, 0, 0);
    market.record_tick(steel, turn, price, 0, 2, 0);
    market.record_tick(
        Commodity::Resource(ResourceType::Iron),
        TurnNumber::new(1),
        price,
        7,
        1,
        1,
    );
    market
        .resource_prices
        .insert(ResourceType::Coal, Money::from_cents(283));
    game.archive.market_archive.push((
        turn,
        MarketTurnRecord {
            offers: vec![MarketOfferRecord {
                seller,
                commodity: coal,
                commodity_label: "Coal".into(),
                offered: 4,
                price_per_unit: price,
                fills: vec![],
            }],
        },
    ));
    let mut report = TurnReport::empty();
    report.turn = turn;
    game.turn = turn.next();
    let telemetry = opening.finish(&game, &report);
    let coal = row(&telemetry["market"], "commodity", "Coal");
    assert_eq!(coal["tick"]["supply"], 4);
    assert_eq!(coal["offers"][0]["quantity"], 4);
    assert_eq!(coal["offers"][0]["seller_id"], seller.0);
    assert_eq!(coal["closing_quote_cents"], 283);
    assert_ne!(coal["opening_quote_cents"], 283);
    assert_eq!(coal["executed_volume"], 0);
    assert!(coal["vwap_cents"].is_null());
    let steel = row(&telemetry["market"], "commodity", "Steel");
    assert_eq!(steel["tick"]["unmet_demand"], 2);
    assert_eq!(steel["offers"], serde_json::json!([]));
    let iron = row(&telemetry["market"], "commodity", "Iron");
    assert!(iron["tick"].is_null());
    assert!(iron["vwap_cents"].is_null());
}

#[test]
fn executed_goods_trades_use_quantity_weighted_prices_in_cents() {
    let game = new_observer_game("telemetry-fills", Difficulty::Normal);
    let buyer = game.human_player_nation;
    let seller = game
        .great_powers()
        .iter()
        .find(|nation| nation.id != buyer)
        .unwrap()
        .id;
    let mut report = TurnReport::empty();
    report.turn = game.turn;
    report.trade_transactions = [(3, 105), (1, 104)]
        .map(|(quantity, price)| TradeTransaction {
            buyer,
            seller,
            commodity: Commodity::Goods(GoodsType::Clothing),
            quantity,
            price_per_unit: Money::from_cents(price),
            total_cost: Money::from_cents(price * i64::from(quantity)),
        })
        .into();
    let telemetry = Opening::capture(&game).finish(&game, &report);
    let clothing = row(&telemetry["market"], "commodity", "Clothing");
    assert_eq!(clothing["executed_volume"], 4);
    assert_eq!(clothing["vwap_cents"], 104.75);
    assert_ne!(clothing["vwap_cents"], clothing["closing_quote_cents"]);
    assert_eq!(
        clothing["executions"],
        serde_json::json!([
            {"buyer_id": buyer.0, "seller_id": seller.0, "quantity": 1, "unit_price_cents": 104},
            {"buyer_id": buyer.0, "seller_id": seller.0, "quantity": 3, "unit_price_cents": 105},
        ])
    );
    let buyer = row(&telemetry["nations"], "nation_id", buyer.0);
    let stock = row(&buyer["stockpiles"], "commodity_id", 202);
    assert_eq!(stock["imports"], 4);
    assert!(stock["accounting_gap"].is_null());
}

#[test]
fn accounting_gap_does_not_turn_unobserved_stock_loss_into_consumption() {
    let mut game = new_observer_game("telemetry-ledger", Difficulty::Normal);
    let buyer = game.human_player_nation;
    let seller = game
        .world
        .nations
        .iter()
        .find(|nation| !nation.is_great_power())
        .unwrap()
        .id;
    let timber = ResourceType::Timber;
    game.get_nation_mut(buyer)
        .unwrap()
        .economy
        .warehouse
        .insert(timber, 10);
    game.get_nation_mut(seller)
        .unwrap()
        .economy
        .warehouse
        .insert(timber, 1);
    let opening = Opening::capture(&game);
    game.get_nation_mut(buyer)
        .unwrap()
        .economy
        .warehouse
        .insert(timber, 12);

    let mut report = TurnReport::empty();
    report.turn = game.turn;
    let stock = Stockpile::Resource(timber);
    let buyer_flow = report.resource_flow.entry(buyer).or_default();
    buyer_flow.add_inflow(stock, ResourceIn::HomeProduction, 8);
    buyer_flow.add_inflow(stock, ResourceIn::TradeImport, 2);
    buyer_flow.add_outflow(stock, ResourceOut::TransportOverflow, 3);
    buyer_flow.add_outflow(stock, ResourceOut::MillConsumed, 4);
    buyer_flow.add_outflow(stock, ResourceOut::DisconnectedLoss, 11);
    report
        .resource_flow
        .entry(seller)
        .or_default()
        .add_outflow(stock, ResourceOut::TradeExport, 2);
    report.trade_transactions.push(TradeTransaction {
        buyer,
        seller,
        commodity: Commodity::Resource(timber),
        quantity: 2,
        price_per_unit: Money::from_cents(100),
        total_cost: Money::from_cents(200),
    });

    let telemetry = opening.finish(&game, &report);
    let buyer = row(&telemetry["nations"], "nation_id", buyer.0);
    let timber = row(&buyer["stockpiles"], "commodity_id", 1);
    assert_eq!(
        timber,
        &serde_json::json!({
            "commodity_id": 1, "opening": 10, "closing": 12, "imports": 2, "exports": 0,
            "off_stockpile_exports": 0,
            "observed_flow": {"production": {"Home production": 8}, "uses": {"Mill consumed": 4},
                "stockpile_trade_in": 2, "stockpile_trade_out": 0, "transport_overflow": 3, "disconnected_loss": 11},
            "accounting_gap": -1,
        })
    );
    let seller = row(&telemetry["nations"], "nation_id", seller.0);
    let timber = row(&seller["stockpiles"], "commodity_id", 1);
    assert_eq!(timber["exports"], 2);
    assert_eq!(timber["off_stockpile_exports"], 2);
    assert_eq!(timber["observed_flow"]["stockpile_trade_out"], 0);
    assert_eq!(timber["accounting_gap"], 0);
}

#[test]
fn ending_capacity_can_rise_without_producing_any_output() {
    let mut game = new_game("telemetry-capacity", Difficulty::Normal, 0);
    let human = game.human_player_nation;
    let nation = game.get_nation_mut(human).unwrap();
    nation
        .economy
        .buildings
        .retain(|b| b.building_type != BuildingType::LumberMill);
    let mut mill = Building::new(BuildingType::LumberMill, 2);
    assert!(mill.start_expansion_with_delay(2, 1));
    nation.economy.buildings.push(mill);
    nation.economy.chain_targets.timber_mill = 0;

    let opening = Opening::capture(&game);
    let report = process_turn(&mut game);
    let telemetry = opening.finish(&game, &report);
    let nation = row(&telemetry["nations"], "nation_id", human.0);
    let mill = row(&nation["industry"], "building_type", "LumberMill");
    assert_eq!(mill["opening_active"], 2);
    assert_eq!(mill["opening_pending"], 2);
    assert_eq!(mill["closing_active"], 4);
    assert_eq!(mill["closing_pending"], 0);
    assert_eq!(mill["active_delta"], 2);
    assert_eq!(mill["pending_delta"], -2);
    assert_eq!(mill["actual_output"], 0);
}
