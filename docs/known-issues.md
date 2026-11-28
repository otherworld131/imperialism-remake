# Known issues

The project has previously observed campaign divergence after roughly 20 turns
with identical map keys. The historical symptom was Devron's treasury differing
between runs. For a new report, capture both executable identities and the full
setup manifest, then compare the first differing turn before attributing the gap
to game logic. [Campaign replay and comparison](campaign-telemetry.md)

The initial dependency advisory scan flagged `ttf-parser` as unmaintained
and reported RustSec advisories in the `quick-xml` and `zstd` dependency chains.
Use the [advisory scan](development-harness.md#review-rust-dependency-advisories)
to find the current IDs and direct dependency paths. Assess feature and platform
reachability when deciding which upgrades to prioritize.
