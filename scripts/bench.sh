#!/usr/bin/env bash
# Reproducible release-mode benchmark suite for Orbit's Rust core crates.
# Usage: ./scripts/bench.sh
set -euo pipefail

echo "Orbit benchmark suite"
echo "Commit: $(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
echo "Rust:   $(rustc --version)"
echo "Host:   $(uname -srm)"
echo

cargo run --release -p orbit-term --example bench_perf
echo
cargo run --release -p orbit-core --example bench_transcript
