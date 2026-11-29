//! End-turn regressions for AI land assaults and the counterattack that can
//! immediately undo a capture.

use domain::ai::AiPersonality;
use domain::diplomacy::DiplomacyState;
use domain::game_state::{GameArchive, GameState, TransientState, new_game};
use domain::hex::HexCoord;
use domain::map::tile::Tile;
use domain::map::{HexMap, Province, UnitId};
use domain::military::units::{ArmyUnit, ArmyUnitType};
use domain::nation::{Nation, NationColor};
use domain::turn::{begin_turn, finish_turn, process_turn};
use domain::types::*;

const ATTACKER: NationId = NationId(2);
const DEFENDER: NationId = NationId(3);
const P25: ProvinceId = ProvinceId(25);
const P26: ProvinceId = ProvinceId(26);
const P27: ProvinceId = ProvinceId(27);
const P20: ProvinceId = ProvinceId(20);
const P21: ProvinceId = ProvinceId(21);
const P28: ProvinceId = ProvinceId(28);
const P29: ProvinceId = ProvinceId(29);

fn custom_game(
    human_player: NationId,
    map_key: &str,
    hex_map: HexMap,
    provinces: Vec<Province>,
    nations: Vec<Nation>,
) -> GameState {
    let mut game = new_game(map_key, Difficulty::Normal, 0);
    game.turn = TurnNumber::new(40);
    game.human_player_nation = human_player;
    game.world.map_key = map_key.to_owned();
    game.world.hex_map = hex_map;
    game.world.provinces = provinces;
    game.world.nations = nations;
    game.world.diplomacy = DiplomacyState::new();
    game.world.sea_zones.clear();
    game.archive = GameArchive::default();
    game.transient = TransientState::default();
    game
}

fn add_province(game: &mut GameState, owner: NationId, id: ProvinceId, coord: HexCoord) {
    game.world
        .hex_map
        .set_tile(coord, Tile::with_province(TerrainType::Grassland, id));
    game.world.provinces.push(Province::new(
        id,
        format!("Province {}", id.0),
        owner,
        coord,
        vec![coord],
        3,
    ));
    game.get_nation_mut(owner).unwrap().add_province(id);
}

/// P25 and P27 are equally small adjacent targets. P25 can be retaken from
/// the defender's field army at P26; P27 has only its own garrison in reach.
fn counterattack_game(human_player: NationId) -> GameState {
    let coords = [
        (ProvinceId(1), HexCoord::new(12, 12)),
        (ProvinceId(2), HexCoord::new(0, 0)),
        (P25, HexCoord::new(1, 0)),
        (P26, HexCoord::new(2, 0)),
        (P27, HexCoord::new(0, 1)),
    ];
    let mut hex_map = HexMap::new(20, 20);
    let provinces = coords
        .into_iter()
        .map(|(id, coord)| {
            let owner = match id {
                ProvinceId(1) => NationId(1),
                ProvinceId(2) => ATTACKER,
                _ => DEFENDER,
            };
            hex_map.set_tile(coord, Tile::with_province(TerrainType::Grassland, id));
            Province::new(
                id,
                format!("Province {}", id.0),
                owner,
                coord,
                vec![coord],
                if owner == DEFENDER { 3 } else { 4 },
            )
        })
        .collect();

    let human = Nation::new(
        NationId(1),
        "Human".into(),
        NationColor::Blue,
        NationType::GreatPower,
        ProvinceId(1),
    );
    let mut attacker = Nation::new(
        ATTACKER,
        "Attacker".into(),
        NationColor::Red,
        NationType::GreatPower,
        ProvinceId(2),
    );
    let mut defender = Nation::new(
        DEFENDER,
        "Defender".into(),
        NationColor::Gray,
        NationType::MinorNation,
        P26,
    );
    defender.province_ids = vec![P25, P26, P27];

    // Six Guards beat the target garrison, while the field force at P26
    // makes a capture of P25 vulnerable to the resolver's counterattack.
    for i in 0..6 {
        attacker.military.army.push(ArmyUnit::new(
            UnitId(1000 + i),
            ArmyUnitType::Guards,
            ATTACKER,
            ProvinceId(2),
        ));
    }
    for (province_index, position) in [P25, P26, P27].into_iter().enumerate() {
        for i in 0..3 {
            defender.military.army.push(ArmyUnit::new(
                UnitId(2000 + province_index as u32 * 10 + i),
                ArmyUnitType::Minutemen,
                DEFENDER,
                position,
            ));
        }
    }
    for i in 0..20 {
        defender.military.army.push(ArmyUnit::new(
            UnitId(3000 + i),
            ArmyUnitType::Guards,
            DEFENDER,
            P26,
        ));
    }

    let mut game = custom_game(
        human_player,
        "land-combat-counterattack",
        hex_map,
        provinces,
        vec![human, attacker, defender],
    );
    game.world.diplomacy.declare_war(ATTACKER, DEFENDER);
    game
}

fn two_hop_staging_game(threaten_capital: bool, capital_guards: u32) -> GameState {
    let mut coords = vec![
        (ProvinceId(1), HexCoord::new(12, 12), NationId(1)),
        (ProvinceId(2), HexCoord::new(0, 0), ATTACKER),
        (ProvinceId(22), HexCoord::new(10, 10), ATTACKER),
        (P20, HexCoord::new(1, 0), ATTACKER),
        (P21, HexCoord::new(2, 0), ATTACKER),
        (P25, HexCoord::new(3, 0), DEFENDER),
        (P26, HexCoord::new(4, 0), DEFENDER),
    ];
    if threaten_capital {
        coords.push((P28, HexCoord::new(10, 9), DEFENDER));
    }
    let mut hex_map = HexMap::new(20, 20);
    let provinces: Vec<_> = coords
        .into_iter()
        .map(|(id, coord, owner)| {
            hex_map.set_tile(coord, Tile::with_province(TerrainType::Grassland, id));
            Province::new(
                id,
                format!("Province {}", id.0),
                owner,
                coord,
                vec![coord],
                3,
            )
        })
        .collect();
    let human = Nation::new(
        NationId(1),
        "Human".into(),
        NationColor::Blue,
        NationType::GreatPower,
        ProvinceId(1),
    );
    let mut attacker = Nation::new(
        ATTACKER,
        "Attacker".into(),
        NationColor::Red,
        NationType::GreatPower,
        ProvinceId(22),
    );
    attacker.add_province(ProvinceId(2));
    attacker.add_province(P20);
    attacker.add_province(P21);
    let mut defender = Nation::new(
        DEFENDER,
        "Defender".into(),
        NationColor::Gray,
        NationType::MinorNation,
        P26,
    );
    defender.add_province(P25);
    if threaten_capital {
        defender.add_province(P28);
    }
    for i in 0..6 {
        attacker.military.army.push(ArmyUnit::new(
            UnitId(4000 + i),
            ArmyUnitType::Guards,
            ATTACKER,
            ProvinceId(2),
        ));
    }
    for i in 0..capital_guards {
        attacker.military.army.push(ArmyUnit::new(
            UnitId(4100 + i),
            ArmyUnitType::Guards,
            ATTACKER,
            ProvinceId(22),
        ));
    }
    attacker.military.army.push(ArmyUnit::new(
        UnitId(4020),
        ArmyUnitType::Minutemen,
        ATTACKER,
        ProvinceId(2),
    ));
    attacker.military.army.push(ArmyUnit::new(
        UnitId(4010),
        ArmyUnitType::Minutemen,
        ATTACKER,
        P20,
    ));
    attacker.military.army.push(ArmyUnit::new(
        UnitId(4011),
        ArmyUnitType::Guards,
        ATTACKER,
        P21,
    ));
    for i in 0..3 {
        defender.military.army.push(ArmyUnit::new(
            UnitId(5000 + i),
            ArmyUnitType::Minutemen,
            DEFENDER,
            P25,
        ));
    }
    if threaten_capital {
        // Keep the adjacent threat province from becoming a viable target;
        // immovable garrison cannot join a later attack on P25.
        for i in 0..40 {
            defender.military.army.push(ArmyUnit::new(
                UnitId(6000 + i),
                ArmyUnitType::Minutemen,
                DEFENDER,
                P28,
            ));
        }
    }

    let mut game = custom_game(
        NationId(1),
        "land-combat-staging",
        hex_map,
        provinces,
        vec![human, attacker, defender],
    );
    game.world.diplomacy.declare_war(ATTACKER, DEFENDER);
    game
}

#[test]
fn ai_stages_safe_reinforcements_from_two_hops_away() {
    let mut game = two_hop_staging_game(false, 6);

    let first_session = begin_turn(&mut game);
    let staged_id = game
        .transient
        .pending_moves
        .iter()
        .find(|(owner, id, destination)| {
            *owner == ATTACKER
                && *destination == P20
                && game
                    .get_nation(ATTACKER)
                    .unwrap()
                    .military
                    .army
                    .iter()
                    .any(|unit| unit.id == *id && unit.position == ProvinceId(2))
        })
        .map(|(_, id, _)| *id)
        .expect("interior unit should stage toward the front through P20");
    assert!(
        !game.transient.pending_attacks.contains(&(ATTACKER, P25)),
        "a unit en route must not also be counted in an assault; pending moves: {:?}; pending attacks: {:?}",
        game.transient.pending_moves,
        game.transient.pending_attacks
    );
    let first_report = finish_turn(&mut game, first_session);
    assert!(
        !first_report
            .battles
            .iter()
            .any(|battle| battle.province == P25),
        "the army should not fight P25 on the turn its reinforcement stages"
    );
    assert_eq!(
        game.get_nation(ATTACKER)
            .unwrap()
            .military
            .army
            .iter()
            .find(|unit| unit.id == staged_id)
            .unwrap()
            .position,
        P20
    );

    let second_session = begin_turn(&mut game);
    assert!(
        game.transient
            .pending_moves
            .contains(&(ATTACKER, staged_id, P21)),
        "the same unit should continue from P20 to the border; pending moves: {:?}; pending attacks: {:?}",
        game.transient.pending_moves,
        game.transient.pending_attacks
    );
    assert!(
        !game.transient.pending_attacks.contains(&(ATTACKER, P25)),
        "the unit must remain excluded from an assault while moving; pending moves: {:?}; pending attacks: {:?}",
        game.transient.pending_moves,
        game.transient.pending_attacks
    );
    let second_report = finish_turn(&mut game, second_session);
    assert!(
        !second_report
            .battles
            .iter()
            .any(|battle| battle.province == P25),
        "the army should not attack before the staged reinforcement arrives"
    );
    assert_eq!(
        game.get_nation(ATTACKER)
            .unwrap()
            .military
            .army
            .iter()
            .find(|unit| unit.id == staged_id)
            .unwrap()
            .position,
        P21
    );

    let third_session = begin_turn(&mut game);
    assert!(
        game.transient.pending_attacks.contains(&(ATTACKER, P25)),
        "the staged force should be ready to attack on the third turn; pending moves: {:?}; pending attacks: {:?}",
        game.transient.pending_moves,
        game.transient.pending_attacks
    );
    assert!(
        !game
            .transient
            .pending_moves
            .iter()
            .any(|(owner, id, _)| *owner == ATTACKER && *id == staged_id),
        "a stationary unit at the front may join the queued assault"
    );
    let report = finish_turn(&mut game, third_session);
    let battle = report
        .battles
        .iter()
        .find(|battle| battle.attacker == ATTACKER && battle.province == P25)
        .expect("queued third-turn assault should resolve");
    assert!(
        battle.attacker_origin_provinces.contains(&P21),
        "the staged border cohort should participate in the assault"
    );
    assert!(
        battle.attacker_initial_count >= 2,
        "the stationed and staged units from P21 should both join the assault"
    );
    assert_eq!(game.get_province(P25).unwrap().owner, ATTACKER);
}

#[test]
fn ai_keeps_threatened_capital_reserve_while_staging_interior_units() {
    let mut game = two_hop_staging_game(true, 6);
    let capital_units: Vec<_> = game
        .get_nation(ATTACKER)
        .unwrap()
        .military
        .army
        .iter()
        .filter(|unit| unit.position == ProvinceId(22))
        .map(|unit| unit.id)
        .collect();

    let session = begin_turn(&mut game);

    assert!(
        !game
            .transient
            .pending_moves
            .iter()
            .any(|(owner, id, _)| *owner == ATTACKER && capital_units.contains(id)),
        "the threatened-capital reserve should stay in place; pending moves: {:?}; pending attacks: {:?}",
        game.transient.pending_moves,
        game.transient.pending_attacks
    );
    assert!(
        game.transient
            .pending_moves
            .iter()
            .any(|(owner, id, dest)| {
                *owner == ATTACKER
                    && *dest == P20
                    && game
                        .get_nation(ATTACKER)
                        .unwrap()
                        .military
                        .army
                        .iter()
                        .any(|unit| unit.id == *id && unit.position == ProvinceId(2))
            }),
        "available interior reinforcements should still stage; pending moves: {:?}; pending attacks: {:?}",
        game.transient.pending_moves,
        game.transient.pending_attacks
    );
    finish_turn(&mut game, session);
}

#[test]
fn threatened_capital_without_rail_does_not_recall_distant_staging_force() {
    let mut game = two_hop_staging_game(true, 2);
    game.get_nation_mut(ATTACKER)
        .unwrap()
        .economy
        .transport
        .freight_cars = 0;

    let first_session = begin_turn(&mut game);
    let staged_id = game
        .transient
        .pending_moves
        .iter()
        .find(|(owner, id, dest)| {
            *owner == ATTACKER
                && *dest == P20
                && game
                    .get_nation(ATTACKER)
                    .unwrap()
                    .military
                    .army
                    .iter()
                    .any(|unit| unit.id == *id && unit.position == ProvinceId(2))
        })
        .map(|(_, id, _)| *id)
        .expect("interior force should continue staging while distant recall is impossible");
    assert!(
        !game
            .transient
            .pending_moves
            .iter()
            .any(|(owner, _, dest)| *owner == ATTACKER && *dest == ProvinceId(22)),
        "without rail, distant units should not receive a futile capital recall; pending moves: {:?}; pending attacks: {:?}",
        game.transient.pending_moves,
        game.transient.pending_attacks
    );
    finish_turn(&mut game, first_session);

    let second_session = begin_turn(&mut game);
    assert!(
        !game
            .transient
            .pending_moves
            .iter()
            .any(|(owner, _, dest)| *owner == ATTACKER && *dest == ProvinceId(22)),
        "the next turn must also avoid the unavailable recall; pending moves: {:?}; pending attacks: {:?}",
        game.transient.pending_moves,
        game.transient.pending_attacks
    );
    assert!(
        game.transient
            .pending_moves
            .contains(&(ATTACKER, staged_id, P21)),
        "the first staged unit should keep advancing toward the front"
    );
    finish_turn(&mut game, second_session);
}

#[test]
fn pending_enemy_reinforcements_are_included_in_target_forecast() {
    let mut game = counterattack_game(NationId(1));
    let incoming: Vec<_> = game
        .get_nation(DEFENDER)
        .unwrap()
        .military
        .army
        .iter()
        .filter(|unit| unit.unit_type == ArmyUnitType::Guards && unit.position == P26)
        .map(|unit| unit.id)
        .collect();
    assert!(!incoming.is_empty());
    game.transient
        .pending_moves
        .extend(incoming.iter().map(|&id| (DEFENDER, id, P25)));

    let session = begin_turn(&mut game);

    assert!(
        !game.transient.pending_attacks.contains(&(ATTACKER, P25)),
        "the queued defenders should make P25 an unsafe target; pending moves: {:?}; pending attacks: {:?}",
        game.transient.pending_moves,
        game.transient.pending_attacks
    );
    assert!(game.transient.pending_attacks.contains(&(ATTACKER, P27)));
    let report = finish_turn(&mut game, session);

    assert!(
        !report.battles.iter().any(|battle| battle.province == P25),
        "the planner should preserve P25 rather than fighting its arriving reserve"
    );
    assert!(incoming.iter().all(|id| {
        game.get_nation(DEFENDER)
            .unwrap()
            .military
            .army
            .iter()
            .any(|unit| unit.id == *id && unit.position == P25)
    }));
    assert_eq!(game.get_province(P25).unwrap().owner, DEFENDER);
}

#[test]
fn blocked_rail_departure_keeps_defender_reserve_eligible_for_counterattack() {
    let mut game = counterattack_game(NationId(1));
    add_province(&mut game, DEFENDER, P29, HexCoord::new(8, 0));
    game.get_nation_mut(DEFENDER)
        .unwrap()
        .economy
        .transport
        .freight_cars = 0;
    let departing: Vec<_> = game
        .get_nation(DEFENDER)
        .unwrap()
        .military
        .army
        .iter()
        .filter(|unit| unit.unit_type == ArmyUnitType::Guards && unit.position == P26)
        .map(|unit| unit.id)
        .collect();
    game.transient
        .pending_moves
        .extend(departing.iter().map(|&id| (DEFENDER, id, P29)));

    let session = begin_turn(&mut game);

    assert!(
        !game.transient.pending_attacks.contains(&(ATTACKER, P25)),
        "the blocked departure should leave P25 protected by the reserve; pending moves: {:?}; pending attacks: {:?}",
        game.transient.pending_moves,
        game.transient.pending_attacks
    );
    assert!(game.transient.pending_attacks.contains(&(ATTACKER, P27)));
    let report = finish_turn(&mut game, session);

    assert!(report.unit_movements.iter().any(|(owner, message)| {
        *owner == DEFENDER && message.contains("rail move") && message.contains("blocked")
    }));
    assert!(departing.iter().all(|id| {
        game.get_nation(DEFENDER)
            .unwrap()
            .military
            .army
            .iter()
            .any(|unit| unit.id == *id && unit.position == P26)
    }));
    assert!(
        !report.battles.iter().any(|battle| battle.province == P25),
        "the vulnerable target should not be attacked while the blocked reserve remains"
    );
}

fn upgrade_rail_cost_game(human_player: NationId) -> GameState {
    let mut game = counterattack_game(human_player);
    add_province(&mut game, DEFENDER, P29, HexCoord::new(8, 0));
    let tech_id = game
        .game_data
        .tech_tree
        .get_by_name("Breech-Loading Rifles")
        .expect("fixture tech exists")
        .id;
    let defender = game.get_nation_mut(DEFENDER).unwrap();
    defender.diplomacy.ai_personality = Some(AiPersonality::Balanced);
    defender.research_tech(tech_id);
    defender.economy.transport.freight_cars = 100;
    for unit in &mut defender.military.army {
        if unit.unit_type == ArmyUnitType::Guards && unit.position == P26 {
            unit.unit_type = ArmyUnitType::Regulars;
        }
    }
    let departing: Vec<_> = defender
        .military
        .army
        .iter()
        .filter(|unit| unit.unit_type == ArmyUnitType::Regulars && unit.position == P26)
        .map(|unit| unit.id)
        .collect();
    game.transient
        .pending_moves
        .extend(departing.into_iter().map(|id| (DEFENDER, id, P29)));
    game
}

#[test]
fn projected_upgrade_rail_cost_keeps_defender_reserve_for_counterattack() {
    let mut game = upgrade_rail_cost_game(NationId(1));

    let session = begin_turn(&mut game);
    assert!(game.transient.pending_attacks.contains(&(ATTACKER, P27)));
    assert!(
        !game.transient.pending_attacks.contains(&(ATTACKER, P25)),
        "the forecast must keep the reserve at P26 when the pending upgrade doubles its rail cost"
    );

    let report = finish_turn(&mut game, session);
    assert!(report.unit_upgrades.iter().any(|(nation, from, to)| {
        *nation == DEFENDER && from == "Regulars" && to == "RifleInfantry"
    }));
    assert!(report.unit_movements.iter().any(|(owner, message)| {
        *owner == DEFENDER && message.contains("rail move") && message.contains("blocked")
    }));
    assert!(
        game.get_nation(DEFENDER)
            .unwrap()
            .military
            .army
            .iter()
            .any(|unit| { unit.position == P26 && unit.unit_type == ArmyUnitType::RifleInfantry })
    );
}

fn queued_capital_recruit_game(human_player: NationId) -> GameState {
    let mut game = counterattack_game(human_player);
    let defender = game.get_nation_mut(DEFENDER).unwrap();
    defender
        .military
        .army
        .retain(|unit| unit.position != P26 || unit.unit_type != ArmyUnitType::Guards);
    defender.economy.treasury = Money::dollars(10_000);
    defender.add_goods(GoodsType::Arms, 40);
    defender.economy.labor.trained = 20;
    defender.economy.pending_army_recruits = vec!["Guards".to_owned(); 20];
    game
}

#[test]
fn queued_capital_recruits_are_counted_as_same_turn_counterattack_reserve() {
    let mut game = queued_capital_recruit_game(NationId(1));

    let session = begin_turn(&mut game);
    assert!(game.transient.pending_attacks.contains(&(ATTACKER, P27)));
    assert!(
        !game.transient.pending_attacks.contains(&(ATTACKER, P25)),
        "the queued capital recruits should make P25 vulnerable to an immediate retake"
    );
    finish_turn(&mut game, session);
    assert!(
        game.get_nation(DEFENDER)
            .unwrap()
            .military
            .army
            .iter()
            .any(|unit| unit.position == P26 && unit.unit_type == ArmyUnitType::Guards),
        "funded recruits should resolve at the defender's capital before combat"
    );

    let mut control = queued_capital_recruit_game(ATTACKER);
    control.transient.pending_attacks.push((ATTACKER, P25));
    let report = process_turn(&mut control);
    assert!(report.battles.iter().any(|battle| {
        battle.attacker == ATTACKER && battle.province == P25 && battle.attacker_won
    }));
    assert!(report.battles.iter().any(|battle| {
        battle.attacker == DEFENDER && battle.province == P25 && battle.attacker_won
    }));
    assert_eq!(control.get_province(P25).unwrap().owner, DEFENDER);
}

#[test]
fn staging_does_not_withdraw_from_a_source_under_hostile_attack() {
    let mut game = two_hop_staging_game(false, 6);
    add_province(&mut game, DEFENDER, P29, HexCoord::new(0, 1));
    for i in 0..40 {
        game.get_nation_mut(DEFENDER)
            .unwrap()
            .military
            .army
            .push(ArmyUnit::new(
                UnitId(9000 + i),
                ArmyUnitType::Minutemen,
                DEFENDER,
                P29,
            ));
    }
    game.get_nation_mut(DEFENDER)
        .unwrap()
        .military
        .army
        .push(ArmyUnit::new(
            UnitId(9100),
            ArmyUnitType::Guards,
            DEFENDER,
            P29,
        ));
    game.transient
        .pending_attacks
        .push((DEFENDER, ProvinceId(2)));
    let source_ids: Vec<_> = game
        .get_nation(ATTACKER)
        .unwrap()
        .military
        .army
        .iter()
        .filter(|unit| unit.position == ProvinceId(2))
        .map(|unit| unit.id)
        .collect();

    let session = begin_turn(&mut game);

    assert!(
        !game
            .transient
            .pending_moves
            .iter()
            .any(|(owner, id, _)| { *owner == ATTACKER && source_ids.contains(id) }),
        "units in the attacked source must stay to defend it; pending moves: {:?}; pending attacks: {:?}",
        game.transient.pending_moves,
        game.transient.pending_attacks
    );
    let report = finish_turn(&mut game, session);
    assert_eq!(game.get_province(ProvinceId(2)).unwrap().owner, ATTACKER);
    assert!(
        report
            .battles
            .iter()
            .any(|battle| { battle.attacker == DEFENDER && battle.province == ProvinceId(2) })
    );
}

#[test]
fn ai_skips_the_first_ranked_capture_that_will_be_counterattacked() {
    let mut game = counterattack_game(NationId(1));

    let session = begin_turn(&mut game);

    assert!(
        game.transient.pending_attacks.contains(&(ATTACKER, P27)),
        "AI should choose the equally ranked target whose capture can hold"
    );
    assert!(
        !game.transient.pending_attacks.contains(&(ATTACKER, P25)),
        "AI should skip the lower-id target that the adjacent reserve can retake"
    );

    let report = finish_turn(&mut game, session);

    assert!(report.battles.iter().any(|battle| {
        battle.attacker == ATTACKER && battle.province == P27 && battle.attacker_won
    }));
    assert_eq!(game.get_province(P27).unwrap().owner, ATTACKER);
}

#[test]
fn winning_first_assault_can_still_revert_to_original_owner_at_end_turn() {
    let mut game = counterattack_game(ATTACKER);
    game.transient.pending_attacks.push((ATTACKER, P25));
    game.world.diplomacy.declare_war(ATTACKER, DEFENDER);

    let report = process_turn(&mut game);

    let initial = report
        .battles
        .iter()
        .find(|battle| battle.attacker == ATTACKER && battle.province == P25)
        .expect("first assault should be reported");
    assert!(
        initial.attacker_won,
        "initial target should be a resolver win"
    );
    assert!(
        report.battles.iter().any(|battle| {
            battle.attacker == DEFENDER && battle.province == P25 && battle.attacker_won
        }),
        "adjacent defender reserve should counterattack the capture"
    );
    assert_eq!(
        game.get_province(P25).unwrap().owner,
        DEFENDER,
        "the original owner should hold P25 after counterattack resolution"
    );
}
