use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "imperialism",
    about = "Imperialism Remake — a turn-based grand strategy game",
    group(clap::ArgGroup::new("batch_mode").args(["batch", "batch_manifest"]))
)]
pub(crate) struct CliArgs {
    /// Map key for world generation
    pub map_key: Option<String>,

    /// Nation index (0-based)
    pub nation_index: Option<usize>,

    /// Run N headless AI-only games and output JSON report
    #[arg(long, conflicts_with_all = ["batch_manifest", "map_key", "scenario", "load", "dump_transport"])]
    pub batch: Option<u32>,

    /// Replay all entries in a versioned batch manifest, ignoring IMP_NUM_GP/MN.
    #[arg(long, conflicts_with_all = ["map_key", "scenario", "load", "dump_transport", "batch_max_turns"])]
    pub batch_manifest: Option<PathBuf>,

    /// Explicit map key (repeat once per game); otherwise batch_0, batch_1, …
    #[arg(long, requires = "batch", value_name = "KEY")]
    pub batch_seed: Vec<String>,

    /// Stream campaign JSONL to a new file; keep the batch summary on stdout.
    #[arg(long, requires = "batch_mode", value_name = "PATH")]
    pub batch_trace: Option<PathBuf>,

    /// Add phase-tagged meal and infrastructure decisions to the batch trace.
    #[arg(long, requires = "batch_trace")]
    pub batch_decisions: bool,

    /// Resume a single batch run from a current observer save with the same seed.
    #[arg(long, requires = "batch_mode", value_name = "PATH")]
    pub batch_opening: Option<PathBuf>,

    /// Save the opening after a single capped batch run without overwriting a file.
    #[arg(long, requires = "batch_mode", value_name = "PATH")]
    pub batch_save_opening: Option<PathBuf>,

    /// Load a scenario by ID
    #[arg(long)]
    pub scenario: Option<String>,

    /// Enable AI debug output
    #[arg(long)]
    pub ai_debug: bool,

    /// In batch mode, include per-turn cash-flow breakdowns for every GP in
    /// the JSON report. Default is cumulative year-snapshot totals only;
    /// this flag switches to a firehose that records income/expense by
    /// source/sink for every turn. Expect output size to grow ~15x per game.
    #[arg(long, requires = "batch_mode")]
    pub batch_verbose_cashflow: bool,

    /// In batch mode, stop each game after this many turns instead of
    /// running to 1915 game-over. Useful for fast smoke tests.
    #[arg(long, requires = "batch")]
    pub batch_max_turns: Option<u32>,

    /// Load a save file from saves/ at startup instead of starting a new game.
    #[arg(long)]
    pub load: Option<String>,

    /// Diagnostic: after loading (or starting), run AI once and dump per-GP
    /// transport state as JSON to stdout, then exit. Skips the REPL.
    #[arg(long)]
    pub dump_transport: bool,

    /// With --dump-transport, force observer_mode=true so AI runs on every
    /// Great Power (including the saved human player's nation).
    #[arg(long)]
    pub force_observer: bool,

    /// With --dump-transport, advance this many turns before dumping (lets us
    /// inspect AI behavior at late game without needing a saved file).
    #[arg(long, default_value_t = 1)]
    pub auto_turns: u32,
}
