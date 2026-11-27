# Animation exchange (#23)

Version 0.3.2. Built with GPT-6.1 Sol. No new dependencies.

Use the existing Import command (also available through F3) for GLB/glTF or FBX.
Imported takes appear in the existing Actions (NLA) controls in Object properties.
The first take supplies the default object animation; all takes remain available
as named actions. Import appends objects and never edits existing objects/files.
Export GLB uses the existing export dialog. Selecting a skinned mesh also includes
its armature. Imported take names are written alongside the sampled Scene clip.

GLB carries hierarchy, cameras, punctual lights, textures, object/bone animation,
skins, inverse bind matrices, morph names/default weights and animated weights.
Every skin influence is retained in JOINTS_n/WEIGHTS_n sets. Mesh attributes,
weights and morph deltas share the exact vertex split map. Animated weights can
be negative or greater than one. Rig rest matrices and mesh-to-joint bind matrices
have serde defaults, so older project files still load. Import retains raw node
identities; exported object nodes carry atlasNodeId in extras.

All three animated scene writers sample Scene::sample_animation from an authored
copy. GLB samples each frame with quaternion hemisphere continuity. FBX/USD keep
their existing frame limits and format features. No writer changes the source.

## Explicit format limits

- Live GLB skin/morph export requires stable topology. The application's checked
  export reports an error when Apply modifiers would evaluate modifiers, reduction
  or soft-body vertices on a deformable mesh. Disable Apply modifiers, or bake a
  separate copy. The compatibility byte-returning writer leaves modifiers out on
  live deformation and records atlasWarning in node extras.
- Legacy Atlas skins without inverse_bind retain their dynamic mesh-to-armature
  behavior through separate sampled binding joints. Imported skins retain fixed
  inverse binds. Unweighted vertices use an identity binding to the mesh node.
- Morph POSITION deltas are supported. Morph normal/tangent deltas, glTF material
  animation extensions and non-triangle primitives are not supported. As before,
  joined glTF primitives use the first material. Bone animation is sampled at scene
  frame boundaries; subframe interpolation is an approximation of the source.
- FBX takes evaluate the existing parser's pivots, pre/post rotations, Euler order,
  geometric transforms, units and axes before conversion to Rust channels. The
  parser exposes scalar key times/values; interpolation is linear. FBX weighted
  animation-layer blending, cubic tangent metadata, special scale inheritance and
  SphericXYZ rotation are not implemented. FBX import keeps the existing parser's
  material/UV capabilities; this change does not add a native FBX bridge.
- GLB animation ranges are capped at 100,000 frames. The additive reader rejects
  longer channel durations, malformed accessor ranges and cyclic/deep hierarchies.
  Sparse morph accessors and MAT4 inverse binds are bounds checked.

## Proof and manual check

Run `cargo test --workspace` and
`cargo clippy --workspace --all-targets -- -D warnings`.
For numeric output use `cargo test -p atlas-core deformation_tests -- --nocapture`,
`cargo test -p atlas-core ascii_normals_uv_skin_anim_parsed -- --nocapture`, and
`cargo test -p atlas-core strip_only_omitted_parent -- --nocapture`.

The combined skin/morph fixture uses an oriented bind, a translated mesh and rig,
UV/flat-normal vertex splits, strip-only bone/shape/object channels, and shuffled
start/interior/end samples. It compares evaluated world-space geometry and checks
that source JSON is byte-identical. Other fixtures check six influences, named
clips, sparse morph bounds, topology errors and shared FBX/USD sampling.

Manual path: Import → choose GLB/FBX → Object properties → Actions (NLA) should
show the named imported takes. Play the cut to inspect the first take. Select the
mesh → Export GLB → import the result into a new project and compare placement,
shape and skeleton movement. Existing controls and their EN/ES translations are
reused; no new command or screen was added.

No executable Unity, Godot or Blender was available on PATH during implementation.
No game-engine or mobile-device validation is claimed.
