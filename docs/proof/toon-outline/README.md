# Issue 16 — artistic materials and inverted hulls

Built with GPT-6.1 Sol. Version 0.3.2, stacked on realtime-lighting PR #83. No new dependency or ray tracing.

Material Inspector and Material Editor share English/Spanish controls for bands (2–8), shadow threshold/softness/color, anime rim and hard shaped highlight, poster color quantization, outline color/width (0–8 physical render pixels) and silhouette masking. F3 → Cartoon preset / Anime preset / Poster preset applies only artistic settings to selected objects; material textures, emission, normal maps, opacity and prior lighting toggles remain in place. The existing material library saves these fields with the material. Legacy mode retains the original toon boolean and defaults to no artistic outline.

Artistic outlines use back-facing expanded geometry, smooth vertex normals and projected screen-space normal direction. They are depth tested and included in final images independently of orange selection overlays. Silhouette-only masks the visible original surface per object; disabling it permits interior hull strokes. Negative object scale flips winding. Fully translucent objects omit hulls; texture alpha below 0.5 is cut out in the hull pass. No additional shader program, render target or texture sampler is allocated.

## Reproduce

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features gpu-proof -- -D warnings
ATLAS_LIGHTING_PROOF=/tmp/atlas16-proof cargo test -p atlas3d --features gpu-proof realtime_lighting_gpu_proof -- --ignored --nocapture
ATLAS_SHOT=/tmp/atlas16-material.png ATLAS_SETUP=material-editor,material,toon ATLAS_LANG=es cargo run -p atlas3d
```

The optional EGL harness retains PR #83 lighting checks and adds style pixel differences, deterministic export, outline-only change, omission on transparent objects, texture influence under legacy/cartoon/anime/poster, and 4px hull widths at two distances with perspective/orthographic projection. The application screenshot setup checks preset undo/redo and scene JSON roundtrip with an embedded checker texture.

## Where to check

Select a mesh → Material properties → Artistic shading, or F3 → Material Editor. Choose Anime; expect hard colored shade, rim, and dark contour around the textured object. Change Outline pixels and its color. Toggle Silhouette only on a concave mesh to compare interior strokes. Export PNG; the artistic contour remains without the orange selection stroke. Undo restores the previous material; save/reopen retains settings. On a narrow display the Material Editor stacks preview above its scrolling controls.

## Limits

An inverted hull needs closed, consistently wound geometry; open planes and nonmanifold meshes cannot promise a closed contour. Smooth-normal expansion is approximate at sharp corners, grazing angles and intersections. Physical output pixels mean an export at a different resolution retains the requested pixel width rather than scaling it with resolution. Partial texture alpha uses the 0.5 hull cutoff; translucent glass omits the outline. Rim/specular shapes are bounded raster approximations, not painted highlight masks. No halftone/paper effects are added by this issue. Real phone performance and APK testing remain unverified. GitHub Actions billing blocks hosted runners per task context. `mise` is absent, so the mandated Cargo checks replace `mise run check`.

## Captured GPU results

On NVIDIA RTX 3060 / driver 620.70.06, desktop GL 3.3 and GLES 3.2 both passed. Cartoon/anime changed 77,012 / 77,013 pixels; poster counts are in `gpu-proof.txt`. The outline-only test changed 1,722 color channels. Requested 4px outlines measured exactly 4 dark pixels at the middle silhouette on both projections at camera distances 5 and 10, on both APIs. Texture influence (all four modes), transparent outline omission, repeat export, PR #83 lighting, resizing and destruction checks passed without GL errors. Images are actual offscreen renders of synthetic meshes, not phone screenshots.

`android-build.txt` records the fresh APK attempt: `android.rs:54` E0308 (`JavaVM::from_raw` returns `JavaVM`, not `Result`), line 74 E0277 (`?` on `JavaVM`), line 75 E0599 (`attach_current_thread`), line 76 E0061 (`JObject::from_raw` now requires an environment). These baseline JNI errors block an APK before testing this feature on a phone.
