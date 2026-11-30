# Android picker launch / 0.3.12

Report: opening the mobile file picker fails before a model is selected.
The requested version is 0.3.12; the mobile Z button opens the existing shading
pie action (`Act::PieShading`), matching the desktop shortcut.

## Reproduction and cause

Baseline: 0.3.11 at main commit 2a3d34f, optimized ARM64 APK. Android 15/API 35
Google APIs x86_64 emulator, with its ARM64 translation support; SwiftShader,
read-only AVD session. No physical phone was connected.

Home → Import Model → Pick with the system picker failed before DocumentsUI
opened. The emulator process stayed alive and displayed a caught Java exception:

```
Attempt to invoke virtual method 'boolean java.util.ArrayList.contains(java.lang.Object)'
on a null object reference
android.animation.AnimationHandler.addOneShotCommitCallback(AnimationHandler.java:316)
com.atlasdesign3d.atlas3d.AtlasBridge.pick(AtlasBridge.java:30)
```

[Baseline screenshot](before.png).

The embedded dex calls `Activity.runOnUiThread` at that line. In
android-activity 0.6.1, init_android_main_thread initializes ndk-context using
get_application and a global reference to Application. Passing that Context as
an Activity violates the Java method's argument type and permits invalid virtual
dispatch. The user's process-terminating crash was not reproduced as such on
this emulator; the picker launch failure and the invalid argument were verified.

## Change

Activity-only JNI now takes the actual activity from a cloned AndroidApp handle,
held for the whole call. A runtime Activity type check rejects invalid references
before passing them to Java. The handle is installed at android_main entry and
released after the event loop returns. The picker and microphone permission
paths share it. The framework Application context remains untouched.

The version bump changes atlas-core/atlas3d workspace versions only; the
unrelated xcursor 0.3.11 lockfile dependency is unchanged. Existing scene files
and project formats are unchanged.

## Regression procedure

Use an emulator or device and a small OBJ fixture in Downloads:

1. Open Import Model and the system picker; verify DocumentsUI opens and Atlas
   remains alive. Cancel/back and verify the editor resumes.
2. Repeat picker launch and select the OBJ. Verify geometry appears and the
   selected object can be framed. Repeat open/cancel after importing it.
3. Tap Z on the mobile top bar. Verify the shading pie opens; select a shading
   mode and verify the editor still responds.
4. Check landscape layout at normal and increased UI scale. Verify the Z button
   remains reachable through the existing wrapping bar and keeps the existing
   minimum touch target.

## Results

- Android ARM64 `cargo check -p atlas3d --lib --target aarch64-linux-android`: passed.
- `cargo test --workspace`: 773 passed, 1 intentional profiling test ignored.
  The initial shell invocation returned 143 after printing completed test results;
  the cached rerun completed with exit status 0 and all tests passed again.
- `cargo clippy --workspace -- -D warnings`: passed.
- Android strict Clippy initially flagged a redundant null-reference borrow
  (fixed) and existing `selftest.rs` thread-local macro warnings, even though
  its initializers already use const blocks. The target check passed with
  `-D warnings -A clippy::missing_const_for_thread_local`. Unqualified Android
  strict Clippy remains limited by those existing macro warnings.
- `git diff --check`: passed. Whole-repository rustfmt differences were already
  present before this patch; no mass formatting was applied.
- The 0.3.12 ARM64 debug APK was installed on the API 35 emulator. The Android
  package version name/code are 0.3.12 / 16777996.
- System picker open and cancel passed repeatedly. DocumentsUI was the resumed
  activity while the Atlas process stayed alive (PID 4300 in this session).
- The 149-byte [OBJ fixture](picker-smoke.obj) imported through the system
  picker: 1 object, 8 vertices, 6 faces, 12 triangles. Importing it again yielded
  two objects; opening/cancelling the picker afterwards preserved both objects
  and their visible geometry. The Android crash buffer stayed empty.
- The mobile Z button opened the shading pie, and choosing Solid worked.
  The button/menu remained reachable at UI scales 1.00 and 1.35 using the
  existing 44-point-minimum touch button sizing and wrapping toolbar.

[Picker opened](picker-open.png), [imported OBJ](imported-obj.png),
[objects after cancellation](after-cancel.png), [Z shading menu](z-menu.png),
[Z menu at 1.35 scale](z-menu-scale-1.35.png).

Physical phones, other Android API levels, desktop GUI layout, microphone
permission UI/recording and save-picker launch were not tested. No performance
or universal Android crash-fix claim follows from the emulator reproduction.

The optimized universal release APK was also built with `cargo apk build
--release --lib -p atlas3d` using NDK 28.2.13676358. It contains ARM64 and ARMv7,
reports version 0.3.12 / 16777996, is not debuggable, and its v2/v3 signatures
verify with the existing local Android Debug certificate. After installing this
release APK on the same emulator, picker open/cancel passed again, the Atlas
PID remained 5381, and the crash buffer stayed empty. ARMv7 was compiled but
not runtime-tested. This is a local review build, not a Play Store publication.
