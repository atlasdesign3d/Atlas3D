#!/usr/bin/env bash
# Verify an ATLAS 3D APK before it is uploaded or published.
#
#   scripts/verify-apk.sh <file.apk> release|debug [expected-cert-sha256]
#
# Checks, and fails (exit 1) on the first problem:
#   - package id is com.atlasdesign3d.atlas3d and versionName is the
#     workspace version (Cargo.toml);
#   - release: NOT debuggable; debug: debuggable;
#   - the signature verifies (apksigner) and, for a release, it is not the
#     Android debug key and, when given, its SHA-256 is the expected one;
#   - both native libraries are inside (arm64-v8a, armeabi-v7a) and, for a
#     release, carry no debug info;
#   - the activity is landscape only (sensorLandscape = 6).
# Needs ANDROID_HOME with build-tools (apksigner, aapt2). Prints only public
# data (package, version, certificate digests), never a secret.
set -euo pipefail

apk=${1:?usage: verify-apk.sh <file.apk> release|debug [cert-sha256]}
kind=${2:?usage: verify-apk.sh <file.apk> release|debug [cert-sha256]}
expect_cert=${3:-}
case "$kind" in release|debug) ;; *) echo "::error::kind must be release or debug"; exit 1 ;; esac

root=$(cd "$(dirname "$0")/.." && pwd)
bt=$(ls -d "${ANDROID_HOME:?ANDROID_HOME is not set}"/build-tools/* | sort -V | tail -1)
aapt2="$bt/aapt2"
apksigner="$bt/apksigner"
fail() { echo "::error::$apk: $*"; exit 1; }

want_version=$(grep -m1 -oE '^version = "[^"]+' "$root/Cargo.toml" | cut -d'"' -f2)
badging=$("$aapt2" dump badging "$apk")
pkg=$(sed -n "s/^package: name='\([^']*\)'.*/\1/p" <<<"$badging")
vname=$(sed -n "s/.*versionName='\([^']*\)'.*/\1/p" <<<"$badging")
vcode=$(sed -n "s/.*versionCode='\([^']*\)'.*/\1/p" <<<"$badging")
echo "package=$pkg versionName=$vname versionCode=$vcode kind=$kind"
[ "$pkg" = "com.atlasdesign3d.atlas3d" ] || fail "package id is '$pkg'"
[ "$vname" = "$want_version" ] || fail "versionName '$vname' is not the workspace version '$want_version'"

manifest=$("$aapt2" dump xmltree --file AndroidManifest.xml "$apk")
# `aapt2 dump badging` prints an «application-debuggable» line only when the
# manifest says android:debuggable=true.
if grep -q '^application-debuggable' <<<"$badging"; then debuggable=true; else debuggable=false; fi
echo "debuggable=$debuggable"
if [ "$kind" = release ] && [ "$debuggable" = true ]; then fail "a release APK must not be debuggable"; fi
if [ "$kind" = debug ] && [ "$debuggable" = false ]; then fail "the internal debug APK is expected to be debuggable"; fi
# 6 = sensorLandscape (aapt2 prints «=6», older aapt «=(type 0x10)0x6»).
grep -E 'screenOrientation\(0x0101001e\)' <<<"$manifest" | sed 's/^ *//' || true
grep -qE 'screenOrientation\(0x0101001e\)=(6|\(type 0x10\)0x6)([^0-9a-fx]|$)' <<<"$manifest" || fail "the activity is not landscape only (sensorLandscape)"
echo "orientation=sensorLandscape"

certs=$("$apksigner" verify --verbose --print-certs "$apk" 2>&1) || { grep -v '^WARNING' <<<"$certs" | head -20; fail "apksigner verify failed"; }
# Public data only (scheme results, certificate subject and digests). The
# signer is named «Signer #1», «Signer (minSdkVersion=…)» or similar
# depending on the build-tools version, so match on the field name.
grep -E '^Verified using' <<<"$certs" || true
grep -iE 'certificate (DN|SHA-256 digest)' <<<"$certs" | sed 's/^ *//' | sort -u || true
digests=$(sed -nE 's/.*[Cc]ertificate SHA-256 digest: *//p' <<<"$certs" | tr -d ' :\r' | tr 'A-F' 'a-f' | sort -u)
cert=$(head -1 <<<"$digests")
dn=$(sed -nE 's/.*[Cc]ertificate DN: *//p' <<<"$certs" | head -1)
if [ -n "$digests" ] && [ "$(wc -l <<<"$digests")" -gt 1 ]; then
  fail "the APK has more than one signing certificate"
fi
if [ -z "$cert" ]; then
  echo "apksigner output (first lines, public):"
  grep -v '^WARNING' <<<"$certs" | head -20
fi
[ -n "$cert" ] || fail "no signer certificate"
if [ "$kind" = release ]; then
  case "$dn" in *"CN=Android Debug"*) fail "a release APK is signed with the Android debug key" ;; esac
fi
if [ -n "$expect_cert" ] && [ "$cert" != "$(tr 'A-F' 'a-f' <<<"${expect_cert//:/}")" ]; then
  fail "signing certificate $cert is not the official one ($expect_cert)"
fi

tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
for abi in arm64-v8a armeabi-v7a; do
  unzip -q -o "$apk" "lib/$abi/libatlas3d.so" -d "$tmp" || fail "lib/$abi/libatlas3d.so is missing"
  so="$tmp/lib/$abi/libatlas3d.so"
  size=$(stat -c %s "$so")
  if readelf -S "$so" | grep -q '\.debug_info'; then dbg=yes; else dbg=no; fi
  echo "lib/$abi/libatlas3d.so size=$size debug_info=$dbg"
  if [ "$kind" = release ] && [ "$dbg" = yes ]; then fail "lib/$abi/libatlas3d.so still has debug info"; fi
done
echo "OK: $apk is a valid $kind APK ($vname, cert $cert)"
