# Android update report

Work branch: `fix/android-touch-report`. These are source changes, not an
Android release or confirmation that the full report is resolved.

## Reporter clarification

Affected release: **0.3.11**. The reporter says the model becomes hidden;
loss of scene data has not been reported or confirmed. Phone model and Android
version are still unknown. Check whether the grid and Outliner entry survive,
and whether Frame Selected restores the view before classifying this as GPU
resource loss or camera/visibility state.

Source inspection: the model export path reads evaluated scene data and does
not explicitly hide the source objects. eframe 0.37 drops the Android window
and surface on suspend but retains its GL context. Context loss therefore
remains a hypothesis, not an established cause. No additional rendering fix
has been applied on the basis of this clarification alone.

## Implemented in this pass

- Reserve the gizmo center for free movement in the view plane, ahead of
  overlapping axis touch targets. Regression test covers center, axis and miss.
- Sculpt: a one-finger drag starting on the background orbits. Ownership stays
  with navigation until release, even when the finger crosses the mesh.
- Quick pie menu: use the interaction position when touch hover disappears on
  release; lifting in the center leaves the menu open for a separate tap.
- Android startup, New Scene and newly created projects use an empty scene.
  Existing files and the desktop starter scene are unchanged.

## Still open / requiring device reproduction

| Report | Next verification |
|---|---|
| Mesh sometimes does not deform; coarse edit movement | Reproduce on vertices/edges/faces, inspect evaluation cache and undo; compare snapping off/on |
| Scene disappears after export, backgrounding or window mode | Capture lifecycle and GL logs with success, cancellation and unsupported export; verify save/reopen |
| Flicker on resume/window changes | Test surface recreation, rotation and split screen on Android GPU |
| Edit gizmo failures beyond center targeting | Test transformed objects, pivots and all axes on device |
| Multiple component selection | Multi already exists; verify visibility in short landscape layouts and tap/box behavior |
| Modifier footer overlaps Android navigation | Measure device insets with gesture and three-button navigation |
| Polygon reduction ineffective | Test actual failing mesh; decimator protects boundaries/UV seams and is best effort |
| Hamburger menu jumps / selects while scrolling | Reproduce popup movement and touch scroll ownership |
| Noisy viewport modes | Identify shading mode, quality settings and GPU with reference images |
| Notifications obstruct interface | Check phone portrait, landscape and split screen |
| Lights/camera missing from Add | Inspect menu reachability and scroll clipping on affected layout |
| Import/render destination selection | Verify Android file picker/export workflow and URI grants |
| Resizable panels, world UI and project thumbnails | Evaluate available viewport space and interface scale on phone/tablet |
| Aspect ratio compatibility | Test portrait/landscape, cutouts, split screen and font scaling |

No physical Android device or interactive visual verification was available in
this pass. No FPS, frame-time or memory improvement is claimed. No merge,
push, PR, or deployment was performed during the initial investigation.
Subsequent integration and APK build status are reported with the PR.

## Validation

- `cargo check -p atlas3d --lib`: passed.
- `cargo check -p atlas3d --lib --target aarch64-linux-android`: passed using
  NDK 28.2.13676358 (API 23 clang, explicit `CC_aarch64_linux_android` and
  `AR_aarch64_linux_android`). This checks compilation, not an APK/device run.
- `cargo test -p atlas3d --lib modeling_input_tests`: 2 passed.
- `git diff --check`: passed.
- `cargo fmt --all -- --check`: reports repository-wide formatting differences,
  including untouched `build.rs` and `actions.rs`; no mass formatting applied.
- `cargo test -p atlas3d --lib`: all 34 tests passed, including GL33/GLES3
  shader compilation and the new gizmo regression.

## Additional report: large models

The reporter also reports excessive memory usage and insufficient resource
utilization. See [the investigation and synthetic measurement](large-model-memory.md).
Resource utilization and unbounded memory growth on Android remain unverified;
source-level retention/rebuild fixes are prepared on the same branch.

## 0.3.12 follow-up: picker launch

A new report narrowed import failure to opening the system picker, before file
selection. The bridge used the framework Application context as an Activity.
The 0.3.12 branch uses AndroidApp's actual activity handle (also for microphone
permissions), adds a mobile Z shading-menu button, and bumps the workspace
version. Android 15 emulator checks cover repeated picker open/cancel, two OBJ
imports and preservation of visible geometry after returning from the picker.
See [reproduction and validation](../proof/android-picker-0.3.12/README.md).
Physical-device behavior and the remaining reports above are still unverified.
