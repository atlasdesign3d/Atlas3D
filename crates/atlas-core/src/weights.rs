//! Local-space weight dabs. Visibility is supplied by the viewport, never x-ray.
use crate::{mesh::Mesh, rig::Skin};
use glam::Vec3;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Brush {
    #[default]
    Add,
    Subtract,
    Smooth,
    Set,
}

#[derive(Clone, Debug)]
pub struct Dab {
    pub center: Vec3,
    pub radius: f32,
    pub strength: f32,
    pub value: f32,
    pub brush: Brush,
    pub normalize: bool,
    pub mirror: bool,
}

/// Only conventional side tokens are exchanged; central bones keep their name.
pub fn mirrored_bone(name: &str) -> String {
    for (a, b) in [(".L", ".R"), ("_L", "_R"), (".l", ".r"), ("_l", "_r")] {
        if let Some(stem) = name.strip_suffix(a) {
            return format!("{stem}{b}");
        }
        if let Some(stem) = name.strip_suffix(b) {
            return format!("{stem}{a}");
        }
    }
    for (a, b) in [("Left", "Right"), ("left", "right")] {
        if name.contains(a) {
            return name.replacen(a, b, 1);
        }
        if name.contains(b) {
            return name.replacen(b, a, 1);
        }
    }
    name.into()
}

impl Skin {
    pub fn paint_dab(
        &mut self,
        mesh: &Mesh,
        bone: &str,
        dab: &Dab,
        visible: &[bool],
        bones: &[String],
    ) {
        if !dab.radius.is_finite() || dab.radius <= 0.0 || !dab.strength.is_finite() {
            return;
        }
        let nverts = mesh.verts.len();
        let r_sq = dab.radius * dab.radius;
        let inv_r = 1.0 / dab.radius;
        let strength = dab.strength.clamp(0., 1.);
        let set_val = dab.value.clamp(0., 1.);

        // Collect vertices hit by the brush first; bail early if none.
        let mut hits: Vec<(usize, f32)> = Vec::new();
        for (v, p) in mesh.verts.iter().enumerate() {
            if !visible.get(v).copied().unwrap_or(false) {
                continue;
            }
            let d2 = p.distance_squared(dab.center);
            if d2 >= r_sq {
                continue;
            }
            let falloff = 1.0 - d2.sqrt() * inv_r;
            hits.push((v, strength * falloff * falloff));
        }
        if hits.is_empty() {
            return;
        }

        // Only compute adjacency for hit vertices when using the Smooth brush.
        let smooth_nb: Vec<Vec<u32>> = if dab.brush == Brush::Smooth {
            let mut slot = vec![u32::MAX; nverts];
            for (k, &(v, _)) in hits.iter().enumerate() {
                slot[v] = k as u32;
            }
            let mut nb = vec![Vec::new(); hits.len()];
            for f in &mesh.faces {
                let n = f.len();
                for k in 0..n {
                    let a = f[k];
                    let b = f[(k + 1) % n];
                    if let Some(&sa) = slot.get(a as usize) {
                        if sa != u32::MAX {
                            let list = &mut nb[sa as usize];
                            if !list.contains(&b) {
                                list.push(b);
                            }
                        }
                    }
                    if let Some(&sb) = slot.get(b as usize) {
                        if sb != u32::MAX {
                            let list = &mut nb[sb as usize];
                            if !list.contains(&a) {
                                list.push(a);
                            }
                        }
                    }
                }
            }
            nb
        } else {
            Vec::new()
        };

        let other_bone = if dab.mirror {
            let other = mirrored_bone(bone);
            if bones.contains(&other) {
                Some(other)
            } else {
                None
            }
        } else {
            None
        };

        // Pre-filter mirror candidates to vertices within the mirrored brush sphere.
        let tolerance = (dab.radius * 0.001).max(1e-5);
        let tol_sq = tolerance * tolerance;
        let mirror_cands: Vec<(usize, Vec3)> = if other_bone.is_some() {
            let ref_center = Vec3::new(-dab.center.x, dab.center.y, dab.center.z);
            let bound_sq = (dab.radius + tolerance) * (dab.radius + tolerance);
            let mut cands: Vec<(usize, Vec3)> = mesh
                .verts
                .iter()
                .enumerate()
                .filter(|(_, q)| q.distance_squared(ref_center) <= bound_sq)
                .map(|(idx, &q)| (idx, q))
                .collect();
            if cands.len() > 32 {
                cands.sort_unstable_by(|a, b| a.1.x.total_cmp(&b.1.x));
            }
            cands
        } else {
            Vec::new()
        };

        let old_col: &[f32] = self.weights.get(bone).map(Vec::as_slice).unwrap_or(&[]);
        let mut direct_edits: Vec<(usize, f32)> = Vec::with_capacity(hits.len());
        let mut mirror_edits: Vec<(usize, f32)> = Vec::new();
        for (k, &(v, amount)) in hits.iter().enumerate() {
            let w = old_col.get(v).copied().unwrap_or(0.0);
            let target = match dab.brush {
                Brush::Add => w + amount,
                Brush::Subtract => w - amount,
                Brush::Set => w + (set_val - w) * amount,
                Brush::Smooth => {
                    let ns = &smooth_nb[k];
                    let mean = if ns.is_empty() {
                        w
                    } else {
                        ns.iter()
                            .map(|&n| old_col.get(n as usize).copied().unwrap_or(0.0))
                            .sum::<f32>()
                            / ns.len() as f32
                    };
                    w + (mean - w) * amount
                }
            }
            .clamp(0., 1.);
            direct_edits.push((v, target));
            if other_bone.is_some() && !mirror_cands.is_empty() {
                let p = mesh.verts[v];
                let reflected = Vec3::new(-p.x, p.y, p.z);
                let slice = if mirror_cands.len() > 32 {
                    let lo = mirror_cands.partition_point(|(_, q)| q.x < reflected.x - tolerance);
                    let hi = mirror_cands.partition_point(|(_, q)| q.x <= reflected.x + tolerance);
                    &mirror_cands[lo..hi]
                } else {
                    &mirror_cands[..]
                };
                let mut best: Option<(usize, f32)> = None;
                for &(idx, q) in slice {
                    let d2 = q.distance_squared(reflected);
                    if d2 <= tol_sq {
                        match best {
                            None => best = Some((idx, d2)),
                            Some((best_idx, best_d2))
                                if d2 < best_d2 || (d2 == best_d2 && idx < best_idx) =>
                            {
                                best = Some((idx, d2));
                            }
                            _ => {}
                        }
                    }
                }
                if let Some((mv, _)) = best {
                    if mv != v {
                        mirror_edits.push((mv, target));
                    }
                }
            }
        }

        // Deduplicate mirror edits keeping first occurrence (matching `entry.or_insert`).
        if !mirror_edits.is_empty() {
            let mut seen = std::collections::HashSet::with_capacity(mirror_edits.len());
            mirror_edits.retain(|(mv, _)| seen.insert(*mv));
        }

        // Handle same-bone mirroring (e.g. central bone): direct edits overwrite mirror edits.
        if let Some(ref other) = other_bone {
            if other == bone {
                if !mirror_edits.is_empty() {
                    let direct_set: std::collections::HashSet<usize> =
                        direct_edits.iter().map(|&(v, _)| v).collect();
                    for (mv, val) in mirror_edits.drain(..) {
                        if !direct_set.contains(&mv) {
                            direct_edits.push((mv, val));
                        }
                    }
                    direct_edits.sort_unstable_by_key(|&(v, _)| v);
                }
            } else if !mirror_edits.is_empty() {
                mirror_edits.sort_unstable_by_key(|&(v, _)| v);
            }
        }

        // Apply edits in the exact lexicographic `(bone_name, vertex_index)` order.
        let apply_column = |skin: &mut Skin, col_name: &str, edits: &[(usize, f32)]| {
            if edits.is_empty() {
                return;
            }
            if dab.normalize {
                skin.weights.entry(col_name.to_string()).or_default();
                for w in skin.weights.values_mut() {
                    if w.len() != nverts {
                        w.resize(nverts, 0.0);
                    }
                }
                for &(v, value) in edits {
                    let others: f32 = skin
                        .weights
                        .iter()
                        .filter(|(n, _)| n.as_str() != col_name)
                        .map(|(_, w)| w[v])
                        .sum();
                    let normalized = if others <= 1e-6 && value > 0.0 { 1.0 } else { value }.clamp(0.0, 1.0);
                    for (n, w) in skin.weights.iter_mut() {
                        if n.as_str() == col_name {
                            w[v] = normalized;
                        } else if others > 1e-6 {
                            w[v] = w[v] / others * (1.0 - normalized);
                        }
                    }
                }
            } else {
                let col = skin
                    .weights
                    .entry(col_name.to_string())
                    .or_insert_with(|| vec![0.0; nverts]);
                if col.len() != nverts {
                    col.resize(nverts, 0.0);
                }
                for &(v, value) in edits {
                    col[v] = value;
                }
            }
        };

        match other_bone {
            Some(ref other) if other != bone && !mirror_edits.is_empty() => {
                if bone <= other.as_str() {
                    apply_column(self, bone, &direct_edits);
                    apply_column(self, other, &mirror_edits);
                } else {
                    apply_column(self, other, &mirror_edits);
                    apply_column(self, bone, &direct_edits);
                }
            }
            _ => apply_column(self, bone, &direct_edits),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mesh() -> Mesh {
        Mesh {
            verts: vec![Vec3::new(-1., 0., 0.), Vec3::new(1., 0., 0.), Vec3::ZERO],
            faces: vec![vec![0, 1, 2]],
            ..Default::default()
        }
    }
    fn dab(brush: Brush) -> Dab {
        Dab {
            center: Vec3::new(-1., 0., 0.),
            radius: 0.5,
            strength: 1.,
            value: 0.25,
            brush,
            normalize: false,
            mirror: false,
        }
    }
    #[test]
    fn brushes_and_geometry_name_mirror() {
        let mesh = mesh();
        let mut skin = Skin::default();
        let mut d = dab(Brush::Set);
        d.mirror = true;
        skin.paint_dab(
            &mesh,
            "Arm.L",
            &d,
            &[true, false, false],
            &["Arm.L".into(), "Arm.R".into()],
        );
        assert_eq!(skin.weight("Arm.L", 0), 0.25);
        assert_eq!(skin.weight("Arm.R", 1), 0.25);
        d.mirror = false;
        d.brush = Brush::Add;
        d.strength = 0.5;
        skin.paint_dab(&mesh, "Arm.L", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("Arm.L", 0), 0.75);
        d.brush = Brush::Subtract;
        skin.paint_dab(&mesh, "Arm.L", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("Arm.L", 0), 0.25);
        d.brush = Brush::Smooth;
        d.strength = 1.;
        skin.paint_dab(&mesh, "Arm.L", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("Arm.L", 0), 0.);
        assert_eq!(mirrored_bone("mix:LeftEye"), "mix:RightEye");
    }
    #[test]
    fn normalized_zero_rows_and_occlusion() {
        let mesh = mesh();
        let mut skin = Skin::default();
        skin.weights.insert("A".into(), vec![0.5, 0., 0.]);
        skin.weights.insert("B".into(), vec![0.5, 0., 0.]);
        let mut d = dab(Brush::Set);
        d.normalize = true;
        skin.paint_dab(&mesh, "A", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("A", 0), 0.25);
        assert_eq!(skin.weight("B", 0), 0.75);
        assert_eq!(skin.weight("A", 1) + skin.weight("B", 1), 0.);
        let before = skin.clone();
        skin.paint_dab(&mesh, "A", &d, &[false; 3], &[]);
        assert_eq!(skin, before);
        d.center = Vec3::ZERO;
        skin.paint_dab(&mesh, "A", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("A", 2), 1.);
        d.brush = Brush::Subtract;
        skin.paint_dab(&mesh, "A", &d, &[true; 3], &[]);
        assert_eq!(skin.weight("A", 2), 0.);
    }
    #[test]
    fn painting_undo_restores_weights() {
        use crate::{
            history::History,
            scene::{ObjKind, Object, Scene},
        };
        let mut scene = Scene::default();
        let mut object = Object::new(0, "Mesh", ObjKind::Mesh(crate::mesh::MeshRef::new(mesh())));
        object.skin = Some(Skin::default());
        let id = scene.add(object);
        let before = scene.clone();
        let mut history = History::default();
        scene.get_mut(id).unwrap().skin.as_mut().unwrap().paint_dab(
            &mesh(),
            "A",
            &dab(Brush::Add),
            &[true; 3],
            &[],
        );
        history.push(before.clone(), "Paint");
        let (restored, _) = history.undo(&scene).unwrap();
        assert_eq!(restored, before);
    }
}
