//! Infrastructure projects that can deliver existing orchard harvests for worker meals.

use std::collections::HashSet;

use crate::economy::civilians::CivilianType;
use crate::economy::labor::worker_food_demand;
use crate::game_state::GameState;
use crate::hex::HexCoord;
use crate::map::infrastructure::{
    collectable_hexes, coord_has_ocean_neighbor, has_effective_port_filtered,
};
use crate::military::naval::{
    blockaded_ocean_zones, compute_blockaded_ports, port_approaches_blockaded,
};
use crate::turn::{connected_provinces_with_reach, processor::nation_rail_reach_with_blockades};
use crate::types::{MaterialType, Money, NationId, ProvinceId, ResourceType};

use super::economy::{DepotPlan, dijkstra_from_seeds, reconstruct_path};

struct Orchard {
    hex: HexCoord,
    province: ProvinceId,
    yield_units: u32,
    province_connected: bool,
    covered: bool,
}

pub(super) struct FruitRoutes {
    pub unmet: u32,
    pub plans: Vec<DepotPlan>,
}

pub(super) fn plan(game: &GameState, id: NationId, reserve: Money) -> Option<FruitRoutes> {
    let nation = game.get_nation(id)?;
    let (grain_need, fruit_need, meat_need) =
        worker_food_demand(nation.economy.labor.total_workers());
    let fruit_in_stock = nation.resource_amount(ResourceType::Fruit);
    if fruit_in_stock >= fruit_need || nation.diplomacy.is_in_anarchy {
        return None;
    }
    let config = &game.game_data.game_config;
    let treasury = nation.economy.treasury.checked_sub(reserve)?;
    if treasury == Money::ZERO {
        return None;
    }

    let blocked_ports = compute_blockaded_ports(game, id);
    let reach = nation_rail_reach_with_blockades(game, id, &blocked_ports);
    let provinces: Vec<_> = game
        .world
        .provinces
        .iter()
        .filter(|p| p.owner == id)
        .collect();
    let connected = connected_provinces_with_reach(game, id, &reach, &blocked_ports);
    let map = &game.world.hex_map;
    let covered = collectable_hexes(map, &provinces, &reach);
    let mut unreachable = Vec::new();
    let mut harvest = 0u32;
    let multiplier = super::transport::ai_difficulty_multiplier(game, id);
    for province in &provinces {
        for &hex in &province.tiles {
            let Some(yield_amount) = map.get_tile(hex).and_then(|tile| {
                tile.calculate_yields()
                    .find(|y| y.resource == ResourceType::Fruit)
            }) else {
                continue;
            };
            let yield_units = (f64::from(yield_amount.quantity) * multiplier).round() as u32;
            let province_connected = connected.contains(&province.id);
            let covered = covered.contains(&hex);
            if province_connected && covered {
                harvest += yield_units;
            } else if yield_units > 0 {
                unreachable.push(Orchard {
                    hex,
                    province: province.id,
                    yield_units,
                    province_connected,
                    covered,
                });
            }
        }
    }
    if unreachable.is_empty() || fruit_in_stock + harvest >= fruit_need {
        return None;
    }

    // Allow room for the other worker rations that share the domestic freight pool.
    let fruit_freight = nation
        .total_transport_capacity(&game.game_data)
        .saturating_sub(grain_need + meat_need);
    let grain_in_stock = nation.resource_amount(ResourceType::Grain);
    let meat_in_stock = nation.resource_amount(ResourceType::Fish)
        + nation.resource_amount(ResourceType::Livestock);
    let canned = nation.material_amount(MaterialType::CannedFood);
    let canned_for_fruit = if canned > 0 {
        let (local, remote) = crate::economy::current_collectable_resources(game, id);
        let mut grain = grain_in_stock;
        let mut meat = meat_in_stock;
        for (resource, quantity) in local.into_iter().chain(remote) {
            match resource {
                ResourceType::Grain => grain += quantity,
                ResourceType::Fish | ResourceType::Livestock => meat += quantity,
                _ => {}
            }
        }
        canned.saturating_sub(grain_need.saturating_sub(grain) + meat_need.saturating_sub(meat))
    } else {
        0
    };
    let unmet = fruit_need
        .saturating_sub(fruit_in_stock + harvest.min(fruit_freight) + canned_for_fruit)
        .min(fruit_freight.saturating_sub(harvest));
    if unmet == 0 {
        return None;
    }

    let owned: HashSet<_> = provinces
        .iter()
        .flat_map(|p| p.tiles.iter().copied())
        .collect();
    let seeds: HashSet<_> = reach
        .iter()
        .filter(|hex| owned.contains(*hex))
        .copied()
        .collect();
    let blocked_starts: HashSet<_> = game
        .world
        .nations
        .iter()
        .flat_map(|n| &n.military.civilians)
        .filter(|c| c.owner != id || c.civilian_type != CivilianType::Engineer)
        .filter_map(|c| c.position)
        .collect();
    let (distances, previous, _) = dijkstra_from_seeds(
        map,
        &seeds,
        &owned,
        config,
        &nation.researched_techs,
        &game.game_data,
        &blocked_starts,
    );
    let sea_hub = seeds
        .iter()
        .any(|&c| has_effective_port_filtered(map, &game.world.sea_zones, c, &blocked_ports));
    let blocked_zones = blockaded_ocean_zones(game, id);
    let mut plans = Vec::new();
    for candidate in owned.difference(&blocked_starts).copied() {
        let Some(tile) = map.get_tile(candidate).filter(|t| t.terrain().is_land()) else {
            continue;
        };
        let Some(province) = tile.province_id else {
            continue;
        };

        let depot_cost = if tile.infrastructure.has_depot {
            Money::ZERO
        } else {
            Money::dollars(config.depot_cost)
        };
        if let Some(&cents) = distances.get(&candidate)
            && (cents > 0 || (!tile.infrastructure.has_depot && map.rail_link_count(candidate) > 0))
            && Money::from_cents(cents) + depot_cost <= treasury
        {
            let fruit: Vec<_> = unreachable
                .iter()
                .filter(|orchard| {
                    (orchard.province_connected || orchard.province == province)
                        && (orchard.covered || candidate.distance(orchard.hex) <= 1)
                })
                .map(|orchard| (orchard.hex, orchard.yield_units))
                .collect();
            if !fruit.is_empty() {
                let path = reconstruct_path(&previous, candidate);
                let origin_capital = path.first().copied().unwrap_or(candidate);
                plans.push(DepotPlan {
                    candidate,
                    port: false,
                    fruit,
                    path,
                    origin_capital,
                    path_cost: Money::from_cents(cents),
                    coverage_value: 0,
                    net_score: 0.0,
                });
            }
        }

        if port_connects_covered_orchard(&unreachable, province)
            && !tile.infrastructure.has_port
            && (sea_hub || seeds.contains(&candidate))
            && treasury >= Money::dollars(config.port_cost)
            && (tile.has_river() || coord_has_ocean_neighbor(map, &game.world.sea_zones, candidate))
            && !port_approaches_blockaded(game, candidate, &blocked_zones)
        {
            let fruit = unreachable
                .iter()
                .filter(|o| o.province == province && o.covered)
                .map(|o| (o.hex, o.yield_units))
                .collect();
            plans.push(DepotPlan {
                fruit,
                ..DepotPlan::port_at(candidate)
            });
        }
    }
    Some(FruitRoutes { unmet, plans })
}

fn port_connects_covered_orchard(orchards: &[Orchard], province: ProvinceId) -> bool {
    orchards.iter().any(|o| o.province == province && o.covered)
}

pub(super) fn project_key(
    game: &GameState,
    id: NationId,
    plan: &DepotPlan,
    gain: u32,
) -> (std::cmp::Reverse<u32>, usize, Money, HexCoord, bool) {
    let config = &game.game_data.game_config;
    let (start, _) = plan.next_step(&game.world.hex_map);
    let movable = game.get_nation(id).is_some_and(|n| {
        n.military
            .civilians
            .iter()
            .any(|c| c.civilian_type == CivilianType::Engineer && c.position == Some(start))
    });
    let travel = usize::from(!movable);
    let (construction, cost) = match plan.port {
        true => (
            usize::from(config.build_turns_port),
            Money::dollars(config.port_cost),
        ),
        false => {
            let map = &game.world.hex_map;
            let depot_exists = map
                .get_tile(plan.candidate)
                .is_some_and(|t| t.infrastructure.has_depot);
            let depot_turns = if depot_exists {
                0
            } else {
                usize::from(config.build_turns_depot)
            };
            let depot_cost = if depot_exists {
                Money::ZERO
            } else {
                Money::dollars(config.depot_cost)
            };
            let turns = depot_turns
                + plan.unbuilt_edge_count(map) * usize::from(config.build_turns_railroad);
            (turns, plan.path_cost + depot_cost)
        }
    };
    (
        std::cmp::Reverse(gain),
        construction + travel,
        cost,
        plan.candidate,
        plan.port,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::common::test_helpers::test_game_with_ai;
    use crate::map::{Province, Tile};
    use crate::types::TerrainType;

    const AI: NationId = NationId(2);
    const CAP: HexCoord = HexCoord::new(3, 3);
    const COLLECTOR: HexCoord = HexCoord::new(4, 3);
    const STATION: HexCoord = HexCoord::new(5, 2);
    const ORCHARD: HexCoord = HexCoord::new(5, 3);

    fn covered_but_disconnected() -> GameState {
        let mut game = test_game_with_ai();
        let home = ProvinceId(2);
        let district = ProvinceId(3);
        let mut capital = Tile::with_province(TerrainType::Grassland, home);
        capital.is_country_capital = true;
        let map = &mut game.world.hex_map;
        map.set_tile(CAP, capital);
        let mut collector = Tile::with_province(TerrainType::Grassland, home);
        collector.infrastructure.has_depot = true;
        collector.set_river(true);
        collector.infrastructure.has_port = true;
        map.set_tile(COLLECTOR, collector);
        let mut station = Tile::with_province(TerrainType::Grassland, district);
        station.set_river(true);
        map.set_tile(STATION, station);
        let mut orchard = Tile::with_province(TerrainType::Grassland, district);
        orchard.set_resource(ResourceType::Fruit);
        map.set_tile(ORCHARD, orchard);
        // Make just the capital itself the home province for the adjacency
        // rule by using a reached depot in a different owned province.
        let relay = ProvinceId(4);
        game.world
            .hex_map
            .get_tile_mut(COLLECTOR)
            .unwrap()
            .province_id = Some(relay);
        game.world.hex_map.add_rail_link(CAP, COLLECTOR);
        game.world.hex_map.add_rail_link(COLLECTOR, STATION);
        game.world.provinces.push(Province::new(
            relay,
            "Relay".into(),
            AI,
            COLLECTOR,
            vec![COLLECTOR],
            0,
        ));
        game.world.provinces.push(Province::new(
            district,
            "Orchards".into(),
            AI,
            STATION,
            vec![STATION, ORCHARD],
            0,
        ));
        let nation = game.get_nation_mut(AI).unwrap();
        nation.province_ids.extend([district, relay]);
        nation.economy.labor.untrained = 8;
        nation.economy.transport.freight_cars = 20;
        game
    }

    #[test]
    fn reached_depot_and_open_port_unlock_covered_orchards_across_the_province_gate() {
        let mut game = covered_but_disconnected();
        let district = ProvinceId(3);
        assert!(!crate::turn::connected_provinces(&game, AI).contains(&district));
        let projects = plan(&game, AI, Money::ZERO).unwrap();
        assert_eq!(projects.unmet, 2);
        for port in [false, true] {
            let candidate = projects
                .plans
                .iter()
                .find(|p| p.candidate == STATION && p.port == port)
                .expect("the project connects existing depot coverage");
            assert_eq!(candidate.fruit, vec![(ORCHARD, 1)]);
        }
        let tile = game.world.hex_map.get_tile_mut(STATION).unwrap();
        tile.infrastructure.has_depot = true;
        assert!(crate::turn::connected_provinces(&game, AI).contains(&district));
        assert!(plan(&game, AI, Money::ZERO).is_none());
    }

    #[test]
    fn no_route_is_needed_when_fruit_stock_or_canned_meals_cover_the_gap() {
        let mut game = covered_but_disconnected();
        let nation = game.get_nation_mut(AI).unwrap();
        nation.add_resource(ResourceType::Fruit, 2);
        assert!(plan(&game, AI, Money::ZERO).is_none());
        let nation = game.get_nation_mut(AI).unwrap();
        nation.remove_resource(ResourceType::Fruit, 2);
        nation.add_material(MaterialType::CannedFood, 8);
        assert!(plan(&game, AI, Money::ZERO).is_none());
    }

    #[test]
    fn spending_selects_one_project_for_the_same_orchard() {
        use crate::economy::civilians::{BuildTask, Civilian};

        let mut game = covered_but_disconnected();
        game.game_data.game_config.infra_min_coverage = u32::MAX;
        let nation = game.get_nation_mut(AI).unwrap();
        nation.economy.treasury = Money::dollars(40_000);
        nation.military.civilians.clear();
        nation.military.civilians.push(Civilian::new(
            crate::map::UnitId(101),
            CivilianType::Engineer,
            AI,
        ));
        nation.military.civilians[0].position = Some(STATION);
        nation.military.civilians.push(Civilian::new(
            crate::map::UnitId(102),
            CivilianType::Engineer,
            AI,
        ));
        super::super::spending::ai_scored_spending(&mut game, AI, &mut Vec::new());
        let nation = game.get_nation(AI).unwrap();
        assert_eq!(
            nation.military.civilians[0].build_task,
            Some(BuildTask::Depot)
        );
        assert!(!nation.military.civilians[1].working);
        assert!(
            nation
                .diplomacy
                .ai_priority_state
                .additional_committed_infra_targets
                .is_empty()
        );
    }

    #[test]
    fn short_rail_route_requires_both_ownership_and_terrain_technology() {
        let mut game = covered_but_disconnected();
        let district = ProvinceId(3);
        let swamp = HexCoord::new(6, 2);
        let orchard = HexCoord::new(7, 2);
        let map = &mut game.world.hex_map;
        map.set_tile(
            ORCHARD,
            Tile::with_province(TerrainType::Grassland, district),
        );
        map.set_tile(swamp, Tile::with_province(TerrainType::Swamp, district));
        let mut tile = Tile::with_province(TerrainType::Grassland, district);
        tile.set_resource(ResourceType::Fruit);
        map.set_tile(orchard, tile);
        game.world
            .provinces
            .iter_mut()
            .find(|p| p.id == district)
            .unwrap()
            .tiles
            .extend([swamp, orchard]);
        assert!(plan(&game, AI, Money::ZERO).unwrap().plans.is_empty());

        game.get_nation_mut(AI)
            .unwrap()
            .researched_techs
            .push(crate::events::TechId(4));
        let projects = plan(&game, AI, Money::ZERO).unwrap();
        assert!(projects.plans.iter().any(|p| p.candidate == swamp
            && p.path == vec![STATION, swamp]
            && p.fruit == vec![(orchard, 1)]));
        game.world.hex_map.get_tile_mut(swamp).unwrap().province_id = Some(ProvinceId(1));
        game.world
            .provinces
            .iter_mut()
            .find(|p| p.id == district)
            .unwrap()
            .tiles
            .retain(|&pos| pos != swamp);
        assert!(plan(&game, AI, Money::ZERO).unwrap().plans.is_empty());
    }

    #[test]
    fn one_link_can_activate_a_dormant_depot_without_paying_for_a_second_one() {
        let mut game = covered_but_disconnected();
        let existing = HexCoord::new(6, 2);
        let district = ProvinceId(3);
        let mut depot = Tile::with_province(TerrainType::Grassland, district);
        depot.infrastructure.has_depot = true;
        game.world.hex_map.set_tile(existing, depot);
        game.world
            .provinces
            .iter_mut()
            .find(|p| p.id == district)
            .unwrap()
            .tiles
            .push(existing);
        game.get_nation_mut(AI).unwrap().economy.treasury = Money::dollars(100);
        let projects = plan(&game, AI, Money::ZERO).unwrap();
        let route = projects
            .plans
            .iter()
            .find(|p| p.candidate == existing)
            .unwrap();
        assert_eq!(route.path, vec![STATION, existing]);
        assert_eq!(route.fruit, vec![(ORCHARD, 1)]);
        let (_, work, cost, _, _) = project_key(&game, AI, route, 1);
        assert_eq!((work, cost), (2, Money::dollars(100)));
    }

    #[test]
    fn lake_only_and_blockaded_port_sites_do_not_compete_for_worker_fruit() {
        use crate::map::sea_zones::{SeaZone, SeaZoneId};
        use crate::military::ships::{Ship, ShipType};
        let mut game = covered_but_disconnected();
        let water = HexCoord::new(6, 2);
        let zone = SeaZoneId(1);
        game.world
            .hex_map
            .get_tile_mut(STATION)
            .unwrap()
            .set_river(false);
        game.world
            .hex_map
            .set_tile(water, Tile::new(TerrainType::Sea));
        game.world.sea_zones.push(SeaZone {
            id: zone,
            name: "Approach".into(),
            hexes: [water].into_iter().collect(),
            is_lake: true,
            adjacent_zone_ids: Vec::new(),
            coastal_provinces: vec![ProvinceId(3)],
        });
        let has_port = |game: &GameState| {
            plan(game, AI, Money::ZERO)
                .unwrap()
                .plans
                .iter()
                .any(|p| p.port && p.candidate == STATION)
        };
        assert!(!has_port(&game));
        game.world.sea_zones[0].is_lake = false;
        assert!(has_port(&game));
        let mut enemy = Ship::new(crate::map::UnitId(91), ShipType::Frigate, NationId(1), 35);
        enemy.sea_zone = Some(zone);
        game.get_nation_mut(NationId(1))
            .unwrap()
            .military
            .warships
            .push(enemy);
        game.world.diplomacy.declare_war(NationId(1), AI);
        assert!(!has_port(&game));
        let mut friendly = Ship::new(crate::map::UnitId(92), ShipType::Frigate, AI, 35);
        friendly.sea_zone = Some(zone);
        game.get_nation_mut(AI)
            .unwrap()
            .military
            .warships
            .push(friendly);
        assert!(has_port(&game));
    }
}
