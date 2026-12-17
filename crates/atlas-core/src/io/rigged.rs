//! Skeletons and skin weights read from model files (issue #1).
//!
//! Importers that understand bones return an [`ImportedRig`] next to their
//! meshes; the app turns each one into an armature object with the meshes
//! skinned to it (see [`crate::rig`]). Formats without bone data simply
//! return no rigs, so [`import_path_rigged`] works for every format.
//!
//! Today: FBX (LimbNode bones + skin clusters), Source `.mdl` (bones +
//! per-vertex weights) and Prisma3D projects (bones + skins + groups). glTF and `.blend` meshes still import unrigged.

use super::{import_path, Imported};
use crate::rig::{Armature, Bone};
use glam::Vec3;
use std::collections::{BTreeMap, HashMap};

/// A skeleton read from a file, in scene space (Z-up, metres), placed like
/// the imported mesh matrices (relative to the scene origin).
#[derive(Clone, Debug, Default)]
pub struct ImportedRig {
    pub name: String,
    /// Rest pose = the bind pose the skins were made on.
    pub armature: Armature,
    /// `(index into the imported meshes, weights by bone name)`, one value
    /// per mesh vertex (same order as `Imported::mesh.verts`).
    pub skins: Vec<(usize, BTreeMap<String, Vec<f32>>)>,
}

/// Pieces that belong together in the file (one model): the app keeps
/// them under one parent, the armature `rig` when there is one.
#[derive(Clone, Debug, Default)]
pub struct ImportedGroup {
    pub name: String,
    /// Indices into the imported meshes.
    pub meshes: Vec<usize>,
    /// Index into the rigs.
    pub rig: Option<usize>,
}

/// Meshes plus any skeletons found in the file.
#[derive(Default)]
pub struct ImportedScene {
    pub meshes: Vec<Imported>,
    pub rigs: Vec<ImportedRig>,
    pub groups: Vec<ImportedGroup>,
}

/// Like [`import_path`], also keeping the bones and skin weights.
pub fn import_path_rigged(path: &std::path::Path) -> Result<ImportedScene, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Imported").to_string();
    let scene = match ext.as_str() {
        "fbx" => super::fbx::read_rigged(&std::fs::read(path).map_err(|e| e.to_string())?, path.parent(), &name)?,
        "mdl" => super::source_mdl::read_rigged(&std::fs::read(path).map_err(|e| e.to_string())?, path.parent(), &name)?,
        "prisma" | "proj" | "pobject" => super::prisma::read_rigged(&std::fs::read(path).map_err(|e| e.to_string())?, path.parent(), &name)?,
        _ => ImportedScene { meshes: import_path(path)?, ..Default::default() },
    };
    if scene.meshes.is_empty() {
        return Err("the file has no meshes".into());
    }
    Ok(scene)
}

/// One joint as the file describes it (scene space).
pub struct Joint {
    pub name: String,
    pub parent: Option<usize>,
    /// Rest position of the joint (bone head).
    pub head: Vec3,
}

/// Build an armature from joints: each bone points at its first child
/// (files store joints, not bone tails); end bones continue their parent's
/// direction. Names are made unique because skins address bones by name.
pub fn armature_from_joints(joints: &[Joint]) -> Armature {
    let mut arm = Armature { bones: Vec::with_capacity(joints.len()), ik: Vec::new() };
    let n = joints.len();
    let parent = |i: usize| joints[i].parent.filter(|&p| p < n && p != i);
    // Typical size for end bones without a child to point at.
    let mut lens: Vec<f32> = (0..n).filter_map(|i| parent(i).map(|p| joints[i].head.distance(joints[p].head))).filter(|l| *l > 1e-5).collect();
    lens.sort_by(f32::total_cmp);
    let typical = lens.get(lens.len() / 2).copied().unwrap_or(0.1).max(0.01);
    let mut first_child: HashMap<usize, usize> = HashMap::new();
    for i in 0..n {
        if let Some(p) = parent(i) {
            if joints[i].head.distance(joints[p].head) > 1e-5 {
                first_child.entry(p).or_insert(i);
            }
        }
    }
    for (i, j) in joints.iter().enumerate() {
        let tail = match first_child.get(&i) {
            Some(&c) => joints[c].head,
            None => {
                let dir = parent(i).map(|p| j.head - joints[p].head).filter(|d| d.length() > 1e-5).map(|d| d.normalize()).unwrap_or(Vec3::Z);
                j.head + dir * typical * 0.5
            }
        };
        let name = arm.unique_bone_name(if j.name.is_empty() { "Bone" } else { &j.name });
        let mut b = Bone::new(name, j.head, tail);
        b.parent = parent(i);
        arm.bones.push(b);
    }
    // Refuse loops (broken files): cut the link that closes one.
    for i in 0..n {
        if let Some(p) = arm.bones[i].parent {
            arm.bones[i].parent = None;
            if !arm.is_ancestor(i, p) {
                arm.bones[i].parent = Some(p);
            }
        }
    }
    arm
}

/// Turn `(bone index, weight)` lists per vertex into name columns for a
/// [`crate::rig::Skin`], normalized so each vertex row sums to 1.
pub fn weights_by_name(arm: &Armature, per_vertex: &[Vec<(usize, f32)>]) -> BTreeMap<String, Vec<f32>> {
    let n = per_vertex.len();
    let nb = arm.bones.len();
    let mut cols: Vec<Vec<f32>> = vec![Vec::new(); nb];
    for (v, list) in per_vertex.iter().enumerate() {
        let mut sum = 0.0f32;
        for &(b, w) in list {
            if b < nb && w > 0.0 {
                sum += w;
            }
        }
        if sum <= 1e-6 {
            continue;
        }
        let inv_sum = 1.0 / sum;
        for &(b, w) in list {
            if b < nb && w > 0.0 {
                let col = &mut cols[b];
                if col.is_empty() {
                    col.resize(n, 0.0);
                }
                col[v] += w * inv_sum;
            }
        }
    }
    let mut out: BTreeMap<String, Vec<f32>> = BTreeMap::new();
    for (b, col) in cols.into_iter().enumerate() {
        if !col.is_empty() {
            out.entry(arm.bones[b].name.clone())
                .and_modify(|existing| {
                    for (dst, src) in existing.iter_mut().zip(&col) {
                        *dst += *src;
                    }
                })
                .or_insert(col);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joints_become_connected_bones() {
        let joints = [
            Joint { name: "hip".into(), parent: None, head: Vec3::ZERO },
            Joint { name: "knee".into(), parent: Some(0), head: Vec3::new(0.0, 0.0, -1.0) },
            Joint { name: "knee".into(), parent: Some(1), head: Vec3::new(0.0, 0.0, -2.0) },
            Joint { name: "bad".into(), parent: Some(3), head: Vec3::X },
        ];
        let a = armature_from_joints(&joints);
        assert_eq!(a.bones.len(), 4);
        assert!(a.bones[0].tail.abs_diff_eq(Vec3::new(0.0, 0.0, -1.0), 1e-6), "points at its child");
        assert!(a.bones[2].tail.z < -2.0, "end bone keeps going down");
        assert_ne!(a.bones[1].name, a.bones[2].name, "names are unique");
        assert_eq!(a.bones[3].parent, None, "self-parent is dropped");
    }

    #[test]
    fn weights_are_normalized_by_name() {
        let joints = [Joint { name: "a".into(), parent: None, head: Vec3::ZERO }, Joint { name: "b".into(), parent: Some(0), head: Vec3::Z }];
        let a = armature_from_joints(&joints);
        let w = weights_by_name(&a, &[vec![(0, 2.0), (1, 2.0)], vec![(1, 0.3)], vec![], vec![(7, 1.0)]]);
        assert_eq!(w["a"], vec![0.5, 0.0, 0.0, 0.0]);
        assert_eq!(w["b"], vec![0.5, 1.0, 0.0, 0.0]);
    }
}
