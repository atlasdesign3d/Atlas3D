# ATLAS 3D (Rust)

Lightweight 3D modeling and animation app, rewritten in Rust from the Unity
version. Eleven UI languages (English and Spanish complete; the rest partial, falling back to English). Workflow inspired by Blender, with every command
reachable from a visible button, a menu, the search box (**F3**) and a shortcut.

> ATLAS 3D is not affiliated with the Blender Foundation. No Blender code is used.

## Run

```bash
cargo run --release -p atlas3d            # open the app
cargo run --release -p atlas3d -- file.atlas
cargo test --workspace                    # core tests (no GPU needed)
```

Linux needs `libxkbcommon`, `libgtk-3` and Wayland/X11 dev packages to build.

## Android (APK)

```bash
cargo install cargo-apk --version 0.10   # once
export ANDROID_HOME=$HOME/Android/Sdk ANDROID_NDK_HOME=$ANDROID_HOME/ndk/28.2.13676358
cargo apk build --lib -p atlas3d        # debug-signed APK at target/debug/apk/atlas3d.apk
```

New Android scenes and projects start empty. In Sculpt Mode, drag the background
with one finger to orbit; drag the mesh to sculpt. The center of the transform
gizmo moves the selection freely in the view plane. Enable **Multi** in the
mobile tool rail to add or remove vertices, edges or faces from the selection.
Tap **Z** in the mobile top bar to open the shading menu (Wireframe, Solid and
Material Preview).

Needs the Android SDK (a platform + build-tools), NDK 28, and the
`aarch64-linux-android` / `armv7-linux-androideabi` Rust targets. CI
builds two APKs: `ATLAS3D-Android-DEBUG-interno` (debuggable, internal tests
only, never published) and `ATLAS3D-Android-release` (optimized, signed with
the official key from the repository secrets); see
[docs/android-release.md](docs/android-release.md). On the phone, files
live in the app's own storage and are picked with an in-app browser
(native file dialogs don't exist on Android), so no storage permission
is needed.

## What is in it

| Area | Features |
|---|---|
| Viewport | Orbit / pan / zoom (mouse, trackpad, touch), navigation gizmo with clickable axes and zoom/pan/camera buttons, front/right/top views, ortho, camera view with render frame, grid, 3D cursor, Wireframe / Solid / Material Preview, X-Ray, orange selection outline |
| Objects | Cube, plane, grid, circle, UV/ico sphere, cylinder, cone, torus, Bezier/path/circle curves, 3D text, point/sun/spot lights, camera, empty; select (click, Shift, box), duplicate, delete, hide, join, parent, apply transform, origin to geometry, smooth/flat shading, 3D cursor snapping, convert to mesh |
| Scene panel | Collections (nested; hide in viewport / render, exclude), move objects with **M** or drag & drop, drag onto an object to parent, rename with F2 or double-click, filter box, long-press / right-click menus, linked duplicates (**Alt+D**, shared mesh), collection instances, select parent / children (`[` `]`, **Shift+G**) |
| Transform | Move / Rotate / Scale gizmo, Blender-style G/R/S with X/Y/Z axis lock, typed values, Ctrl snapping, Esc/right-click cancel |
| Edit Mode | Vertex / face select, extrude (along normal), inset, subdivide, merge (center / by distance), fill, flip/recalculate normals, delete, select linked, add shapes into a mesh |
| Modifiers | Subdivision Surface (Catmull-Clark), Mirror, Array, Solidify, Smooth, Displace, Wave (animated), Twist, Triangulate — reorder, toggle, apply |
| Materials | Dedicated editor (Alt+M) with rotating sphere/cube/plane preview, HSV + HEX color; metallic, roughness, pure emission and bump; local material library with portable maps; 10 seamless procedural patterns for color/relief/emission; keyed opacity and UV repeat/offset |
| UV & sculpt | Per-face UVs, unwrap (smart/box/planar/cylindrical/spherical), UV editor, sculpt mode (draw, smooth, grab, inflate, flatten, mask) |
| Animation | Keyframes for location / rotation / scale / color / light power / camera FOV / shake, auto keying, 7 interpolations, timeline with draggable keys, Graph Editor (F-curves per property, move keys and Bezier handles, interpolation per key, frame all/selected, mouse and touch zoom/pan), onion skinning (ghosts before/after, step or keyframes, selected only), playback, timeline sounds |
| Rigging | Armatures and bones (add, extrude, parent), Pose Mode with bone keyframes, automatic skin weights + CPU skinning, IK chains (CCD), animatable shape keys, imported glTF/FBX/.blend skins |
| Camera | Procedural, repeatable camera shake (Handheld / Walking / Earthquake / Explosion) with keyframeable intensity and speed, Look At and Follow (with offset) for cameras and objects — added at playback/render time, keys untouched |
| Render | PNG image, PNG sequence, GIF or MP4 (external ffmpeg) from the scene camera, supersampled, transparent background option |
| Files | `.atlas` scenes (JSON), import OBJ / STL / PLY / glTF / GLB / FBX / Blender / Prisma3D / Source MDL / Blockbench, export GLB / OBJ / STL, drag-and-drop, recent files, auto-save + recover |
| glTF animation | GLB export keeps parents, cameras, lights (`KHR_lights_punctual`) and location / rotation / scale animation (sampled per frame); options: selection only, apply modifiers, include animation, frame range. glTF/GLB import brings the same back (first clip) |
| Scripting | Embedded Rhai scripts (editor with Alt+P, console), add-ons folder with menu/F3 commands and on/off in Preferences — see [docs/scripting.md](docs/scripting.md) |
| UX | Welcome screen, command search, keyboard shortcut list, undo/redo with names, confirm before losing work, touch mode, interface size, dark/light theme |

## Layout

| Path | What |
|---|---|
| `crates/atlas-core` | Scene, mesh, modifiers, animation, undo, file formats, translations. No GUI; unit-tested. |
| `crates/atlas-core/src/lang.txt`, `lang/<code>.txt` | `lang.txt` is `English§Español` (master list; new UI text goes here). Other languages: `lang/<code>.txt`, same format, partial is fine. |
| `apps/atlas3d` | The app: `actions.rs` (all commands), `viewport.rs`, `render.rs` (OpenGL), `panels.rs` (UI) |
| `.agents/skills`, `.claude/skills` | Agent skills from [t3dotgg/tstack](https://github.com/t3dotgg/tstack) (MIT) |
| `.github/workflows/ci.yml` | Tests + Linux / Windows / macOS builds |

## Not ported yet from the Unity version

NLA.

## License

The ATLAS 3D Rust source code is licensed under the [GNU General Public
License, version 3](LICENSE). Third-party materials retain their own licenses
and notices.
