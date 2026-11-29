#!/usr/bin/env bash
# Build-only checks (no execution) for Android and Windows. Run from the repo root.
set -u
ndk="$HOME/Android/Sdk/ndk/28.2.13676358/toolchains/llvm/prebuilt/linux-x86_64/bin"
export PATH="$ndk:$PATH"
export CC_aarch64_linux_android=aarch64-linux-android26-clang AR_aarch64_linux_android=llvm-ar
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=aarch64-linux-android26-clang
export CC_armv7_linux_androideabi=armv7a-linux-androideabi26-clang AR_armv7_linux_androideabi=llvm-ar
export CARGO_TARGET_ARMV7_LINUX_ANDROID_LINKER=armv7a-linux-androideabi26-clang
export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER=armv7a-linux-androideabi26-clang
D=docs/spikes/hito0-cpu-data
for t in aarch64-linux-android armv7-linux-androideabi; do
  flock /tmp/atlas3d-heavy.lock nice -n 10 cargo build --release --locked --manifest-path spikes/pt-cpu/Cargo.toml --target $t > $D/build-$t.txt 2>&1
  echo "$t exit=$?" | tee -a $D/build-status.txt
done
flock /tmp/atlas3d-heavy.lock nice -n 10 cargo xwin build --release --locked --manifest-path spikes/pt-cpu/Cargo.toml --target x86_64-pc-windows-msvc > $D/build-windows.txt 2>&1
echo "x86_64-pc-windows-msvc exit=$?" | tee -a $D/build-status.txt
