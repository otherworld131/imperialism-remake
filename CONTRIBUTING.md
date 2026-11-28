# Contributing to Imperialism Remake

## Build & Test

Run `./scripts/check.sh` from the repository root. See the
[development harness](docs/development-harness.md) for focused domain tests,
hook and shared-slot setup, and release-note fragments.

## Architecture

See [CLAUDE.md](./CLAUDE.md) for full architecture documentation.

Key rules:
- The domain dependency allowlist is in the [Rust and Lua ADR](docs/adr/0006-rust-lua-boundary.md#dependency-policy).
- Application crate depends only on domain
- Infrastructure and presentation never leak into domain
- All game logic in domain crate, UI/IO in presentation/infrastructure

## Code Style

- `cargo fmt` enforced
- `cargo clippy` zero warnings
- Tests required for all new domain logic
- Commits: `<area>: <description>` format

## ADRs

Architectural decisions documented in `docs/adr/`. Follow the template:
Status / Context / Decision / Consequences.
