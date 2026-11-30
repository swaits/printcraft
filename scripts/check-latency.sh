#!/usr/bin/env bash
# Latency guard: runs the instruction-count benches for open, proxy, rotate and crop-frame. Each has a hard limit
# in benches/hot.rs; gungraun prints the exceeded limit and this script exits non-zero.
# Needs valgrind and gungraun-runner 0.20.1. When a change is meant to cost more, raise the limit in benches/hot.rs.
set -euo pipefail
cd "$(dirname "$0")/.."
for b in open proxy_build rotate crop_zoom_frame; do
  prlimit --core=1:1 -- nice -n 19 cargo bench --bench hot -- "hot::hot::$b*"
done
