#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/../.."
exec 9>/tmp/atlas3d-heavy.lock
flock 9
bin=spikes/pt-gpu/target/release/atlas-pt-gpu-spike
for n in 100000 1000000; do
 nice -n 10 "$bin" intersect "$n" > "docs/spikes/hito0-gpu-logs/intersect-$n.txt" 2>&1
done
nice -n 10 "$bin" pt > docs/spikes/hito0-gpu-logs/pt.txt 2>&1
SPIKE_CANCEL_MS=100 nice -n 10 "$bin" pt > docs/spikes/hito0-gpu-logs/cancel.txt 2>&1
if test -x spikes/pt-gpu/coexist/target/release/atlas-gpu-glow-coexist; then
 timeout 120s nice -n 10 spikes/pt-gpu/coexist/target/release/atlas-gpu-glow-coexist pt > docs/spikes/hito0-gpu-logs/coexist.txt 2>&1
fi
