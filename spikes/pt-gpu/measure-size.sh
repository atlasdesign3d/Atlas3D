#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/../.."
# New target dirs: no compiled artifact reuse; registry/downloads and OS cache remain warm.
for variant in baseline full reduced; do
 target="/tmp/atlas-gpu-cold-$variant-$$"
 args=(--release --target-dir "$target")
 case "$variant" in
 baseline) manifest=spikes/pt-gpu/baseline/Cargo.toml; bin=atlas-no-gpu-baseline ;;
 full) manifest=spikes/pt-gpu/Cargo.toml; bin=atlas-pt-gpu-spike ;;
 reduced) manifest=spikes/pt-gpu/Cargo.toml; bin=atlas-pt-gpu-spike; args+=(--no-default-features --features reduced) ;;
 esac
 flock /tmp/atlas3d-heavy.lock /usr/bin/time -f 'BUILD elapsed_seconds=%e maxrss_KiB=%M' nice -n 10 cargo build --manifest-path "$manifest" "${args[@]}" > "docs/spikes/hito0-gpu-logs/size-$variant.txt" 2>&1
 stat -c 'BINARY bytes=%s' "$target/release/$bin" >> "docs/spikes/hito0-gpu-logs/size-$variant.txt"
done
