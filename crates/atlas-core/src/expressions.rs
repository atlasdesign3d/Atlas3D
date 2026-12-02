//! Named pose presets travel with a model through project and object-library saves.
use crate::scene::{ObjId, Object, Scene};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Expression {
    pub name: String,
    pub bones: BTreeMap<String, [Vec3; 3]>,
    pub shapes: BTreeMap<String, f32>,
}

impl Scene {
    pub fn capture_expression(&mut self, id: ObjId, name: &str) -> bool {
        if name.trim().is_empty() {
            return false;
        }
        let Some(object) = self.get(id) else {
            return false;
        };
        let arm = object
            .skin
            .as_ref()
            .and_then(|s| self.get(s.armature))
            .unwrap_or(object);
        let bones = arm
            .armature()
            .map(|a| {
                a.bones
                    .iter()
                    .map(|b| (b.name.clone(), [b.loc, b.rot, b.scale]))
                    .collect()
            })
            .unwrap_or_default();
        let shapes = object
            .shape_keys
            .keys
            .iter()
            .map(|s| (s.name.clone(), s.value))
            .collect();
        let preset = Expression {
            name: name.trim().into(),
            bones,
            shapes,
        };
        let object = self.get_mut(id).unwrap();
        object.expressions.retain(|e| e.name != preset.name);
        object.expressions.push(preset);
        true
    }

    /// Exact names first, then unique namespace-free, case-insensitive names.
    /// Ambiguous/missing channels are reported, never assigned by index.
    pub fn apply_expression(&mut self, id: ObjId, expression: &Expression) -> Vec<String> {
        let mut missing = Vec::new();
        let Some(object) = self.get(id) else {
            return vec!["model".into()];
        };
        let arm_id = object.skin.as_ref().map_or(id, |s| s.armature);
        if !expression.bones.is_empty() {
            if let Some(arm) = self.get_mut(arm_id).and_then(Object::armature_mut) {
                let resolved: Vec<Option<usize>> = {
                    let lookup = ChannelLookup::new(arm.bones.iter().map(|b| b.name.as_str()));
                    expression.bones.keys().map(|name| lookup.find(name)).collect()
                };
                for ((name, pose), idx) in expression.bones.iter().zip(resolved) {
                    if let Some(i) = idx {
                        let b = &mut arm.bones[i];
                        [b.loc, b.rot, b.scale] = *pose;
                    } else {
                        missing.push(format!("bone: {name}"));
                    }
                }
            } else {
                for name in expression.bones.keys() {
                    missing.push(format!("bone: {name}"));
                }
            }
        }
        if !expression.shapes.is_empty() {
            let object = self.get_mut(id).unwrap();
            let resolved: Vec<Option<usize>> = {
                let lookup = ChannelLookup::new(object.shape_keys.keys.iter().map(|s| s.name.as_str()));
                expression.shapes.keys().map(|name| lookup.find(name)).collect()
            };
            for ((name, value), idx) in expression.shapes.iter().zip(resolved) {
                if let Some(i) = idx {
                    object.shape_keys.keys[i].value = *value;
                } else {
                    missing.push(format!("shape: {name}"));
                }
            }
        }
        missing
    }
}

struct ChannelLookup<'a> {
    exact: std::collections::HashMap<&'a str, usize>,
    /// `Some(idx)` = unique leaf match; `None` = ambiguous (multiple channels share leaf).
    leaf: std::collections::HashMap<String, Option<usize>>,
}

impl<'a> ChannelLookup<'a> {
    fn new(names: impl Iterator<Item = &'a str>) -> Self {
        let mut exact = std::collections::HashMap::new();
        let mut leaf: std::collections::HashMap<String, Option<usize>> = std::collections::HashMap::new();
        for (i, n) in names.enumerate() {
            exact.entry(n).or_insert(i);
            let k = leaf_key(n);
            leaf.entry(k).and_modify(|slot| *slot = None).or_insert(Some(i));
        }
        Self { exact, leaf }
    }

    fn find(&self, name: &str) -> Option<usize> {
        if let Some(&i) = self.exact.get(name) {
            return Some(i);
        }
        self.leaf.get(&leaf_key(name)).copied().flatten()
    }
}

fn leaf_key(s: &str) -> String {
    s.rsplit([':', '/', '|']).next().unwrap_or(s).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        anim::{Action, Interp, NamedAction},
        rig::{Armature, Bone},
        scene::ObjKind,
    };
    #[test]
    fn library_reload_and_name_mapping_between_models() {
        let mut scene = Scene::default();
        let arm = Armature {
            bones: vec![Bone::new("source:Jaw", Vec3::ZERO, Vec3::Z)],
            ik: vec![],
        };
        let source = scene.add(Object::new(0, "Face", ObjKind::Armature(arm)));
        scene.get_mut(source).unwrap().armature_mut().unwrap().bones[0]
            .rot
            .x = 25.;
        scene
            .get_mut(source)
            .unwrap()
            .shape_keys
            .keys
            .push(crate::rig::ShapeKey {
                name: "source:Smile".into(),
                delta: vec![],
                value: 0.7,
            });
        assert!(scene.capture_expression(source, "Smile"));
        let root =
            std::env::temp_dir().join(format!("atlas-expression-test-{}", std::process::id()));
        let dir =
            crate::projects::save_to_library(&root, "Face", scene.get(source).unwrap()).unwrap();
        let loaded = crate::projects::load_from_library(&dir).unwrap();
        let expression = &loaded.expressions[0];
        let arm = Armature {
            bones: vec![
                Bone::new("Eye", Vec3::ZERO, Vec3::Z),
                Bone::new("target:jaw", Vec3::ZERO, Vec3::Z),
            ],
            ik: vec![],
        };
        let target = scene.add(Object::new(0, "Other face", ObjKind::Armature(arm)));
        scene.get_mut(target).unwrap().shape_keys.keys = vec![
            crate::rig::ShapeKey {
                name: "Other".into(),
                delta: vec![],
                value: 0.1,
            },
            crate::rig::ShapeKey {
                name: "target:smile".into(),
                delta: vec![],
                value: 0.,
            },
        ].into();
        assert!(scene.apply_expression(target, expression).is_empty());
        assert_eq!(scene.get(target).unwrap().shape_keys.keys[1].value, 0.7);
        assert_eq!(scene.get(target).unwrap().shape_keys.keys[0].value, 0.1);
        assert_eq!(
            scene.get(target).unwrap().armature().unwrap().bones[1]
                .rot
                .x,
            25.
        );
        assert_eq!(
            scene.get(target).unwrap().armature().unwrap().bones[0]
                .rot
                .x,
            0.
        );
        let mut missing = expression.clone();
        missing.bones.insert("Unknown".into(), [Vec3::ZERO; 3]);
        assert_eq!(
            scene.apply_expression(target, &missing),
            vec!["bone: Unknown"]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn bake_imported_bone_clip_matches_frames_and_preserves_original() {
        let mut scene = Scene::default();
        let id = scene.add(Object::new(0, "Rig", ObjKind::Armature(Armature::new())));
        let mut animation = Action::default();
        for (path, end) in [("bone.0.rotation.0", 72.), ("bone.0.location.1", 2.)] {
            let curve = animation.curves.entry(path.into()).or_default();
            curve.insert(0., 0., Interp::Bezier);
            curve.insert(12., end, Interp::Bezier);
        }
        scene.actions.push(NamedAction {
            target: Some(id),
            clip: Some("Take".into()),
            name: "Take rig".into(),
            animation: animation.clone(),
            length: 12.,
            bone_names: vec!["Bone".into()],
            shape_names: vec![],
        });
        let original = serde_json::to_string(scene.get(id).unwrap()).unwrap();
        let clips = scene.actions.clone();
        let baked = scene.bake_imported_clip(id, 0).unwrap();
        let mut max_error = 0f32;
        for frame in 0..=12 {
            let mut expected = scene.get(id).unwrap().clone();
            expected.action = animation.clone();
            expected.apply_animation(frame as f32);
            let actual = scene.sample_animation(frame as f32);
            let a = expected.armature().unwrap().pose_globals();
            let b = actual
                .get(baked)
                .unwrap()
                .armature()
                .unwrap()
                .pose_globals();
            for (a, b) in a.iter().zip(&b) {
                for (a, b) in a.to_cols_array().iter().zip(b.to_cols_array()) {
                    max_error = max_error.max((a - b).abs());
                }
            }
        }
        eprintln!("imported clip bake: 13 frames, max matrix error={max_error}");
        assert!(max_error < 1e-5);
        assert_eq!(
            serde_json::to_string(scene.get(id).unwrap()).unwrap(),
            original
        );
        assert_eq!(&scene.actions[..clips.len()], clips.as_slice());
    }
}
