# Weight brushes, expressions and imported clip baking (#34)

Built with GPT-6.1 Sol. No new dependencies. Version 0.3.3.

## Check in the app (English / Spanish)

1. Import a rigged GLB/FBX, select its mesh, open Properties → Data → Skinning.
   Pick **Weight bone**, click **Paint Bone Weights** (F3 also finds this command).
   The app enters mesh Edit Mode. Vertices show blue at zero, green halfway,
   red at one. Material rendering is unchanged; this is a depth-tested dot overlay.
2. Choose **Weight Brush: Add / Subtract / Smooth / Set**. Set Radius (mesh-local
   units), Strength, Normalize weights and Mirror X. The existing Weight slider is
   the Set target. Drag one finger or the left mouse button over the visible mesh.
   Middle/right drag, Alt-drag or two-finger pinch navigates. Pinch cancels the
   pending stroke; Escape cancels it; release records one undo step. Ctrl-Z restores
   the weights. Numeric selected-vertex Assign/Remove remains available.
3. Adjust facial bones in Pose Mode and shape sliders under Data → Shape Keys.
   Back on the mesh, Data → Facial Expressions → enter **Smile** →
   **Save Facial Expression**. Change the sliders, then tap **Smile**: the saved
   bone and shape values return. Missing/ambiguous channels are listed in a toast.
4. Save that model in **My Models**, open another project, and insert the library
   model. Its expressions are retained. With a second rigged model selected, use
   **Copy Expressions from Model** and choose the library model. Tap the preset.
   Exact names win; otherwise unique namespace-free case-insensitive names match.
   Unmatched channels keep their current values. Rig/shape order may differ.
5. Select the imported armature, open **Actions (NLA)**, choose the named imported
   clip and click **Bake Imported Clip to New Copy**. New objects with **Baked**
   names appear. Their bone keys are editable in the cut (timeline), and their
   sampled actions are also saved. The source objects, source keys and imported
   clip entries remain unchanged. Copied skins link to the copied armature.

## Scope and limits

- Paint operates on rest geometry in mesh Edit Mode, on visible vertex positions;
  it does not paint through occluders, even with x-ray enabled. The radius is local
  to the mesh. Ray normals use inverse-transpose transformation for nonuniform scale.
- Smoothing uses existing mesh-edge neighbors and a pre-dab snapshot. Normalization
  redistributes other bone influences only on affected rows. Untouched zero rows
  remain zero; painting a previously zero row gives the selected bone full influence
  when normalization is on. With normalization off, weights may sum below/above one.
- Mirror uses local X-reflected positions within a small tolerance and conventional
  `.L/.R`, `_L/_R`, `Left/Right` names. Missing counterparts are skipped. Central
  vertices are painted once. Arbitrary asymmetric topology and unnamed side rigs
  are not automatically retargeted. Duplicate coincident seam vertices can require
  a second dab. This is vertex painting, not a texture heat-map replacement.
- Presets contain all captured rig pose channels and shape values, not an anatomical
  facial-bone classifier. They preserve current authored shapes and rest matrices.
  Cross-project transport uses the existing model library; no new external format.
- Bake samples each integer frame from zero through the clip's rounded-up last frame,
  with linear interpolation between samples. It copies the selected rig hierarchy
  and attached skins, including matching imported morph channels. It is not a
  promise of subframe interpolation parity, physics baking or Unity-wide parity.
  Takes longer than 100,000 frames are refused to bound memory usage.
- Visibility checks use CPU raycasts; very dense meshes can be slow. Android and
  physical touch hardware require device verification. Existing sculpt masks are
  left intact; this delivery does not replace the sculpt-mask system.

## Local proof

`cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`.
Tests cover all four operations, geometry/name mirroring, row normalization including
zero rows, occlusion eligibility, scene undo, library persistence and bone+shape
name mapping between reordered models. The bake test compares all matrix components
at every sampled frame and verifies unchanged source JSON and original clip entries.

Developer captures: `ATLAS_SETUP=weights` and `ATLAS_SETUP=expressions` with
`ATLAS_SHOT=/absolute/path.png cargo run -p atlas3d` use the existing screenshot
harness. The expression setup saves Smile/Rest and reapplies Smile before capture.
