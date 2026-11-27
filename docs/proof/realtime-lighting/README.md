# Issue 15: opt-in realtime raster lighting

Built by GPT-6.1 Sol, version 0.3.1. No ray tracing, renderer replacement or new Rust dependency.

## What changed

Material Preview and exported images share a single sun/spot depth map with 3×3 PCF filtering, slope bias and per-object cast/receive switches. The primary light is saved by object identity, not selection order. Alpha textures use a 0.5 cutout threshold in the shadow pass; translucent objects do not cast opaque shadows. Video and particles retain their existing rendering paths and do not cast shadows.

SSAO reconstructs view-space positions and normals from depth, runs at half resolution and uses a depth-aware upsample. A radial depth-mask pass supplies screen-space main-light shafts. Both need the Look master switch on. Sky lighting adds Z-up horizon/zenith/sun colors, roughness-dependent environment reflections and a visible background. The same panorama illuminates and reflects from materials. PNG/JPEG panoramas use the existing texture loader, embedding policy, desktop picker and Android browser; rotation and intensity are saved.

All new effects default off. Lighting quality is saved in the scene and shared by viewport/export: Low 512px/4 AO samples, Medium 1024px/8, High 2048px/16. Shadow targets are reused, recreated when quality changes, and destroyed with the renderer. AO targets follow the existing post-processing resize/eviction cleanup. Unsupported depth FBOs omit shadows; unsupported post FBOs use the existing plain-render fallback. Texture size is bounded by the device limit.

## Manual checks

1. Open a scene with a plane, a cube above it, and a metallic sphere. Switch the viewport to Material Preview (shading menu → Material).
2. Properties → Render (camera icon) → Look → Realtime lighting → Soft shadows. Expect a shadow on the plane. Choose a sun or spot in the light list; reorder/select other objects and expect that same light to remain the source.
3. Select the cube → Properties → Object → Cast shadows: off removes its shadow. Select the plane → Object → Receive shadows: off removes shadowing on the plane.
4. Render → Look → Realtime lighting → Ambient occlusion. Expect darker contacts around the cube and sphere; radius controls their spread.
5. Enable Sky lighting. Change Horizon, Zenith, Sun color, Sun size and Environment strength. Expect both background and metallic reflection to change. F3 → Load panorama… selects PNG/JPEG; Sky rotation rotates the picture and reflection together. Remove panorama restores the gradient.
6. Enable Light shafts with the main sun in front of the camera, near the top of the frame and partly occluded. Expect radial shafts from unoccluded background; a light behind the camera produces none.
7. Save/reopen and export PNG. Settings and chosen light persist; the same view and lighting quality produce the same lighting. Resize the viewport and export at another size; effects should remain intact. Toggle all effects off to recover the previous scene appearance.

## Reproduce the real GPU proof

On Linux with EGL development libraries and a desktop/GLES driver:

```sh
cargo test -p atlas3d --features gpu-proof realtime_lighting_gpu_proof -- --ignored --nocapture
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features gpu-proof -- -D warnings
```

The optional test creates surfaceless EGL contexts, compiles and draws on desktop GL and GLES, writes actual 640×360 offscreen PNGs under `/tmp/atlas-lighting-proof`, checks nonzero pixel differences per effect, cast/receive switches, deterministic repeat export, matching viewport/export post targets, and resize/destruction without GL errors. No user scene or window is involved. `glslangValidator` also checks every shader in both languages in the ordinary test suite.

## Limits

- SSR is deliberately unsupported; reflections show the sky/panorama, not nearby objects. No ray tracing.
- This is one bounded shadow map, without cascades or point-light shadows. Shadow distance can crop large scenes. Only the first eight rendered lights participate.
- SSAO and shafts are screen-space approximations. Shafts require visible background; they do not simulate participating media or offscreen occluders. Glass does not cast colored/translucent shadows.
- Environment reflections approximate roughness by blending directional and normal samples; there is no prefiltered HDR cubemap convolution. The reused picker supports PNG/JPEG, not HDR files.
- Mobile Medium performance still needs a real device measurement. Desktop GLES proof is not a phone test.
- `mise` is absent. Mandated Cargo checks replace `mise run check`. GitHub Actions runners are blocked by account billing, per the task context.
- Android APK build was attempted with installed SDK/NDK 28.2.13676358. Existing `android.rs` JNI 0.22 API errors (lines 54, 74–76, also present in origin/main) block compilation before an APK is produced. No phone claim.

## Captured result

`before.png` and `after.png` are actual offscreen exports from the synthetic test above (plane, cube occluder, reflective sphere). Full GL/GLES output is in `gpu-proof.txt`. Both contexts reported zero GL errors and identical effect pixel counts: shadows 24,962; environment 230,400; AO 20,051; shafts 227,840 (out of 230,400 pixels). Cast/receive switches, repeat export, same-settings viewport/export targets, and resize/destruction assertions passed.

GPU: NVIDIA RTX 3060, driver 620.70.06; desktop context 3.3, GLES context 3.2. Single 640×360 effect captures including CPU submission and readback took 3.48–4.57 ms after first capture; all effects 4.06 ms desktop / 4.01 ms GLES. First captures were 23.85 / 15.58 ms. These are noisy single captures, not isolated GPU timings or a mobile performance benchmark.

Workspace checks: 435 core tests + 24 application tests passed; workspace Clippy and the optional GPU-proof feature Clippy passed with `-D warnings`.
