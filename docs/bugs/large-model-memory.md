# Large-model memory investigation

Branch: `fix/android-touch-report`. Source changes, not a shipped release.

## Findings and changes

1. Sculpt and vertex paint rebuilt `RenderMesh` on every viewport preparation,
   even when geometry had not changed. Each fresh Arc also caused a fresh GPU
   upload; the GPU cache retained several recent versions. A single-entry base
   mesh cache now reuses the render data until the mesh identity changes. Its
   weak source reference does not keep scene geometry alive or add a strong
   copy-on-write owner. `Arc::make_mut` also invalidates weak identities when
   the source has no other strong owners.
2. Undoing an import could leave an evaluated mesh for an object no longer in
   the scene. History jumps now clear evaluated/base/edit caches. Scene reset
   and low-memory cleanup also release base/edit data. Undo history itself is
   intentionally preserved: it owns snapshots up to the user's step limit.
3. Before viewport uploads, GPU meshes with no CPU/descriptor owners are freed,
   rather than retaining each obsolete animation/sculpt version for more frames.
4. Partial upload errors previously leaked a VAO when VBO creation failed, or
   triangle buffers when edge upload failed. Those error paths now release the
   resources already created. Driver allocation failure was not fault-injected.

These are confirmed source-level allocation/retention problems. They do not
establish the cause of every reported memory increase, low utilization, or
Android disappearing-model incident. Peak memory during active sculpting,
import parsing, modifiers, textures and undo history still needs device profiling.
No thread-pool or quality changes were introduced without profiling evidence.

## Reproducible CPU preparation measurement

Reference machine: Linux x86_64, Intel Core i7-7700K, 8 logical CPUs, 15,943 MiB
RAM. Cargo test profile (optimized dependencies/dev settings), no GPU context,
viewport resolution or shading. Grid 256 x 256, 65,536 quads / 131,072 triangles,
no textures, no modifiers, no edits. 24 preparations per fresh process. First
build is included, so the cached p99 includes cold preparation. Each run retains
four results to model the old GPU cache's completed-frame retention. This is a
synthetic preparation test, not an interactive FPS or Android benchmark.

Commands after `cargo test -p atlas3d --lib --no-run` (use the emitted test binary):

```bash
ATLAS_PROFILE_BASELINE=1 <test-binary> base_mesh_cache_profile --ignored --nocapture
<test-binary> base_mesh_cache_profile --ignored --nocapture
```

| Measurement | Rebuild every time (baseline) | Cached source |
|---|---:|---:|
| Mean preparation, ms | 21.9257 | 1.0062 |
| p95 preparation, ms | 24.9453 | 0.0002 |
| p99 preparation, ms | 29.3653 | 24.1471 |
| Unique retained render meshes | 4 | 1 |
| Payload capacity per render mesh, bytes | 23,592,960 | 23,592,960 |
| Process RSS at sample end, KiB | 127,608 | 39,332 |

RSS is a process snapshot, not an allocation counter or leak slope. GPU memory,
CPU/GPU utilization, interactive frame-time percentiles and sustained edit
behavior were not measured. No 240 FPS claim is made. Warm cache hits reuse an
Arc; active geometry edits still require rebuilding and uploading the mesh.

## Regression coverage

- Repeated idle access returns the same render allocation.
- An in-place source edit with no other strong source owner invalidates it and
  changes rendered triangles.
- Switching objects releases the replaced render allocation.
- Dropping source geometry is not prevented by the cache.
- Clearing the cache releases its rendered mesh.

Manual Android gate still required: import a large mesh; orbit and idle in
Sculpt/vertex paint; perform repeated strokes; undo/redo import and edits;
open another project; background/resume; export; save/reopen. Record RSS slope,
peak CPU/GPU memory and frame-time p95/p99 on the affected phone. Check rendered
geometry/colors and undo results alongside memory.

## Checks for this revision

- `cargo test -p atlas3d --lib`: 36 passed, 0 failed; 1 profiling test ignored
  in the default suite and executed separately for both measurements above.
- `cargo check -p atlas3d --lib --target aarch64-linux-android`: passed with
  NDK 28.2.13676358 / API 23 compiler and archiver overrides.
- `cargo clippy -p atlas3d --lib`: passed without warnings.
- `git diff --check`: passed.
- Full-repository formatting check from the preceding pass reports existing
  differences in untouched files; no repository-wide reformat was applied.
- No Android runtime, GPU allocation-failure injection, interactive visual or
  save/reopen verification performed. The initial investigation did not include a PR, merge, APK release or push;
  subsequent integration/build status is recorded with the PR.
