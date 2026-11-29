#!/usr/bin/env bash
# Reproduces every measurement of docs/spikes/hito0-cpu.md (logs -> docs/spikes/hito0-cpu-data/).
# Each heavy command is serialised with the shared lock. Run from the repo root.
set -u
B=spikes/pt-cpu/target/release/bench
D=docs/spikes/hito0-cpu-data
H="flock /tmp/atlas3d-heavy.lock nice -n 10"
$H cargo build --release --manifest-path spikes/pt-cpu/Cargo.toml
$H $B validate threads=8 > $D/validate.txt 2>&1
for n in 100000 1000000; do
  $H $B bvh tris=$n threads=1,2,4,8 reps=5 > $D/bvh-$n.txt 2>&1
  $H taskset -c 0,1 $B bvh tris=$n threads=2 reps=5 > $D/bvh-$n-taskset01.txt 2>&1
done
for sc in classic mixed; do
  $H $B pt scene=$sc w=640 h=480 spp=256 threads=1,2,4,8 reps=3 > $D/pt-$sc.txt 2>&1
  $H taskset -c 0,1 $B pt scene=$sc w=640 h=480 spp=256 threads=2 reps=3 > $D/pt-$sc-taskset01.txt 2>&1
done
$H $B cancel threads=8 trials=30 > $D/cancel-8t.txt 2>&1
$H taskset -c 0,1 $B cancel threads=2 trials=30 > $D/cancel-taskset01.txt 2>&1
for sc in classic mixed; do
  $H $B denoise scene=$sc w=640 h=480 ref_spp=4096 spps=16,64 seeds=5 threads=8 out=spikes/pt-cpu/out export=1 > $D/denoise-$sc.txt 2>&1
done
$H $B aov threads=8 reps=7 > $D/aov.txt 2>&1
$H taskset -c 0,1 $B aov threads=2 reps=5 > $D/aov-taskset01.txt 2>&1
echo done > $D/.done
