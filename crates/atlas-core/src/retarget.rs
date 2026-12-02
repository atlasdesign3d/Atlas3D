//! Retargeting (issue #18): play the animation of one skeleton on another.
//!
//! Bones are paired by role ([`crate::autorig::map_bones`]), so a Mixamo clip
//! drives the standard skeleton and the other way round. For every frame the
//! source pose is sampled and each bone's *world rotation change* from its
//! rest pose is transferred to the paired target bone; the hips' movement is
//! scaled by the ratio of the two hip heights, so a short character walks
//! with short steps instead of sliding. Both skeletons are expected to rest
//! in a similar pose (T or A pose, like most characters).

use crate::anim::{Action, FCurve, Interp};
use crate::autorig::{map_bones, standard_names};
use crate::rig::Armature;
use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;

pub struct Retargeted {
    pub action: Action,
    /// How many bone pairs were found.
    pub mapped: usize,
    pub frames: usize,
}

/// `bone.{i}.{location|rotation|scale}.{c}` -> (bone, property, channel).
fn parse_path(path: &str) -> Option<(usize, &str, usize)> {
    let mut it = path.strip_prefix("bone.")?.split('.');
    let b = it.next()?.parse().ok()?;
    let prop = it.next()?;
    let c: usize = it.next()?.parse().ok()?;
    (c < 3).then_some((b, prop, c))
}

/// Put the pose of `action` at `frame` on the armature.
pub fn pose_at(arm: &mut Armature, action: &Action, frame: f32) {
    for (path, curve) in &action.curves {
        let (Some((b, prop, c)), Some(v)) = (parse_path(path), curve.eval(frame)) else { continue };
        let Some(bone) = arm.bones.get_mut(b) else { continue };
        match prop {
            "location" => bone.loc[c] = v,
            "rotation" => bone.rot[c] = v,
            "scale" => bone.scale[c] = v,
            _ => {}
        }
    }
}

/// Re-index a saved action (whose bone paths follow `bone_names`) so it
/// matches the bone order of `arm`.
pub fn remap_bones(action: &Action, bone_names: &[String], arm: &Armature) -> Action {
    let mut out = Action::default();
    let by_name: HashMap<&str, usize> = arm
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.as_str(), i))
        .collect();
    for (path, curve) in &action.curves {
        let Some((b, prop, c)) = parse_path(path) else { continue };
        let Some(name) = bone_names.get(b) else { continue };
        if let Some(&i) = by_name.get(name.as_str()) {
            out.curves.insert(format!("bone.{i}.{prop}.{c}"), curve.clone());
        }
    }
    out
}

fn rot3(m: &Mat4) -> Quat {
    m.to_scale_rotation_translation().1
}

fn depth(arm: &Armature, mut i: usize) -> usize {
    let mut d = 0;
    while let Some(p) = arm.bones[i].parent {
        i = p;
        d += 1;
        if d > 256 {
            break;
        }
    }
    d
}

/// Frames to sample: the range of the keys of the bone curves.
pub fn bone_frame_range(action: &Action) -> Option<(i32, i32)> {
    let mut range: Option<(f32, f32)> = None;
    for (p, c) in &action.curves {
        if parse_path(p).is_none() {
            continue;
        }
        for k in &c.keys {
            range = Some(range.map_or((k.frame, k.frame), |(a, b)| (a.min(k.frame), b.max(k.frame))));
        }
    }
    range.map(|(a, b)| (a.floor() as i32, b.ceil() as i32))
}

/// Make a new action for `dst` that moves like `action` moves `src`.
/// Returns `None` when no bones match or the action has no bone keys.
pub fn retarget(src: &Armature, action: &Action, dst: &Armature) -> Option<Retargeted> {
    let pairs = map_bones(src, dst);
    let (start, end) = bone_frame_range(action)?;
    if pairs.is_empty() || end - start > 100_000 {
        return None;
    }
    let hips = |a: &Armature| standard_names(a).iter().position(|n| n.as_deref() == Some("Hips"));
    let (src_hips, dst_hips) = (hips(src), hips(dst));
    let height = |a: &Armature, i: usize| a.rest_global(i).w_axis.truncate().z.abs();
    let ratio = match (src_hips, dst_hips) {
        (Some(s), Some(d)) if height(src, s) > 1e-4 => height(dst, d) / height(src, s),
        _ => 1.0,
    };
    let mut src_of = vec![None; dst.bones.len()];
    for (i, j) in &pairs {
        src_of[*j] = Some(*i);
    }
    let src_rest_inv: Vec<Quat> = (0..src.bones.len()).map(|i| rot3(&src.rest_global(i)).inverse()).collect();
    let src_rest_pos: Vec<Vec3> = (0..src.bones.len()).map(|i| src.rest_global(i).w_axis.truncate()).collect();
    let dst_rest_locals: Vec<Mat4> = (0..dst.bones.len()).map(|j| dst.rest_local(j)).collect();
    let dst_rest_rots: Vec<Quat> = (0..dst.bones.len()).map(|j| rot3(&dst.rest_global(j))).collect();
    let dst_rest_pos: Vec<Vec3> = (0..dst.bones.len()).map(|j| dst.rest_global(j).w_axis.truncate()).collect();
    let depths: Vec<usize> = (0..dst.bones.len()).map(|i| depth(dst, i)).collect();
    let mut order: Vec<usize> = (0..dst.bones.len()).collect();
    order.sort_unstable_by_key(|&i| (depths[i], i));

    // Pre-parse source curves once instead of reparsing strings on every frame.
    let parsed_curves: Vec<(usize, u8, usize, &FCurve)> = action
        .curves
        .iter()
        .filter_map(|(path, curve)| {
            let (b, prop, c) = parse_path(path)?;
            if b >= src.bones.len() {
                return None;
            }
            let kind = match prop {
                "location" => 0,
                "rotation" => 1,
                "scale" => 2,
                _ => return None,
            };
            Some((b, kind, c, curve))
        })
        .collect();

    let nframes = (end - start + 1) as usize;
    // Map dst bone index -> output curve slot for O(1) curve appends without formatting per frame.
    let mut rot_slot = vec![usize::MAX; dst.bones.len()];
    let mut rot_curves: Vec<(usize, [FCurve; 3])> = Vec::with_capacity(pairs.len());
    for &j in &order {
        if src_of[j].is_some() {
            rot_slot[j] = rot_curves.len();
            rot_curves.push((j, [FCurve::default(), FCurve::default(), FCurve::default()]));
        }
    }
    let mut hips_loc_curves: Option<[FCurve; 3]> = dst_hips
        .filter(|&j| src_of[j].is_some())
        .map(|_| [FCurve::default(), FCurve::default(), FCurve::default()]);

    let mut s = src.clone();
    let mut d = dst.clone();
    for b in &mut d.bones {
        b.clear_pose();
    }
    let mut globals = vec![Mat4::IDENTITY; d.bones.len()];

    for frame in start..=end {
        let ff = frame as f32;
        for b in &mut s.bones {
            b.clear_pose();
        }
        for &(b, kind, c, curve) in &parsed_curves {
            if let Some(v) = curve.eval(ff) {
                match kind {
                    0 => s.bones[b].loc[c] = v,
                    1 => s.bones[b].rot[c] = v,
                    _ => s.bones[b].scale[c] = v,
                }
            }
        }
        let sg = s.pose_globals();
        for &j in &order {
            let gp = d.bones[j].parent.map_or(Mat4::IDENTITY, |p| globals[p]);
            let base = gp * dst_rest_locals[j];
            if let Some(i) = src_of[j] {
                let delta = rot3(&sg[i]) * src_rest_inv[i];
                let target = delta * dst_rest_rots[j];
                let q = rot3(&base).inverse() * target;
                d.bones[j].set_quat(q);
                if Some(j) == dst_hips {
                    let moved = sg[i].w_axis.truncate() - src_rest_pos[i];
                    let goal = dst_rest_pos[j] + moved * ratio;
                    d.bones[j].loc = base.inverse().transform_point3(goal);
                }
            }
            let b = &d.bones[j];
            globals[j] = base * Mat4::from_scale_rotation_translation(b.scale, b.quat(), b.loc);
            let slot = rot_slot[j];
            if slot != usize::MAX {
                let curves = &mut rot_curves[slot].1;
                for c in 0..3 {
                    curves[c].insert(ff, b.rot[c], Interp::Linear);
                }
                if Some(j) == dst_hips {
                    if let Some(loc_curves) = hips_loc_curves.as_mut() {
                        for c in 0..3 {
                            loc_curves[c].insert(ff, b.loc[c], Interp::Linear);
                        }
                    }
                }
            }
        }
    }

    let mut out = Action::default();
    for (j, curves) in rot_curves {
        for (c, curve) in curves.into_iter().enumerate() {
            out.curves.insert(format!("bone.{j}.rotation.{c}"), curve);
        }
    }
    if let (Some(j), Some(loc_curves)) = (dst_hips, hips_loc_curves) {
        for (c, curve) in loc_curves.into_iter().enumerate() {
            out.curves.insert(format!("bone.{j}.location.{c}"), curve);
        }
    }
    Some(Retargeted { action: out, mapped: pairs.len(), frames: nframes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autorig::{fit_human, Markers};
    use crate::quickchar::human_armature;
    use glam::Vec3;

    fn keyed(arm: &Armature, name: &str, frames: &[(f32, Vec3)], loc: bool) -> Action {
        let i = arm.find(name).unwrap();
        let mut a = Action::default();
        for (f, v) in frames {
            for c in 0..3 {
                let prop = if loc { "location" } else { "rotation" };
                a.curves.entry(format!("bone.{i}.{prop}.{c}")).or_default().insert(*f, v[c], Interp::Linear);
            }
        }
        a
    }

    fn mixamo_names(a: &mut Armature) {
        for (from, to) in [("UpperLeg.L", "mixamorig:LeftUpLeg"), ("UpperArm.L", "mixamorig:LeftArm"), ("LowerArm.L", "mixamorig:LeftForeArm"), ("Hips", "mixamorig:Hips")] {
            let i = a.find(from).unwrap();
            a.bones[i].name = to.into();
        }
    }

    #[test]
    fn arm_swing_transfers_to_a_bigger_character_with_other_names() {
        let src = human_armature();
        let mut dst = fit_human(&Markers::from_bounds(Vec3::new(-1.8, -0.2, 0.0), Vec3::new(1.8, 0.2, 3.5)));
        mixamo_names(&mut dst);
        let mut act = keyed(&src, "UpperArm.L", &[(0.0, Vec3::ZERO), (10.0, Vec3::new(0.0, 0.0, 50.0))], false);
        act.curves.extend(keyed(&src, "Hips", &[(0.0, Vec3::ZERO), (10.0, Vec3::new(0.0, 0.5, 0.0))], true).curves);
        let r = retarget(&src, &act, &dst).expect("bones should match");
        assert!(r.mapped >= 20, "{}", r.mapped);
        assert_eq!(r.frames, 11);

        let mut s = src.clone();
        pose_at(&mut s, &act, 10.0);
        let mut d = dst.clone();
        pose_at(&mut d, &r.action, 10.0);
        let dir = |a: &Armature, from: &str, to: &str| {
            let g = a.posed_endpoints();
            (g[a.find(to).unwrap()].0 - g[a.find(from).unwrap()].0).normalize()
        };
        let (a, b) = (dir(&s, "UpperArm.L", "LowerArm.L"), dir(&d, "mixamorig:LeftArm", "mixamorig:LeftForeArm"));
        assert!(a.distance(b) < 0.02, "{a:?} vs {b:?}");
        // The arm really moved (not the rest direction).
        assert!(a.distance(Vec3::X) > 0.5);
        // Hips travel is scaled by the height ratio (2x).
        let h = d.find("mixamorig:Hips").unwrap();
        assert!((d.bones[h].loc.y - 1.0).abs() < 0.05, "{:?}", d.bones[h].loc);
    }

    #[test]
    fn nothing_to_retarget_returns_none() {
        let a = human_armature();
        assert!(retarget(&a, &Action::default(), &a).is_none());
        let mut odd = Armature::new();
        odd.add_bone(Vec3::ZERO, Vec3::Z, None);
        let act = keyed(&a, "Hips", &[(0.0, Vec3::ZERO), (4.0, Vec3::splat(10.0))], false);
        assert!(retarget(&a, &act, &odd).is_none());
    }

    #[test]
    fn remap_follows_bone_names() {
        let a = human_armature();
        let act = keyed(&a, "Head", &[(0.0, Vec3::ZERO), (4.0, Vec3::X)], false);
        let names: Vec<String> = a.bones.iter().map(|b| b.name.clone()).collect();
        let mut shuffled = a.clone();
        shuffled.bones.reverse();
        for b in &mut shuffled.bones {
            b.parent = None;
        }
        let r = remap_bones(&act, &names, &shuffled);
        let i = shuffled.find("Head").unwrap();
        assert!(r.curves.contains_key(&format!("bone.{i}.rotation.0")));
    }
}
