use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use domain::game_state::GameState;
use domain::turn::TurnReport;
use domain::types::{NationId, TurnNumber};
use serde::Serialize;
use serde_json::{Value, json};

use super::manifest::Run;

pub(super) struct Trace {
    path: PathBuf,
    writer: BufWriter<File>,
}

impl Trace {
    pub fn create(path: &Path) -> io::Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            writer: BufWriter::new(File::create_new(path).map_err(|e| trace_error(path, e))?),
        })
    }

    pub fn write(&mut self, kind: &str, run: &Run, data: impl Serialize) -> io::Result<()> {
        #[derive(Serialize)]
        struct Record<'a, T> {
            version: u32,
            kind: &'a str,
            run_id: &'a str,
            seed: &'a str,
            data: T,
        }
        serde_json::to_writer(
            &mut self.writer,
            &Record {
                version: 1,
                kind,
                run_id: &run.id,
                seed: &run.seed,
                data,
            },
        )
        .map_err(io::Error::from)
        .and_then(|()| self.writer.write_all(b"\n"))
        .map_err(|e| trace_error(&self.path, e))
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.writer.flush().map_err(|e| trace_error(&self.path, e))
    }
}

fn trace_error(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("trace {}: {error}", path.display()))
}

#[derive(Serialize)]
pub(super) struct Calendar {
    turn: u32,
    year: u32,
    quarter: u32,
}

impl From<TurnNumber> for Calendar {
    fn from(turn: TurnNumber) -> Self {
        Self {
            turn: turn.0,
            year: turn.year(),
            quarter: turn.quarter(),
        }
    }
}

pub(super) fn council(report: &TurnReport) -> Option<Value> {
    report.council_vote.as_ref().map(|v| {
        json!({
            "votes": v.votes.iter().map(|(id, n)| (id.0, n)).collect::<Vec<_>>(),
            "winner": v.winner.map(|id| id.0),
            "total": v.total_governors,
            "threshold": v.majority_threshold,
            "is_final": v.is_final,
        })
    })
}

pub(super) fn comparison(
    game: &GameState,
    report: &TurnReport,
    owners: Vec<NationId>,
    before_wars: &BTreeSet<(u32, u32)>,
    after_wars: &BTreeSet<(u32, u32)>,
) -> Value {
    let changes: Vec<_> = game
        .world
        .provinces
        .iter()
        .zip(owners)
        .filter(|(p, before)| p.owner != *before)
        .map(|(p, before)| (before.0, p.owner.0))
        .collect();
    let nations: Vec<_> = game
        .great_powers()
        .iter()
        .map(|n| {
            json!({
                "id": n.id.0,
                "cash": n.economy.treasury.as_dollars(),
                "techs": n.researched_techs.len(),
                "workers": n.economy.labor.total_workers(),
                "provinces": n.province_count(),
            })
        })
        .collect();
    json!({
        "turn": report.turn.0, "year": report.year, "q": report.quarter,
        "land": report.battles.len(), "sea": report.naval_battles.len(),
        "changes": changes, "incorporated": report.incorporations.len(),
        "wars": after_wars.difference(before_wars).collect::<Vec<_>>(),
        "war_ends": before_wars.difference(after_wars).collect::<Vec<_>>(),
        "active_wars": after_wars,
        "scores": report.scores.iter().map(|(id, _, n)| (id.0, n)).collect::<Vec<_>>(),
        "council": council(report),
        "trades": report.trade_transactions.len(),
        "trade_pairs": report.trade_transactions.iter().map(|t| (t.buyer.0, t.seller.0)).collect::<BTreeSet<_>>(),
        "nations": nations,
    })
}

pub(super) fn naval(report: &TurnReport) -> Vec<Value> {
    report
        .naval_battles
        .iter()
        .map(|b| {
            json!({
                "attacker": b.attacker.0, "defender": b.defender.0,
                "attacker_won": b.attacker_won,
                "attacker_ships_lost": b.attacker_ships_lost.len(),
                "defender_ships_lost": b.defender_ships_lost.len(),
            })
        })
        .collect()
}
