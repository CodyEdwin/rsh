#!/bin/sh
# Performance benchmarks for rsh. Builds the release binary, then runs the
# timing tests and the slow-git responsiveness test with output visible.
set -eu
cd "$(dirname "$0")/.."

echo "== building release binary =="
cargo build --release

echo
echo "== release startup + interactive first-prompt latency =="
cargo test --release --test perf -- --ignored --nocapture --test-threads=1

echo
echo "== slow-git non-blocking prompt (PTY integration test) =="
cargo test --release --test interactive prompt_is_async_and_repaints_when_git_is_slow -- --nocapture

echo
echo "== binary size =="
ls -lh target/release/rsh | awk '{print $5, $9}'
