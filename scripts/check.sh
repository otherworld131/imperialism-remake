#!/usr/bin/env bash
set -euo pipefail

echo "=== Quick check (build + test + lint) ==="
cargo build --locked
exec "$(dirname -- "$0")/test.sh"
