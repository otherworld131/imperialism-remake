# Development harness

## Verify domain changes

Start with a fixture that fails for the behavior being changed. Run it by name,
then run the suites that share the changed domain or snapshot boundary.

```sh
cargo test --locked -p domain --lib TEST_NAME
cargo test --locked -p domain --lib
cargo test --locked -p domain-snapshot
cargo test --locked --test architecture
./scripts/check.sh
./scripts/smoke_test.sh
python3 -B -m unittest discover -s tools
```

Run the snapshot suite when changing persisted state and the architecture suite
when changing crate boundaries. `check.sh` builds the root package and runs the
workspace tests, formatting and Clippy. The smoke script runs one headless game
for 20 turns. Use the [campaign verification guide](campaign-telemetry.md) for
AI policy changes. Capture the [native Council smoke](../README.md#native-council-smoke)
when changing the final election flow.

Install the tracked hook once per clone with `git config core.hooksPath .githooks`.
The hook runs formatting and workspace Clippy for staged Rust or Cargo changes.
It also tests the domain library when staged paths change its sources, Lua
configuration, game definitions, or root Cargo configuration. Run the local
checks before integrating changes into `main`.

## Share a low-memory Cargo slot

On Linux and WSL, agree on one absolute lock file across concurrent worktrees.
For a new shared slot in one clone, use its common Git directory. If a campaign
already uses a host coordination lock, use that exact lock file too.

```sh
export IMPERIALISM_CARGO_SLOT="$(git rev-parse --path-format=absolute --git-common-dir)/imperialism-cargo.lock"
export IMPERIALISM_CARGO_MIN_KIB=3145728
scripts/cargo-slot.sh ./scripts/check.sh
scripts/cargo-slot.sh ./scripts/smoke_test.sh
```

The slot uses `flock` and caps Cargo, test, Rayon and CMake concurrency at one.
`IMPERIALISM_CARGO_MIN_KIB` enables a `MemAvailable` check before launch. Exit
75 means the slot is busy or the machine is below your memory threshold. Wait
for capacity and retry with the same lock. With the slot exported, the tracked
commit hook takes it automatically. A hook run within an existing slot reuses
that claim. On machines without `flock`, run the checks directly with the slot
variables unset. Keep Cargo targets local to their source trees. The shared
resource is the lock, and archived replay builds each get their own target.

## Set up code and library lookup

- **CodeGraph.** Install the CLI, then run `codegraph install` if your agent
  needs the MCP integration. In worktrees that already have `.codegraph/`, run
  `codegraph status` to check for pending changes and `codegraph sync` to refresh
  it after branch switches if needed. Use `codegraph_explore` in the agent or
  `codegraph explore "symbol or file"` in the shell. Index a fresh worktree with
  `codegraph init` when you choose to enable it there. [CodeGraph setup](https://github.com/colbymchenry/codegraph#installation)
- **Context7.** Enable the remote MCP server at `https://mcp.context7.com/mcp`
  through your agent's MCP configuration. Keep credentials in your local agent
  configuration. Verify library resolution and documentation lookup with a
  public library query. Resolve the library, then request docs for the version
  in the project manifest or lockfile. Use upstream documentation when MCP
  lookup is unavailable. [Context7 setup](https://github.com/upstash/context7#installation)

## Review Rust dependency advisories

The report-only [GitHub Actions job](../.github/workflows/dependency-advisories.yml)
runs weekly, on dependency changes to `main`, and on demand. The local equivalent
with cargo-deny installed is `cargo deny --locked --all-features check advisories`.
It examines the Cargo graph against RustSec and reports advisory IDs and
dependency paths. Open the scan step in Actions to read warnings or errors even
when the workflow succeeds. Use the path to identify the direct dependency and
the advisory to find an upgrade or mitigation. The pilot covers advisories.
Cargo-deny provides separate checks for license and source policy.
[Cargo-deny checks](https://embarkstudios.github.io/cargo-deny/checks/index.html)

## Record player-visible changes

Add a short Markdown fragment to [release-notes](../release-notes/) in the same
change as the behavior. State what players will notice and include save or
campaign impacts where applicable.
