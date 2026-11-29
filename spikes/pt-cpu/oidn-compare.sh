#!/usr/bin/env bash
# Needs: bench denoise ... export=1 already run (spikes/pt-cpu/out), and OIDN's official release tarball
# (https://github.com/RenderKit/oidn/releases/tag/v2.5.1, oidn-2.5.1.x86_64.linux.tar.gz) extracted; pass its dir as $1.
set -u
O=$1; export LD_LIBRARY_PATH=$O/lib
B=spikes/pt-cpu/target/release/bench; OUT=spikes/pt-cpu/out; H="flock /tmp/atlas3d-heavy.lock nice -n 10"
declare -A EXPO=( [classic]=1.51953 [mixed]=1.49363 )
for sc in classic mixed; do for spp in 16 64; do
  p=$OUT/${sc}_${spp}spp
  echo "=== $sc ${spp}spp (exposure ${EXPO[$sc]})"
  for dev in cpu 0; do
    $H $O/bin/oidnDenoise -d $dev --hdr ${p}_color.pfm --alb ${p}_albedo.pfm --nrm ${p}_normal.pfm -o ${p}_oidn_$dev.pfm -n 5 -v 2 2>&1 | grep -E 'msec=|Memory usage' | tr '\n' ' '; echo
    echo -n "OIDN device=$dev: "; $B metrics ref=$OUT/ref_${sc}_640x480_4096spp.pfm img=${p}_oidn_$dev.pfm exposure=${EXPO[$sc]}
  done
  echo -n "noisy:  "; $B metrics ref=$OUT/ref_${sc}_640x480_4096spp.pfm img=${p}_color.pfm exposure=${EXPO[$sc]}
  echo -n "a-trous (own): "; $B metrics ref=$OUT/ref_${sc}_640x480_4096spp.pfm img=${p}_atrous.pfm exposure=${EXPO[$sc]}
done; done
echo "=== CPU restricted to 2 cores (taskset -c 0,1, --threads 2), classic 16spp"
p=$OUT/classic_16spp
$H taskset -c 0,1 $O/bin/oidnDenoise -d cpu --threads 2 --hdr ${p}_color.pfm --alb ${p}_albedo.pfm --nrm ${p}_normal.pfm -o /dev/null -n 5 -v 2 2>&1 | grep -E 'msec=' | tr '\n' ' '; echo
