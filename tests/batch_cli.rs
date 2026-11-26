use serde_json::Value;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_imperialism"))
        .env_remove("IMP_NUM_GP")
        .env_remove("IMP_NUM_MN")
        .args(args)
        .output()
        .unwrap()
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "imperialism-batch-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn summary(out: &Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn streamed_trace_and_manifest_replay_preserve_summary() {
    let scratch = Scratch::new();
    let path = scratch.0.join("trace.jsonl");
    let trace = path.to_str().unwrap();
    let out = run(&[
        "--batch",
        "1",
        "--batch-seed",
        "imperialism",
        "--batch-max-turns",
        "2",
        "--batch-trace",
        trace,
    ]);
    let report = summary(&out);
    let manifest = scratch.0.join("manifest.json");
    std::fs::write(&manifest, report["manifest"].to_string()).unwrap();
    let replay = run(&["--batch-manifest", manifest.to_str().unwrap()]);
    assert_eq!(report, summary(&replay));
    let raw = std::fs::read_to_string(path).unwrap();
    assert!(raw.ends_with('\n'));
    let records: Vec<Value> = raw
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records.len(), 4);
    for record in &records {
        assert_eq!(record["version"], 1);
        assert_eq!(record["run_id"], "batch_0");
        assert_eq!(record["seed"], "imperialism");
    }
    assert_eq!(records[0]["kind"], "start");
    assert_eq!(records[0]["data"]["manifest"], report["manifest"]);
    for (index, record) in records[1..3].iter().enumerate() {
        assert_eq!(record["kind"], "turn");
        assert_eq!(record["data"]["comparison"]["turn"], index + 1);
        assert_eq!(record["data"]["comparison"]["q"], index + 1);
        assert_eq!(record["data"]["comparison"]["year"], 1815);
        assert!(record["data"]["economy"]["market"].is_array());
        assert!(record["data"]["diplomacy"]["report_events"].is_array());
    }
    assert_eq!(records[3]["kind"], "end");
    let end = &records[3]["data"]["end"];
    assert_eq!(end, &report["games"][0]["end"]);
    assert_eq!(end["reason"], "turn_cap");
    assert_eq!(end["resolved_turns"], 2);
    assert_eq!(end["next_turn"]["turn"], 3);
    assert!(report["games"][0]["final_council_winner"].is_null());
    assert_eq!(
        report["games"][0]["winner"],
        report["games"][0]["score_leader"]
    );
}

#[test]
fn zero_cap_resolves_no_turns() {
    let report = summary(&run(&[
        "--batch",
        "1",
        "--batch-max-turns",
        "0",
        "--batch-verbose-cashflow",
    ]));
    let game = &report["games"][0];
    assert_eq!(game["end"]["resolved_turns"], 0);
    assert!(game["end"]["last_resolved"].is_null());
    assert_eq!(game["end"]["next_turn"]["turn"], 1);
    assert_eq!(game["per_turn_cash_flow"], serde_json::json!([]));
}

#[test]
fn invalid_cli_or_paths_fail_without_a_summary_or_overwrite() {
    let scratch = Scratch::new();
    let path = scratch.0.join("existing");
    std::fs::write(&path, "untouched").unwrap();
    let existing = path.to_str().unwrap();
    for (args, error) in [
        (&["--batch", "0"][..], "positive"),
        (
            &["--batch", "2", "--batch-seed", "one"][..],
            "one --batch-seed",
        ),
        (&["--batch-trace", existing][..], "required"),
        (&["--batch", "1", "--batch-trace", existing][..], "trace"),
        (&["--batch-manifest", existing][..], "manifest"),
        (
            &["--batch", "1", "--batch-manifest", existing][..],
            "cannot be used",
        ),
    ] {
        let out = run(args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && out.stdout.is_empty() && stderr.contains(error),
            "{args:?}: {stderr}"
        );
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), "untouched");
}

#[test]
fn manifest_rejects_missing_cap_and_duplicate_identity() {
    let scratch = Scratch::new();
    let path = scratch.0.join("manifest.json");
    let mut manifest =
        summary(&run(&["--batch", "1", "--batch-max-turns", "0"]))["manifest"].clone();
    manifest.as_object_mut().unwrap().remove("max_turns");
    let replay = || {
        let out = run(&["--batch-manifest", path.to_str().unwrap()]);
        assert!(!out.status.success() && out.stdout.is_empty());
        String::from_utf8(out.stderr).unwrap()
    };
    std::fs::write(&path, manifest.to_string()).unwrap();
    assert!(replay().contains("missing field `max_turns`"));
    manifest["max_turns"] = 0.into();
    let runs = manifest["runs"].as_array_mut().unwrap();
    runs.push(runs[0].clone());
    std::fs::write(&path, manifest.to_string()).unwrap();
    assert!(replay().contains("unique"));
}
