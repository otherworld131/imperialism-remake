#!/usr/bin/env bash
set -euo pipefail

cargo run --locked --release --bin imperialism -- --batch 1 --batch-max-turns 20 > /dev/null
echo '20-turn headless smoke passed'
