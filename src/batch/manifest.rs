use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, BufReader};

use domain::game_state::GameState;
use domain::map::MapGenConfig;
use serde::{Deserialize, Serialize};

use crate::cli::CliArgs;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    version: u32,
    setup: Setup,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub max_turns: Option<u32>,
    pub runs: Vec<Run>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    difficulty: u8,
    width: i32,
    height: i32,
    great_powers: u32,
    minor_nations: u32,
    flavor_key: String,
    // v1 fixes the terrain to the native default; make it explicit in replays.
    terrain: Terrain,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Terrain {
    NativeDefault,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Run {
    pub id: String,
    pub seed: String,
}

impl Manifest {
    pub fn from_args(args: &CliArgs) -> Result<Self, Box<dyn std::error::Error>> {
        let manifest = if let Some(path) = &args.batch_manifest {
            (|| -> Result<Self, Box<dyn std::error::Error>> {
                Ok(serde_json::from_reader(BufReader::new(File::open(path)?))?)
            })()
            .map_err(|e| format!("manifest {}: {e}", path.display()))?
        } else {
            let n = args.batch.expect("batch count or manifest");
            if n == 0 {
                return Err("--batch requires a positive number".into());
            }
            if !args.batch_seed.is_empty() && args.batch_seed.len() != n as usize {
                return Err("provide exactly one --batch-seed per game".into());
            }
            let defaults = MapGenConfig::default();
            Self {
                version: 1,
                setup: Setup {
                    difficulty: 2,
                    width: defaults.width,
                    height: defaults.height,
                    great_powers: env_count("IMP_NUM_GP", defaults.num_great_powers as u32)?,
                    minor_nations: env_count("IMP_NUM_MN", defaults.num_minor_nations as u32)?,
                    flavor_key: String::new(),
                    terrain: Terrain::NativeDefault,
                },
                max_turns: args.batch_max_turns,
                runs: (0..n)
                    .map(|i| Run {
                        id: format!("batch_{i}"),
                        seed: args
                            .batch_seed
                            .get(i as usize)
                            .cloned()
                            .unwrap_or_else(|| format!("batch_{i}")),
                    })
                    .collect(),
            }
        };
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!("unsupported manifest version {}", self.version));
        }
        let s = &self.setup;
        if !(30..=200).contains(&s.width)
            || !(20..=150).contains(&s.height)
            || !(1..=20).contains(&s.great_powers)
            || s.minor_nations > 32
            || s.difficulty > 4
        {
            return Err("manifest setup outside native observer configuration ranges".into());
        }
        let mut ids = BTreeSet::new();
        if self.runs.is_empty()
            || self.runs.iter().any(|run| {
                run.id.trim().is_empty() || run.seed.trim().is_empty() || !ids.insert(&run.id)
            })
        {
            return Err(
                "manifest requires runs with unique, nonempty IDs and nonempty seeds".into(),
            );
        }
        Ok(())
    }

    pub fn difficulty(&self) -> String {
        format!("{:?}", self.game_difficulty())
    }

    fn game_difficulty(&self) -> domain::types::Difficulty {
        frontend_api::setup::difficulty_from_u8(self.setup.difficulty)
    }

    pub fn validate_opening(&self, game: &GameState, run: &Run) -> Result<(), &'static str> {
        if !game.observer_mode || game.is_game_over() {
            return Err("batch opening must be a current observer game with turns remaining");
        }
        let great_powers = game.great_powers().len();
        let minor_nations = game.world.nations.len() - great_powers;
        if game.world.map_key != run.seed
            || game.difficulty != self.game_difficulty()
            || game.world.hex_map.width() != self.setup.width
            || game.world.hex_map.height() != self.setup.height
            || great_powers != self.setup.great_powers as usize
            || minor_nations != self.setup.minor_nations as usize
        {
            return Err(
                "batch opening seed, difficulty, map dimensions and nation counts must match the manifest",
            );
        }
        Ok(())
    }

    pub fn start(&self, run: &Run) -> GameState {
        let s = &self.setup;
        frontend_api::setup::new_observer_game(
            &run.seed,
            s.difficulty,
            s.width,
            s.height,
            s.great_powers,
            s.minor_nations,
            &s.flavor_key,
            match s.terrain {
                Terrain::NativeDefault => "",
            },
        )
    }
}

fn env_count(name: &str, default: u32) -> Result<u32, io::Error> {
    match std::env::var(name) {
        Ok(value) => value.parse().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid {name}: {value}"),
            )
        }),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(e) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{name}: {e}"),
        )),
    }
}
