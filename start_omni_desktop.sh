#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if [ -x "./target/release/omni-desktop" ]; then
  exec ./target/release/omni-desktop "$@"
else
  exec cargo run --release -p agent-server --bin omni-desktop -- "$@"
fi
