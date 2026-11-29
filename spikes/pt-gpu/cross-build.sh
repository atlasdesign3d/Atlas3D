#!/usr/bin/env bash
set -u
cd "$(dirname "$0")/../.."
ndk="$HOME/Android/Sdk/ndk/28.2.13676358/toolchains/llvm/prebuilt/linux-x86_64/bin"
export PATH="$ndk:$PATH"
export CC_aarch64_linux_android=aarch64-linux-android26-clang
export AR_aarch64_linux_android=llvm-ar
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=aarch64-linux-android26-clang
export CC_armv7_linux_androideabi=armv7a-linux-androideabi26-clang
export AR_armv7_linux_androideabi=llvm-ar
export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER=armv7a-linux-androideabi26-clang
for target in aarch64-linux-android armv7-linux-androideabi; do
 flock /tmp/atlas3d-heavy.lock nice -n 10 cargo build --release --locked --manifest-path spikes/pt-gpu/Cargo.toml --target "$target" > "docs/spikes/hito0-gpu-logs/build-$target.txt" 2>&1
 echo "$target exit=$?"
done
flock /tmp/atlas3d-heavy.lock nice -n 10 cargo xwin build --release --locked --manifest-path spikes/pt-gpu/Cargo.toml --target x86_64-pc-windows-msvc > docs/spikes/hito0-gpu-logs/build-windows.txt 2>&1
echo "windows exit=$?"
