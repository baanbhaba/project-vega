#!/usr/bin/env bash
# Continuous test runner for project-vega
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

ITER=1
while true; do
    echo "=== Vega Test Iteration #$ITER ($(date '+%Y-%m-%d %H:%M:%S')) ==="
    cargo test
    echo "=== Iteration #$ITER passed. Sleeping 5s (Ctrl+C to stop) ==="
    ITER=$((ITER + 1))
    sleep 5
done
