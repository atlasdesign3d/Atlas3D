//! PCM envelope to editable, portable mouth curves. No audio is modified.
use crate::{
    anim::{Action, Interp, NamedAction},
    audio::AudioClip,
    scene::{ObjId, Scene},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LipSettings {
    pub name: String,
    pub audio_index: usize,
    pub target: MouthTarget,
    pub attack: f32,
    pub release: f32,
    pub angle: f32,
}
impl Default for LipSettings {
    fn default() -> Self {
        Self {
            audio_index: 0,
            target: MouthTarget::Shapes(Vec::new()),
            name: "Unity voice".into(),
            attack: 0.8,
            release: 0.45,
            angle: 18.,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MouthTarget {
    Jaw(String),
    Shapes(Vec<String>),
}

/// RMS and per-channel zero crossings; exact sample boundaries avoid drift.
pub fn envelope(
    samples: &[f32],
    channels: usize,
    rate: u32,
    fps: u32,
    volume: f32,
    settings: &LipSettings,
) -> Result<Vec<(f32, f32)>, String> {
    if channels == 0
        || rate == 0
        || fps == 0
        || samples.is_empty()
        || !samples.len().is_multiple_of(channels)
        || samples.iter().any(|s| !s.is_finite())
        || !volume.is_finite()
        || !settings.attack.is_finite()
        || !settings.release.is_finite()
    {
        return Err("Invalid audio or settings".into());
    }
    let count = samples.len() / channels;
    let frames = (count as u64 * fps as u64).div_ceil(rate as u64) as usize;
    let mut levels = Vec::with_capacity(frames);
    let mut crossings = Vec::with_capacity(frames);
    for frame in 0..frames {
        let a = ((frame as u64 * rate as u64 / fps as u64) as usize * channels).min(samples.len());
        let b = (((frame + 1) as u64 * rate as u64 / fps as u64) as usize * channels)
            .min(samples.len());
        let n = (b - a).max(1) as f32;
        levels.push((samples[a..b].iter().map(|s| s * s).sum::<f32>() / n).sqrt());
        crossings.push(
            (a + channels..b)
                .filter(|&i| {
                    samples[i].is_sign_positive() != samples[i - channels].is_sign_positive()
                })
                .count() as f32
                / n,
        );
    }
    let mut sorted = levels.clone();
    sorted.sort_by(f32::total_cmp);
    let top = sorted[(frames * 95 / 100).min(frames - 1)].max(1e-4);
    let mut sorted = crossings.clone();
    sorted.sort_by(f32::total_cmp);
    let mid = sorted[frames / 2].max(1e-4);
    let mut open = 0.;
    let mut out = Vec::with_capacity(frames + 1);
    for (level, crossing) in levels
        .into_iter()
        .zip(crossings)
        .chain(std::iter::once((0., mid)))
    {
        let target = ((level / top - 0.12) / 0.88).clamp(0., 1.) * volume.clamp(0., 1.);
        let smoothing = if target > open {
            settings.attack
        } else {
            settings.release
        }
        .clamp(0., 1.);
        open += (target - open) * smoothing;
        out.push((open, ((crossing - mid) / mid).clamp(-1., 1.)));
    }
    if let Some(last) = out.last_mut() {
        last.0 = 0.;
    }
    Ok(out)
}
impl Scene {
    pub fn lipsync_copy(
        &mut self,
        id: ObjId,
        clip: &AudioClip,
        samples: &[f32],
        format: (usize, u32),
        target: MouthTarget,
        settings: &LipSettings,
    ) -> Result<ObjId, String> {
        if !settings.angle.is_finite() {
            return Err("Invalid jaw angle".into());
        }
        let (channels, rate) = format;
        let source = self.get(id).ok_or("Missing object")?;
        let paths: Vec<(String, f32)> = match target {
            MouthTarget::Jaw(name) => {
                let arm = source.armature().ok_or("Missing armature")?;
                let index = arm
                    .bones
                    .iter()
                    .position(|b| b.name == name)
                    .ok_or("Missing jaw bone")?;
                vec![(format!("bone.{index}.rotation.0"), arm.bones[index].rot.x)]
            }
            MouthTarget::Shapes(names) => {
                if names.is_empty() {
                    return Err("Missing mouth shapes".into());
                }
                names
                    .iter()
                    .map(|name| {
                        source
                            .shape_keys
                            .keys
                            .iter()
                            .position(|s| &s.name == name)
                            .map(|i| (format!("shape.{i}"), 0.))
                            .ok_or_else(|| format!("Missing mouth shape: {name}"))
                    })
                    .collect::<Result<_, _>>()?
            }
        };
        let jaw = paths[0].0.starts_with("bone.");
        let levels = envelope(samples, channels, rate, self.fps, clip.volume, settings)?;
        let mut animation = Action::default();
        for (frame, (open, bright)) in levels.iter().enumerate() {
            let mut weights = vec![*open];
            if paths.len() > 1 {
                weights[0] *= 0.75;
                weights.push(open * (-bright).max(0.));
            }
            if paths.len() > 2 {
                weights.push(open * bright.max(0.));
            }
            let total = weights.iter().sum::<f32>().max(1.);
            for (i, (path, rest)) in paths.iter().enumerate() {
                let value = if jaw {
                    rest + open * settings.angle.clamp(0., 45.)
                } else {
                    weights.get(i).copied().unwrap_or(0.) / total
                };
                animation.curves.entry(path.clone()).or_default().insert(
                    frame as f32,
                    value,
                    Interp::Linear,
                );
            }
        }
        let mut copy = source.clone();
        copy.name.push_str(" Lip sync");
        let action = NamedAction {
            target: None,
            clip: None,
            name: format!(
                "{} {} {}",
                source.name,
                settings.name,
                self.actions.len() + 1
            ),
            length: (levels.len() - 1) as f32,
            animation,
            bone_names: source
                .armature()
                .map(|a| a.bones.iter().map(|b| b.name.clone()).collect())
                .unwrap_or_default(),
            shape_names: source
                .shape_keys
                .keys
                .iter()
                .map(|s| s.name.clone())
                .collect(),
        };
        for path in action.animation.curves.keys() {
            if let Some(value) = copy.get_prop(path) {
                copy.nla_base.entry(path.clone()).or_insert(value);
            }
        }
        copy.strips.push(crate::anim::NlaStrip {
            action: action.name.clone(),
            start: clip.start as f32,
            ..Default::default()
        });
        self.actions.push(action);
        Ok(self.add(copy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        rig::{Armature, ShapeKey},
        scene::{ObjKind, Object},
    };
    #[test]
    fn synthetic_envelope_bounds_silence_and_offsets() {
        let settings = LipSettings::default();
        let samples: Vec<_> = (0..48000)
            .map(|i| {
                if i < 24000 {
                    (i as f32 * 0.1).sin() * 0.5
                } else {
                    0.
                }
            })
            .collect();
        let env = envelope(&samples, 1, 48000, 24, 1., &settings).unwrap();
        assert_eq!(env.len(), 25);
        assert!(env[8].0 > 0.9);
        assert!(env[23].0 < 0.01);
        assert!(env
            .iter()
            .all(|(w, b)| (0. ..=1.).contains(w) && (-1. ..=1.).contains(b)));
        assert!(envelope(&[], 1, 48000, 24, 1., &settings).is_err());
        assert!(envelope(&[f32::NAN], 1, 48000, 24, 1., &settings).is_err());
        assert!(envelope(&samples, 0, 48000, 24, 1., &settings).is_err());
        assert!(envelope(&[0.; 480], 1, 48000, 24, 1., &settings)
            .unwrap()
            .iter()
            .all(|e| e.0 == 0.));
        assert!(envelope(&samples, 1, 48000, 24, 0., &settings)
            .unwrap()
            .iter()
            .all(|e| e.0 == 0.));
        let mut scene = Scene::default();
        scene.objects.clear();
        scene.fps = 24;
        let mut arm = Armature::default();
        arm.add_bone(glam::Vec3::ZERO, glam::Vec3::Z, None);
        let mut object = Object::new(0, "Mouth", ObjKind::Armature(arm));
        object.shape_keys.keys.push(ShapeKey {
            name: "Open".into(),
            delta: vec![],
            value: 0.,
        });
        let id = scene.add(object);
        let clip = AudioClip::new("synthetic.wav", 10);
        let before = serde_json::to_value(scene.get(id)).unwrap();
        let jaw = scene
            .lipsync_copy(
                id,
                &clip,
                &samples,
                (1, 48000),
                MouthTarget::Jaw("Bone".into()),
                &settings,
            )
            .unwrap();
        let morph = scene
            .lipsync_copy(
                id,
                &clip,
                &samples,
                (1, 48000),
                MouthTarget::Shapes(vec!["Open".into()]),
                &settings,
            )
            .unwrap();
        assert_eq!(serde_json::to_value(scene.get(id)).unwrap(), before);
        let sample = scene.sample_animation(18.);
        assert!(
            sample
                .get(jaw)
                .unwrap()
                .get_prop("bone.0.rotation.0")
                .unwrap()
                > 15.
        );
        assert!(sample.get(morph).unwrap().get_prop("shape.0").unwrap() > 0.9);
        assert_eq!(
            scene
                .sample_animation(9.)
                .get(morph)
                .unwrap()
                .get_prop("shape.0"),
            Some(0.)
        );
        assert!(scene
            .lipsync_copy(
                id,
                &clip,
                &samples,
                (1, 48000),
                MouthTarget::Jaw("missing".into()),
                &settings
            )
            .is_err());
    }
}
