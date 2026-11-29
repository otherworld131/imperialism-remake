use std::collections::{HashMap, HashSet, VecDeque};

use crate::game_state::GameState;
use crate::map::UnitId;
use crate::military::{
    ArmyUnit, ArmyUnitType, BattleRole, CombatForce, StrengthCtx,
    combat::resolve_battle_with_config, force_strength,
};
use crate::turn::processor::{MilitaryMovement, build_battle_config, defender_retreat_neighbors};
use crate::types::{NationId, ProvinceId};

pub(super) enum RankedTarget {
    Landing(Vec<UnitId>),
    Land(LandTarget, Vec<ArmyUnit>),
}

pub(super) struct LandTarget {
    pub province: ProvinceId,
    pub attacker: NationId,
    pub defender: NationId,
    pub front: Vec<ProvinceId>,
    pub defenders: Vec<ArmyUnit>,
    pub ratio: f64,
}

impl LandTarget {
    fn site(&self, game: &GameState) -> (Option<crate::types::TerrainType>, u8) {
        let tile = game
            .get_province(self.province)
            .and_then(|p| game.world.hex_map.get_tile(p.capital_tile));
        (
            tile.map(|t| t.terrain()),
            tile.filter(|t| t.infrastructure.has_fort)
                .map_or(0, |t| t.infrastructure.fort_level),
        )
    }

    pub(super) fn meets_strength_ratio(
        &self,
        game: &GameState,
        units: &[ArmyUnit],
        battle_turn: u32,
    ) -> bool {
        let (terrain, fort_level) = self.site(game);
        let ctx = StrengthCtx {
            terrain,
            fort_level,
            attacker_has_siege: units.iter().any(|u| {
                matches!(
                    u.unit_type,
                    ArmyUnitType::SiegeArtillery | ArmyUnitType::RailroadGuns
                )
            }),
            opponent_max_range: max_range(&self.defenders),
            distance: 1,
            current_turn: battle_turn,
        };
        let cfg = &game.game_data.game_config;
        force_strength(units, BattleRole::Attacker, &ctx, cfg)
            >= self.ratio
                * force_strength(
                    &self.defenders,
                    BattleRole::Defender,
                    &StrengthCtx {
                        opponent_max_range: max_range(units),
                        ..ctx
                    },
                    cfg,
                )
    }

    pub(super) fn durable(
        &self,
        game: &GameState,
        units: &[ArmyUnit],
        unavailable: &HashSet<UnitId>,
        movement: &MilitaryMovement,
        battle_turn: u32,
    ) -> bool {
        if !units.iter().any(|u| u.effective_firepower() > 0.0)
            || !self.meets_strength_ratio(game, units, battle_turn)
        {
            return false;
        }
        // Undefended captures bypass the battle report used to schedule counterattacks.
        if self.defenders.is_empty() {
            return true;
        }
        let (terrain, fort) = self.site(game);
        let neighbors = defender_retreat_neighbors(game, self.defender, self.province);
        let simulate = |atk: CombatForce, def: CombatForce, fort, neighbors| {
            let mut config =
                build_battle_config(game, atk.nation, def.nation, self.province, neighbors);
            config.current_turn = battle_turn;
            resolve_battle_with_config(
                &atk,
                &def,
                self.province,
                terrain,
                fort,
                config,
                &game.game_data.game_config,
            )
        };
        let attacker = game.get_nation(self.attacker).expect("known attacker");
        // The resolver pulls every stationary movable unit at the front, even
        // wounded units discounted by the AI's readiness gate.
        let eligible: HashSet<_> = units.iter().map(|u| u.id).collect();
        let army = movement
            .roster(attacker)
            .filter(|u| {
                eligible.contains(&u.id)
                    || (u.unit_type.can_move()
                        && self.front.contains(&u.position)
                        && !unavailable.contains(&u.id))
            })
            .cloned()
            .collect();
        let assault = simulate(
            CombatForce {
                nation: self.attacker,
                units: army,
            },
            CombatForce {
                nation: self.defender,
                units: self.defenders.clone(),
            },
            fort,
            neighbors.len(),
        );
        if !assault.attacker_won {
            return false;
        }
        let defender = game.get_nation(self.defender).expect("known defender");
        let mut counter: Vec<_> = movement
            .roster(defender)
            .filter(|u| {
                u.unit_type.can_move()
                    && neighbors.contains(&movement.position(u))
                    && (battle_turn > game.turn.0 || !movement.moved(u.id))
            })
            .cloned()
            .collect();
        if assault.defender_retreated {
            // Every retreating field unit is placed in one of the adjacent
            // friendly provinces before the counterattack cohort is assembled.
            counter.extend(assault.defender_survivors.into_iter().filter(|u| {
                u.unit_type.can_move() && (battle_turn > game.turn.0 || !movement.moved(u.id))
            }));
        }
        if counter.is_empty() {
            return true;
        }
        let friendly_neighbors = defender_retreat_neighbors(game, self.attacker, self.province);
        let militia = crate::turn::processor::occupation_militia(
            game,
            self.attacker,
            self.province,
            &friendly_neighbors,
        );
        // The occupier's original roster retains the militia in place and
        // appends surviving attackers. Preserve that order for targeting ties.
        let mut occupiers: Vec<_> = attacker
            .military
            .army
            .iter()
            .filter_map(|u| militia.iter().find(|garrison| garrison.id == u.id).cloned())
            .collect();
        for unit in &mut occupiers {
            unit.arrived_turn = battle_turn;
        }
        occupiers.extend(assault.attacker_survivors);
        !simulate(
            CombatForce {
                nation: self.defender,
                units: counter,
            },
            CombatForce {
                nation: self.attacker,
                units: occupiers,
            },
            fort.saturating_sub(u8::from(assault.siege_reduced_fort)),
            friendly_neighbors.len(),
        )
        .attacker_won
    }
}

fn max_range(units: &[ArmyUnit]) -> u32 {
    units
        .iter()
        .filter(|u| u.is_alive())
        .map(|u| u.unit_type.stats().range)
        .max()
        .unwrap_or(0)
}

/// Snapshot of friendly march routes and the surplus that can leave each post.
pub(super) struct LandFront {
    graph: HashMap<ProvinceId, Vec<ProvinceId>>,
    can_transit: HashSet<ProvinceId>,
    reinforcements: Vec<ArmyUnit>,
}

impl LandFront {
    pub(super) fn new(
        game: &GameState,
        owner: NationId,
        enemies: &[NationId],
        reserve: usize,
        health: u8,
        unavailable: &HashSet<UnitId>,
    ) -> Self {
        let nation = game.get_nation(owner).expect("known attacker");
        let personality = crate::ai::common::get_personality(game, owner);
        let interior_reserve = crate::ai::lua_bridge::get_personality_config(game, personality)
            .and_then(|cfg| cfg.interior_staging_reserve)
            .unwrap_or_else(|| {
                panic!("missing interior_staging_reserve for AI personality {personality:?}")
            });
        let mut graph = HashMap::new();
        let mut can_transit = HashSet::new();
        let mut reinforcements = Vec::new();
        for &source in &nation.province_ids {
            let Some(prov) = game.get_province(source) else {
                continue;
            };
            let mut adjacent: Vec<_> = prov
                .tiles
                .iter()
                .flat_map(|h| h.neighbors())
                .filter_map(|h| game.world.hex_map.get_tile(h)?.province_id)
                .filter(|pid| *pid != source)
                .collect();
            adjacent.sort_by_key(|pid| pid.0);
            adjacent.dedup();
            let border = adjacent.iter().any(|pid| {
                game.get_province(*pid)
                    .is_some_and(|p| enemies.contains(&p.owner))
            });
            adjacent.retain(|pid| nation.province_ids.contains(pid));
            graph.insert(source, adjacent);
            // Troops facing another front or an incoming attack stay on defense.
            if border || super::super::tactical::under_attack(game, owner, source) {
                continue;
            }
            let mut local: Vec<_> = nation
                .military
                .army
                .iter()
                .filter(|u| {
                    u.position == source && u.unit_type.can_move() && !unavailable.contains(&u.id)
                })
                .collect();
            let required = if source == nation.capital_province_id {
                reserve
            } else if !nation
                .military
                .army
                .iter()
                .any(|u| u.position == source && !u.unit_type.can_move() && u.is_alive())
            {
                interior_reserve
            } else {
                0
            };
            if local.len() >= required {
                can_transit.insert(source);
            }
            let surplus = local.len().saturating_sub(required);
            local.retain(|u| u.health >= health);
            local.sort_by(|a, b| {
                b.effective_firepower()
                    .total_cmp(&a.effective_firepower())
                    .then(a.id.0.cmp(&b.id.0))
            });
            reinforcements.extend(local.into_iter().take(surplus).cloned());
        }
        Self {
            graph,
            can_transit,
            reinforcements,
        }
    }

    pub(super) fn staging_marches(
        &self,
        game: &GameState,
        target: &LandTarget,
        stationary: &[ArmyUnit],
        unavailable: &HashSet<UnitId>,
        movement: &MilitaryMovement,
    ) -> Option<Vec<(UnitId, ProvinceId)>> {
        let mut routes = HashMap::new();
        let mut queue = VecDeque::new();
        let mut goals = target.front.clone();
        goals.sort_by_key(|pid| pid.0);
        for goal in goals {
            routes.insert(goal, (0usize, goal));
            queue.push_back(goal);
        }
        while let Some(toward) = queue.pop_front() {
            let distance = routes[&toward].0;
            if distance > 0 && !self.can_transit.contains(&toward) {
                continue;
            }
            for &neighbor in self.graph.get(&toward).into_iter().flatten() {
                if let std::collections::hash_map::Entry::Vacant(entry) = routes.entry(neighbor) {
                    entry.insert((distance + 1, toward));
                    queue.push_back(neighbor);
                }
            }
        }
        let mut reachable: Vec<_> = self
            .reinforcements
            .iter()
            .filter_map(|u| {
                let &(distance, next) = routes.get(&u.position)?;
                (distance > 0).then_some((distance, next, u))
            })
            .collect();
        reachable.sort_by(|(ad, _, a), (bd, _, b)| {
            ad.cmp(bd)
                .then_with(|| b.effective_firepower().total_cmp(&a.effective_firepower()))
                .then(a.id.0.cmp(&b.id.0))
        });
        let mut projected = stationary.to_vec();
        let mut marches = Vec::new();
        for (distance, next, unit) in reachable {
            projected.push(movement.unit(unit).clone());
            marches.push((unit.id, next));
            let battle_turn = game.turn.0.saturating_add(distance as u32);
            if target.durable(game, &projected, unavailable, movement, battle_turn) {
                return Some(marches);
            }
        }
        None
    }
}
