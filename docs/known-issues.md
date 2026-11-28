# Known issues

The project has previously observed campaign divergence after roughly 20 turns
with identical map keys. The historical symptom was Devron's treasury differing
between runs. For a new report, capture both executable identities and the full
setup manifest, then compare the first differing turn before attributing the gap
to game logic. [Campaign replay and comparison](campaign-telemetry.md)

Use the [advisory scan](development-harness.md#review-rust-dependency-advisories)
for current dependency issues. Assess feature and platform reachability when
deciding which upgrades to prioritize.
