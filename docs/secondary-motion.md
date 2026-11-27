# Secondary motion (#22)

Built with GPT-6.1 Sol. No new dependencies. Z is up.

Unity parity subset: `AtlasApp.Rig2.cs/BakeSpring` chain secondary motion,
`AtlasApp.World.cs/BuildCloth` deformable grids with top/left edge holds, and
frame-based playback/baking. This is physical Verlet cloth, **not** a port of
`WaveCloth`'s artistic sine/noise waves or its flag/cape/curtain presets.
Issue #22 additionally requires sphere/capsule/floor collision. The existing
rigid/joint/field/softbody/fluid implementation and bake command remain intact.

## Try it

- Spring: add an armature, extrude a chain in Edit Mode, return to Object/Pose
  Mode, select its root bone. F3 → Enable Spring Chain. Data properties show
  Spring Bone and per-bone Stiffness, Damping, Gravity. Disable individual
  bones to keep their animated pose. Bone heads and hierarchy remain attached;
  length is constrained. Animate the armature or parent, then scrub/play.
- Cloth: use a subdivided mesh (at most 2000 vertices). F3 → Enable Cloth.
  Object properties → Secondary Motion: adjust stiffness/damping/gravity,
  edit comma-separated pin indices, or Pin top edge / Pin left edge. Use a
  vertical grid for a cape/curtain or flag. Pin indices outside the mesh are
  ignored. Pinned vertices follow the object's animation even inside colliders.
- Collision: F3 → Add Cloth Collider. Move the helper with normal transform
  tools. Object/Data properties → Secondary Motion: Radius and Capsule length
  (zero is sphere). Its local segment follows the object's transform;
  nonuniform scale uses the largest axis for a conservative radius. Scene
  Physics ground enables the Z=0 floor. These explicit cloth colliders are
  separate from existing rigid-body colliders.
- F3 → Bake Secondary to Copies. New named cloth objects carry vertex caches;
  new armatures carry rotation keys and copies of their bound meshes. Original
  objects, meshes and actions are unchanged. Hide the originals to compare.
  Undo restores the pre-bake scene. Save/reopen preserves parameters and caches.

EN/ES labels use the app language setting. The same commands are available in
F3 search on desktop and the command search on touch layouts.

## Limits and verification

Simulation replays from Scene frame_start for each sample, independently of
scrub order. At least 120 substeps/second (up to 240 at high FPS), eight cloth
constraint iterations, maximum 14400 steps per sample, 256 bones, 2000 cloth
vertices, and 600 inclusive frames per bake. Long replays/bakes are synchronous;
keep ranges short on phones. Error text is shown in cloth properties or a bake
toast. No self collision, friction, cloth tearing, aerodynamic forces, or spring
collisions. Cloth needs an unskinned mesh without softbody/fluid. Pins override
collision. Overlapping incompatible colliders may need repositioning. Cloth
caches sample integer frames; fractional baked playback uses the existing
nearest-frame cache policy. Live cloth precedes skin/modifiers; unskinned
cloth is required. Spring solves start from animated IK, then secondary motion;
baked copies remove IK and spring simulation, retaining source IK untouched.

Capture synthetic controls/result:
`ATLAS_SHOT=/tmp/atlas22-secondary.png ATLAS_SETUP=secondary ATLAS_LANG=es cargo run -p atlas3d`

Required checks:
`cargo test --workspace`
`cargo clippy --workspace --all-targets -- -D warnings`

Tests cover initial/interior/end/fractional/out-of-order/repeated samples,
rest stability and chain lengths, pins and sphere/capsule/floor finite collision,
copy-only bake, sample equality, save/reopen, undo and limits. Android compilation
requires the native Android toolchain; desktop checks do not establish that.
