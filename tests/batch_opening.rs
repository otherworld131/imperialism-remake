use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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
