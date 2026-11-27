#!/bin/sh
# Rebuilds java/atlas_bridge.dex (embedded by src/android_saf.rs).
# Needs a JDK and the Android SDK (platform android-35, build-tools).
set -e
cd "$(dirname "$0")"
SDK="${ANDROID_HOME:-$HOME/Android/Sdk}"
JAR="$SDK/platforms/android-35/android.jar"
D8="$(ls -d "$SDK"/build-tools/*/d8 | tail -1)"
rm -rf build && mkdir -p build
javac --release 8 -cp "$JAR" -d build src/com/atlasdesign3d/atlas3d/AtlasBridge.java
"$D8" --min-api 26 --output build build/com/atlasdesign3d/atlas3d/*.class
cp build/classes.dex atlas_bridge.dex
rm -rf build
