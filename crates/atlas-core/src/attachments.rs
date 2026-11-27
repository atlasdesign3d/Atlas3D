//! Temporal attachment events. Release events contain an explicit world pose.
use crate::{anim::{Action, Interp}, scene::{ObjId, Scene}};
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
    pub fn anchor_event(&mut self, id: ObjId, target: Option<ObjId>, bone: Option<String>, frame: f32) -> Result<(), String> {
        if !frame.is_finite() || self.get(id).is_none() { return Err("Invalid attachment".into()); }
        if let Some(target) = target {
            if self.get(target).is_none() || crate::constraints::would_loop(self, id, target) { return Err("Attachment cycle or missing target".into()); }
        }
        let sampled = self.sample_animation(frame);
        let world = sampled.world_matrix(id);
        let mut anchor = target.map(|t| sampled.world_matrix(t)).unwrap_or(Mat4::IDENTITY);
        if let Some(name) = &bone {
            let arm = target.and_then(|t| sampled.get(t)).and_then(|o| o.armature()).ok_or("Missing armature")?;
            let index = arm.bones.iter().position(|b| &b.name == name).ok_or("Missing bone")?;
            anchor *= arm.solved_globals()[index];
        }
        if anchor.determinant().abs() < 1e-8 { return Err("Singular attachment target".into()); }
        let events = &mut self.get_mut(id).unwrap().attachments;
        events.retain(|e| e.frame != frame);
        events.push(AnchorEvent { frame, target, bone, offset: anchor.inverse() * world });
        events.sort_by(|a,b| a.frame.total_cmp(&b.frame));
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
        copy.follow = None;
        copy.look_at = None;
        copy.shake = Default::default();
        for frame in self.frame_start..=self.frame_end {
            let sampled = self.sample_animation(frame as f32);
            copy.set_local_matrix(sampled.world_matrix(id));
            for property in ["location", "rotation", "scale"] {
                for axis in 0..3 {
                    let path = format!("{property}.{axis}");
                    let value = copy.get_prop(&path)?;
                    copy.action.curves.entry(path).or_default().insert(frame as f32, value, Interp::Linear);
                }
            }
        }
        Some(self.add(copy))
    }
}
