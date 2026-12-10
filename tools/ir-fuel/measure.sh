#!/bin/sh
# Exact instruction counts for rusty_expressions on wasm32 (wasmtime fuel:
# one unit per executed wasm operator). Deterministic: same source, same
# numbers, to the unit. Run from anywhere; one invocation = one arm.
#
#   tools/ir-fuel/measure.sh            totals for both workloads + anchors
#   PERCASE=1 tools/ir-fuel/measure.sh  fuel per pattern
#
# Workload A: prose + logs (16 KB each), find-all over 19 patterns.
# Workload B: 600 short markdown/code lines x 11 highlighter patterns.
# The checksum / calls / matches columns are work-parity anchors: if any of
# them moves, the experiment changed, not the code.
set -e
D=$(cd "$(dirname "$0")" && pwd)
( cd "$D/workload" && cargo build -q --release --target wasm32-unknown-unknown )
( cd "$D/host" && cargo build -q --release )
HOST="$D/host/target/release/ir-fuel-host"
[ -x "$HOST" ] || HOST="$HOST.exe"
"$HOST" "$D/workload/target/wasm32-unknown-unknown/release/ir_fuel_workload.wasm"
