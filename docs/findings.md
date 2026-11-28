# Findings and known issues

- [Known issues](known-issues.md) tracks open problems and workarounds.
- [Architecture decisions](adr/) records why the project chose its boundaries,
  including the [Rust and Lua dependency policy](adr/0006-rust-lua-boundary.md).
- [Architecture audit](architecture-audit.md) maps the crate boundaries.
- [Campaign telemetry](campaign-telemetry.md) documents replay evidence and
  interpretation of market, industry and Council metrics.
- [Orchard campaign impact](#orchard-campaign-impact) records the paired trade
  and production changes that motivated the impact report.
- [Transport and warehouse deliveries](#transport-and-warehouse-deliveries)
  explains three stages that can produce different explanations for missing fruit.

## Transport and warehouse deliveries

```mermaid
flowchart TD
    reach[Rail links and usable sea routes] --> connected[Province connectivity]
    reach --> radius[Reachable depot and capital collector radii]
    connected --> yield[Eligible orchard tile yield]
    radius --> yield
    yield --> gross[Domestic production credited to warehouse]
    gross --> freight[Freight resolution removes overflow]
    freight --> meals[Stocks available for worker meals]
    imports[Market imports credited before meals] --> meals
```

A connected province can have orchards outside every collector's radius.
Ordinary tile yields require both province connectivity and tile coverage.
Reachable depots and owned country capitals cover their own and adjacent
owned hexes. Passive grain and port fish have separate collection rules.
Use `resource_production` for gross credited output, `transport_overflow`
for the amount removed in freight resolution, and market executions and the
meal trace for imports and actual consumption. In particular, an AI infrastructure
plan's expected fruit gain represents an estimate before construction and freight.

## Orchard campaign impact

In the archived six-seed orchard comparison, traded units fell 19.9% and Great
Power textile output fell 30.0% across turns 1–400. Both variants completed all
six campaigns. Use the per-seed rows to distinguish broad shifts from changes
concentrated in one campaign. [Paired campaign impact](campaign-telemetry.md#paired-impact-before-integration)

## Advisory pilot baseline

The first locked scan on 2026-11-28 flagged `ttf-parser` as unmaintained and
reported six RustSec advisories in the `quick-xml` and `zstd` dependency chains.
[Dependency advisory workflow](development-harness.md#review-rust-dependency-advisories)
