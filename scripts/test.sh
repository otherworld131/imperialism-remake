#!/usr/bin/env bash
set -euo pipefail

echo "=== Running all tests ==="
cargo test --workspace --locked
echo ""
echo "=== Checking formatting ==="
cargo fmt --all -- --check
echo ""
echo "=== Running clippy ==="
cargo clippy --workspace --all-targets --locked -- -D warnings
echo ""
echo "=== All checks passed ==="
