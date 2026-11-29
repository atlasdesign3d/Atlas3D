#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/../.."
# Paquete usado en esta máquina, extraído sin instalar ni cambiar el driver.
base=/tmp/atlas-lavapipe
mkdir -p "$base"
curl -fL 'https://mirror.krfoss.org/cachyos/repo/x86_64_v3/cachyos-v3/vulkan-swrast-3:26.2.6-1-x86_64_v3.pkg.tar.zst' -o /tmp/atlas-lavapipe.pkg.tar.zst
tar -xf /tmp/atlas-lavapipe.pkg.tar.zst -C "$base"
VK_DRIVER_FILES="$base/usr/share/vulkan/icd.d/lvp_icd.json" LD_LIBRARY_PATH="$base/usr/lib" spikes/pt-gpu/target/release/atlas-pt-gpu-spike probe
