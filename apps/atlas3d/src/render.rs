//! OpenGL (glow) renderer for the 3D viewport and for final renders.
//! Works on desktop GL 3.3 and GLES 3 (Android).

use atlas_core::glam::{Mat4, Vec3};
use atlas_core::mesh::Mesh;
use glow::HasContext;
use std::collections::HashMap;
use std::sync::Arc;

/// Triangles ready for the GPU: position, face normal, smooth normal, UV,
/// and (only when the mesh has vertex colors) an RGBA color.
pub struct RenderMesh {
    pub bounds: Option<(Vec3,Vec3)>,
    pub tris: Vec<f32>,
    pub edges: Arc<Vec<f32>>,
    /// Floats per vertex in `tris`: 11, or 15 with colors.
    pub stride: usize,
    /// Stable GPU buffer identity for in-place `glBufferSubData` updates during
    /// interactive vertex painting (0 = immutable pointer-keyed mesh).
    pub stable_id: u64,
    /// Monotonic revision bumped when `tris` updates in place for `stable_id`.
    pub data_rev: u64,
}

/// Fast sRGB-ish (`c^2.2`) conversion using a 256-entry LUT with linear
/// interpolation (avoids 3x `powf(2.2)` per triangle corner during vertex paint).
#[inline]
fn srgb_to_linear_fast(c: f32) -> f32 {
    static LUT: std::sync::OnceLock<[f32; 257]> = std::sync::OnceLock::new();
    let lut = LUT.get_or_init(|| {
        let mut t = [0.0f32; 257];
        for (i, slot) in t.iter_mut().enumerate() {
            *slot = (i as f32 / 256.0).powf(2.2);
        }
        t
    });
    let x = c.clamp(0.0, 1.0) * 256.0;
    let i = (x as usize).min(255);
    let frac = x - i as f32;
    lut[i] + (lut[i + 1] - lut[i]) * frac
}

struct BaseMeshEntry {
    id: atlas_core::scene::ObjId,
    source: std::sync::Weak<Mesh>,
    rev: u64,
    topo: (usize, usize, usize, u64),
    /// Active weight-heatmap state `(bone_name, weight_rev)` when caching heatmap colors.
    weight_key: Option<(String, u64)>,
    render: Arc<RenderMesh>,
}

fn mesh_geom_sig(m: &Mesh) -> (usize, usize, usize, u64) {
    let sample = |v: Vec3| -> u64 {
        (v.x.to_bits() as u64)
            ^ ((v.y.to_bits() as u64).rotate_left(21))
            ^ ((v.z.to_bits() as u64).rotate_left(42))
    };
    let n = m.verts.len();
    let mut sig = u64::from(m.smooth);
    if n > 0 {
        sig ^= sample(m.verts[0]).rotate_left(3);
        sig ^= sample(m.verts[n / 2]).rotate_left(13);
        sig ^= sample(m.verts[n - 1]).rotate_left(29);
    }
    (n, m.faces.len(), m.tri_count(), sig)
}

/// One active sculpt/vertex-paint mesh. A weak source identity avoids retaining
/// scene data or forcing an extra copy on write while still detecting edits.
#[derive(Default)]
pub struct BaseMeshCache {
    entry: Option<BaseMeshEntry>,
    next_stable_id: u64,
}

impl BaseMeshCache {
    pub fn get(&mut self, id: atlas_core::scene::ObjId, source: &atlas_core::mesh::MeshRef) -> Arc<RenderMesh> {
        self.get_inner(id, source, false)
    }

    /// Fast path for interactive Vertex Paint: when geometry & topology are
    /// unchanged and vertex colors are present, updates only the 4 color floats
    /// without rebuilding normals, bounds, or edge HashSets, and preserves
    /// `stable_id` so the GPU updates via `glBufferSubData` even across `Arc::make_mut` clones.
    pub fn get_for_vpaint(&mut self, id: atlas_core::scene::ObjId, source: &atlas_core::mesh::MeshRef) -> Arc<RenderMesh> {
        self.get_inner(id, source, true)
    }

    /// Fast path for interactive Weight Painting: builds a stride-15 heatmap
    /// RenderMesh once and updates ONLY the 4 per-vertex color floats in-place
    /// via `stable_id` / `glBufferSubData` whenever weights or active bone change.
    pub fn get_for_weight_heatmap(
        &mut self,
        id: atlas_core::scene::ObjId,
        source: &atlas_core::mesh::MeshRef,
        skin: &atlas_core::rig::Skin,
        bone: &str,
        weight_rev: u64,
    ) -> Arc<RenderMesh> {
        let identity = Arc::downgrade(&source.0);
        let rev = source.rev();
        let m = source.get();
        let topo = mesh_geom_sig(m);
        if let Some(old) = &self.entry {
            if old.id == id && old.weight_key.is_some() {
                let same_weights = old
                    .weight_key
                    .as_ref()
                    .is_some_and(|(b, wr)| b == bone && *wr == weight_rev);
                if old.source.ptr_eq(&identity) && old.rev == rev && same_weights {
                    return old.render.clone();
                }
                if old.topo == topo && old.render.stride == 15 {
                    let mut tris = old.render.tris.clone();
                    let mut off = 0usize;
                    for f in &m.faces {
                        if f.len() < 3 {
                            continue;
                        }
                        for k in 1..f.len() - 1 {
                            for &ci in &[0, k, k + 1] {
                                let vi = f[ci] as usize;
                                let c = atlas_core::weights::heatmap_color(skin.weight(bone, vi));
                                tris[off + 11] = srgb_to_linear_fast(c[0]);
                                tris[off + 12] = srgb_to_linear_fast(c[1]);
                                tris[off + 13] = srgb_to_linear_fast(c[2]);
                                tris[off + 14] = c[3];
                                off += 15;
                            }
                        }
                    }
                    let updated = Arc::new(RenderMesh {
                        bounds: old.render.bounds,
                        tris,
                        edges: old.render.edges.clone(),
                        stride: 15,
                        stable_id: old.render.stable_id,
                        data_rev: old.render.data_rev.wrapping_add(1),
                    });
                    self.entry = Some(BaseMeshEntry {
                        id,
                        source: identity,
                        rev,
                        topo,
                        weight_key: Some((bone.to_string(), weight_rev)),
                        render: updated.clone(),
                    });
                    return updated;
                }
            }
        }
        self.next_stable_id = self.next_stable_id.wrapping_add(1).max(1);
        let mut built = RenderMesh::build_weight_heatmap(m, skin, bone);
        built.stable_id = self.next_stable_id;
        let render = Arc::new(built);
        self.entry = Some(BaseMeshEntry {
            id,
            source: identity,
            rev,
            topo,
            weight_key: Some((bone.to_string(), weight_rev)),
            render: render.clone(),
        });
        render
    }

    fn get_inner(&mut self, id: atlas_core::scene::ObjId, source: &atlas_core::mesh::MeshRef, vcolor_fast: bool) -> Arc<RenderMesh> {
        let identity = Arc::downgrade(&source.0);
        let rev = source.rev();
        let m = source.get();
        let topo = mesh_geom_sig(m);
        if let Some(old) = &self.entry {
            if old.id == id && old.weight_key.is_none() {
                if old.source.ptr_eq(&identity) && old.rev == rev {
                    return old.render.clone();
                }
                if vcolor_fast && old.topo == topo && old.render.stride == 15 && m.has_vcolors() {
                    let mut tris = old.render.tris.clone();
                    let mut off = 0usize;
                    for f in &m.faces {
                        if f.len() < 3 {
                            continue;
                        }
                        for k in 1..f.len() - 1 {
                            for &ci in &[0, k, k + 1] {
                                let vi = f[ci] as usize;
                                let c = m.vcolor_at(vi);
                                tris[off + 11] = srgb_to_linear_fast(c[0]);
                                tris[off + 12] = srgb_to_linear_fast(c[1]);
                                tris[off + 13] = srgb_to_linear_fast(c[2]);
                                tris[off + 14] = c[3];
                                off += 15;
                            }
                        }
                    }
                    let updated = Arc::new(RenderMesh {
                        bounds: old.render.bounds,
                        tris,
                        edges: old.render.edges.clone(),
                        stride: 15,
                        stable_id: old.render.stable_id,
                        data_rev: old.render.data_rev.wrapping_add(1),
                    });
                    self.entry = Some(BaseMeshEntry { id, source: identity, rev, topo, weight_key: None, render: updated.clone() });
                    return updated;
                }
            }
        }
        let stable_id = if vcolor_fast {
            self.next_stable_id = self.next_stable_id.wrapping_add(1).max(1);
            self.next_stable_id
        } else {
            0
        };
        let mut built = RenderMesh::build(m);
        built.stable_id = stable_id;
        let render = Arc::new(built);
        self.entry = Some(BaseMeshEntry { id, source: identity, rev, topo, weight_key: None, render: render.clone() });
        render
    }

    pub fn clear(&mut self) {
        self.entry = None;
    }
}

impl RenderMesh {
    /// Build a smooth shaded weight-heatmap RenderMesh (stride 15) where each
    /// vertex carries the active bone's linear RGB heatmap color.
    pub fn build_weight_heatmap(m: &Mesh, skin: &atlas_core::rig::Skin, bone: &str) -> RenderMesh {
        let vn = m.vertex_normals();
        let stride = 15;
        let mut tris = Vec::with_capacity(m.tri_count() * 3 * stride);
        for (fi, f) in m.faces.iter().enumerate() {
            if f.len() < 3 {
                continue;
            }
            let fnrm = m.face_normal(f);
            for k in 1..f.len() - 1 {
                for &ci in &[0, k, k + 1] {
                    let i = f[ci];
                    let p = m.verts[i as usize];
                    let sn = vn[i as usize];
                    let n = if m.smooth { sn } else { fnrm };
                    let u = m.uv_corner(fi, ci);
                    let c = atlas_core::weights::heatmap_color(skin.weight(bone, i as usize));
                    tris.extend_from_slice(&[
                        p.x, p.y, p.z,
                        n.x, n.y, n.z,
                        sn.x, sn.y, sn.z,
                        u.x, u.y,
                        srgb_to_linear_fast(c[0]),
                        srgb_to_linear_fast(c[1]),
                        srgb_to_linear_fast(c[2]),
                        c[3],
                    ]);
                }
            }
        }
        let mut edges = Vec::new();
        for [a, b] in m.edges() {
            let (p, q) = (m.verts[a as usize], m.verts[b as usize]);
            edges.extend_from_slice(&[p.x, p.y, p.z, q.x, q.y, q.z]);
        }
        RenderMesh { bounds: m.bounds(), tris, edges: Arc::new(edges), stride, stable_id: 0, data_rev: 0 }
    }

    /// Split a mesh into one `RenderMesh` per active material slot (`face_materials`),
    /// sharing computed vertex normals and bounds so each face group draws with its
    /// own PBR material (color, metallic/roughness, textures).
    pub fn build_by_material_slot(m: &Mesh, slot_count: usize) -> Vec<(u16, RenderMesh)> {
        let slots = slot_count.max(1);
        let vn = m.vertex_normals();
        let colored = m.has_vcolors();
        let stride = if colored { 15 } else { 11 };
        let mut buckets: Vec<Vec<f32>> = vec![Vec::new(); slots];
        for (fi, f) in m.faces.iter().enumerate() {
            if f.len() < 3 {
                continue;
            }
            let raw_slot = m.face_material(fi) as usize;
            let slot = if raw_slot < slots { raw_slot } else { 0 };
            let tris = &mut buckets[slot];
            let fnrm = m.face_normal(f);
            for k in 1..f.len() - 1 {
                for &ci in &[0, k, k + 1] {
                    let i = f[ci];
                    let p = m.verts[i as usize];
                    let sn = vn[i as usize];
                    let n = if m.smooth { sn } else { fnrm };
                    let u = m.uv_corner(fi, ci);
                    tris.extend_from_slice(&[p.x, p.y, p.z, n.x, n.y, n.z, sn.x, sn.y, sn.z, u.x, u.y]);
                    if colored {
                        let c = m.vcolor_at(i as usize);
                        tris.extend_from_slice(&[
                            srgb_to_linear_fast(c[0]),
                            srgb_to_linear_fast(c[1]),
                            srgb_to_linear_fast(c[2]),
                            c[3],
                        ]);
                    }
                }
            }
        }
        let mut edges_vec = Vec::new();
        for [a, b] in m.edges() {
            let (p, q) = (m.verts[a as usize], m.verts[b as usize]);
            edges_vec.extend_from_slice(&[p.x, p.y, p.z, q.x, q.y, q.z]);
        }
        let shared_edges = Arc::new(edges_vec);
        let empty_edges = Arc::new(Vec::new());
        let bounds = m.bounds();
        let mut out = Vec::new();
        let mut attached_edges = false;
        for (slot_idx, tris) in buckets.into_iter().enumerate() {
            if tris.is_empty() {
                continue;
            }
            let edges = if !attached_edges {
                attached_edges = true;
                shared_edges.clone()
            } else {
                empty_edges.clone()
            };
            out.push((
                slot_idx as u16,
                RenderMesh { bounds, tris, edges, stride, stable_id: 0, data_rev: 0 },
            ));
        }
        out
    }

    pub fn build(m: &Mesh) -> RenderMesh {
        let vn = m.vertex_normals();
        let colored = m.has_vcolors();
        let stride = if colored { 15 } else { 11 };
        let mut tris = Vec::with_capacity(m.tri_count() * 3 * stride);
        for (fi, f) in m.faces.iter().enumerate() {
            if f.len() < 3 {
                continue;
            }
            let fnrm = m.face_normal(f);
            for k in 1..f.len() - 1 {
                for &ci in &[0, k, k + 1] {
                    let i = f[ci];
                    let p = m.verts[i as usize];
                    let sn = vn[i as usize];
                    let n = if m.smooth { sn } else { fnrm };
                    let u = m.uv_corner(fi, ci);
                    tris.extend_from_slice(&[p.x, p.y, p.z, n.x, n.y, n.z, sn.x, sn.y, sn.z, u.x, u.y]);
                    if colored {
                        // Painted colors are display values, like texture
                        // bytes (which the GPU decodes from sRGB).
                        let c = m.vcolor_at(i as usize);
                        tris.extend_from_slice(&[
                            srgb_to_linear_fast(c[0]),
                            srgb_to_linear_fast(c[1]),
                            srgb_to_linear_fast(c[2]),
                            c[3],
                        ]);
                    }
                }
            }
        }
        let mut edges = Vec::new();
        for [a, b] in m.edges() {
            let (p, q) = (m.verts[a as usize], m.verts[b as usize]);
            edges.extend_from_slice(&[p.x, p.y, p.z, q.x, q.y, q.z]);
        }
        RenderMesh { bounds: m.bounds(), tris, edges: Arc::new(edges), stride, stable_id: 0, data_rev: 0 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize, Default)]
pub enum Shading {
    Wireframe,
    #[default]
    Solid,
    Material,
}

#[derive(Clone)]
pub struct DrawItem {
    pub mesh: Arc<RenderMesh>,
    pub model: Mat4,
    pub color: [f32; 4],
    pub cast_shadow: bool,
    pub receive_shadow: bool,
    pub metallic: f32,
    pub roughness: f32,
    pub emission: f32,
    pub toon: bool,
    pub toon_style: atlas_core::scene::ToonStyle,
    pub pure_emission: bool,
    pub uv_transform: [f32; 4],
    pub bump: f32,
    /// Image textures (set in Material Preview and renders only).
    pub base_tex: Option<Arc<crate::textures::TexImage>>,
    pub norm_tex: Option<Arc<crate::textures::TexImage>>,
    pub emit_tex: Option<Arc<crate::textures::TexImage>>,
    /// Glass, subsurface, varnish, cloth, brushed metal and the extra PBR maps.
    pub surface: SurfaceDraw,
    /// 0 = not selected, 1 = selected, 2 = active.
    pub selected: u8,
    /// Draw the wire on top (edit mode / wireframe).
    pub wire: Option<[f32; 4]>,
}

/// The realistic-surface part of a material, ready to draw.
#[derive(Clone, Default)]
pub struct SurfaceDraw {
    pub s: atlas_core::surface::Surface,
    pub rough_tex: Option<Arc<crate::textures::TexImage>>,
    pub metal_tex: Option<Arc<crate::textures::TexImage>>,
    pub ao_tex: Option<Arc<crate::textures::TexImage>>,
    pub height_tex: Option<Arc<crate::textures::TexImage>>,
    /// Optional live `.atlas-fx` GLSL PBR shader program source & hash.
    pub glsl_mat: Option<atlas_core::nodes::GlslMaterial>,
    /// Packed `u_fx_knobs[4]` uniform values uploaded when `glsl_mat.uses_fx_knobs`.
    pub fx_knobs: [[f32; 4]; 4],
}

impl SurfaceDraw {
    /// Settings and decoded maps of `m` (maps only when `textured`).
    pub fn of(m: &atlas_core::scene::Material, cache: &mut crate::textures::TextureCache, base_dir: Option<&std::path::Path>, textured: bool) -> Self {
        let mut get = |slot: &atlas_core::texture::TextureSlot| if textured { cache.get(slot, base_dir) } else { None };
        SurfaceDraw {
            s: m.surface.sanitized(),
            rough_tex: get(&m.rough_tex),
            metal_tex: get(&m.metal_tex),
            ao_tex: get(&m.ao_tex),
            height_tex: get(&m.height_tex),
            glsl_mat: None,
            fx_knobs: [[0.0; 4]; 4],
        }
    }

    /// Glass: drawn in the see-through pass with premultiplied blending.
    pub fn transmissive(&self) -> bool {
        self.s.fx_mask() & atlas_core::surface::fx::TRANSMISSION != 0
    }
}

/// A mesh drawn with a video/image frame stretched over its local XY
/// bounds (video planes; issue #3 will bring real UV textures, this is a
/// minimal separate path for #5).
#[derive(Clone)]
pub struct TexturedQuad {
    pub mesh: Arc<RenderMesh>,
    pub model: Mat4,
    /// Object-space bounds the frame maps to: [min_x, min_y, max_x, max_y].
    pub bounds: [f32; 4],
    /// Cache key: source + frame index (a new frame uploads a new texture).
    pub tex_id: u64,
    pub opacity: f32,
    /// Decoded frame, shared with the video cache (no copy per draw).
    pub pixels: Arc<crate::media::VideoFrame>,
}

/// Lines or points with per-vertex color (pos3 + rgba).
#[derive(Clone, Default)]
pub struct Batch {
    pub data: Vec<f32>,
    pub model: Mat4,
    pub points: bool,
    pub point_size: f32,
    pub depth_test: bool,
}

impl Batch {
    pub fn lines() -> Self {
        Self { model: Mat4::IDENTITY, depth_test: true, ..Default::default() }
    }
    pub fn line(&mut self, a: Vec3, b: Vec3, c: [f32; 4]) {
        self.data.extend_from_slice(&[a.x, a.y, a.z, c[0], c[1], c[2], c[3], b.x, b.y, b.z, c[0], c[1], c[2], c[3]]);
    }
    pub fn point(&mut self, a: Vec3, c: [f32; 4]) {
        self.data.extend_from_slice(&[a.x, a.y, a.z, c[0], c[1], c[2], c[3]]);
    }
}

/// Camera-facing particle quads, expanded on the CPU: pos(3) + color(4) +
/// uv(2) + sprite id(1), 6 vertices per quad. Unlike `Batch`, these are
/// drawn in final renders too.
#[derive(Clone, Default)]
pub struct ParticleDraw {
    pub data: Vec<f32>,
    pub additive: bool,
    /// Drawing strokes: shown even when view effects are off.
    pub keep: bool,
}

#[derive(Clone, Copy, Default)]
pub struct GpuLight {
    /// xyz = position (point/spot) or direction toward the light (sun); w = kind (0 sun, 1 point, 2 spot)
    pub pos: [f32; 4],
    /// rgb * strength, w = cos(spot half angle)
    pub color: [f32; 4],
    /// spot direction
    pub dir: [f32; 3],
    /// Gobo: x = pattern (0 none, see `Gobo::code`), y = scale, z = tan(half angle).
    pub gobo: [f32; 3],
    /// Gobo: the pattern's horizontal axis in world space.
    pub gobo_u: [f32; 3],
}

#[derive(Clone)]
pub struct FrameDesc {
    pub view: Mat4,
    pub proj: Mat4,
    pub cam_pos: Vec3,
    pub items: Vec<DrawItem>,
    /// Video planes, drawn after the meshes (also in final renders).
    pub quads: Vec<TexturedQuad>,
    /// Faces tinted in edit mode (selected faces), drawn flat.
    pub tint: Vec<(Arc<RenderMesh>, Mat4, [f32; 4])>,
    pub batches: Vec<Batch>,
    pub particles: Vec<ParticleDraw>,
    pub lights: Vec<GpuLight>,
    pub panorama: Option<Arc<crate::textures::TexImage>>,
    pub lighting: atlas_core::look::Look,
    pub shadow_light: Option<usize>,
    pub ambient: [f32; 3],
    pub background: [f32; 4],
    pub shading: Shading,
    pub xray: bool,
    pub grid: bool,
    pub outline: bool,
    /// Selection outline width in pixels.
    pub outline_width: f32,
    pub grid_scale: f32,
    /// Post-processing (Look). `None` draws straight to the screen.
    pub post: Option<crate::postfx::PostDesc>,
    /// Viewport overlays (never set for final renders).
    pub wire_on_top: bool,
    pub face_orient: bool,
    pub matcap: u8,
    /// Editing view only: skip objects outside the screen or too small to see.
    pub cull: bool,
    /// While the camera moves: objects past this many triangles are drawn as
    /// boxes, smallest on screen first (0 = off).
    pub lod_budget: u32,
}

struct GpuMesh {
    keep: Arc<RenderMesh>,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    count: i32,
    stride: usize,
    data_rev: u64,
    evao: glow::VertexArray,
    evbo: glow::Buffer,
    ecount: i32,
    last_used: u64,
}

struct VideoGpuTex {
    tex: glow::Texture,
    last_used: u64,
}

struct GpuTex {
    keep: Arc<crate::textures::TexImage>,
    tex: glow::Texture,
    width: u32,
    height: u32,
    linear_filter: bool,
    last_used: u64,
}

/// The buffers of one mesh: triangle VAO and count, edge VAO and count.
type GpuHandles = (glow::VertexArray, i32, glow::VertexArray, i32);

/// Sampler + switch uniform locations for the 3 texture units.
type TexLocs = (
    Option<glow::UniformLocation>,
    Option<glow::UniformLocation>,
    Option<glow::UniformLocation>,
    Option<glow::UniformLocation>,
    Option<glow::UniformLocation>,
    Option<glow::UniformLocation>,
);

/// What the last frame of the view cost, for the statistics box.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RenderStats {
    /// Triangles sent to the GPU (without the shadow map and outlines).
    pub tris: u32,
    /// Triangles of everything in the scene.
    pub scene_tris: u32,
    /// Objects drawn / skipped because they are off screen or tiny / drawn as boxes.
    pub drawn: u32,
    pub culled: u32,
    pub boxed: u32,
    /// Shadow maps drawn since the start (it stays still while the shadow is reused).
    pub shadow_draws: u64,
    /// Time the graphics chip took, when the driver can tell.
    pub gpu_ms: Option<f32>,
    /// Time the processor spent sending the frame to the graphics chip (ms).
    pub cpu_ms: f32,
}

pub struct Renderer {
    /// Numbers of the last frame.
    pub stats: RenderStats,
    /// An unfinished GPU time measurement.
    timer: Option<glow::Query>,
    shadow: Option<ShadowTarget>,
    /// Light matrix of the last shadow pass (volumetric light reads it).
    shadow_matrix: Option<Mat4>,
    shadow_prog: glow::Program,
    sky_prog: glow::Program,
    mesh_prog: glow::Program,
    line_prog: glow::Program,
    tex_prog: glow::Program,
    part_prog: glow::Program,
    cache: HashMap<usize, GpuMesh>,
    tex_cache: HashMap<usize, GpuTex>,
    video_cache: HashMap<u64, VideoGpuTex>,
    batch_vao: glow::VertexArray,
    batch_vbo: glow::Buffer,
    part_vao: glow::VertexArray,
    part_vbo: glow::Buffer,
    /// Floor grid drawn in a shader (anti-aliased, no shimmer when moving).
    grid_prog: glow::Program,
    frame: u64,
    embedded: bool,
    /// HDR mode for the next scene pass: 0 display, 1 float, 2 encoded.
    hdr: (i32, i32, f32),
    /// Post-processing, created on first use (`Err` = unsupported here).
    post: Option<Result<crate::postfx::PostFx, String>>,
    /// What the GPU says it is (shown in bug reports).
    pub gpu_name: String,
    /// Smaller off-screen target for drawing the view at a lower resolution.
    scale_target: Option<ScaleTarget>,
    stretch_prog: glow::Program,
    stretch_vao: glow::VertexArray,
    /// A unit cube drawn in place of heavy objects while the camera moves.
    box_vao: glow::VertexArray,
    box_vbo: glow::Buffer,
    /// How many shadow maps were drawn (shown by the benchmark).
    pub shadow_draws: u64,
    /// Some item left surface maps bound (they are cleared by the next item).
    surf_maps_on: bool,
    /// Compiled `.atlas-fx` live GLSL PBR programs keyed by `GlslMaterial.hash`,
    /// with last-used frame for bounded LRU eviction (prevents GPU program leaks).
    fx_progs: HashMap<u64, (Option<glow::Program>, u64)>,
    /// True when the GL/GLES3 context supports linear `RGBA16F` half-float sky textures.
    rgba16f_sky_supported: bool,
}

struct ShadowTarget {
    fb: glow::Framebuffer,
    tex: glow::Texture,
    size: i32,
    /// What the map was drawn from: it is drawn again only when this changes
    /// (the light and the casters, not the camera).
    key: u64,
}

const SHADOW_VS: &str = r#"
layout(location=0) in vec3 a_pos;
layout(location=3) in vec2 a_uv;
layout(location=4) in vec4 a_col;
uniform mat4 u_mvp;
uniform vec4 u_uv;
out vec2 v_uv;
out float v_alpha;
void main() { v_uv=a_uv*u_uv.xy+u_uv.zw; v_alpha=a_col.a; gl_Position = u_mvp * vec4(a_pos, 1.0); }
"#;
const SHADOW_FS: &str = r#"
precision highp float;
in vec2 v_uv;
in float v_alpha;
uniform sampler2D u_base;
uniform int u_has_base;
void main() {
    float a=v_alpha;
    if(u_has_base==1) a*=texture(u_base,v_uv).a;
    if(a<0.5) discard;
}
"#;

/// Off-screen target the view is drawn into when its resolution is lowered.
struct ScaleTarget {
    fb: glow::Framebuffer,
    color: glow::Texture,
    depth: glow::Renderbuffer,
    /// Smoothed edges: the scene is drawn into these multisampled buffers
    /// and then resolved into `color` (none when the GPU has no MSAA).
    msaa: Option<(glow::Framebuffer, glow::Renderbuffer, glow::Renderbuffer)>,
    w: i32,
    h: i32,
}

/// Samples per pixel of the reduced-resolution view: without them the edges
/// of a view drawn small and stretched look pixelated.
const SCALE_MSAA: i32 = 4;

/// How a view frame is placed on screen.
#[derive(Clone, Copy)]
pub struct PaintOpts {
    /// Fraction of the view's pixels to draw (1 = all).
    pub scale: f32,
    /// Where the view is in the window: x, y (from the bottom), width, height in pixels.
    pub dest: [i32; 4],
    /// Free the GPU memory that is not needed right now.
    pub trim: bool,
    /// Measure how long the graphics chip takes (the statistics box is open).
    pub measure: bool,
}

const MESH_VS: &str = r#"
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec3 a_nrm;
layout(location = 2) in vec3 a_snrm;
layout(location = 3) in vec2 a_uv;
layout(location = 4) in vec4 a_col;
uniform mat4 u_model;
uniform mat4 u_nmat;
uniform mat4 u_view;
uniform mat4 u_proj;
uniform float u_outline;
uniform vec2 u_vp;
out vec3 v_wpos;
out vec3 v_lpos;
out vec3 v_nrm;
out vec2 v_uv;
out vec4 v_col;
void main() {
    vec4 w = u_model * vec4(a_pos, 1.0);
    v_wpos = w.xyz;
    v_lpos = a_pos;
    v_uv = a_uv;
    v_col = a_col;
    v_nrm = normalize(mat3(u_nmat) * a_nrm);
    vec4 clip = u_proj * u_view * w;
    if (u_outline > 0.0) {
        vec3 sn = mat3(u_view) * normalize(mat3(u_nmat) * a_snrm);
        vec4 dn = u_proj * vec4(sn, 0.0);
        vec2 d = (dn.xy * clip.w - clip.xy * dn.w) * u_vp;
        float l = length(d);
        if (l > 1e-6) clip.xy += d / l * u_outline * 2.0 / u_vp * clip.w;
    }
    gl_Position = clip;
}
"#;

const MESH_FS: &str = r#"
precision highp float;
in vec3 v_wpos;
in vec3 v_lpos;
in vec3 v_nrm;
in vec2 v_uv;
in vec4 v_col;
uniform vec4 u_color;
uniform float u_metal;
uniform float u_rough;
uniform float u_emit;
uniform int u_pure_emission;
uniform vec4 u_uv;
uniform float u_bump;
uniform int u_mode;     // 0 solid, 1 material, 2 flat color
uniform int u_toon;
uniform int u_style;
uniform int u_art_outline;
uniform vec4 u_bands;
uniform vec3 u_shade;
uniform vec2 u_anime;
uniform int u_matcap;   // 0 off, 1..4 lit-sphere looks (Solid only)
uniform int u_face;     // 1 = face orientation colors
uniform mat4 u_view;
uniform vec3 u_campos;
uniform int u_nlights;
uniform vec4 u_lpos[8];
uniform vec4 u_lcol[8];
uniform vec3 u_ldir[8];
uniform vec3 u_lgobo[8];
uniform vec3 u_lgobo_u[8];
uniform vec3 u_ambient;
uniform highp sampler2D u_shadow;
uniform mat4 u_shadow_vp;
uniform int u_shadow_light;
uniform int u_receive_shadow;
uniform float u_shadow_bias;
uniform int u_environment;
uniform vec3 u_horizon;
uniform vec3 u_zenith;
uniform float u_env_strength;
uniform float u_sky_rotation;
uniform sampler2D u_panorama;
uniform int u_has_panorama;
uniform vec3 u_sun_dir;
uniform vec3 u_sun_color;
uniform float u_sun_size;

uniform float u_soft_k;     // penumbra growth per unit of depth (0 = fixed filter)
uniform int u_soft_n;       // shadow taps
float visibility(vec3 n, vec3 l) {
    vec4 q = u_shadow_vp * vec4(v_wpos, 1.0);
    vec3 p = q.xyz / q.w * 0.5 + 0.5;
    if (q.w <= 0.0 || any(lessThan(p,vec3(0.0))) || any(greaterThan(p,vec3(1.0)))) return 1.0;
    float bias = u_shadow_bias * (1.0 + 2.0 * (1.0 - max(dot(n,l),0.0)));
    vec2 px = 1.0 / vec2(textureSize(u_shadow,0));
    float sum = 0.0;
    if (u_soft_k <= 0.0) {
        for (int y=-1;y<=1;y++) for(int x=-1;x<=1;x++)
            sum += p.z-bias <= texture(u_shadow,p.xy+vec2(x,y)*px).r ? 1.0 : 0.0;
        return sum / 9.0;
    }
    // Soft shadows: find the blockers, grow the filter with their distance.
    float rot = fract(sin(dot(gl_FragCoord.xy, vec2(12.9898,78.233))) * 43758.5453) * 6.2831853;
    float search = u_soft_k * 0.5 + 2.0 * px.x;
    float blockers = 0.0, depth = 0.0;
    for (int i=0;i<24;i++) {
        if (i >= u_soft_n) break;
        float a = float(i) * 2.399963 + rot;
        float r = sqrt((float(i)+0.5) / float(u_soft_n));
        float z = texture(u_shadow, p.xy + vec2(cos(a),sin(a)) * r * min(search, 0.05)).r;
        if (z < p.z - bias) { blockers += 1.0; depth += z; }
    }
    if (blockers < 0.5) return 1.0;
    float pen = clamp((p.z - depth / blockers) * u_soft_k, 1.5 * px.x, 0.04);
    for (int i=0;i<24;i++) {
        if (i >= u_soft_n) break;
        float a = float(i) * 2.399963 + rot;
        float r = sqrt((float(i)+0.5) / float(u_soft_n));
        sum += p.z - bias <= texture(u_shadow, p.xy + vec2(cos(a),sin(a)) * r * pen).r ? 1.0 : 0.0;
    }
    return sum / float(u_soft_n);
}
// Same shapes as `Gobo::mask` in atlas-core/src/cinema.rs.
float gobo_mask(int g, vec2 p) {
    if (g == 1) return (abs(p.x) <= 0.8 && abs(p.y) <= 0.8 && abs(p.x) >= 0.07 && abs(p.y) >= 0.07) ? 1.0 : 0.0;
    if (g == 2) return fract(p.y*3.0+0.5) <= 0.55 ? 1.0 : 0.0;
    if (g == 3) {
        float a = sin(p.x*3.1+1.7)*sin(p.y*3.1-0.9);
        float b = sin(p.x*7.3+p.y*2.1)*0.35;
        float c = cos(p.y*6.1-p.x*3.7+0.5)*0.25;
        return clamp((a+b+c+0.15)*4.0,0.0,1.0);
    }
    if (g == 4) return clamp(1.0-(length(p)-0.6)/0.25,0.0,1.0);
    return 1.0;
}
vec3 environment(vec3 r) {
    r = normalize(r);
    vec3 c = mix(u_horizon, u_zenith, smoothstep(0.0,1.0,max(r.z,0.0)));
    if (u_has_panorama == 1) {
        vec2 uv = vec2(fract(atan(r.y,r.x)/6.2831853+0.5+u_sky_rotation/360.0),asin(clamp(r.z,-1.0,1.0))/3.14159265+0.5);
        c = texture(u_panorama,uv).rgb;
    } else {
        float angle = radians(u_sun_size);
        c += u_sun_color * smoothstep(cos(angle),cos(angle*0.8),dot(r,u_sun_dir));
    }
    return c * u_env_strength;
}
uniform sampler2D u_tex;
uniform int u_has_tex;
uniform sampler2D u_norm;
uniform int u_has_norm;
uniform sampler2D u_emit_tex;
uniform int u_has_emit;
uniform int u_hdr;      // 0 display colors, 1 linear HDR, 2 HDR squeezed into 8 bits
// Realistic surface layers. u_fx is 0 for plain materials: they skip all of it.
uniform int u_fx;       // bit 0 glass, 1 subsurface, 2 clear coat, 3 sheen, 4 anisotropy
uniform int u_fxq;      // 0 light version (Low quality), 1 full
uniform vec4 u_sf0;     // transmission, ior, specular level, specular tint
uniform vec4 u_sf1;     // subsurface, radius, sheen, sheen tint
uniform vec4 u_sf2;     // clear coat, coat roughness, anisotropy, rotation (turns)
uniform vec3 u_glass;   // glass tint
uniform vec3 u_sss_col; // scatter color
uniform vec2 u_sf3;     // height scale, occlusion strength
uniform sampler2D u_rough_tex;
uniform int u_has_rough;
uniform sampler2D u_metal_tex;
uniform int u_has_metal;
uniform sampler2D u_ao_tex;
uniform int u_has_ao;
uniform sampler2D u_height_tex;
uniform int u_has_height;
out vec4 o_color;

// Sky look-up blurred by roughness: the panorama is read from its mip
// levels (a prefiltered environment), the gradient sky widens its sun.
vec3 environment_lod(vec3 r, float rough) {
    r = normalize(r);
    float blur = rough * rough;
    vec3 c = mix(u_horizon, u_zenith, smoothstep(0.0, 1.0, max(r.z, 0.0)));
    if (u_has_panorama == 1) {
        vec2 uv = vec2(fract(atan(r.y, r.x) / 6.2831853 + 0.5 + u_sky_rotation / 360.0), asin(clamp(r.z, -1.0, 1.0)) / 3.14159265 + 0.5);
        float top = log2(float(max(textureSize(u_panorama, 0).x, 2)));
        c = textureLod(u_panorama, uv, clamp(rough * top * 0.85, 0.0, top)).rgb;
    } else {
        c = mix(c, mix(u_horizon, u_zenith, 0.4), blur);
        float spread = 1.0 + 10.0 * blur;
        float angle = radians(u_sun_size) * spread;
        c += u_sun_color * (1.0 / (spread * spread)) * smoothstep(cos(angle), cos(angle * 0.8), dot(r, u_sun_dir));
    }
    return c * u_env_strength;
}
// Soft studio light for glass, varnish and cloth when the sky is off.
vec3 fx_env(vec3 r, float rough) {
    if (u_environment == 1) return environment_lod(r, rough);
    r = normalize(r);
    float blur = 0.03 + rough * rough;
    vec3 c = mix(vec3(0.10, 0.11, 0.13), vec3(0.62, 0.68, 0.78), smoothstep(-0.35, 0.9, r.z));
    c += vec3(3.2) * smoothstep(0.9 - blur, 0.97, dot(r, normalize(vec3(-0.45, -0.55, 0.7))));
    c += vec3(0.9, 0.95, 1.0) * 1.6 * smoothstep(0.88 - blur, 0.96, dot(r, normalize(vec3(0.6, 0.5, 0.3))));
    return c;
}
// Surface directions from the UV derivatives (no stored tangents).
bool tangent_frame(vec2 uv, vec3 n, out vec3 T, out vec3 B) {
    vec3 q0 = dFdx(v_wpos);
    vec3 q1 = dFdy(v_wpos);
    vec2 st0 = dFdx(uv);
    vec2 st1 = dFdy(uv);
    float handed = sign(st0.s * st1.t - st0.t * st1.s);
    vec3 S = (q0 * st1.t - q1 * st0.t) * handed;
    vec3 Tt = (-q0 * st1.s + q1 * st0.s) * handed;
    T = vec3(1.0, 0.0, 0.0);
    B = vec3(0.0, 1.0, 0.0);
    if (length(S) < 1e-8 || length(Tt) < 1e-8) return false;
    T = normalize(S - n * dot(n, S));
    B = cross(n, T);
    if (dot(B, Tt) < 0.0) B = -B;
    return true;
}
float d_aniso(float nh, float th, float bh, float ax, float ay) {
    float a = th / ax;
    float b = bh / ay;
    float d = a * a + b * b + nh * nh;
    return 1.0 / (3.14159265 * ax * ay * d * d);
}

vec3 aces(vec3 x) {
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
}

// ATLAS_FX_DECLS

void main() {
    if (u_mode == 2) {
        if (u_art_outline == 1 && u_has_tex == 1 && texture(u_tex, v_uv*u_uv.xy+u_uv.zw).a < 0.5) discard;
        o_color = u_color; return;
    }
    vec3 n = normalize(v_nrm);
    if (!gl_FrontFacing) n = -n;
    vec3 V = normalize(u_campos - v_wpos);
    vec3 base = u_color.rgb * v_col.rgb;
    float alpha = u_color.a;
    vec3 emit_map = vec3(1.0);
    vec3 fx_emit_add = vec3(0.0);
    vec2 uv = v_uv * u_uv.xy + u_uv.zw;
    float metal = u_metal;
    float roughv = u_rough;
    float ao = 1.0;
    vec3 n0 = n;
    float fa = alpha;   // alpha written out
    float fm = 1.0;     // color multiplier (glass is written premultiplied)
    int fx_flags = u_fx;
    float trans = (u_fx & 1) != 0 ? u_sf0.x : 0.0;
    float iorv = u_sf0.y;
    float specv = u_sf0.z;
    float sss = (u_fx & 2) != 0 ? u_sf1.x : 0.0;
    float cc = (u_fx & 4) != 0 ? u_sf2.x : 0.0;
    float sh = (u_fx & 8) != 0 ? u_sf1.z : 0.0;
    if (u_mode == 1) {
        if (u_has_height == 1 && u_fxq == 1 && u_sf3.x > 0.0) {
            // Simple parallax: slide the UVs along the view direction by the height.
            vec3 T;
            vec3 B;
            if (tangent_frame(uv, n, T, B)) {
                vec3 vt = vec3(dot(V, T), dot(V, B), max(dot(V, n), 0.2));
                vec2 uv0 = uv;
                for (int k = 0; k < 2; k++) uv = uv0 - vt.xy / vt.z * texture(u_height_tex, uv).r * u_sf3.x;
            }
        }
        if (u_has_rough == 1) roughv *= texture(u_rough_tex, uv).r;
        if (u_has_metal == 1) metal *= texture(u_metal_tex, uv).r;
        if (u_has_ao == 1) ao = mix(1.0, texture(u_ao_tex, uv).r, u_sf3.y);
        if (u_has_tex == 1) {
            vec4 t = texture(u_tex, uv);
            base *= t.rgb;
            alpha *= t.a;
        }
        if (u_has_emit == 1) emit_map = texture(u_emit_tex, uv).rgb;
        if (u_has_norm == 1) {
            // Tangent-less normal mapping (screen-space derivatives).
            vec3 q0 = dFdx(v_wpos);
            vec3 q1 = dFdy(v_wpos);
            vec2 st0 = dFdx(uv);
            vec2 st1 = dFdy(uv);
            float handed = sign(st0.s * st1.t - st0.t * st1.s);
            vec3 S = (q0 * st1.t - q1 * st0.t) * handed;
            vec3 T = (-q0 * st1.s + q1 * st0.s) * handed;
            float lS = length(S);
            float lT = length(T);
            if (lS > 1e-8 && lT > 1e-8) {
                vec3 mapN = texture(u_norm, uv).xyz * 2.0 - 1.0;
                mapN.xy *= u_bump;
                n = normalize(S * (mapN.x / lS) + T * (mapN.y / lT) + n * mapN.z);
            }
        }
        // ATLAS_FX_HOOK
    }
    if (alpha <= 0.0) discard;
    if (u_pure_emission == 1 && u_mode == 1) {
        o_color = vec4(pow(aces(base * max(u_emit, 1.0) * emit_map), vec3(1.0 / 2.2)), alpha);
        return;
    }
    vec3 col;
    if (u_mode == 0) {
        // Studio lighting (like Blender's Solid view): light follows the view.
        vec3 key = normalize(V + vec3(0.25, 0.0, 0.6));
        float d = max(dot(n, key), 0.0);
        float rim = pow(1.0 - max(dot(n, V), 0.0), 3.0);
        float up = n.z * 0.5 + 0.5;
        col = base * (0.18 + 0.72 * d + 0.12 * up) + vec3(0.05) * rim + vec3(0.12) * pow(max(dot(reflect(-key, n), V), 0.0), 24.0) * (1.0 - u_rough);
        if (u_matcap > 0) {
            // Lit sphere looked up with the normal in view space.
            vec3 nv = normalize(mat3(u_view) * n);
            float l = dot(nv, normalize(vec3(-0.45, 0.55, 0.7))) * 0.5 + 0.5;
            float r = 1.0 - nv.z;
            if (u_matcap == 1) col = mix(vec3(0.20, 0.17, 0.15), vec3(0.95, 0.86, 0.78), l);
            else if (u_matcap == 2) col = mix(vec3(0.05, 0.06, 0.08), vec3(0.95, 0.97, 1.0), smoothstep(0.1, 0.9, nv.y * 0.5 + 0.5)) * (0.7 + 0.3 * l) + vec3(0.25) * pow(r, 4.0);
            else if (u_matcap == 3) col = mix(vec3(0.02, 0.18, 0.12), vec3(0.55, 0.95, 0.75), l) + vec3(0.2) * pow(max(nv.z, 0.0), 24.0);
            else col = mix(vec3(0.25, 0.03, 0.03), vec3(1.0, 0.45, 0.35), l) + vec3(0.35) * pow(max(nv.z, 0.0), 40.0);
        }
        col = clamp(col, 0.0, 1.0);
    } else {
        float rough = clamp(roughv, 0.03, 1.0);
        float shin = 2.0 / (rough * rough * rough * rough) - 2.0;
        float ccr = max(u_sf2.y, 0.05);
        float aniso = ((fx_flags & 16) != 0 && u_fxq == 1) ? u_sf2.z : 0.0;
        float f0d = pow((iorv - 1.0) / (iorv + 1.0), 2.0) * 2.0 * specv;
        vec3 hue = base / max(dot(base, vec3(0.3333)), 1e-3);
        vec3 f0 = mix(vec3(f0d) * mix(vec3(1.0), hue, u_sf0.w), base, metal);
        vec3 diff = base * (1.0 - metal) * (1.0 - trans);
        vec3 sheen_col = sh * mix(vec3(1.0), min(hue, vec3(3.0)), u_sf1.w);
        float ndv = max(dot(n, V), 0.0);
        float Fc = 0.04 + 0.96 * pow(1.0 - max(dot(n0, V), 0.0), 5.0);
        vec3 Ta = vec3(1.0, 0.0, 0.0);
        vec3 Ba = vec3(0.0, 1.0, 0.0);
        float ax = 0.0;
        float ay = 0.0;
        if (aniso != 0.0) {
            vec3 T;
            vec3 B;
            if (tangent_frame(uv, n, T, B)) {
                float ang = 6.2831853 * u_sf2.w;
                Ta = T * cos(ang) + B * sin(ang);
                Ba = B * cos(ang) - T * sin(ang);
                float a2 = rough * rough;
                float asp = sqrt(1.0 - 0.9 * abs(aniso));
                ax = max(a2 / asp, 0.002);
                ay = max(a2 * asp, 0.002);
                if (aniso < 0.0) { float t = ax; ax = ay; ay = t; }
            } else {
                aniso = 0.0;
            }
        }
        vec3 coat = vec3(0.0);
        col = u_ambient * base * (1.0 - trans) * ao;
        if (u_environment == 1 || fx_flags != 0) {
            vec3 F = f0 + (1.0 - f0) * pow(1.0 - ndv, 5.0);
            if (u_environment == 1) col += environment_lod(n, 1.0) * diff * ao;
            col += fx_env(reflect(-V, n), rough) * F * (1.0 - 0.5 * rough) * mix(1.0, ao, 0.7);
            if (sh > 0.0) col += sheen_col * fx_env(n, 1.0) * pow(1.0 - ndv, 4.0) * 0.5 * ao;
        }
        if (cc > 0.0) coat += fx_env(reflect(-V, n0), ccr) * Fc;
        for (int i = 0; i < 8; i++) {
            if (i >= u_nlights) break;
            vec3 L;
            float att = 1.0;
            if (u_lpos[i].w < 0.5) {
                L = normalize(u_lpos[i].xyz);
            } else {
                vec3 dl = u_lpos[i].xyz - v_wpos;
                float d2 = max(dot(dl, dl), 1e-4);
                L = dl * inversesqrt(d2);
                att = 1.0 / (12.566 * d2);
                if (u_lpos[i].w > 1.5) {
                    float c = dot(-L, normalize(u_ldir[i]));
                    att *= smoothstep(u_lcol[i].w, mix(u_lcol[i].w, 1.0, 0.15), c);
                    if (u_lgobo[i].x > 0.5) {
                        vec3 f = normalize(u_ldir[i]);
                        float t = max(dot(-dl, f), 1e-3);
                        vec3 side = -dl - f * t;
                        vec3 gu = normalize(u_lgobo_u[i]);
                        vec3 gv = cross(f, gu);
                        vec2 gp = vec2(dot(side, gu), dot(side, gv)) / t / max(u_lgobo[i].z, 1e-3) * u_lgobo[i].y;
                        att *= gobo_mask(int(u_lgobo[i].x + 0.5), gp);
                    }
                }
            }
            if (i == u_shadow_light && u_receive_shadow == 1) att *= visibility(n,L);
            float ndl = max(dot(n, L), 0.0);
            if (u_toon == 1 && u_style == 0) ndl = floor(ndl * 3.0 + 0.5) / 3.0;
            float shade = 1.0;
            if (u_style > 0) {
                float soft = u_style == 2 ? 0.0001 : max(u_bands.z, 0.0001);
                shade = smoothstep(u_bands.y-soft, u_bands.y+soft, ndl);
                float bands = max(u_bands.x, 2.0);
                ndl = mix(0.25, 1.0, floor(ndl*(bands-1.0)+0.5)/(bands-1.0));
            }
            vec3 H = normalize(L + V);
            float nh = max(dot(n, H), 0.0);
            float spec = (shin + 8.0) / 25.13 * pow(nh, shin);
            if (aniso != 0.0) spec = d_aniso(nh, dot(H, Ta), dot(H, Ba), ax, ay);
            vec3 F = f0 + (1.0 - f0) * pow(1.0 - max(dot(H, V), 0.0), 5.0);
            if (u_style == 2) spec = step(1.0-u_anime.y*0.3, max(dot(n,H),0.0));
            vec3 tint = u_style > 0 ? mix(u_shade,vec3(1.0),shade) : vec3(1.0);
            vec3 lit = u_lcol[i].rgb * att;
            vec3 dterm = vec3(ndl);
            if (sss > 0.0 && u_style == 0) {
                // Light bleeds past the terminator and picks up the scatter color.
                float w = u_sf1.y * 0.8;
                float wr = clamp((dot(n, L) + w) / (1.0 + w), 0.0, 1.0);
                dterm = vec3(ndl) + sss * (wr - ndl) * (0.4 + 1.6 * u_sss_col);
                if (u_fxq == 1) {
                    // Thin parts glow when the light is behind them.
                    float tb = pow(clamp(dot(V, -normalize(L + n * (0.2 + 0.5 * u_sf1.y))), 0.0, 1.0), 3.0);
                    col += lit * sss * u_sf1.y * tb * u_sss_col * (1.0 - metal) * 0.8;
                }
            }
            col += lit * (diff * tint * dterm + ndl * F * min(spec, 400.0) * 0.25);
            if (cc > 0.0) {
                float cs = 2.0 / (ccr * ccr * ccr * ccr) - 2.0;
                float Fch = 0.04 + 0.96 * pow(1.0 - max(dot(H, V), 0.0), 5.0);
                coat += lit * max(dot(n0, L), 0.0) * Fch * min((cs + 8.0) / 25.13 * pow(max(dot(n0, H), 0.0), cs), 400.0) * 0.25;
            }
            if (sh > 0.0) {
                float sn = sqrt(max(1.0 - nh * nh, 0.0));
                col += lit * ndl * sheen_col * (1.2 * pow(1.0 - ndv, 3.0) + 0.2 * sn * sn);
            }
        }
        if (cc > 0.0) col = col * (1.0 - cc * Fc) + coat * cc;
        if (trans > 0.0) {
            // Glass: the sky seen through it (refracted), tinted and frosted by roughness.
            float Fv = f0d + (1.0 - f0d) * pow(1.0 - ndv, 5.0);
            float seen = trans * (1.0 - metal) * (1.0 - Fv);
            vec3 Rr = refract(-V, n, 1.0 / max(iorv, 1.01));
            if (dot(Rr, Rr) < 1e-4) Rr = reflect(-V, n);
            float absorb = 1.0 - dot(u_glass, vec3(0.3333));
            float clear = seen * (1.0 - 0.75 * absorb) * (1.0 - 0.7 * roughv);
            col += fx_env(Rr, rough) * u_glass * (seen - clear);
            fa = alpha * (1.0 - clear);
            fm = alpha;
        }
        if (u_style == 2) col += base * u_anime.x * step(0.65, 1.0-max(dot(n,V),0.0));
        if (u_style == 3) {
            float bands = max(u_bands.x, 2.0);
            col = floor(base*bands+0.5)/bands * clamp(floor(length(col)*bands+0.5)/bands,0.25,1.0);
        }
        col += base * u_emit * emit_map + fx_emit_add;
        if (u_hdr == 1) { o_color = vec4(max(col, vec3(0.0)) * fm, fa); return; }
        if (u_hdr == 2) { col = max(col, vec3(0.0)); o_color = vec4(pow(col / (vec3(1.0) + col), vec3(1.0 / 2.2)) * fm, fa); return; }
        col = aces(col);
    }
    if (u_face == 1) {
        vec3 fc = gl_FrontFacing ? vec3(0.10, 0.35, 0.85) : vec3(0.85, 0.15, 0.15);
        col = fc * (0.45 + 0.55 * max(dot(n, V), 0.0));
    }
    o_color = vec4(pow(col, vec3(1.0 / 2.2)) * fm, fa);
}
"#;

/// Stretches the small off-screen picture over the view (one big triangle).
const STRETCH_VS: &str = r#"
out vec2 v_uv;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    v_uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;


const SKY_FS: &str = r#"
precision highp float;
in vec2 v_uv;
out vec4 o_color;
uniform mat4 u_inv_vp;
uniform vec3 u_campos;
uniform vec3 u_horizon;
uniform vec3 u_zenith;
uniform float u_env_strength;
uniform int u_hdr;
uniform float u_sky_rotation;
uniform sampler2D u_panorama;
uniform int u_has_panorama;
uniform vec3 u_sun_dir;
uniform vec3 u_sun_color;
uniform float u_sun_size;
vec3 environment(vec3 r) {
    r = normalize(r);
    vec3 c = mix(u_horizon, u_zenith, smoothstep(0.0,1.0,max(r.z,0.0)));
    if (u_has_panorama == 1) {
        vec2 uv = vec2(fract(atan(r.y,r.x)/6.2831853+0.5+u_sky_rotation/360.0),asin(clamp(r.z,-1.0,1.0))/3.14159265+0.5);
        c = texture(u_panorama,uv).rgb;
    } else {
        float angle = radians(u_sun_size);
        c += u_sun_color * smoothstep(cos(angle),cos(angle*0.8),dot(r,u_sun_dir));
    }
    return c * u_env_strength;
}
void main() {
    vec4 q=u_inv_vp*vec4(v_uv*2.0-1.0,1.0,1.0);
    vec4 near_q=u_inv_vp*vec4(v_uv*2.0-1.0,-1.0,1.0);
    vec3 c=environment(q.xyz/q.w-near_q.xyz/near_q.w);
    if(u_hdr==2) c=pow(c/(1.0+c),vec3(1.0/2.2));
    else if(u_hdr==0) c=pow(clamp((c*(2.51*c+0.03))/(c*(2.43*c+0.59)+0.14),0.0,1.0),vec3(1.0/2.2));
    o_color=vec4(c,1.0);
}
"#;

const STRETCH_FS: &str = r#"
precision highp float;
in vec2 v_uv;
uniform sampler2D u_tex;
out vec4 o_color;
void main() {
    o_color = texture(u_tex, v_uv);
}
"#;

const TEX_VS: &str = r#"
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec3 a_nrm;
layout(location = 2) in vec3 a_snrm;
uniform mat4 u_model;
uniform mat4 u_view;
uniform mat4 u_proj;
uniform vec4 u_bounds;
out vec2 v_uv;
void main() {
    vec2 size = max(u_bounds.zw - u_bounds.xy, vec2(1e-6));
    v_uv = vec2((a_pos.x - u_bounds.x) / size.x, (a_pos.y - u_bounds.y) / size.y);
    gl_Position = u_proj * u_view * u_model * vec4(a_pos, 1.0);
}
"#;

const TEX_FS: &str = r#"
precision highp float;
in vec2 v_uv;
uniform sampler2D u_tex;
uniform float u_opacity;
out vec4 o_color;

// Display-ready colors (video frames, particles) drawn into the HDR image:
// undo the tonemap so they look the same after it.
uniform int u_hdr;
uniform int u_tm;
uniform float u_expo;
vec3 to_scene(vec3 s) {
    if (u_hdr == 0) return s;
    vec3 y = clamp(pow(max(s, vec3(0.0)), vec3(2.2)), 0.0, 0.985);
    vec3 x;
    if (u_tm == 0) {
        vec3 a = 2.43 * y - 2.51;
        vec3 b = 0.59 * y - 0.03;
        vec3 c = 0.14 * y;
        x = (-b - sqrt(max(b * b - 4.0 * a * c, vec3(0.0)))) / (2.0 * a);
    } else if (u_tm == 1) {
        x = y / (vec3(1.0) - y);
    } else {
        x = y;
    }
    x = max(x, vec3(0.0)) / max(u_expo, 1e-4);
    if (u_hdr == 2) return pow(x / (vec3(1.0) + x), vec3(1.0 / 2.2));
    return x;
}
void main() {
    // Pixels are display-ready sRGB: no lighting, no gamma curve.
    vec4 t = texture(u_tex, vec2(v_uv.x, 1.0 - v_uv.y));
    o_color = vec4(to_scene(t.rgb), t.a * u_opacity);
    if (o_color.a <= 0.0) discard;
}
"#;

const LINE_VS: &str = r#"
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec4 a_col;
uniform mat4 u_mvp;
uniform mat4 u_model;
uniform float u_psize;
out vec4 v_col;
out vec3 v_wpos;
void main() {
    v_col = a_col;
    v_wpos = (u_model * vec4(a_pos, 1.0)).xyz;
    gl_Position = u_mvp * vec4(a_pos, 1.0);
    gl_PointSize = u_psize;
}
"#;

const LINE_FS: &str = r#"
precision highp float;
in vec4 v_col;
in vec3 v_wpos;
uniform vec3 u_campos;
uniform float u_fade;
out vec4 o_color;
void main() {
    float a = v_col.a;
    if (u_fade > 0.0) a *= clamp(1.0 - length(v_wpos.xy - u_campos.xy) / u_fade, 0.0, 1.0);
    o_color = vec4(v_col.rgb, a);
}
"#;

const GRID_VS: &str = r#"
uniform mat4 u_vp;
uniform vec3 u_campos;
uniform float u_far;
out vec3 v_wpos;
void main() {
    vec2 c[6] = vec2[6](vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0),
                        vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0));
    v_wpos = vec3(u_campos.xy + c[gl_VertexID] * u_far, 0.0);
    gl_Position = u_vp * vec4(v_wpos, 1.0);
}
"#;

const GRID_FS: &str = r#"
precision highp float;
in vec3 v_wpos;
uniform vec3 u_campos;
uniform float u_far;
out vec4 o_color;
// Coverage (0..1) of the lines every `cell` units, about one pixel wide.
float lines(vec2 p, float cell, vec2 fw) {
    vec2 g = abs(fract(p / cell - 0.5) - 0.5) * cell / fw;
    return 1.0 - clamp(min(g.x, g.y) - 0.25, 0.0, 1.0);
}
void main() {
    vec2 p = v_wpos.xy;
    vec2 fw = max(fwidth(p), vec2(1e-6));
    // Level of detail from the pixel size: cells never get under ~28 px,
    // so the floor stays calm instead of a dense mesh of lines.
    float lod = log(max(fw.x, fw.y) * 28.0) / log(10.0);
    float lf = floor(lod);
    float t = lod - lf;
    float c0 = pow(10.0, lf);
    float minor = max(lines(p, c0, fw) * (1.0 - t), lines(p, c0 * 10.0, fw));
    float major = max(lines(p, c0 * 100.0, fw) * (1.0 - t), lines(p, c0 * 1000.0, fw));
    // Fine lines stay faint; the bigger ones carry the structure.
    float a = max(minor * 0.38, major * 0.85);
    vec3 col = mix(vec3(0.34), vec3(0.44), step(minor * 0.38, major * 0.85));
    // X axis (y = 0) red, Y axis (x = 0) green.
    float ax = 1.0 - clamp(abs(p.y) / (fw.y * 1.5), 0.0, 1.0);
    float ay = 1.0 - clamp(abs(p.x) / (fw.x * 1.5), 0.0, 1.0);
    if (ax > 0.0) { col = mix(col, vec3(0.85, 0.24, 0.27), ax); a = max(a, ax); }
    if (ay > 0.0) { col = mix(col, vec3(0.45, 0.72, 0.15), ay); a = max(a, ay); }
    // Fade far away (and at grazing angles), where lines would crowd.
    float d = length(p - u_campos.xy);
    a *= 1.0 - smoothstep(0.35 * u_far, u_far, d);
    a *= clamp(1.6 - max(fw.x, fw.y) / max(abs(u_campos.z), 1e-3) * 12.0, 0.0, 1.0);
    if (a < 0.003) discard;
    o_color = vec4(col, a);
}
"#;

const PART_VS: &str = r#"
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec4 a_col;
layout(location = 2) in vec2 a_uv;
layout(location = 3) in float a_tex;
uniform mat4 u_mvp;
out vec4 v_col;
out vec2 v_uv;
out float v_tex;
void main() {
    v_col = a_col;
    v_uv = a_uv;
    v_tex = a_tex;
    gl_Position = u_mvp * vec4(a_pos, 1.0);
}
"#;

// Procedural particle sprites (ids must match ParticleTex::shader_id):
// 0 dot, 1 puff, 2 streak, 3 star, 4 ring, 5 square, 6 bubble.
const PART_FS: &str = r#"
precision highp float;
in vec4 v_col;
in vec2 v_uv;
in float v_tex;
out vec4 o_color;

// Display-ready colors (video frames, particles) drawn into the HDR image:
// undo the tonemap so they look the same after it.
uniform int u_hdr;
uniform int u_tm;
uniform float u_expo;
vec3 to_scene(vec3 s) {
    if (u_hdr == 0) return s;
    vec3 y = clamp(pow(max(s, vec3(0.0)), vec3(2.2)), 0.0, 0.985);
    vec3 x;
    if (u_tm == 0) {
        vec3 a = 2.43 * y - 2.51;
        vec3 b = 0.59 * y - 0.03;
        vec3 c = 0.14 * y;
        x = (-b - sqrt(max(b * b - 4.0 * a * c, vec3(0.0)))) / (2.0 * a);
    } else if (u_tm == 1) {
        x = y / (vec3(1.0) - y);
    } else {
        x = y;
    }
    x = max(x, vec3(0.0)) / max(u_expo, 1e-4);
    if (u_hdr == 2) return pow(x / (vec3(1.0) + x), vec3(1.0 / 2.2));
    return x;
}
void main() {
    vec2 p = v_uv * 2.0 - 1.0;
    float r = length(p);
    float a = 1.0;
    int t = int(v_tex + 0.5);
    if (t == 0) {
        a = clamp(1.0 - r, 0.0, 1.0);
        a *= a;
    } else if (t == 1) {
        a = clamp(1.0 - r, 0.0, 1.0);
        a = a * a * (0.75 + 0.25 * sin(v_uv.x * 23.0) * sin(v_uv.y * 19.0));
    } else if (t == 2) {
        a = clamp(1.0 - abs(p.x), 0.0, 1.0);
        a = a * a * clamp(1.0 - abs(p.y) * 0.9, 0.0, 1.0);
    } else if (t == 3) {
        a = clamp(1.0 - r * 1.6, 0.0, 1.0)
            + clamp(1.0 - abs(p.x) * 14.0, 0.0, 1.0) * clamp(1.0 - abs(p.y), 0.0, 1.0)
            + clamp(1.0 - abs(p.y) * 14.0, 0.0, 1.0) * clamp(1.0 - abs(p.x), 0.0, 1.0);
        a = clamp(a, 0.0, 1.0);
    } else if (t == 4) {
        a = clamp(1.0 - abs(r - 0.68) * 4.5, 0.0, 1.0);
        a = a * a + clamp(1.0 - r, 0.0, 1.0) * 0.15;
    } else if (t == 5) {
        a = (abs(p.x) < 0.8 && abs(p.y) < 0.5) ? 1.0 : 0.0;
    } else if (t == 7) {
        a = 1.0;
    } else if (t == 8) {
        a = clamp((1.0 - r) * 24.0, 0.0, 1.0);
    } else {
        a = r < 1.0 ? clamp((r - 0.78) * 6.0, 0.0, 1.0) * clamp((1.0 - r) * 12.0, 0.0, 1.0) + 0.12 : 0.0;
        float hl = clamp(1.0 - length(vec2(p.x + 0.35, p.y - 0.4)) * 5.0, 0.0, 1.0);
        a = clamp(a + hl, 0.0, 1.0);
    }
    if (a < 0.004) discard;
    o_color = vec4(to_scene(v_col.rgb), v_col.a * a);
}
"#;

/// Every scene shader (name, vertex, fragment), for the compile test.
#[cfg(test)]
pub const SCENE_SHADERS: [(&str, &str, &str); 6] =
    [("shadow",SHADOW_VS,SHADOW_FS),("sky",STRETCH_VS,SKY_FS),("mesh", MESH_VS, MESH_FS), ("line", LINE_VS, LINE_FS), ("tex", TEX_VS, TEX_FS), ("part", PART_VS, PART_FS)];

/// `#version` line (+ default precision on GLES).
pub fn shader_header(embedded: bool) -> &'static str {
    if embedded {
        "#version 300 es\nprecision highp float;\n"
    } else {
        "#version 330 core\n"
    }
}

pub(crate) unsafe fn compile(gl: &glow::Context, embedded: bool, vs: &str, fs: &str) -> Result<glow::Program, String> {
    let header = shader_header(embedded);
    let prog = gl.create_program()?;
    let mut shaders = Vec::new();
    for (ty, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
        let s = gl.create_shader(ty)?;
        gl.shader_source(s, &format!("{header}{src}"));
        gl.compile_shader(s);
        if !gl.get_shader_compile_status(s) {
            return Err(gl.get_shader_info_log(s));
        }
        gl.attach_shader(prog, s);
        shaders.push(s);
    }
    gl.link_program(prog);
    if !gl.get_program_link_status(prog) {
        return Err(gl.get_program_info_log(prog));
    }
    for s in shaders {
        gl.detach_shader(prog, s);
        gl.delete_shader(s);
    }
    Ok(prog)
}

unsafe fn upload(gl: &glow::Context, data: &[f32], layout: &[(u32, i32)]) -> Result<(glow::VertexArray, glow::Buffer), String> {
    let vao = gl.create_vertex_array()?;
    let vbo = match gl.create_buffer() {
        Ok(vbo) => vbo,
        Err(error) => {
            gl.delete_vertex_array(vao);
            return Err(error);
        }
    };
    gl.bind_vertex_array(Some(vao));
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
    gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(data), glow::STATIC_DRAW);
    let stride: i32 = layout.iter().map(|l| l.1).sum::<i32>() * 4;
    let mut off = 0;
    for &(loc, n) in layout {
        gl.enable_vertex_attrib_array(loc);
        gl.vertex_attrib_pointer_f32(loc, n, glow::FLOAT, false, stride, off);
        off += n * 4;
    }
    gl.bind_vertex_array(None);
    Ok((vao, vbo))
}

fn bytes(d: &[f32]) -> &[u8] {
    // SAFETY: f32 has no padding and any byte pattern is valid u8.
    unsafe { std::slice::from_raw_parts(d.as_ptr() as *const u8, std::mem::size_of_val(d)) }
}

/// A cube from (-.5,-.5,-.5) to (.5,.5,.5) in the mesh vertex layout.
fn unit_box() -> Vec<f32> {
    let mut v = Vec::with_capacity(36 * 11);
    for axis in 0..3usize {
        for sign in [-1.0f32, 1.0] {
            let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
            let corner = |i: f32, j: f32| {
                let mut p = [0.0f32; 3];
                p[axis] = sign * 0.5;
                p[a] = i * 0.5;
                p[b] = j * 0.5;
                p
            };
            let mut n = [0.0f32; 3];
            n[axis] = sign;
            let quad = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)];
            for k in [0, 1, 2, 0, 2, 3] {
                v.extend_from_slice(&quad[k]);
                v.extend_from_slice(&n);
                v.extend_from_slice(&n);
                v.extend_from_slice(&[0.0, 0.0]);
            }
        }
    }
    v
}

const MESH_LAYOUT: [(u32, i32); 4] = [(0, 3), (1, 3), (2, 3), (3, 2)];
const MESH_LAYOUT_COLOR: [(u32, i32); 5] = [(0, 3), (1, 3), (2, 3), (3, 2), (4, 4)];
const LINE_LAYOUT: [(u32, i32); 2] = [(0, 3), (1, 4)];
const PART_LAYOUT: [(u32, i32); 4] = [(0, 3), (1, 4), (2, 2), (3, 1)];

impl Renderer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let embedded = gl.version().is_embedded;
        unsafe {
            let gpu_name = format!("{} ({})", gl.get_parameter_string(glow::RENDERER), gl.get_parameter_string(glow::VERSION));
            let sky_prog = compile(gl, embedded, STRETCH_VS, SKY_FS)?;
            let shadow_prog = compile(gl, embedded, SHADOW_VS, SHADOW_FS)?;
            let mesh_prog = compile(gl, embedded, MESH_VS, MESH_FS)?;
            let line_prog = compile(gl, embedded, LINE_VS, LINE_FS)?;
            let tex_prog = compile(gl, embedded, TEX_VS, TEX_FS)?;
            let part_prog = compile(gl, embedded, PART_VS, PART_FS)?;
            let stretch_prog = compile(gl, embedded, STRETCH_VS, STRETCH_FS)?;
            let stretch_vao = gl.create_vertex_array()?;
            let (batch_vao, batch_vbo) = upload(gl, &[], &LINE_LAYOUT)?;
            let (part_vao, part_vbo) = upload(gl, &[], &PART_LAYOUT)?;
            let grid_prog = compile(gl, embedded, GRID_VS, GRID_FS)?;
            let (box_vao, box_vbo) = upload(gl, &unit_box(), &MESH_LAYOUT)?;
            Ok(Self {
                stats: RenderStats::default(),
                timer: None,
                shadow: None,
                shadow_matrix: None,
                shadow_prog,
                sky_prog,
                mesh_prog,
                line_prog,
                tex_prog,
                part_prog,
                cache: HashMap::new(),
                tex_cache: HashMap::new(),
                video_cache: HashMap::new(),
                batch_vao,
                batch_vbo,
                part_vao,
                part_vbo,
                grid_prog,
                frame: 0,
                embedded,
                hdr: (0, 0, 1.0),
                post: None,
                gpu_name,
                scale_target: None,
                stretch_prog,
                stretch_vao,
                box_vao,
                box_vbo,
                shadow_draws: 0,
                surf_maps_on: false,
                fx_progs: HashMap::new(),
                rgba16f_sky_supported: !embedded || gl.version().major >= 3,
            })
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        unsafe {
            self.free_shadow(gl);
            gl.delete_program(self.shadow_prog);
            gl.delete_program(self.sky_prog);
            for (_, m) in self.cache.drain() {
                Self::free(gl, &m);
            }
            for (_, t) in self.video_cache.drain() {
                gl.delete_texture(t.tex);
            }
            for (_, t) in self.tex_cache.drain() {
                gl.delete_texture(t.tex);
            }
            if let Some(Ok(mut p)) = self.post.take() {
                p.destroy(gl);
            }
            self.free_scale_target(gl);
            gl.delete_program(self.stretch_prog);
            gl.delete_vertex_array(self.stretch_vao);
            gl.delete_program(self.mesh_prog);
            for (_, (prog, _)) in self.fx_progs.drain() {
                if let Some(p) = prog {
                    gl.delete_program(p);
                }
            }
            gl.delete_program(self.line_prog);
            gl.delete_program(self.tex_prog);
            gl.delete_program(self.part_prog);
            gl.delete_vertex_array(self.batch_vao);
            gl.delete_buffer(self.batch_vbo);
            gl.delete_vertex_array(self.part_vao);
            gl.delete_buffer(self.part_vbo);
            gl.delete_program(self.grid_prog);
            gl.delete_vertex_array(self.box_vao);
            gl.delete_buffer(self.box_vbo);
        }
    }

    unsafe fn environment_uniforms(&mut self, gl: &glow::Context, p: glow::Program, d: &FrameDesc) {
        let u = |n: &str| gl.get_uniform_location(p,n);
        gl.uniform_3_f32_slice(u("u_horizon").as_ref(),&d.lighting.horizon);
        gl.uniform_3_f32_slice(u("u_zenith").as_ref(),&d.lighting.zenith);
        gl.uniform_3_f32_slice(u("u_sun_color").as_ref(),&d.lighting.sun_color);
        gl.uniform_1_f32(u("u_sky_rotation").as_ref(),d.lighting.sky_rotation);
        gl.uniform_1_f32(u("u_sun_size").as_ref(),d.lighting.sun_size.clamp(0.1,20.0));
        gl.uniform_1_f32(u("u_env_strength").as_ref(),d.lighting.environment_strength.clamp(0.0,10.0));
        let dir = d.shadow_light.and_then(|i| d.lights.get(i)).filter(|l| l.pos[3]<0.5)
            .map(|l| Vec3::new(l.pos[0],l.pos[1],l.pos[2]).normalize_or(Vec3::Z)).unwrap_or(Vec3::Z);
        gl.uniform_3_f32_slice(u("u_sun_dir").as_ref(),&dir.to_array());
        gl.active_texture(glow::TEXTURE4);
        let tex=d.panorama.as_ref().and_then(|img| self.get_tex(gl,img,true));
        gl.bind_texture(glow::TEXTURE_2D,tex);
        gl.uniform_1_i32(u("u_panorama").as_ref(),4);
        gl.uniform_1_i32(u("u_has_panorama").as_ref(),tex.is_some() as i32);
    }

    /// Depth map and matrix of the shadow-casting light from the last frame.
    pub(crate) fn shadow_state(&self) -> Option<(glow::Texture, Mat4)> {
        Some((self.shadow.as_ref()?.tex, self.shadow_matrix?))
    }

    unsafe fn free_shadow(&mut self, gl: &glow::Context) {
        if let Some(s) = self.shadow.take() {
            gl.delete_framebuffer(s.fb);
            gl.delete_texture(s.tex);
        }
    }

    /// A single bounded depth map, reused by viewport and export. Transparent
    /// surfaces do not cast opaque silhouettes; video and particles keep their paths.
    unsafe fn draw_shadow(&mut self, gl: &glow::Context, d: &FrameDesc) -> Option<(usize, Mat4)> {
        if !d.lighting.shadows { self.free_shadow(gl); return None; }
        let index = d.shadow_light?;
        let l = d.lights.get(index)?;
        if index >= 8 || l.pos[3] == 1.0 { return None; }
        let size = d.lighting.lighting_quality.shadow_size().min(gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE));
        if size < 256 { return None; }
        let fb = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
        let mut viewport = [0;4];
        gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
        if self.shadow.as_ref().is_none_or(|s| s.size != size) {
            self.free_shadow(gl);
            let tex = gl.create_texture().ok()?;
            let target = match gl.create_framebuffer() {
                Ok(f) => f,
                Err(_) => { gl.delete_texture(tex); return None; }
            };
            gl.active_texture(glow::TEXTURE3);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_image_2d(glow::TEXTURE_2D,0,glow::DEPTH_COMPONENT24 as i32,size,size,0,glow::DEPTH_COMPONENT,glow::UNSIGNED_INT,glow::PixelUnpackData::Slice(None));
            for parameter in [glow::TEXTURE_MIN_FILTER,glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D,parameter,glow::NEAREST as i32);
            }
            for parameter in [glow::TEXTURE_WRAP_S,glow::TEXTURE_WRAP_T] {
                gl.tex_parameter_i32(glow::TEXTURE_2D,parameter,glow::CLAMP_TO_EDGE as i32);
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER,Some(target));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER,glow::DEPTH_ATTACHMENT,glow::TEXTURE_2D,Some(tex),0);
            gl.draw_buffers(&[glow::NONE]);
            gl.read_buffer(glow::NONE);
            let complete = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            gl.bind_framebuffer(glow::FRAMEBUFFER,fb);
            if !complete {
                gl.delete_framebuffer(target); gl.delete_texture(tex);
                return None;
            }
            self.shadow = Some(ShadowTarget { fb: target, tex, size, key: 0 });
        }
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for it in &d.items {
            let Some((lo,hi))=it.mesh.bounds else {continue};
            for x in [lo.x,hi.x] { for y in [lo.y,hi.y] { for z in [lo.z,hi.z] {
                let p = it.model.transform_point3(Vec3::new(x,y,z));
                min = min.min(p); max = max.max(p);
            }}}

        }
        if !min.is_finite() || !max.is_finite() { return None; }
        let center = (min+max)*0.5;
        let radius = ((max-min).length()*0.55).clamp(1.0,d.lighting.shadow_distance.clamp(1.0,200.0));
        let (eye, direction) = if l.pos[3] < 0.5 {
            let dir = Vec3::from_array([l.pos[0],l.pos[1],l.pos[2]]).normalize_or(Vec3::Z);
            (center+dir*radius*2.0,-dir)
        } else {
            (Vec3::new(l.pos[0],l.pos[1],l.pos[2]),Vec3::from_array(l.dir).normalize_or(-Vec3::Z))
        };
        let up = if direction.dot(Vec3::Z).abs() > 0.95 { Vec3::Y } else { Vec3::Z };
        let view = crate::camera::look_at(eye,eye+direction,up);
        let proj = if l.pos[3] < 0.5 {
            crate::camera::orthographic(-radius,radius,-radius,radius,0.05,radius*4.0)
        } else {
            crate::camera::perspective((2.0*l.color[3].clamp(-0.999,0.999).acos()).clamp(0.02,3.12),1.0,0.05,d.lighting.shadow_distance.clamp(1.0,200.0))
        };
        let matrix = proj*view;
        // The map depends on the light and the casters, not on the camera:
        // while orbiting it stays valid and is not drawn again.
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            size.hash(&mut h);
            matrix.to_cols_array().iter().for_each(|f| f.to_bits().hash(&mut h));
            for it in d.items.iter().filter(|it| it.cast_shadow && it.color[3] >= 0.999) {
                (Arc::as_ptr(&it.mesh) as usize).hash(&mut h);
                it.mesh.tris.len().hash(&mut h);
                it.model.to_cols_array().iter().for_each(|f| f.to_bits().hash(&mut h));
                it.uv_transform.iter().for_each(|f| f.to_bits().hash(&mut h));
                // Live paint updates refresh albedo pixels only and must not invalidate
                // the shadow-map FBO every stroke frame.
                it.base_tex
                    .as_ref()
                    .map(|t| if t.live { usize::MAX } else { Arc::as_ptr(t) as usize })
                    .hash(&mut h);
            }
            h.finish()
        };
        if self.shadow.as_ref().is_some_and(|s| s.key == key) {
            return Some((index, matrix));
        }
        self.shadow_draws += 1;
        let scissor = gl.is_enabled(glow::SCISSOR_TEST);
        gl.disable(glow::SCISSOR_TEST);
        gl.disable(glow::BLEND);
        gl.disable(glow::STENCIL_TEST);
        gl.disable(glow::CULL_FACE);
        gl.enable(glow::DEPTH_TEST);
        gl.depth_mask(true);
        gl.depth_func(glow::LEQUAL);
        gl.bind_framebuffer(glow::FRAMEBUFFER, self.shadow.as_ref().map(|s| s.fb));
        gl.viewport(0,0,size,size);
        gl.clear_depth_f32(1.0);
        gl.clear(glow::DEPTH_BUFFER_BIT);
        gl.use_program(Some(self.shadow_prog));
        let loc = gl.get_uniform_location(self.shadow_prog,"u_mvp");
        let (u_base, u_has_base, u_uv) = (gl.get_uniform_location(self.shadow_prog,"u_base"), gl.get_uniform_location(self.shadow_prog,"u_has_base"), gl.get_uniform_location(self.shadow_prog,"u_uv"));
        gl.vertex_attrib_4_f32(4,1.0,1.0,1.0,1.0);
        for it in &d.items {
            if !it.cast_shadow || it.color[3] < 0.999 { continue; }
            gl.active_texture(glow::TEXTURE0);
            let tex=it.base_tex.as_ref().and_then(|img|self.get_tex(gl,img,true));
            gl.bind_texture(glow::TEXTURE_2D,tex);
            gl.uniform_1_i32(u_base.as_ref(),0);
            gl.uniform_1_i32(u_has_base.as_ref(),tex.is_some() as i32);
            gl.uniform_4_f32_slice(u_uv.as_ref(),&it.uv_transform);
            if let Some((vao,count,_,_)) = self.gpu(gl,&it.mesh) {
                gl.uniform_matrix_4_f32_slice(loc.as_ref(),false,&(matrix*it.model).to_cols_array());
                gl.bind_vertex_array(Some(vao));
                gl.draw_arrays(glow::TRIANGLES,0,count);
            }
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER,fb);
        gl.viewport(viewport[0],viewport[1],viewport[2],viewport[3]);
        if scissor { gl.enable(glow::SCISSOR_TEST); }
        if let Some(s) = self.shadow.as_mut() { s.key = key; }
        Some((index,matrix))
    }

    unsafe fn free(gl: &glow::Context, m: &GpuMesh) {
        gl.delete_vertex_array(m.vao);
        gl.delete_buffer(m.vbo);
        gl.delete_vertex_array(m.evao);
        gl.delete_buffer(m.evbo);
    }

    fn gpu(&mut self, gl: &glow::Context, mesh: &Arc<RenderMesh>) -> Option<(glow::VertexArray, i32, glow::VertexArray, i32)> {
        // Stable IDs use bit 0 = 1 so they never collide with aligned Arc pointers.
        let key = if mesh.stable_id != 0 {
            ((mesh.stable_id as usize) << 1) | 1
        } else {
            Arc::as_ptr(mesh) as usize
        };
        let frame = self.frame;
        let new_count = (mesh.tris.len() / mesh.stride) as i32;
        let new_ecount = (mesh.edges.len() / 3) as i32;
        if let Some(g) = self.cache.get_mut(&key) {
            if Arc::ptr_eq(&g.keep, mesh) {
                g.last_used = frame;
                return Some((g.vao, g.count, g.evao, g.ecount));
            }
            if mesh.stable_id != 0 && g.count == new_count && g.stride == mesh.stride && g.ecount == new_ecount {
                if g.data_rev != mesh.data_rev {
                    unsafe {
                        gl.bind_buffer(glow::ARRAY_BUFFER, Some(g.vbo));
                        gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes(&mesh.tris));
                    }
                    g.data_rev = mesh.data_rev;
                }
                g.keep = mesh.clone();
                g.last_used = frame;
                return Some((g.vao, g.count, g.evao, g.ecount));
            }
        }
        unsafe {
            let layout: &[(u32, i32)] = if mesh.stride == 15 { &MESH_LAYOUT_COLOR } else { &MESH_LAYOUT };
            let (vao, vbo) = upload(gl, &mesh.tris, layout).ok()?;
            let (evao, evbo) = match upload(gl, &mesh.edges, &[(0, 3)]) {
                Ok(buffers) => buffers,
                Err(error) => {
                    gl.delete_vertex_array(vao);
                    gl.delete_buffer(vbo);
                    log::error!("Cannot upload mesh edges: {error}");
                    return None;
                }
            };
            let g = GpuMesh {
                keep: mesh.clone(),
                vao,
                vbo,
                count: new_count,
                stride: mesh.stride,
                data_rev: mesh.data_rev,
                evao,
                evbo,
                ecount: new_ecount,
                last_used: frame,
            };
            let out = (g.vao, g.count, g.evao, g.ecount);
            if let Some(old) = self.cache.insert(key, g) {
                Self::free(gl, &old);
            }
            Some(out)
        }
    }

    fn evict(&mut self, gl: &glow::Context) {
        let frame = self.frame;
        let stale: Vec<usize> = self.cache.iter().filter(|(_, g)| frame - g.last_used > 3).map(|(k, _)| *k).collect();
        for k in stale {
            if let Some(g) = self.cache.remove(&k) {
                unsafe { Self::free(gl, &g) };
            }
        }
        let stale_video: Vec<u64> = self.video_cache.iter().filter(|(_, t)| frame - t.last_used > 3).map(|(k, _)| *k).collect();
        for key in stale_video {
            if let Some(t) = self.video_cache.remove(&key) {
                unsafe { gl.delete_texture(t.tex) };
            }
        }
        let stale_tex: Vec<usize> = self.tex_cache.iter().filter(|(_, g)| frame - g.last_used > 30).map(|(k, _)| *k).collect();
        for k in stale_tex {
            if let Some(t) = self.tex_cache.remove(&k) {
                unsafe { gl.delete_texture(t.tex) };
            }
        }
        let stale_fx: Vec<u64> = self
            .fx_progs
            .iter()
            .filter(|(_, (_, last))| frame.saturating_sub(*last) > 300)
            .map(|(k, _)| *k)
            .collect();
        for k in stale_fx {
            if let Some((Some(prog), _)) = self.fx_progs.remove(&k) {
                unsafe { gl.delete_program(prog) };
            }
        }
    }

    fn tex(&mut self, gl: &glow::Context, id: u64, px: &crate::media::VideoFrame) -> Option<glow::Texture> {
        let frame = self.frame;
        if let Some(t) = self.video_cache.get_mut(&id) {
            t.last_used = frame;
            return Some(t.tex);
        }
        unsafe {
            let tex = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                px.width as i32,
                px.height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&px.rgba)),
            );
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            gl.generate_mipmap(glow::TEXTURE_2D);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            self.video_cache.insert(id, VideoGpuTex { tex, last_used: frame });
            Some(tex)
        }
    }

    fn get_tex(&mut self, gl: &glow::Context, img: &Arc<crate::textures::TexImage>, srgb: bool) -> Option<glow::Texture> {
        // A texture being painted keeps one GPU texture that is refreshed in place.
        let key = if img.live { usize::MAX - srgb as usize } else { Arc::as_ptr(img) as usize };
        if let Some(g) = self.tex_cache.get_mut(&key) {
            if Arc::ptr_eq(&g.keep, img) {
                g.last_used = self.frame;
                return Some(g.tex);
            }
        }
        if img.width == 0 || img.height == 0 {
            return None;
        }
        // Incremental dirty-rectangle upload for active paint strokes (zero full-buffer flip/upload).
        if img.live {
            if let Some(patch) = img.patch.as_ref() {
                if let Some(g) = self.tex_cache.get_mut(&key) {
                    if g.width == img.width && g.height == img.height {
                        unsafe {
                            gl.bind_texture(glow::TEXTURE_2D, Some(g.tex));
                            let [rx, ry, rw, rh] = patch.rect;
                            if rw > 0 && rh > 0 && rx + rw <= img.width && ry + rh <= img.height && patch.rgba.len() == (rw * rh * 4) as usize {
                                let row_bytes = (rw as usize) * 4;
                                let mut flipped_patch = vec![0u8; patch.rgba.len()];
                                for y in 0..rh as usize {
                                    let dst = y * row_bytes;
                                    let src = (rh as usize - 1 - y) * row_bytes;
                                    flipped_patch[dst..dst + row_bytes].copy_from_slice(&patch.rgba[src..src + row_bytes]);
                                }
                                let gl_y = (img.height - (ry + rh)) as i32;
                                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
                                gl.tex_sub_image_2d(
                                    glow::TEXTURE_2D,
                                    0,
                                    rx as i32,
                                    gl_y,
                                    rw as i32,
                                    rh as i32,
                                    glow::RGBA,
                                    glow::UNSIGNED_BYTE,
                                    glow::PixelUnpackData::Slice(Some(&flipped_patch)),
                                );
                                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                            }
                            if patch.in_stroke {
                                if !g.linear_filter {
                                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
                                    g.linear_filter = true;
                                }
                            } else {
                                if g.linear_filter {
                                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
                                    g.linear_filter = false;
                                }
                                gl.generate_mipmap(glow::TEXTURE_2D);
                            }
                        }
                        g.keep = img.clone();
                        g.last_used = self.frame;
                        return Some(g.tex);
                    }
                }
                if img.rgba.is_empty() {
                    return self.tex_cache.get(&key).map(|g| g.tex);
                }
            }
        }
        if img.rgba.len() != (img.width * img.height * 4) as usize {
            return None;
        }
        // Pixels arrive rows top-first; GL row 0 is the bottom (V = 0).
        let w = img.width as usize;
        let h = img.height as usize;
        let mut flipped = vec![0u8; img.rgba.len()];
        for y in 0..h {
            flipped[y * w * 4..(y + 1) * w * 4].copy_from_slice(&img.rgba[(h - 1 - y) * w * 4..(h - y) * w * 4]);
        }
        unsafe {
            if img.live {
                if let Some(g) = self.tex_cache.get_mut(&key) {
                    if g.width == img.width && g.height == img.height {
                        gl.bind_texture(glow::TEXTURE_2D, Some(g.tex));
                        if g.linear_filter {
                            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
                            g.linear_filter = false;
                        }
                        gl.tex_sub_image_2d(
                            glow::TEXTURE_2D,
                            0,
                            0,
                            0,
                            img.width as i32,
                            img.height as i32,
                            glow::RGBA,
                            glow::UNSIGNED_BYTE,
                            glow::PixelUnpackData::Slice(Some(&flipped)),
                        );
                        gl.generate_mipmap(glow::TEXTURE_2D);
                        g.keep = img.clone();
                        g.last_used = self.frame;
                        return Some(g.tex);
                    }
                }
            }
            let t = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::REPEAT as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::REPEAT as i32);

            let mut linear_filter = false;
            let mut uploaded_hdr = false;
            if img.upload_kind(self.rgba16f_sky_supported) == crate::textures::TexUploadKind::Rgba16f {
                if let Some(f16_pixels) = img.hdr_f16.as_ref() {
                    let row_u16 = w * 4;
                    let mut flipped_f16 = vec![0u16; f16_pixels.len()];
                    for y in 0..h {
                        flipped_f16[y * row_u16..(y + 1) * row_u16]
                            .copy_from_slice(&f16_pixels[(h - 1 - y) * row_u16..(h - y) * row_u16]);
                    }
                    let mut flipped_bytes = Vec::with_capacity(flipped_f16.len() * 2);
                    for half in flipped_f16 {
                        flipped_bytes.extend_from_slice(&half.to_ne_bytes());
                    }
                    // Drain any prior unrelated GL error before probing RGBA16F upload.
                    while gl.get_error() != glow::NO_ERROR {}
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        glow::RGBA16F as i32,
                        img.width as i32,
                        img.height as i32,
                        0,
                        glow::RGBA,
                        glow::HALF_FLOAT,
                        glow::PixelUnpackData::Slice(Some(&flipped_bytes)),
                    );
                    if gl.get_error() == glow::NO_ERROR {
                        gl.generate_mipmap(glow::TEXTURE_2D);
                        if gl.get_error() != glow::NO_ERROR {
                            // Some GLES drivers allow RGBA16F sampling but disallow mipmap gen
                            // without EXT_color_buffer_float: keep linear HDR sampling safely.
                            gl.tex_parameter_i32(
                                glow::TEXTURE_2D,
                                glow::TEXTURE_MIN_FILTER,
                                glow::LINEAR as i32,
                            );
                            linear_filter = true;
                        }
                        uploaded_hdr = true;
                    } else {
                        self.rgba16f_sky_supported = false;
                    }
                }
            }

            if !uploaded_hdr {
                let internal = if srgb { glow::SRGB8_ALPHA8 } else { glow::RGBA8 };
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    internal as i32,
                    img.width as i32,
                    img.height as i32,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&flipped)),
                );
                gl.generate_mipmap(glow::TEXTURE_2D);
            }
            if let Some(old) = self.tex_cache.insert(
                key,
                GpuTex { keep: img.clone(), tex: t, width: img.width, height: img.height, linear_filter, last_used: self.frame },
            ) {
                gl.delete_texture(old.tex);
            }
            Some(t)
        }
    }

    fn tex_unit(
        &mut self,
        gl: &glow::Context,
        unit: u32,
        sampler: &Option<glow::UniformLocation>,
        has: &Option<glow::UniformLocation>,
        img: &Option<Arc<crate::textures::TexImage>>,
        srgb: bool,
    ) {
        let t = img.as_ref().and_then(|im| self.get_tex(gl, im, srgb));
        unsafe {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, t);
            gl.uniform_1_i32(sampler.as_ref(), unit as i32);
            gl.uniform_1_i32(has.as_ref(), t.is_some() as i32);
        }
    }

    /// Surface maps on units 5..8 (unit 3 is the shadow map, 4 the panorama).
    fn bind_surface_tex(&mut self, gl: &glow::Context, p: glow::Program, it: &DrawItem) {
        let any = it.surface.rough_tex.is_some() || it.surface.metal_tex.is_some() || it.surface.ao_tex.is_some() || it.surface.height_tex.is_some();
        if !any && !self.surf_maps_on {
            return;
        }
        self.surf_maps_on = any;
        let maps = [
            ("rough", &it.surface.rough_tex, 5u32),
            ("metal", &it.surface.metal_tex, 6),
            ("ao", &it.surface.ao_tex, 7),
            ("height", &it.surface.height_tex, 8),
        ];
        for (name, img, unit) in maps {
            let t = img.as_ref().and_then(|im| self.get_tex(gl, im, false));
            unsafe {
                gl.active_texture(glow::TEXTURE0 + unit);
                gl.bind_texture(glow::TEXTURE_2D, t);
                gl.uniform_1_i32(gl.get_uniform_location(p, &format!("u_{name}_tex")).as_ref(), unit as i32);
                gl.uniform_1_i32(gl.get_uniform_location(p, &format!("u_has_{name}")).as_ref(), t.is_some() as i32);
            }
        }
        unsafe { gl.active_texture(glow::TEXTURE0) };
    }

    fn bind_item_tex(&mut self, gl: &glow::Context, locs: &TexLocs, it: &DrawItem) {
        self.tex_unit(gl, 0, &locs.0, &locs.1, &it.base_tex, true);
        self.tex_unit(gl, 1, &locs.2, &locs.3, &it.norm_tex, false);
        self.tex_unit(gl, 2, &locs.4, &locs.5, &it.emit_tex, true);
        unsafe {
            gl.active_texture(glow::TEXTURE0);
        }
    }

    /// Draw the viewport. GL viewport/scissor are already set by egui.
    pub fn paint(&mut self, gl: &glow::Context, d: &FrameDesc, vp_px: [f32; 2], o: PaintOpts) {
        // Release obsolete animated/sculpt buffers before uploading their
        // replacement. Current frame descriptors and CPU caches own live meshes.
        self.cache.retain(|_, mesh| {
            if Arc::strong_count(&mesh.keep) > 1 { return true; }
            unsafe { Self::free(gl, mesh); }
            false
        });
        // Read the measurement of an earlier frame (without waiting for it).
        if let Some(q) = self.timer {
            unsafe {
                if gl.get_query_parameter_u32(q, glow::QUERY_RESULT_AVAILABLE) != 0 {
                    let ns = gl.get_query_parameter_u32(q, glow::QUERY_RESULT);
                    let ms = ns as f32 / 1.0e6;
                    self.stats.gpu_ms = Some(self.stats.gpu_ms.map_or(ms, |old| old * 0.7 + ms * 0.3));
                    gl.delete_query(q);
                    self.timer = None;
                }
            }
        }
        let v = gl.version();
        let can_time = !self.embedded && (v.major * 10 + v.minor >= 33 || gl.supported_extensions().contains("GL_ARB_timer_query"));
        let started = o.measure && can_time && self.timer.is_none() && unsafe {
            match gl.create_query() {
                Ok(q) => {
                    gl.begin_query(glow::TIME_ELAPSED, q);
                    self.timer = Some(q);
                    true
                }
                Err(_) => false,
            }
        };
        let cpu = std::time::Instant::now();
        self.paint_frame(gl, d, vp_px, o);
        let ms = cpu.elapsed().as_secs_f32() * 1000.0;
        self.stats.cpu_ms = if self.stats.cpu_ms == 0.0 { ms } else { self.stats.cpu_ms * 0.8 + ms * 0.2 };
        if started {
            unsafe { gl.end_query(glow::TIME_ELAPSED) };
        }
    }

    fn paint_frame(&mut self, gl: &glow::Context, d: &FrameDesc, vp_px: [f32; 2], o: PaintOpts) {
        self.frame += 1;
        if o.trim {
            self.trim(gl);
        }
        if let Some(p) = &d.post {
            if self.paint_post(gl, d, p, vp_px) {
                self.evict(gl);
                return;
            }
        }
        unsafe {
            gl.clear_color(d.background[0], d.background[1], d.background[2], d.background[3]);
            gl.clear_depth_f32(1.0);
            gl.clear_stencil(0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
            self.draw_scene(gl, d, vp_px, true, true);
            self.restore(gl);
        }
        unsafe {
            let size = [(vp_px[0] * o.scale).round() as i32, (vp_px[1] * o.scale).round() as i32];
            let target = if o.scale < 0.999 && size[0] >= 16 && size[1] >= 16 { self.scale_target(gl, size[0], size[1]) } else { None };
            if let Some((fb, tex, tw, th)) = target {
                // Draw small (with smoothed edges), then stretch onto the view.
                let prev_fb = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
                let mut prev_vp = [0i32; 4];
                gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_vp);
                let scissor = gl.is_enabled(glow::SCISSOR_TEST);
                let msaa_fb = self.scale_target.as_ref().and_then(|t| t.msaa.map(|m| m.0));
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(msaa_fb.unwrap_or(fb)));
                gl.disable(glow::SCISSOR_TEST);
                gl.viewport(0, 0, tw, th);
                self.clear_view(gl, d);
                self.draw_scene(gl, d, [tw as f32, th as f32], true, true);
                self.restore(gl);
                if let Some(m) = msaa_fb {
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(m));
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fb));
                    gl.blit_framebuffer(0, 0, tw, th, 0, 0, tw, th, glow::COLOR_BUFFER_BIT, glow::NEAREST);
                }
                gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fb);
                if scissor {
                    gl.enable(glow::SCISSOR_TEST);
                }
                gl.viewport(o.dest[0], o.dest[1], o.dest[2], o.dest[3]);
                gl.disable(glow::DEPTH_TEST);
                gl.disable(glow::BLEND);
                gl.use_program(Some(self.stretch_prog));
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.uniform_1_i32(gl.get_uniform_location(self.stretch_prog, "u_tex").as_ref(), 0);
                gl.bind_vertex_array(Some(self.stretch_vao));
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                self.restore(gl);
                gl.viewport(prev_vp[0], prev_vp[1], prev_vp[2], prev_vp[3]);
            } else {
                self.clear_view(gl, d);
                self.draw_scene(gl, d, vp_px, true, true);
                self.restore(gl);
            }
        }
        self.evict(gl);
    }

    pub fn frame_count(&self) -> u64 {
        self.frame
    }

    /// Set how the next scene pass writes color (see `u_hdr`).
    pub fn set_hdr(&mut self, mode: i32, tonemap: i32, exposure: f32) {
        self.hdr = (mode, tonemap, exposure);
    }

    /// The post pipeline, created on first use. `None` if this GPU cannot run it.
    fn take_post(&mut self, gl: &glow::Context) -> Option<crate::postfx::PostFx> {
        if self.post.is_none() {
            let p = crate::postfx::PostFx::new(gl, self.embedded);
            if let Err(e) = &p {
                eprintln!("post-processing disabled: {e}");
            }
            self.post = Some(p);
        }
        match self.post.take() {
            Some(Ok(p)) => Some(p),
            other => {
                self.post = other;
                None
            }
        }
    }

    /// Viewport through the post pipeline. False = not available (draw directly).
    fn paint_post(&mut self, gl: &glow::Context, d: &FrameDesc, p: &crate::postfx::PostDesc, vp_px: [f32; 2]) -> bool {
        let Some(mut post) = self.take_post(gl) else { return false };
        let ok = unsafe {
            let prev_fb = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            let mut prev_vp = [0i32; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_vp);
            let scissor = gl.is_enabled(glow::SCISSOR_TEST);
            let (w, h) = ((vp_px[0] as i32).max(1), (vp_px[1] as i32).max(1));
            let res = post.run(self, gl, d, p, crate::postfx::Slot::View, w, h, true);
            gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fb);
            gl.viewport(prev_vp[0], prev_vp[1], prev_vp[2], prev_vp[3]);
            if scissor {
                gl.enable(glow::SCISSOR_TEST);
            }
            if let Err(e) = &res {
                eprintln!("post-processing failed: {e}");
            } else {
                post.present(gl, crate::postfx::Slot::View);
            }
            res.is_ok()
        };
        post.evict(gl, self.frame);
        self.post = Some(Ok(post));
        ok
    }

    unsafe fn clear_view(&self, gl: &glow::Context, d: &FrameDesc) {
        gl.clear_color(d.background[0], d.background[1], d.background[2], d.background[3]);
        gl.clear_depth_f32(1.0);
        gl.clear_stencil(0);
        gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
    }

    /// The off-screen target for the lowered resolution (made when the size changes).
    unsafe fn scale_target(&mut self, gl: &glow::Context, w: i32, h: i32) -> Option<(glow::Framebuffer, glow::Texture, i32, i32)> {
        if let Some(t) = &self.scale_target {
            if t.w == w && t.h == h {
                return Some((t.fb, t.color, w, h));
            }
        }
        self.free_scale_target(gl);
        let max = gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE);
        if w > max || h > max {
            return None;
        }
        let prev_fb = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
        let (fb, color, depth) = (gl.create_framebuffer().ok()?, gl.create_texture().ok()?, gl.create_renderbuffer().ok()?);
        gl.bind_texture(glow::TEXTURE_2D, Some(color));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(color), 0);
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
        gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH24_STENCIL8, w, h);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::RENDERBUFFER, Some(depth));
        let ok = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
        gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fb);
        if !ok {
            gl.delete_framebuffer(fb);
            gl.delete_texture(color);
            gl.delete_renderbuffer(depth);
            return None;
        }
        let msaa = Self::scale_msaa(gl, w, h);
        gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fb);
        self.scale_target = Some(ScaleTarget { fb, color, depth, msaa, w, h });
        Some((fb, color, w, h))
    }

    /// Multisampled color and depth for the reduced-resolution view, or
    /// `None` when the GPU cannot (the view is then drawn without them).
    unsafe fn scale_msaa(gl: &glow::Context, w: i32, h: i32) -> Option<(glow::Framebuffer, glow::Renderbuffer, glow::Renderbuffer)> {
        let samples = SCALE_MSAA.min(gl.get_parameter_i32(glow::MAX_SAMPLES));
        if samples < 2 {
            return None;
        }
        let fb = gl.create_framebuffer().ok()?;
        let (color, depth) = match (gl.create_renderbuffer(), gl.create_renderbuffer()) {
            (Ok(c), Ok(d)) => (c, d),
            (c, d) => {
                gl.delete_framebuffer(fb);
                if let Ok(c) = c { gl.delete_renderbuffer(c); }
                if let Ok(d) = d { gl.delete_renderbuffer(d); }
                return None;
            }
        };
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
        gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, samples, glow::RGBA8, w, h);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(color));
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
        gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, samples, glow::DEPTH24_STENCIL8, w, h);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::RENDERBUFFER, Some(depth));
        gl.bind_renderbuffer(glow::RENDERBUFFER, None);
        let ok = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
        // Some drivers report an error instead of an incomplete framebuffer.
        let err = gl.get_error() != glow::NO_ERROR;
        if !ok || err {
            gl.delete_framebuffer(fb);
            gl.delete_renderbuffer(color);
            gl.delete_renderbuffer(depth);
            return None;
        }
        Some((fb, color, depth))
    }

    unsafe fn free_scale_target(&mut self, gl: &glow::Context) {
        if let Some(t) = self.scale_target.take() {
            gl.delete_framebuffer(t.fb);
            gl.delete_texture(t.color);
            gl.delete_renderbuffer(t.depth);
            if let Some((fb, c, d)) = t.msaa {
                gl.delete_framebuffer(fb);
                gl.delete_renderbuffer(c);
                gl.delete_renderbuffer(d);
            }
        }
    }

    /// Frees every GPU buffer and texture; what is still needed is uploaded
    /// again by the frame being drawn. Used when the device is low on memory.
    fn trim(&mut self, gl: &glow::Context) {
        unsafe {
            for (_, m) in self.cache.drain() {
                Self::free(gl, &m);
            }
            for (_, t) in self.video_cache.drain() {
                gl.delete_texture(t.tex);
            }
            for (_, t) in self.tex_cache.drain() {
                gl.delete_texture(t.tex);
            }
            self.free_scale_target(gl);
        }
    }

    pub(crate) unsafe fn restore(&self, gl: &glow::Context) {
        gl.disable(glow::DEPTH_TEST);
        gl.disable(glow::STENCIL_TEST);
        gl.disable(glow::CULL_FACE);
        gl.disable(glow::POLYGON_OFFSET_FILL);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.depth_mask(true);
        gl.stencil_mask(0xff);
        gl.color_mask(true, true, true, true);
        if !self.embedded {
            gl.disable(glow::PROGRAM_POINT_SIZE);
        }
        gl.bind_vertex_array(None);
        gl.use_program(None);
    }

    /// What to draw this frame: skips objects outside the screen or too small
    /// to see (editing view only) and swaps heavy ones for boxes while the
    /// camera moves. Returns the items to draw and their GPU buffers.
    unsafe fn plan_items<'a>(&mut self, gl: &glow::Context, d: &'a FrameDesc, vp: Mat4, vp_px: [f32; 2], scene_pass: bool) -> (Vec<std::borrow::Cow<'a, DrawItem>>, Vec<Option<GpuHandles>>) {
        use atlas_core::viewcost::{box_size_px, box_visible, plan_moving_lod, LodItem};
        use std::borrow::Cow;
        let mut items: Vec<Cow<DrawItem>> = Vec::with_capacity(d.items.len());
        let mut gpu = Vec::with_capacity(d.items.len());
        // (index into `items`, bounds, size) of what is kept, for the box plan.
        let mut kept: Vec<(usize, LodItem, Vec3, Vec3)> = Vec::new();
        for it in &d.items {
            let mut show = true;
            let mut px = f32::INFINITY;
            if d.cull {
                if let Some((lo, hi)) = it.mesh.bounds {
                    show = box_visible(&vp, &it.model, lo, hi);
                    if show {
                        px = box_size_px(&vp, &it.model, lo, hi, vp_px[1]);
                        // Under a pixel and not selected: nothing to see.
                        show = px >= 1.0 || it.selected > 0 || it.wire.is_some();
                    }
                }
            }
            if !show {
                // Keep its buffers warm so it does not stutter when it comes back.
                let frame = self.frame;
                if let Some(g) = self.cache.get_mut(&(Arc::as_ptr(&it.mesh) as usize)) {
                    g.last_used = frame;
                }
                items.push(Cow::Borrowed(it));
                gpu.push(None);
                continue;
            }
            let g = self.gpu(gl, &it.mesh);
            if let (Some((lo, hi)), Some((_, count, _, _))) = (it.mesh.bounds, g) {
                kept.push((items.len(), LodItem { tris: (count / 3) as u32, px, keep: it.selected > 0 || it.wire.is_some() }, lo, hi));
            }
            items.push(Cow::Borrowed(it));
            gpu.push(g);
        }
        if d.lod_budget > 0 && !kept.is_empty() {
            let plan = plan_moving_lod(&kept.iter().map(|k| k.1).collect::<Vec<_>>(), d.lod_budget);
            for (k, boxed) in kept.iter().zip(plan) {
                if !boxed {
                    continue;
                }
                let (i, _, lo, hi) = *k;
                let mut b = items[i].clone().into_owned();
                b.model = b.model * Mat4::from_translation((lo + hi) * 0.5) * Mat4::from_scale((hi - lo).max(Vec3::splat(1e-4)));
                b.wire = None;
                let evao = gpu[i].map_or(self.box_vao, |g| g.2);
                gpu[i] = Some((self.box_vao, 36, evao, 0));
                items[i] = Cow::Owned(b);
            }
        }
        if scene_pass {
            let mut st = RenderStats { shadow_draws: self.shadow_draws, gpu_ms: self.stats.gpu_ms, cpu_ms: self.stats.cpu_ms, ..Default::default() };
            for (it, g) in items.iter().zip(&gpu) {
                let tris = (it.mesh.tris.len() / it.mesh.stride) as u32 / 3;
                st.scene_tris = st.scene_tris.saturating_add(tris);
                match g {
                    None => st.culled += 1,
                    Some((vao, count, _, _)) => {
                        st.drawn += 1;
                        st.boxed += (*vao == self.box_vao) as u32;
                        st.tris = st.tris.saturating_add(*count as u32 / 3);
                    }
                }
            }
            self.stats = st;
        }
        (items, gpu)
    }

    /// Compile or fetch a cached `.atlas-fx` live GLSL PBR program, evicting
    /// the least-recently-used stale program when the cache exceeds its cap.
    unsafe fn fx_program(&mut self, gl: &glow::Context, glsl: &atlas_core::nodes::GlslMaterial) -> Option<glow::Program> {
        const MAX_FX_PROGS: usize = 32;
        let frame = self.frame;
        if let Some((cached, last_used)) = self.fx_progs.get_mut(&glsl.hash) {
            *last_used = frame;
            return *cached;
        }
        if self.fx_progs.len() >= MAX_FX_PROGS {
            if let Some(oldest_key) = self
                .fx_progs
                .iter()
                .filter(|(_, (_, last))| *last < frame)
                .min_by_key(|(_, (_, last))| *last)
                .map(|(k, _)| *k)
            {
                if let Some((Some(old_prog), _)) = self.fx_progs.remove(&oldest_key) {
                    gl.delete_program(old_prog);
                }
            }
        }
        let fs = build_fx_mesh_fs(glsl);
        let prog = compile(gl, self.embedded, MESH_VS, &fs).ok();
        self.fx_progs.insert(glsl.hash, (prog, frame));
        prog
    }

    unsafe fn bind_mesh_frame_uniforms(
        &mut self,
        gl: &glow::Context,
        p: glow::Program,
        d: &FrameDesc,
        shadow: Option<(usize, Mat4)>,
        vp_px: [f32; 2],
        mode: i32,
    ) {
        self.environment_uniforms(gl, p, d);
        let u = |n: &str| gl.get_uniform_location(p, n);
        gl.uniform_matrix_4_f32_slice(u("u_view").as_ref(), false, &d.view.to_cols_array());
        gl.uniform_matrix_4_f32_slice(u("u_proj").as_ref(), false, &d.proj.to_cols_array());
        gl.uniform_3_f32_slice(u("u_campos").as_ref(), &d.cam_pos.to_array());
        gl.uniform_3_f32_slice(u("u_ambient").as_ref(), &d.ambient);
        gl.uniform_1_i32(u("u_shadow_light").as_ref(), shadow.map_or(-1, |s| s.0 as i32));
        if let Some((_, matrix)) = shadow {
            gl.active_texture(glow::TEXTURE3);
            gl.bind_texture(glow::TEXTURE_2D, self.shadow.as_ref().map(|s| s.tex));
            gl.uniform_1_i32(u("u_shadow").as_ref(), 3);
            gl.uniform_matrix_4_f32_slice(u("u_shadow_vp").as_ref(), false, &matrix.to_cols_array());
        }
        gl.uniform_1_f32(u("u_shadow_bias").as_ref(), d.lighting.shadow_bias.clamp(0.00001, 0.05));
        gl.uniform_1_f32(u("u_soft_k").as_ref(), crate::postfx::soft_shadow_k(d.lighting.shadow_softness));
        gl.uniform_1_i32(u("u_soft_n").as_ref(), d.lighting.lighting_quality.soft_shadow_samples());
        gl.uniform_1_i32(u("u_environment").as_ref(), d.lighting.environment as i32);
        gl.uniform_3_f32_slice(u("u_horizon").as_ref(), &d.lighting.horizon);
        gl.uniform_3_f32_slice(u("u_zenith").as_ref(), &d.lighting.zenith);
        gl.uniform_1_f32(u("u_env_strength").as_ref(), d.lighting.environment_strength.clamp(0.0, 10.0));
        gl.uniform_2_f32(u("u_vp").as_ref(), vp_px[0], vp_px[1]);
        gl.uniform_1_f32(u("u_outline").as_ref(), 0.0);
        gl.uniform_1_i32(u("u_hdr").as_ref(), self.hdr.0);
        gl.uniform_1_i32(u("u_matcap").as_ref(), if d.shading == Shading::Solid { d.matcap as i32 } else { 0 });
        gl.uniform_1_i32(u("u_face").as_ref(), d.face_orient as i32);
        let n = d.lights.len().min(8);
        gl.uniform_1_i32(u("u_nlights").as_ref(), n as i32);
        for (i, l) in d.lights.iter().take(8).enumerate() {
            gl.uniform_4_f32_slice(u(&format!("u_lpos[{i}]")).as_ref(), &l.pos);
            gl.uniform_4_f32_slice(u(&format!("u_lcol[{i}]")).as_ref(), &l.color);
            gl.uniform_3_f32_slice(u(&format!("u_ldir[{i}]")).as_ref(), &l.dir);
            gl.uniform_3_f32_slice(u(&format!("u_lgobo[{i}]")).as_ref(), &l.gobo);
            gl.uniform_3_f32_slice(u(&format!("u_lgobo_u[{i}]")).as_ref(), &l.gobo_u);
        }
        gl.uniform_1_i32(u("u_mode").as_ref(), mode);
    }

    unsafe fn bind_fx_item_uniforms(
        gl: &glow::Context,
        p: glow::Program,
        d: &FrameDesc,
        it: &DrawItem,
        alpha: f32,
        uses_fx_knobs: bool,
    ) {
        let u = |n: &str| gl.get_uniform_location(p, n);
        gl.uniform_matrix_4_f32_slice(u("u_model").as_ref(), false, &it.model.to_cols_array());
        gl.uniform_matrix_4_f32_slice(u("u_nmat").as_ref(), false, &it.model.inverse().transpose().to_cols_array());
        let c = it.color;
        gl.uniform_4_f32(u("u_color").as_ref(), c[0], c[1], c[2], c[3] * alpha);
        gl.uniform_1_f32(u("u_metal").as_ref(), it.metallic);
        gl.uniform_1_f32(u("u_rough").as_ref(), it.roughness);
        gl.uniform_1_f32(u("u_emit").as_ref(), it.emission);
        gl.uniform_4_f32_slice(u("u_uv").as_ref(), &it.uv_transform);
        gl.uniform_1_f32(u("u_bump").as_ref(), it.bump);
        gl.uniform_1_i32(u("u_pure_emission").as_ref(), it.pure_emission as i32);
        gl.uniform_1_i32(u("u_receive_shadow").as_ref(), it.receive_shadow as i32);
        gl.uniform_1_i32(u("u_toon").as_ref(), it.toon as i32);
        let t = &it.toon_style;
        gl.uniform_1_i32(u("u_style").as_ref(), t.style.min(3) as i32);
        gl.uniform_4_f32(u("u_bands").as_ref(), t.bands.clamp(2, 8) as f32, t.threshold.clamp(0.0, 1.0), t.softness.clamp(0.0, 0.5), 0.0);
        gl.uniform_3_f32_slice(u("u_shade").as_ref(), &t.shadow);
        gl.uniform_2_f32(u("u_anime").as_ref(), t.rim.clamp(0.0, 2.0), t.specular.clamp(0.0, 1.0));
        let s = &it.surface.s;
        gl.uniform_1_i32(u("u_fx").as_ref(), s.fx_mask() as i32);
        gl.uniform_1_i32(u("u_fxq").as_ref(), (d.lighting.lighting_quality != atlas_core::look::Quality::Low) as i32);
        gl.uniform_4_f32(u("u_sf0").as_ref(), s.transmission, s.ior, s.specular, s.specular_tint);
        gl.uniform_4_f32(u("u_sf1").as_ref(), s.subsurface, s.subsurface_radius, s.sheen, s.sheen_tint);
        gl.uniform_4_f32(u("u_sf2").as_ref(), s.clearcoat, s.clearcoat_roughness, s.anisotropy, s.aniso_rotation);
        gl.uniform_3_f32_slice(u("u_glass").as_ref(), &s.glass_tint);
        gl.uniform_3_f32_slice(u("u_sss_col").as_ref(), &s.subsurface_color);
        gl.uniform_2_f32(u("u_sf3").as_ref(), s.height_scale, s.ao_strength);
        if uses_fx_knobs {
            if let Some(loc) = gl.get_uniform_location(p, "u_fx_knobs") {
                let k = &it.surface.fx_knobs;
                let flat: [f32; 16] = [
                    k[0][0], k[0][1], k[0][2], k[0][3],
                    k[1][0], k[1][1], k[1][2], k[1][3],
                    k[2][0], k[2][1], k[2][2], k[2][3],
                    k[3][0], k[3][1], k[3][2], k[3][3],
                ];
                gl.uniform_4_f32_slice(Some(&loc), &flat);
            }
        }
    }

    pub(crate) unsafe fn draw_scene(&mut self, gl: &glow::Context, d: &FrameDesc, vp_px: [f32; 2], scene: bool, overlays: bool) {
        let shadow = if scene && d.shading == Shading::Material { self.draw_shadow(gl, d) } else { None };
        if scene { self.shadow_matrix = shadow.map(|s| s.1); }
        let vp = d.proj * d.view;
        if scene && d.shading == Shading::Material && d.lighting.environment && d.background[3] > 0.5 {
            let p = self.sky_prog;
            gl.use_program(Some(p));
            self.environment_uniforms(gl,p,d);
            gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(p,"u_inv_vp").as_ref(),false,&vp.inverse().to_cols_array());
            gl.uniform_3_f32_slice(gl.get_uniform_location(p,"u_campos").as_ref(),&d.cam_pos.to_array());
            gl.uniform_1_i32(gl.get_uniform_location(p,"u_hdr").as_ref(),self.hdr.0);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::BLEND);
            gl.depth_mask(false);
            gl.bind_vertex_array(Some(self.stretch_vao));
            gl.draw_arrays(glow::TRIANGLES,0,3);
            gl.depth_mask(true);
        }
        gl.enable(glow::DEPTH_TEST);
        gl.depth_func(glow::LEQUAL);
        gl.enable(glow::BLEND);
        gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        gl.disable(glow::CULL_FACE);
        if !self.embedded {
            gl.enable(glow::PROGRAM_POINT_SIZE);
        }

        if overlays && d.grid {
            self.draw_grid(gl, vp, d.cam_pos, 60.0 * d.grid_scale);
        }

        // --- meshes
        let p = self.mesh_prog;
        let mode = match d.shading {
            Shading::Material => 1,
            _ => 0,
        };
        gl.use_program(Some(p));
        self.bind_mesh_frame_uniforms(gl, p, d, shadow, vp_px, mode);
        // Meshes without vertex colors leave attribute 4 disabled: white.
        gl.vertex_attrib_4_f32(4, 1.0, 1.0, 1.0, 1.0);
        let u = |n: &str| gl.get_uniform_location(p, n);
        let (u_model, u_nmat, u_color, u_metal, u_rough, u_emit, u_mode, u_toon, u_outline) = (
            u("u_model"),
            u("u_nmat"),
            u("u_color"),
            u("u_metal"),
            u("u_rough"),
            u("u_emit"),
            u("u_mode"),
            u("u_toon"),
            u("u_outline"),
        );
        let tex_locs: TexLocs = (u("u_tex"), u("u_has_tex"), u("u_norm"), u("u_has_norm"), u("u_emit_tex"), u("u_has_emit"));
        let u_uv = u("u_uv");
        let u_bump = u("u_bump");
        let u_pure = u("u_pure_emission");
        let (u_recv, u_style, u_bands, u_shade, u_anime) = (u("u_receive_shadow"), u("u_style"), u("u_bands"), u("u_shade"), u("u_anime"));
        // Many objects share the same look: the uniforms that did not change
        // since the previous object are not sent again (thousands of GL calls
        // per frame on a slow processor).
        let last_look: std::cell::Cell<Option<([u32; 10], bool)>> = std::cell::Cell::new(None);
        let last_surface: std::cell::RefCell<Option<atlas_core::surface::Surface>> = std::cell::RefCell::new(None);
        let set_item = |it: &DrawItem, alpha: f32| {
            gl.uniform_matrix_4_f32_slice(u_model.as_ref(), false, &it.model.to_cols_array());
            gl.uniform_matrix_4_f32_slice(u_nmat.as_ref(), false, &it.model.inverse().transpose().to_cols_array());
            let c = it.color;
            gl.uniform_4_f32(u_color.as_ref(), c[0], c[1], c[2], c[3] * alpha);
            let key = [
                it.metallic.to_bits(),
                it.roughness.to_bits(),
                it.emission.to_bits(),
                it.bump.to_bits(),
                it.uv_transform[0].to_bits(),
                it.uv_transform[1].to_bits(),
                it.uv_transform[2].to_bits(),
                it.uv_transform[3].to_bits(),
                it.pure_emission as u32,
                it.receive_shadow as u32,
            ];
            // Artistic shading always sets its own uniforms.
            let art = it.toon || it.toon_style.outline > 0.0 || it.toon_style.style != 0;
            let prev = last_look.get();
            if prev.is_none_or(|(k, a)| a || k != key) || art {
                gl.uniform_1_f32(u_metal.as_ref(), it.metallic);
                gl.uniform_1_f32(u_rough.as_ref(), it.roughness);
                gl.uniform_1_f32(u_emit.as_ref(), it.emission);
                gl.uniform_4_f32_slice(u_uv.as_ref(), &it.uv_transform);
                gl.uniform_1_f32(u_bump.as_ref(), it.bump);
                gl.uniform_1_i32(u_pure.as_ref(), it.pure_emission as i32);
                gl.uniform_1_i32(u_recv.as_ref(), it.receive_shadow as i32);
            }
            if prev.is_none_or(|(_, a)| a) || art {
                gl.uniform_1_i32(u_toon.as_ref(), it.toon as i32);
                let t = &it.toon_style;
                gl.uniform_1_i32(u_style.as_ref(), t.style.min(3) as i32);
                gl.uniform_4_f32(u_bands.as_ref(), t.bands.clamp(2,8) as f32, t.threshold.clamp(0.0,1.0), t.softness.clamp(0.0,0.5), 0.0);
                gl.uniform_3_f32_slice(u_shade.as_ref(), &t.shadow);
                gl.uniform_2_f32(u_anime.as_ref(), t.rim.clamp(0.0,2.0), t.specular.clamp(0.0,1.0));
            }
            last_look.set(Some((key, art)));
            let s = &it.surface.s;
            if last_surface.borrow().as_ref() != Some(s) {
                gl.uniform_1_i32(u("u_fx").as_ref(), s.fx_mask() as i32);
                gl.uniform_1_i32(u("u_fxq").as_ref(), (d.lighting.lighting_quality != atlas_core::look::Quality::Low) as i32);
                gl.uniform_4_f32(u("u_sf0").as_ref(), s.transmission, s.ior, s.specular, s.specular_tint);
                gl.uniform_4_f32(u("u_sf1").as_ref(), s.subsurface, s.subsurface_radius, s.sheen, s.sheen_tint);
                gl.uniform_4_f32(u("u_sf2").as_ref(), s.clearcoat, s.clearcoat_roughness, s.anisotropy, s.aniso_rotation);
                gl.uniform_3_f32_slice(u("u_glass").as_ref(), &s.glass_tint);
                gl.uniform_3_f32_slice(u("u_sss_col").as_ref(), &s.subsurface_color);
                gl.uniform_2_f32(u("u_sf3").as_ref(), s.height_scale, s.ao_strength);
                *last_surface.borrow_mut() = Some(s.clone());
            }        };
        let (items, gpu) = self.plan_items(gl, d, vp, vp_px, scene);

        if d.shading != Shading::Wireframe {
            gl.uniform_1_i32(u_mode.as_ref(), mode);
            // Selected objects write 1 in the stencil for the outline pass.
            gl.enable(glow::STENCIL_TEST);
            gl.stencil_op(glow::KEEP, glow::KEEP, glow::REPLACE);
            let xray_a = if d.xray { 0.45 } else { 1.0 };
            // GL state is only sent when it changes from one object to the next.
            let mut last_state: Option<(bool, bool, bool)> = None;
            let mut no_textures = false;
            let mut last_vao: Option<glow::VertexArray> = None;
            for pass in 0..if scene { 2 } else { 0 } {
                for (it, g) in items.iter().zip(&gpu) {
                    let Some((vao, count, _, _)) = *g else { continue };
                    let glass = it.surface.transmissive();
                    let transparent = it.color[3] * xray_a < 0.999 || glass;
                    if (pass == 0) == transparent {
                        continue;
                    }
                    let state = (transparent, it.selected > 0, glass);
                    if last_state != Some(state) {
                        gl.depth_mask(!transparent);
                        // Glass is written premultiplied: reflections stay bright, the rest is see-through.
                        gl.blend_func_separate(if glass { glow::ONE } else { glow::SRC_ALPHA }, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
                        gl.stencil_func(glow::ALWAYS, if it.selected > 0 { 1 } else { 0 }, 0xff);
                        gl.stencil_mask(if it.selected > 0 { 0xff } else { 0x00 });
                        last_state = Some(state);
                    }
                    let custom_fx = if mode == 1 {
                        it.surface.glsl_mat.as_ref().and_then(|glsl| {
                            self.fx_program(gl, glsl).map(|fp| (fp, glsl.uses_fx_knobs))
                        })
                    } else {
                        None
                    };
                    if let Some((fx_prog, uses_fx_knobs)) = custom_fx {
                        gl.use_program(Some(fx_prog));
                        self.bind_mesh_frame_uniforms(gl, fx_prog, d, shadow, vp_px, mode);
                        Self::bind_fx_item_uniforms(gl, fx_prog, d, it, xray_a, uses_fx_knobs);
                        let fu = |n: &str| gl.get_uniform_location(fx_prog, n);
                        let fx_tex_locs: TexLocs = (
                            fu("u_tex"),
                            fu("u_has_tex"),
                            fu("u_norm"),
                            fu("u_has_norm"),
                            fu("u_emit_tex"),
                            fu("u_has_emit"),
                        );
                        self.bind_item_tex(gl, &fx_tex_locs, it);
                        self.bind_surface_tex(gl, fx_prog, it);
                        if last_vao != Some(vao) {
                            gl.bind_vertex_array(Some(vao));
                            last_vao = Some(vao);
                        }
                        gl.draw_arrays(glow::TRIANGLES, 0, count);
                        gl.use_program(Some(p));
                        no_textures = false;
                        continue;
                    }
                    set_item(it, xray_a);
                    if it.base_tex.is_none() && it.norm_tex.is_none() && it.emit_tex.is_none() {
                        if !no_textures {
                            self.bind_item_tex(gl, &tex_locs, it);
                            no_textures = true;
                        }
                    } else {
                        self.bind_item_tex(gl, &tex_locs, it);
                        no_textures = false;
                    }
                    self.bind_surface_tex(gl, p, it);
                    if last_vao != Some(vao) {
                        gl.bind_vertex_array(Some(vao));
                        last_vao = Some(vao);
                    }                    gl.draw_arrays(glow::TRIANGLES, 0, count);
                }
            }
            gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.depth_mask(true);
            gl.stencil_mask(0x00);

            // Artistic hulls belong to scene/export, independently of selection overlays.
            if scene && items.iter().any(|it| it.toon_style.outline > 0.0 && it.color[3] >= 0.999) {
                gl.uniform_1_i32(u_mode.as_ref(), 2);
                gl.enable(glow::CULL_FACE);
                gl.cull_face(glow::FRONT);
                gl.uniform_1_i32(u("u_art_outline").as_ref(),1);
                gl.depth_mask(false);
                for (it,g) in items.iter().zip(&gpu) {
                    let Some((vao,count,_,_)) = *g else { continue };
                    let t = &it.toon_style;
                    if t.outline <= 0.0 || it.color[3] < 0.999 { continue; }
                    set_item(it, 1.0);
                    self.bind_item_tex(gl, &tex_locs, it);
                    gl.front_face(if it.model.determinant() < 0.0 { glow::CW } else { glow::CCW });
                    gl.bind_vertex_array(Some(vao));
                    gl.uniform_1_f32(u_outline.as_ref(),0.0);
                    if t.silhouette {
                        // Mask this object's visible unexpanded surface, not other objects.
                        gl.stencil_mask(0xff);
                        gl.clear(glow::STENCIL_BUFFER_BIT);
                        gl.stencil_func(glow::ALWAYS, 2, 0xff);
                        gl.color_mask(false,false,false,false);
                        gl.disable(glow::CULL_FACE);
                        gl.draw_arrays(glow::TRIANGLES,0,count);
                        gl.enable(glow::CULL_FACE);
                        gl.color_mask(true,true,true,true);
                        gl.stencil_mask(0);
                        gl.stencil_func(glow::NOTEQUAL,2,0xff);
                    } else { gl.stencil_func(glow::ALWAYS,0,0xff); }
                    let c = t.outline_color;
                    gl.uniform_4_f32(u_color.as_ref(),c[0],c[1],c[2],1.0);
                    gl.uniform_1_f32(u_outline.as_ref(),t.outline.clamp(0.0,8.0));
                    gl.draw_arrays(glow::TRIANGLES,0,count);
                    gl.uniform_1_f32(u_outline.as_ref(),0.0);
                }
                gl.disable(glow::CULL_FACE);
                gl.front_face(glow::CCW);
                gl.uniform_1_i32(u("u_art_outline").as_ref(),0);
                gl.stencil_mask(0xff);
                gl.clear(glow::STENCIL_BUFFER_BIT);
                gl.color_mask(false,false,false,false);
                for (it,g) in items.iter().zip(&gpu) {
                    if it.selected == 0 { continue; }
                    let Some((vao,count,_,_)) = *g else { continue };
                    set_item(it,1.0);
                    gl.stencil_func(glow::ALWAYS,1,0xff);
                    gl.bind_vertex_array(Some(vao));
                    gl.draw_arrays(glow::TRIANGLES,0,count);
                }
                gl.color_mask(true,true,true,true);
                gl.stencil_mask(0);
                gl.cull_face(glow::BACK);
                gl.stencil_func(glow::ALWAYS,0,0xff);
                gl.depth_mask(true);
            }

            // Edit-mode face tint.
            if overlays && !d.tint.is_empty() {
                gl.uniform_1_i32(u_mode.as_ref(), 2);
                gl.enable(glow::POLYGON_OFFSET_FILL);
                gl.polygon_offset(-1.0, -1.0);
                gl.depth_mask(false);
                for (m, model, c) in &d.tint {
                    if let Some((vao, count, _, _)) = self.gpu(gl, m) {
                        gl.uniform_matrix_4_f32_slice(u_model.as_ref(), false, &model.to_cols_array());
                        gl.uniform_matrix_4_f32_slice(u_nmat.as_ref(), false, &model.inverse().transpose().to_cols_array());
                        gl.uniform_4_f32_slice(u_color.as_ref(), c);
                        gl.bind_vertex_array(Some(vao));
                        gl.draw_arrays(glow::TRIANGLES, 0, count);
                    }
                }
                gl.depth_mask(true);
                gl.disable(glow::POLYGON_OFFSET_FILL);
                gl.use_program(Some(p));
            }

            // Orange outline around selected objects (Blender style).
            if overlays && d.outline && d.outline_width > 0.0 {
                gl.uniform_1_i32(u_mode.as_ref(), 2);
                gl.stencil_func(glow::NOTEQUAL, 1, 0xff);
                gl.disable(glow::DEPTH_TEST);
                for (it, g) in items.iter().zip(&gpu) {
                    let Some((vao, count, _, _)) = *g else { continue };
                    if it.selected == 0 || it.wire.is_some() {
                        continue;
                    }
                    set_item(it, 1.0);
                    let c = if it.selected == 2 { [1.0, 0.63, 0.16, 1.0] } else { [0.95, 0.42, 0.05, 1.0] };
                    gl.uniform_4_f32_slice(u_color.as_ref(), &c);
                    gl.uniform_1_f32(u_outline.as_ref(), d.outline_width);
                    gl.bind_vertex_array(Some(vao));
                    gl.draw_arrays(glow::TRIANGLES, 0, count);
                }
                gl.uniform_1_f32(u_outline.as_ref(), 0.0);
                gl.enable(glow::DEPTH_TEST);
            }
            gl.disable(glow::STENCIL_TEST);
        }

        // Video planes: the frame stretched over each mesh's local XY.
        if scene && d.shading != Shading::Wireframe && !d.quads.is_empty() {
            let p = self.tex_prog;
            gl.use_program(Some(p));
            self.hdr_uniforms(gl, p);
            gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(p, "u_view").as_ref(), false, &d.view.to_cols_array());
            gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(p, "u_proj").as_ref(), false, &d.proj.to_cols_array());
            gl.uniform_1_i32(gl.get_uniform_location(p, "u_tex").as_ref(), 0);
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            for q in &d.quads {
                let Some(tex) = self.tex(gl, q.tex_id, &q.pixels) else { continue };
                let Some((vao, count, _, _)) = self.gpu(gl, &q.mesh) else { continue };
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(p, "u_model").as_ref(), false, &q.model.to_cols_array());
                gl.uniform_4_f32_slice(gl.get_uniform_location(p, "u_bounds").as_ref(), &q.bounds);
                gl.uniform_1_f32(gl.get_uniform_location(p, "u_opacity").as_ref(), q.opacity);
                gl.bind_vertex_array(Some(vao));
                gl.draw_arrays(glow::TRIANGLES, 0, count);
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
        }

        // Wires (wireframe mode, edit mode cage, selected in wireframe).
        let wire_all = d.shading == Shading::Wireframe;
        let wire_top = overlays && d.wire_on_top;
        if overlays || (scene && wire_all) {
            for (it, g) in items.iter().zip(&gpu) {
                let Some((_, _, evao, ecount)) = *g else { continue };
                let color = match (it.wire, wire_all) {
                    (Some(c), _) => c,
                    (None, _) if wire_all || wire_top => match it.selected {
                        2 => [1.0, 0.63, 0.16, 1.0],
                        1 => [0.95, 0.42, 0.05, 1.0],
                        _ => [0.0, 0.0, 0.0, if wire_all { 0.85 } else { 0.5 }],
                    },
                    _ => continue,
                };
                self.draw_mesh_wire(gl, evao, ecount, vp * it.model, color, d.xray || wire_all);
            }
        }

        // Particles (viewport and renders alike): depth-tested against the
        // scene, but they never write depth themselves.
        if scene && !d.particles.is_empty() {
            gl.depth_mask(false);
            let p = self.part_prog;
            gl.use_program(Some(p));
            self.hdr_uniforms(gl, p);
            gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(p, "u_mvp").as_ref(), false, &vp.to_cols_array());
            for b in &d.particles {
                if b.data.is_empty() {
                    continue;
                }
                if b.additive {
                    gl.blend_func(glow::ONE, glow::ONE);
                } else {
                    gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
                }
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.part_vbo));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&b.data), glow::STREAM_DRAW);
                gl.bind_vertex_array(Some(self.part_vao));
                gl.draw_arrays(glow::TRIANGLES, 0, (b.data.len() / 10) as i32);
            }
            gl.depth_mask(true);
            gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        }

        if overlays {
            for b in &d.batches {
                if b.data.is_empty() {
                    continue;
                }
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.batch_vbo));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&b.data), glow::STREAM_DRAW);
                if b.depth_test {
                    gl.enable(glow::DEPTH_TEST);
                } else {
                    gl.disable(glow::DEPTH_TEST);
                }
                let count = (b.data.len() / 7) as i32;
                if b.points {
                    self.draw_points(gl, count, vp * b.model, b.model, b.point_size);
                } else {
                    self.draw_lines(gl, self.batch_vao, count, vp * b.model, b.model, false, 1.0, d.cam_pos, 0.0);
                }
            }
            gl.enable(glow::DEPTH_TEST);
        }
    }

    /// Draw the items that moved since the previous frame into the bound
    /// velocity image (uv per frame), depth-tested against the scene.
    pub(crate) unsafe fn draw_velocity(&mut self, gl: &glow::Context, prog: glow::Program, items: &[DrawItem], prev_models: &[Mat4], vp: Mat4, prev_vp: Mat4) {
        gl.use_program(Some(prog));
        gl.disable(glow::BLEND);
        gl.disable(glow::CULL_FACE);
        gl.disable(glow::STENCIL_TEST);
        let (mvp, prev_mvp) = (gl.get_uniform_location(prog, "u_mvp"), gl.get_uniform_location(prog, "u_prev_mvp"));
        for (it, prev) in items.iter().zip(prev_models) {
            if prev.abs_diff_eq(it.model, 1e-6) || it.color[3] < 0.5 {
                continue;
            }
            let Some((vao, count, _, _)) = self.gpu(gl, &it.mesh) else { continue };
            gl.uniform_matrix_4_f32_slice(mvp.as_ref(), false, &(vp * it.model).to_cols_array());
            gl.uniform_matrix_4_f32_slice(prev_mvp.as_ref(), false, &(prev_vp * *prev).to_cols_array());
            gl.bind_vertex_array(Some(vao));
            gl.draw_arrays(glow::TRIANGLES, 0, count);
        }
    }

    unsafe fn hdr_uniforms(&self, gl: &glow::Context, p: glow::Program) {
        gl.uniform_1_i32(gl.get_uniform_location(p, "u_hdr").as_ref(), self.hdr.0);
        gl.uniform_1_i32(gl.get_uniform_location(p, "u_tm").as_ref(), self.hdr.1);
        gl.uniform_1_f32(gl.get_uniform_location(p, "u_expo").as_ref(), self.hdr.2);
    }

    unsafe fn line_uniforms(&self, gl: &glow::Context, mvp: Mat4, model: Mat4, psize: f32, cam: Vec3, fade: f32) {
        let p = self.line_prog;
        gl.use_program(Some(p));
        gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(p, "u_mvp").as_ref(), false, &mvp.to_cols_array());
        gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(p, "u_model").as_ref(), false, &model.to_cols_array());
        gl.uniform_1_f32(gl.get_uniform_location(p, "u_psize").as_ref(), psize);
        gl.uniform_3_f32_slice(gl.get_uniform_location(p, "u_campos").as_ref(), &cam.to_array());
        gl.uniform_1_f32(gl.get_uniform_location(p, "u_fade").as_ref(), fade);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_lines(&self, gl: &glow::Context, vao: glow::VertexArray, count: i32, mvp: Mat4, model: Mat4, _pts: bool, psize: f32, cam: Vec3, fade: f32) {
        self.line_uniforms(gl, mvp, model, psize, cam, fade);
        gl.depth_mask(false);
        gl.bind_vertex_array(Some(vao));
        gl.draw_arrays(glow::LINES, 0, count);
        gl.depth_mask(true);
    }

    /// The floor grid: one big quad on Z = 0 around the camera. The shader
    /// keeps lines at least ~8 px apart, blends the levels while zooming and
    /// fades towards the horizon, so the floor does not flicker.
    unsafe fn draw_grid(&self, gl: &glow::Context, vp: Mat4, cam: Vec3, far: f32) {
        let p = self.grid_prog;
        gl.use_program(Some(p));
        gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(p, "u_vp").as_ref(), false, &vp.to_cols_array());
        gl.uniform_3_f32_slice(gl.get_uniform_location(p, "u_campos").as_ref(), &cam.to_array());
        gl.uniform_1_f32(gl.get_uniform_location(p, "u_far").as_ref(), far.max(1.0));
        gl.depth_mask(false);
        gl.bind_vertex_array(Some(self.stretch_vao));
        gl.draw_arrays(glow::TRIANGLES, 0, 6);
        gl.depth_mask(true);
    }

    unsafe fn draw_points(&self, gl: &glow::Context, count: i32, mvp: Mat4, model: Mat4, psize: f32) {
        self.line_uniforms(gl, mvp, model, psize, Vec3::ZERO, 0.0);
        gl.bind_vertex_array(Some(self.batch_vao));
        gl.draw_arrays(glow::POINTS, 0, count);
    }

    unsafe fn draw_mesh_wire(&self, gl: &glow::Context, evao: glow::VertexArray, ecount: i32, mvp: Mat4, c: [f32; 4], no_depth: bool) {
        // Edge buffers only have positions: feed color as a constant attribute.
        self.line_uniforms(gl, mvp, Mat4::IDENTITY, 1.0, Vec3::ZERO, 0.0);
        gl.bind_vertex_array(Some(evao));
        gl.disable_vertex_attrib_array(1);
        gl.vertex_attrib_4_f32(1, c[0], c[1], c[2], c[3]);
        if no_depth {
            gl.disable(glow::DEPTH_TEST);
        }
        gl.depth_mask(false);
        gl.draw_arrays(glow::LINES, 0, ecount);
        gl.depth_mask(true);
        gl.enable(glow::DEPTH_TEST);
    }

    /// Render the scene to an image (RGBA8, top row first) with supersampling.
    /// With a Look (`d.post`) it goes through the same post pipeline as the
    /// viewport; without one (or if this GPU cannot) it draws directly.
    pub fn render_image(&mut self, gl: &glow::Context, d: &FrameDesc, w: u32, h: u32, samples: u32) -> Result<Vec<u8>, String> {
        // A transparent background needs at least 2x2 supersampling: with
        // multisampling alone the edge pixels would blend the object with the
        // (invisible) background color and show a halo in the PNG.
        let transparent = d.post.as_ref().map_or(d.background[3] < 1.0, |p| p.transparent);
        let s = if transparent { samples.clamp(2, 4) } else { samples.clamp(1, 4) };
        let (rw, rh) = ((w * s) as i32, (h * s) as i32);
        unsafe {
            let max = gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE).min(gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE));
            if rw > max || rh > max {
                return Err(format!("render size {rw}x{rh} is larger than this GPU allows ({max})"));
            }
            let prev_fb = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            let mut prev_vp = [0i32; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_vp);
            let scissor = gl.is_enabled(glow::SCISSOR_TEST);
            let mut px = vec![0u8; (rw * rh * 4) as usize];
            let mut done = false;
            if let Some(p) = &d.post {
                if let Some(mut post) = self.take_post(gl) {
                    // Final renders: best blur quality at full resolution;
                    // supersampling already smooths edges, so MSAA only without it.
                    let mut p = p.clone();
                    p.px_scale = s as f32;
                    p.quality = atlas_core::look::Quality::High;
                    p.msaa = if s >= 2 { 1 } else { 4 };
                    p.post_scale = 1.0;
                    let res = post.run(self, gl, d, &p, crate::postfx::Slot::Render, rw, rh, false);
                    match res {
                        Ok(()) => {
                            post.read(gl, crate::postfx::Slot::Render, &mut px);
                            done = true;
                        }
                        Err(e) => eprintln!("post-processing failed, rendering without it: {e}"),
                    }
                    self.post = Some(Ok(post));
                }
            }
            let mut ok = true;
            if !done {
                let fb = gl.create_framebuffer()?;
                let color = gl.create_renderbuffer()?;
                let depth = gl.create_renderbuffer()?;
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
                gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, rw, rh);
                gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(color));
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
                gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH24_STENCIL8, rw, rh);
                gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_STENCIL_ATTACHMENT, glow::RENDERBUFFER, Some(depth));
                ok = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
                if ok {
                    gl.disable(glow::SCISSOR_TEST);
                    gl.viewport(0, 0, rw, rh);
                    gl.clear_color(d.background[0], d.background[1], d.background[2], d.background[3]);
                    gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
                    self.draw_scene(gl, d, [rw as f32, rh as f32], true, false);
                    gl.read_pixels(0, 0, rw, rh, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
                }
                self.restore(gl);
                gl.delete_framebuffer(fb);
                gl.delete_renderbuffer(color);
                gl.delete_renderbuffer(depth);
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fb);
            gl.viewport(prev_vp[0], prev_vp[1], prev_vp[2], prev_vp[3]);
            if scissor {
                gl.enable(glow::SCISSOR_TEST);
            }
            if !ok {
                return Err("could not create the render target".into());
            }
            Ok(atlas_core::cinema::downsample_rgba(&px, w, h, s))
        }
    }
}

/// Splice a compiled `.atlas-fx` [`atlas_core::nodes::GlslMaterial`] into
/// `MESH_FS` so `atlas_material_pbr(...)` drives full PBR shading, procedural
/// `fx_bump` normal perturbation, object-space fallback coordinates on UV-less
/// meshes, and live `u_fx_knobs[4]` uniforms on the GPU without per-frame CPU baking.
fn build_fx_mesh_fs(glsl: &atlas_core::nodes::GlslMaterial) -> String {
    const HOOK: &str = r#"{
            vec4 fx_base;
            float fx_metal;
            float fx_rough;
            vec3 fx_emit;
            float fx_trans;
            float fx_ior;
            float fx_sss;
            float fx_cc;
            float fx_sheen;
            float fx_spec;
            float fx_bump;
            vec2 fx_uv = uv;
            if (dot(dFdx(v_uv), dFdx(v_uv)) + dot(dFdy(v_uv), dFdy(v_uv)) < 1e-10) {
                vec3 an = abs(n);
                fx_uv = an.z >= an.x && an.z >= an.y ? v_lpos.xy
                      : (an.x >= an.y ? v_lpos.yz : v_lpos.xz);
            }
            atlas_material_pbr(fx_uv, v_wpos, n, V, fx_base, fx_metal, fx_rough, fx_emit, fx_trans, fx_ior, fx_sss, fx_cc, fx_sheen, fx_spec, fx_bump);
            base = fx_base.rgb * v_col.rgb;
            alpha = clamp(fx_base.a, 0.0, 1.0) * u_color.a;
            metal = clamp(fx_metal, 0.0, 1.0);
            roughv = clamp(fx_rough, 0.0, 1.0);
            fx_emit_add = max(fx_emit, vec3(0.0));
            trans = clamp(max(trans, fx_trans), 0.0, 1.0);
            iorv = fx_ior > 1.001 ? fx_ior : iorv;
            specv = clamp(fx_spec, 0.0, 1.0);
            sss = clamp(max(sss, fx_sss), 0.0, 1.0);
            cc = clamp(max(cc, fx_cc), 0.0, 1.0);
            sh = clamp(max(sh, fx_sheen), 0.0, 1.0);
            if (trans > 0.001) fx_flags |= 1;
            if (sss > 0.001) fx_flags |= 2;
            if (cc > 0.001) fx_flags |= 4;
            if (sh > 0.001) fx_flags |= 8;
            vec3 dp_dx = dFdx(v_wpos);
            vec3 dp_dy = dFdy(v_wpos);
            float dh_dx = dFdx(fx_bump);
            float dh_dy = dFdy(fx_bump);
            vec3 r1 = cross(dp_dy, n);
            vec3 r2 = cross(n, dp_dx);
            float det = dot(dp_dx, r1);
            if (abs(det) > 1e-10 && (abs(dh_dx) + abs(dh_dy)) > 1e-7) {
                vec3 surf_grad = sign(det) * (dh_dx * r1 + dh_dy * r2);
                n = normalize(abs(det) * n - surf_grad * 2.5);
            }
        }"#;
    MESH_FS
        .replace("// ATLAS_FX_DECLS", &glsl.source)
        .replace("// ATLAS_FX_HOOK", HOOK)
}

#[cfg(test)]
mod base_mesh_cache_tests {
    use super::*;
    use atlas_core::{mesh::MeshRef, primitives};

    #[test]
    fn fx_mesh_fs_splices_glsl_pbr_and_u_fx_knobs() {
        let pkg = atlas_core::fx_macro::builtin_by_id("atlas.surface.worn_titanium").unwrap();
        let fx = atlas_core::fx_macro::FxInstance::from_package(pkg);
        let g = fx.apply_fx_to_material_graph().unwrap();
        let glsl = g.to_glsl_pbr().unwrap();
        let fs = build_fx_mesh_fs(&glsl);
        assert!(fs.contains("void atlas_material_pbr("));
        assert!(fs.contains("atlas_material_pbr(fx_uv, v_wpos, n, V,"));
        assert!(fs.contains("dFdx(fx_bump)"));
        assert!(fs.contains("v_lpos"));
        if glsl.uses_fx_knobs {
            assert!(fs.contains("uniform vec4 u_fx_knobs[4];"));
        }
        assert!(!fs.contains("// ATLAS_FX_DECLS"));
        assert!(!fs.contains("// ATLAS_FX_HOOK"));
    }

    #[test]
    fn base_mesh_cache_invalidates_on_in_place_vertex_edit() {
        let mut source = MeshRef::new(primitives::cube(2.0));
        let mut cache = BaseMeshCache::default();
        let first = cache.get(1, &source);
        let orig_x = source.get().verts[0].x;
        // Move vertex 0 in place twice (simulating multi-frame Edit Mode drags).
        source.make_mut().verts[0].x = orig_x + 2.5;
        let frame1 = cache.get(1, &source);
        assert!(!Arc::ptr_eq(&first, &frame1));
        assert!(frame1.tris.chunks_exact(frame1.stride).any(|v| (v[0] - (orig_x + 2.5)).abs() < 1e-5));

        source.make_mut().verts[0].x = orig_x + 5.0;
        let frame2 = cache.get(1, &source);
        assert!(!Arc::ptr_eq(&frame1, &frame2));
        assert!(frame2.tris.chunks_exact(frame2.stride).any(|v| (v[0] - (orig_x + 5.0)).abs() < 1e-5));
    }

    #[test]
    fn reuses_idle_mesh_and_rebuilds_after_in_place_edit() {
        let mut source = MeshRef::new(primitives::cube(2.0));
        let mut cache = BaseMeshCache::default();
        let first = cache.get(1, &source);
        let next = cache.get(1, &source);
        assert!(Arc::ptr_eq(&first, &next));
        // There is no strong owner of source besides the scene. make_mut
        // must still invalidate a weak identity, rather than reuse stale data.
        assert_eq!(Arc::strong_count(&source.0), 1);
        source.make_mut().verts[0].x += 1.0;
        let edited = cache.get(1, &source);
        assert!(!Arc::ptr_eq(&first, &edited));
        assert_ne!(first.tris, edited.tris);
    }

    #[test]
    fn releases_replaced_and_cleared_meshes_without_retaining_source() {
        let mut cache = BaseMeshCache::default();
        let source = MeshRef::new(primitives::cube(2.0));
        let source_weak = Arc::downgrade(&source.0);
        let render_weak = Arc::downgrade(&cache.get(1, &source));
        cache.get(2, &source);
        assert!(render_weak.upgrade().is_none());
        let render_weak = Arc::downgrade(&cache.get(2, &source));
        drop(source);
        assert!(source_weak.upgrade().is_none());
        cache.clear();
        assert!(render_weak.upgrade().is_none());
    }

    /// CPU preparation only. Run baseline and cached cases in separate processes
    /// with --ignored --nocapture; no GPU/FPS conclusions follow from this.
    #[test]
    #[ignore]
    fn base_mesh_cache_profile() {
        let source = MeshRef::new(primitives::grid(256, 2.0));
        let baseline = std::env::var_os("ATLAS_PROFILE_BASELINE").is_some();
        let mut cache = BaseMeshCache::default();
        let mut samples = Vec::new();
        let mut retained = std::collections::VecDeque::new();
        for _ in 0..24 {
            let start = std::time::Instant::now();
            let mesh = if baseline { Arc::new(RenderMesh::build(source.get())) } else { cache.get(1, &source) };
            std::hint::black_box(&mesh);
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
            // Existing GPU cache keeps current plus three previous frames.
            retained.push_back(mesh);
            if retained.len() > 4 { retained.pop_front(); }
        }
        samples.sort_by(f64::total_cmp);
        let mesh = retained.front().unwrap();
        let bytes = (mesh.tris.capacity() + mesh.edges.capacity()) * std::mem::size_of::<f32>();
        let unique = retained.iter().map(|m| Arc::as_ptr(m) as usize).collect::<std::collections::HashSet<_>>().len();
        println!("baseline={baseline}, triangles={}, samples=24, mean_ms={:.4}, p95_ms={:.4}, p99_ms={:.4}, render_bytes={bytes}, retained_unique={unique}, rss_kb={:?}", mesh.tris.len()/mesh.stride/3, samples.iter().sum::<f64>()/samples.len() as f64, samples[22], samples[23], atlas_core::stability::process_memory_kb());
    }

    #[test]
    fn vpaint_base_mesh_cache_reuses_edges_and_stable_id() {
        let mut mesh = primitives::cube(2.0);
        mesh.ensure_vcolors();
        let mut source = MeshRef::new(mesh);
        let mut cache = BaseMeshCache::default();

        let first = cache.get_for_vpaint(7, &source);
        assert_ne!(first.stable_id, 0);
        assert_eq!(first.stride, 15);
        assert_eq!(first.data_rev, 0);

        source.make_mut().vcolors[0] = [1.0, 0.0, 0.0, 1.0];
        let second = cache.get_for_vpaint(7, &source);
        assert_eq!(second.stable_id, first.stable_id, "vpaint must keep stable GPU buffer id");
        assert_eq!(second.data_rev, 1);
        assert!(Arc::ptr_eq(&first.edges, &second.edges), "vpaint must reuse edge buffer without HashSet rebuild");
        assert_ne!(first.tris, second.tris);
    }

    #[test]
    fn fx_mesh_fs_wires_bump_pbr_outputs_and_uv_fallback() {
        let pkg = atlas_core::fx_macro::builtin_by_id("atlas.surface.weathered_rust").unwrap();
        let fx = atlas_core::fx_macro::FxInstance::from_package(pkg);
        let g = fx.apply_fx_to_material_graph().unwrap();
        let glsl = g.to_glsl_pbr().unwrap();
        let fs = build_fx_mesh_fs(&glsl);
        for needle in [
            "dFdx(fx_bump)",
            "dFdy(fx_bump)",
            "v_lpos",
            "fx_trans",
            "fx_ior",
            "fx_sss",
            "fx_cc",
            "fx_sheen",
            "fx_spec",
            "fx_emit_add",
        ] {
            assert!(fs.contains(needle), "missing {needle} in compiled fx fragment shader");
        }
    }
}
