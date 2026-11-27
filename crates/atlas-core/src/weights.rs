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
        let old = self.clone();
        let neighbors = crate::mesh_tools::neighbors(mesh);
        let mut edits = std::collections::BTreeMap::new();
        for (v, p) in mesh.verts.iter().enumerate() {
            let distance = p.distance(dab.center);
            if !visible.get(v).copied().unwrap_or(false) || distance >= dab.radius {
                continue;
            }
            let amount = dab.strength.clamp(0., 1.) * (1. - distance / dab.radius).powi(2);
            let w = old.weight(bone, v);
            let target = match dab.brush {
                Brush::Add => w + amount,
                Brush::Subtract => w - amount,
                Brush::Set => w + (dab.value.clamp(0., 1.) - w) * amount,
                Brush::Smooth => {
                    let ns = neighbors.get(&(v as u32)).map(Vec::as_slice).unwrap_or(&[]);
                    let mean = if ns.is_empty() {
                        w
                    } else {
                        ns.iter()
                            .map(|&n| old.weight(bone, n as usize))
                            .sum::<f32>()
                            / ns.len() as f32
                    };
                    w + (mean - w) * amount
                }
            }
            .clamp(0., 1.);
            edits.insert((bone.to_string(), v), target);
            if dab.mirror {
                let other = mirrored_bone(bone);
                if bones.contains(&other) {
                    let reflected = Vec3::new(-p.x, p.y, p.z);
                    let tolerance = (dab.radius * 0.001).max(1e-5);
                    if let Some((mv, _)) = mesh
                        .verts
                        .iter()
                        .enumerate()
                        .filter(|(_, q)| q.distance(reflected) <= tolerance)
                        .min_by(|a, b| {
                            a.1.distance_squared(reflected)
                                .total_cmp(&b.1.distance_squared(reflected))
                        })
                    {
                        if mv != v {
                            edits.entry((other, mv)).or_insert(target);
                        }
                    }
                }
            }
        }
        for ((name, v), value) in edits {
            if dab.normalize {
                let others: f32 = self
                    .weights
                    .iter()
                    .filter(|(n, _)| *n != &name)
                    .map(|(_, w)| w.get(v).copied().unwrap_or(0.))
                    .sum();
                let normalized = if others <= 1e-6 && value > 0. {
                    1.
                } else {
                    value
                };
                self.assign(&name, &[v], normalized, mesh.verts.len());
            } else {
                self.weights
                    .entry(name.clone())
                    .or_insert_with(|| vec![0.; mesh.verts.len()])
                    .resize(mesh.verts.len(), 0.);
                self.weights.get_mut(&name).unwrap()[v] = value;
            }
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
