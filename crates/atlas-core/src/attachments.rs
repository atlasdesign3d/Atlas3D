//! Temporal attachment events. Release events contain an explicit world pose.
use crate::{
    anim::{Action, Interp},
    scene::{ObjId, Scene},
};
use glam::Mat4;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnchorEvent {
    pub frame: f32,
    pub target: Option<ObjId>,
    #[serde(default)]
    pub bone: Option<String>,
    pub offset: Mat4,
}
impl Scene {
    /// Capture a grip/regrip or release without touching authored curves.
    pub fn anchor_event(
        &mut self,
        id: ObjId,
        target: Option<ObjId>,
        bone: Option<String>,
        frame: f32,
    ) -> Result<(), String> {
        if !frame.is_finite() || self.get(id).is_none() {
            return Err("Invalid attachment".into());
        }
        if let Some(target) = target {
            if self.get(target).is_none() || crate::constraints::would_loop(self, id, target) {
                return Err("Attachment cycle or missing target".into());
            }
        }
        let sampled = self.sample_animation(frame);
        let world = sampled.world_matrix(id);
        let mut anchor = target
            .map(|t| sampled.world_matrix(t))
            .unwrap_or(Mat4::IDENTITY);
        if let Some(name) = &bone {
            let arm = target
                .and_then(|t| sampled.get(t))
                .and_then(|o| o.armature())
                .ok_or("Missing armature")?;
            let index = arm
                .bones
                .iter()
                .position(|b| &b.name == name)
                .ok_or("Missing bone")?;
            anchor *= arm.solved_globals()[index];
        }
        if anchor.determinant().abs() < 1e-8 {
            return Err("Singular attachment target".into());
        }
        let events = &mut self.get_mut(id).unwrap().attachments;
        events.retain(|e| e.frame != frame);
        events.push(AnchorEvent {
            frame,
            target,
            bone,
            offset: anchor.inverse() * world,
        });
        events.sort_by(|a, b| a.frame.total_cmp(&b.frame));
        Ok(())
    }

    pub fn bake_attachments(&mut self, id: ObjId) -> Option<ObjId> {
        let mut copy = self.get(id)?.clone();
        copy.name.push_str(" Attachments baked");
        copy.action = Action::default();
        copy.parent = None;
        copy.attachments.clear();
        copy.strips.clear();
        copy.nla_base.clear();
        copy.constraints.clear();
        copy.constraint_state = Default::default();
        copy.drivers.clear();
        copy.follow = None;
        copy.look_at = None;
        copy.shake = Default::default();
        for frame in self.frame_start..=self.frame_end {
            let sampled = self.sample_animation(frame as f32);
            copy.set_local_matrix(sampled.world_matrix(id));
            let source = sampled.get(id)?;
            let mut paths: Vec<String> = source.action.curves.keys().cloned().collect();
            for strip in &source.strips {
                if let Some(action) = self.actions.iter().find(|a| a.name == strip.action) {
                    paths.extend(
                        action
                            .animation
                            .curves
                            .keys()
                            .filter_map(|path| source.nla_path(action, path)),
                    );
                }
            }
            for path in paths {
                if !path.starts_with("location.")
                    && !path.starts_with("rotation.")
                    && !path.starts_with("scale.")
                {
                    if let Some(value) = source.get_prop(&path) {
                        copy.action.curves.entry(path).or_default().insert(
                            frame as f32,
                            value,
                            Interp::Linear,
                        );
                    }
                }
            }
            for property in ["location", "rotation", "scale"] {
                for axis in 0..3 {
                    let path = format!("{property}.{axis}");
                    let value = copy.get_prop(&path)?;
                    copy.action.curves.entry(path).or_default().insert(
                        frame as f32,
                        value,
                        Interp::Linear,
                    );
                }
            }
        }
        Some(self.add(copy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        rig::Armature,
        scene::{ObjKind, Object},
    };
    use glam::Vec3;
    fn fixture() -> (Scene, ObjId, ObjId) {
        let mut scene = Scene::default();
        scene.objects.clear();
        scene.frame_end = 20;
        let mut arm = Armature::default();
        arm.add_bone(Vec3::ZERO, Vec3::Z, None);
        let mut hand = Object::new(0, "Hand", ObjKind::Armature(arm));
        hand.action
            .curves
            .entry("location.0".into())
            .or_default()
            .insert(1., 0., Interp::Linear);
        hand.action
            .curves
            .get_mut("location.0")
            .unwrap()
            .insert(20., 19., Interp::Linear);
        let target = scene.add(hand);
        let mut prop = Object::new(0, "Prop", ObjKind::Empty);
        prop.location.y = 2.;
        let id = scene.add(prop);
        (scene, id, target)
    }
    #[test]
    fn grab_release_regrip_random_seek_and_copy() {
        for bone in [None, Some("Bone".to_owned())] {
            let (mut scene, id, target) = fixture();
            scene
                .anchor_event(id, Some(target), bone.clone(), 1.)
                .unwrap();
            scene.anchor_event(id, None, None, 8.).unwrap();
            let released = scene.sample_animation(8.).world_matrix(id);
            scene.anchor_event(id, Some(target), bone, 13.).unwrap();
            let original = serde_json::to_value(&scene).unwrap();
            for f in [18., 2., 12., 8., 20., 1., 9., 18.] {
                let result = scene.sample_animation(f).world_matrix(id);
                if (8. ..13.).contains(&f) {
                    assert!(result.abs_diff_eq(released, 1e-5));
                }
                assert!(result.is_finite());
            }
            assert_eq!(serde_json::to_value(&scene).unwrap(), original);
            let source = serde_json::to_value(scene.get(id).unwrap()).unwrap();
            let baked = scene.bake_attachments(id).unwrap();
            for f in 1..=20 {
                let sample = scene.sample_animation(f as f32);
                assert!(sample
                    .world_matrix(id)
                    .abs_diff_eq(sample.world_matrix(baked), 1e-4));
            }
            assert_eq!(
                serde_json::to_value(scene.get(id).unwrap()).unwrap(),
                source
            );
            let back: Scene =
                serde_json::from_value(serde_json::to_value(&scene).unwrap()).unwrap();
            assert_eq!(back, scene);
        }
    }
    #[test]
    fn cycles_offsets_and_hierarchy() {
        let (mut scene, id, target) = fixture();
        scene.get_mut(target).unwrap().parent = Some(id);
        assert!(scene.anchor_event(id, Some(target), None, 1.).is_err());
        scene.get_mut(target).unwrap().parent = None;
        scene.anchor_event(id, Some(target), None, 1.).unwrap();
        assert!(scene.anchor_event(target, Some(id), None, 1.).is_err());
        assert!(!scene.set_parent(target, Some(id)));
        let mut constrained = scene.clone();
        constrained.get_mut(target).unwrap().constraints.push(crate::constraints::Constraint {
            kind: crate::constraints::ConstraintKind::CopyLocation { target: Some(id), axes:[true;3] }, enabled:true, influence:1.,
        });
        assert!(constrained.anchor_event(id,Some(target),None,2.).is_err());
        scene.get_mut(id).unwrap().attachments[0].offset = Mat4::from_translation(Vec3::Y * 3.);
        assert!(
            (scene
                .sample_animation(5.)
                .world_matrix(id)
                .transform_point3(Vec3::ZERO)
                - Vec3::new(4., 3., 0.))
            .length()
                < 1e-5
        );
    }
}
