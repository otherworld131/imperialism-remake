# Imperialism Remake

A faithful remake of **Imperialism** (Frog City Software, 1997) — a turn-based grand-strategy game set in the 19th-century Industrial Revolution.

Lead one of seven Great Powers competing for world dominance through economics, diplomacy, and military conquest. Research technologies, build infrastructure, trade with Minor Nations, raise armies, and win the Council of Governors.

## Prerequisites

| Tool | Required for | Install |
|------|-------------|---------|
| **Rust (stable)** | Core engine, CLI | `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh` |
| **wasm-pack** | WASM build (web frontend) | `cargo install wasm-pack` |
| **wasm32-unknown-unknown** | Rust WASM target (web frontend) | `rustup target add wasm32-unknown-unknown` |
| **Node.js + npm** | Web dev server (web frontend) | `curl -o- https://raw.githubusercontent.com/nvm-sh/nvm/v0.40.1/install.sh \| bash && nvm install --lts` |
| **Python 3 + PyMuPDF** | Manual PDF extraction (optional) | `sudo apt install python3 python3-pip && pip install pymupdf` |

## Quick Start (CLI)

```bash
# Build and run
cargo run

# Play a historical scenario
cargo run -- --scenario 1848

# Play with a specific map key and nation
cargo run -- "rome" 3
```

## Native Council smoke

On a machine with a graphical session, run the seeded final-election smoke:

```bash
COUNCIL_SMOKE_SEED=fun-f0cd41f12e58 COUNCIL_SMOKE_SCREENSHOT=/tmp/council.png \
  cargo run --release --features gui --bin imperialism-gui
```

The smoke places a fresh observer map at 1915 Q1, submits End Turn, and saves
the Council result shown in the newspaper as a PNG. The generated map and
starting nations come from the seed. Use a [campaign replay](docs/campaign-telemetry.md)
to verify a historical seed's developed economy, diplomacy, or vote tally.

## Quick Start (Web)

```bash
# Install web dependencies (first time only)
cd web && npm install && cd ..

# Build WASM and start dev server
./web/restart-web-server.sh

# Build optimized WASM when testing runtime performance
./web/restart-web-server.sh --opt

# Open http://localhost:43173
```

## Historical Scenarios

| Scenario | Year | Description |
|----------|------|-------------|
| `--scenario 1815` | 1815 | Congress of Vienna — post-Napoleonic Europe |
| `--scenario 1820` | 1820 | Concert of Europe — fragile balance of power |
| `--scenario 1848` | 1848 | Year of Revolutions — empires tremble |
| `--scenario 1882` | 1882 | Scramble for Africa — colonial dominance |

## Commands

| Category | Commands |
|----------|----------|
| **Economy** | `warehouse`, `buildings`, `pop`, `transport`, `trade`, `fleet`, `build`, `expand`, `recruit`, `train`, `sell`, `build car`, `build ship`, `produce arms` |
| **Military** | `army`, `build unit`, `move`, `attack`, `upgrade`, `navy`, `build warship`, `blockade` |
| **Diplomacy** | `diplomacy`, `consulate`, `embassy`, `war`, `peace`, `pact`, `alliance`, `grant`, `subsidy` |
| **Civilians** | `civilians`, `hire`, `deploy` |
| **Technology** | `tech`, `research` |
| **Infrastructure** | `build railroad`, `build depot`, `build port`, `build fort`, `infra` |
| **Map** | `map`, `provinces`, `info`, `nations`, `score`, `overview`, `history` |
| **Game** | `turn`, `auto`, `save`, `load`, `quicksave`, `quickload`, `orders`, `scenarios`, `help`, `quit` |

## Nation Index (Random Maps)

| Index | Nation  | Color      | AI Personality |
|-------|---------|------------|----------------|
| 0     | Deneb   | Yellow     | Balanced       |
| 1     | Devron  | Orange     | Aggressive     |
| 2     | Haxaco  | Light Blue | Economic       |
| 3     | Kem     | Red        | Aggressive     |
| 4     | Ordune  | Green      | Diplomatic     |
| 5     | Patagon | Purple     | Economic       |
| 6     | Zimm    | Blue       | Balanced       |

## Game Systems

- **Economy**: 3 production chains (Timber→Lumber→Furniture, Coal+Iron→Steel→Hardware, Cotton/Wool→Fabric→Clothing), town autonomy (Hamlet→Village→Town), food/starvation, immigration
- **Military**: 22 army unit types, 13 ship types, medals (4=2× firepower), upgrades, Generals, combat with terrain/fort bonuses
- **Diplomacy**: Consulates, embassies, pacts, alliances, cash grants, trade subsidies, Council of Governors voting
- **Technology**: 28 technologies from the Industrial Revolution era
- **Trade**: Resource trading with 16 Minor Nations, supply/demand pricing, blockades
- **AI**: 4 distinct personalities (Aggressive/Diplomatic/Economic/Balanced), difficulty bonuses

## Running Tests

```bash
./scripts/check.sh        # Build, workspace tests, formatting and Clippy
./scripts/smoke_test.sh   # 20-turn headless observer game
```

See the [development harness](docs/development-harness.md) for focused checks
and shared Cargo capacity. See the [release-note fragments](release-notes/) for
pending player-visible changes.

## Project Stats

| Metric | Value |
|--------|-------|
| Lines of Rust | 36,900+ |
| Tests | 982 |
| Source files | 51 |
| Release binary | 2.3 MB |
| Full game (400 turns) | ~7 seconds |
| Turn resolution | ~13 ms |

## Architecture

Hexagonal (Ports & Adapters) architecture with a hard frontend/backend boundary:

```
crates/
├── domain/          Pure game logic (serde only dependency)
├── application/     Screen queries, view models
├── infrastructure/  Save/load (JSON + versioning)
└── presentation/    (Future: Bevy/Godot graphical frontend)
src/main.rs          CLI binary (current frontend)
data/                RON definitions, localization, scenarios
docs/adr/            7 Architectural Decision Records
plan/                28 implementation checklists (1,058/1,633 items complete)
```

See [CLAUDE.md](./CLAUDE.md) for full architecture documentation.

## License

MIT
