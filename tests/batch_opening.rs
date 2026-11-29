use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use domain::game_state::GameState;
use domain::military::units::{ArmyUnit, ArmyUnitType};
use domain::turn::process_turn;
use domain::types::{NationId, NationType};
use serde_json::Value;

struct TestDirectory(PathBuf);

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn batch(directory: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_imperialism"))
        .current_dir(directory)
        .env_remove("IMP_NUM_GP")
        .env_remove("IMP_NUM_MN")
        .args(["--batch", "1", "--batch-seed", "fixed-opening"])
        .args(args)
        .output()
        .unwrap()
}

fn trace(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn adjacent_great_power_attack(game: &GameState) -> Option<(NationId, u32, NationId, u32)> {
    for source in &game.world.provinces {
        if game
            .get_nation(source.owner)
            .is_none_or(|nation| nation.nation_type != NationType::GreatPower)
        {
            continue;
        }
        for &coord in &source.tiles {
            for neighbor in coord.neighbors() {
                let Some(target_id) = game
                    .world
                    .hex_map
                    .get_tile(neighbor)
                    .and_then(|tile| tile.province_id)
                else {
                    continue;
                };
                let Some(target) = game.get_province(target_id) else {
                    continue;
                };
                if game
                    .get_nation(target.owner)
                    .is_some_and(|nation| nation.nation_type == NationType::MinorNation)
                {
                    return Some((source.owner, source.id.0, target.owner, target.id.0));
                }
            }
        }
    }
    None
}

#[test]
fn decision_trace_captures_a_controlled_land_battle() {
    let dir = TestDirectory(std::env::temp_dir().join(format!(
        "imperialism-batch-land-battle-{}",
        std::process::id()
    )));
    fs::create_dir(&dir.0).unwrap();
    let opening_path = dir.0.join("opening.save");
    let output = batch(
        &dir.0,
        &[
            "--batch-max-turns",
            "2",
            "--batch-save-opening",
            "opening.save",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mut game = infrastructure::persistence::load_game_with_data(
        &opening_path,
        infrastructure::data_loader::load_embedded_game_data(),
    )
    .unwrap();
    let (attacker_id, source_id, defender_id, target_id) = adjacent_great_power_attack(&game)
        .expect("observer map should have a Great Power/minor border");
    game.world.diplomacy.declare_war(attacker_id, defender_id);
    for _ in 0..24 {
        let id = game.alloc_unit_id();
        game.get_nation_mut(attacker_id)
            .unwrap()
            .military
            .army
            .push(ArmyUnit::new(
                id,
                ArmyUnitType::Guards,
                attacker_id,
                domain::types::ProvinceId(source_id),
            ));
    }
    for _ in 0..4 {
        let id = game.alloc_unit_id();
        game.get_nation_mut(defender_id)
            .unwrap()
            .military
            .army
            .push(ArmyUnit::new(
                id,
                ArmyUnitType::Minutemen,
                defender_id,
                domain::types::ProvinceId(target_id),
            ));
    }
    let battle_opening = dir.0.join("battle-opening.save");
    infrastructure::persistence::save_game(&game, &battle_opening).unwrap();
    let expected_report = process_turn(&mut game);

    let output = batch(
        &dir.0,
        &[
            "--batch-opening",
            "battle-opening.save",
            "--batch-max-turns",
            "1",
            "--batch-trace",
            "land-battle.jsonl",
            "--batch-decisions",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let traced = trace(&dir.0.join("land-battle.jsonl"));
    let battles = traced[1]["data"]["land_battles"].as_array().unwrap();
    assert!(
        !battles.is_empty(),
        "the controlled turn should contain a land battle"
    );
    for battle in battles {
        let province_id = domain::types::ProvinceId(battle["province"].as_u64().unwrap() as u32);
        let final_owner = game.get_province(province_id).unwrap().owner.0;
        assert_eq!(battle["final_owner"], final_owner);
        let resolved = expected_report
            .battles
            .iter()
            .find(|resolved| {
                resolved.attacker.0 == battle["attacker"].as_u64().unwrap() as u32
                    && resolved.defender.0 == battle["defender"].as_u64().unwrap() as u32
                    && resolved.province.0 == province_id.0
            })
            .expect("trace entries should match the public end-turn battle report");
        assert_eq!(battle["attacker_won"], resolved.attacker_won);
        assert!(battle["attacker"].is_number());
        assert!(battle["defender"].is_number());
    }
    assert!(
        battles
            .iter()
            .any(|battle| battle["attacker"] == attacker_id.0)
    );
}

#[test]
fn checkpoint_replay_and_decision_capture_preserve_turn_results() {
    let dir = TestDirectory(
        std::env::temp_dir().join(format!("imperialism-batch-opening-{}", std::process::id())),
    );
    fs::create_dir(&dir.0).unwrap();
    for args in [
        vec![
            "--batch-max-turns",
            "2",
            "--batch-save-opening",
            "opening.save",
        ],
        vec!["--batch-max-turns", "3", "--batch-trace", "full.jsonl"],
        vec![
            "--batch-max-turns",
            "1",
            "--batch-opening",
            "opening.save",
            "--batch-trace",
            "plain.jsonl",
        ],
        vec![
            "--batch-max-turns",
            "1",
            "--batch-opening",
            "opening.save",
            "--batch-trace",
            "decisions.jsonl",
            "--batch-decisions",
        ],
    ] {
        let output = batch(&dir.0, &args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let full = trace(&dir.0.join("full.jsonl"));
    let plain = trace(&dir.0.join("plain.jsonl"));
    let mut traced = trace(&dir.0.join("decisions.jsonl"));
    assert_eq!(plain[0]["data"]["start_turn"]["turn"], 3);
    assert_eq!(
        plain[0]["data"]["opening_blake3"].as_str().unwrap().len(),
        64
    );
    assert_eq!(full[3], plain[1]);
    let decisions = traced[1]["data"]
        .as_object_mut()
        .unwrap()
        .remove("decisions")
        .unwrap();
    let land_battles = traced[1]["data"]
        .as_object_mut()
        .unwrap()
        .remove("land_battles")
        .unwrap();
    let land_battles = land_battles.as_array().unwrap();
    for battle in land_battles {
        assert!(battle["attacker"].is_number());
        assert!(battle["defender"].is_number());
        assert!(battle["province"].is_number());
        assert!(battle["attacker_won"].is_boolean());
        assert!(battle["final_owner"].is_number());
    }
    let meals = decisions["meals"].as_array().unwrap();
    assert!(!meals.is_empty());
    assert_eq!(meals[0]["phase"], "food_consumption");
    assert!(decisions["infrastructure"].is_array());
    assert_eq!(plain, traced);

    let checkpoint = fs::read(dir.0.join("opening.save")).unwrap();
    let output = batch(
        &dir.0,
        &[
            "--batch-max-turns",
            "0",
            "--batch-save-opening",
            "opening.save",
        ],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("already exists"));
    assert_eq!(fs::read(dir.0.join("opening.save")).unwrap(), checkpoint);

    let wrong_seed = Command::new(env!("CARGO_BIN_EXE_imperialism"))
        .current_dir(&dir.0)
        .args([
            "--batch",
            "1",
            "--batch-seed",
            "wrong-seed",
            "--batch-opening",
            "opening.save",
            "--batch-trace",
            "invalid.jsonl",
        ])
        .output()
        .unwrap();
    assert!(!wrong_seed.status.success());
    assert!(String::from_utf8_lossy(&wrong_seed.stderr).contains("must match the manifest"));
    assert!(!dir.0.join("invalid.jsonl").exists());

    let mut different_manifest = full[0]["data"]["manifest"].clone();
    different_manifest["setup"]["great_powers"] = 6.into();
    let manifest_path = dir.0.join("different-manifest.json");
    fs::write(&manifest_path, different_manifest.to_string()).unwrap();
    let wrong_roster = Command::new(env!("CARGO_BIN_EXE_imperialism"))
        .current_dir(&dir.0)
        .args([
            "--batch-manifest",
            "different-manifest.json",
            "--batch-opening",
            "opening.save",
        ])
        .output()
        .unwrap();
    assert!(!wrong_roster.status.success());
    assert!(String::from_utf8_lossy(&wrong_roster.stderr).contains("nation counts must match"));
}
