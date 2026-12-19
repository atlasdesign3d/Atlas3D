//! One-tap animation controls for any skeleton (imported or built here):
//! finds the legs, arms, hips, spine, neck, head and tail from the bone
//! names (Mixamo, Unreal, Blender, Maya, game rigs…) or, failing that, from
//! the shape of the skeleton, then adds leg/arm IK with knee/elbow poles and
//! gives the main bones control shapes coloured by side.

use crate::rig::{Armature, BoneShape, IkChain};
use glam::Vec3;

pub const LEFT: [f32; 3] = [0.3, 0.55, 1.0];
pub const RIGHT: [f32; 3] = [1.0, 0.35, 0.35];
pub const CENTER: [f32; 3] = [1.0, 0.75, 0.2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Center,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Root,
    Hips,
    Spine,
    Neck,
    Head,
    Tail,
    /// Foot, ankle, paw or hoof: the end of a leg.
    Foot,
    /// Hand or wrist: the end of an arm.
    Hand,
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub legs: usize,
    pub arms: usize,
    pub shaped: usize,
    /// Limbs found from the skeleton's shape because the names said nothing.
    pub guessed: bool,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self.legs + self.arms + self.shaped == 0
    }
}

/// Lower-case words of a bone name: namespaces dropped, camelCase and
/// separators split ("mixamorig:LeftUpLeg" → ["left", "up", "leg"]).
pub fn words(name: &str) -> Vec<String> {
    let name = name.rsplit([':', '|']).next().unwrap_or(name);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for ch in name.chars() {
        if !ch.is_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        let upper = ch.is_uppercase();
        let digit = ch.is_ascii_digit();
        if (upper && prev_lower) || (digit && !cur.is_empty() && !cur.ends_with(|c: char| c.is_ascii_digit())) {
            out.push(std::mem::take(&mut cur));
        }
        cur.extend(ch.to_lowercase());
        prev_lower = ch.is_lowercase();
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Side from the name ("Hand.L", "l_hand", "LeftArm", "Bip01 R Foot").
pub fn side_of(name: &str) -> Side {
    let w = words(name);
    let has = |s: &[&str]| w.iter().any(|x| s.contains(&x.as_str()));
    if has(&["l", "left", "lft", "izq", "izquierda"]) {
        return Side::Left;
    }
    if has(&["r", "right", "rgt", "der", "derecha"]) {
        return Side::Right;
    }
    // "lefthand", "handleft" glued together.
    let flat: String = w.concat();
    if flat.starts_with("left") || flat.ends_with("left") {
        return Side::Left;
    }
    if flat.starts_with("right") || flat.ends_with("right") {
        return Side::Right;
    }
    Side::Center
}

pub fn role_of(name: &str) -> Role {
    let w = words(name);
    let flat: String = w.concat();
    let has = |s: &[&str]| w.iter().any(|x| s.contains(&x.as_str()));
    let contains = |s: &[&str]| s.iter().any(|k| flat.contains(k));
    // Helper and twist bones are not controls.
    if has(&["twist", "roll", "aux", "helper", "nub", "end", "ik", "pole", "target", "ctrl", "ctl"]) && !(has(&["aux"]) && contains(&["neck"])) {
        return Role::Other;
    }
    if contains(&["toe", "finger", "thumb", "index", "middle", "ring", "pinky", "eye", "jaw", "brow", "lip", "tongue", "teeth", "ear", "hair", "cheek"]) {
        return Role::Other;
    }
    if contains(&["foot", "ankle", "paw", "hoof", "heel"]) || has(&["pie", "tobillo"]) {
        return Role::Foot;
    }
    if contains(&["hand", "wrist", "palm"]) || has(&["mano", "muneca"]) {
        return Role::Hand;
    }
    if contains(&["tail", "cola"]) {
        return Role::Tail;
    }
    if contains(&["head", "skull"]) || has(&["cabeza"]) {
        return Role::Head;
    }
    if contains(&["neck", "cuello"]) {
        return Role::Neck;
    }
    if contains(&["hip", "pelvis", "cog"]) || has(&["cadera"]) {
        return Role::Hips;
    }
    if contains(&["spine", "chest", "torso", "back", "abdomen", "belly"]) || has(&["columna", "pecho"]) {
        // "BackLeg" is a leg, not the back.
        if contains(&["leg", "arm"]) {
            return Role::Other;
        }
        return Role::Spine;
    }
    if has(&["root"]) || flat == "armature" || flat == "master" {
        return Role::Root;
    }
    Role::Other
}

fn color(side: Side) -> [f32; 3] {
    match side {
        Side::Left => LEFT,
        Side::Right => RIGHT,
        Side::Center => CENTER,
    }
}

/// Number of bones from `i` up to the root (0 for a root bone).
fn depth(a: &Armature, mut i: usize) -> usize {
    let mut d = 0;
    while let Some(p) = a.bones[i].parent {
        d += 1;
        i = p;
        if d > a.bones.len() {
            break;
        }
    }
    d
}

/// The two bones above a limb end, when it has them: (upper, lower).
fn limb(a: &Armature, end: usize) -> Option<(usize, usize)> {
    let lower = a.bones[end].parent?;
    let upper = a.bones[lower].parent?;
    // A real limb has length: skip zero-length helper chains.
    let len = |i: usize| a.bones[i].head.distance(a.bones[i].tail);
    (len(lower) > 1e-5 && len(upper) > 1e-5).then_some((upper, lower))
}

/// Adds IK and control shapes. Bones that already have a shape and limbs
/// that already have IK are left alone, so it can be run again safely.
pub fn add_controls(a: &mut Armature) -> Report {
    let n = a.bones.len();
    let mut report = Report::default();
    if n == 0 {
        return report;
    }
    let roles: Vec<Role> = a.bones.iter().map(|b| role_of(&b.name)).collect();
    let lo = a.bones.iter().fold(f32::MAX, |m, b| m.min(b.head.z).min(b.tail.z));
    let hi = a.bones.iter().fold(f32::MIN, |m, b| m.max(b.head.z).max(b.tail.z));
    let height = (hi - lo).max(1e-4);
    let cx = a.bones.iter().map(|b| b.head.x).sum::<f32>() / n as f32;
    let side_at = |i: usize, a: &Armature| match side_of(&a.bones[i].name) {
        Side::Center => {
            let x = a.bones[i].head.x - cx;
            if x > height * 0.03 {
                Side::Left
            } else if x < -height * 0.03 {
                Side::Right
            } else {
                Side::Center
            }
        }
        s => s,
    };

    // Limb ends: the top-most foot/hand bone of each chain.
    let mut ends: Vec<(usize, Role)> = Vec::new();
    for i in 0..n {
        let r = roles[i];
        if !matches!(r, Role::Foot | Role::Hand) {
            continue;
        }
        let mut p = a.bones[i].parent;
        let mut covered = false;
        while let Some(q) = p {
            if roles[q] == r {
                covered = true;
                break;
            }
            p = a.bones[q].parent;
        }
        if !covered {
            ends.push((i, r));
        }
    }
    // No names to go by: unbranched chains reaching the ground are legs,
    // those reaching far to the side are arms.
    if ends.is_empty() {
        report.guessed = true;
        let kids: Vec<usize> = (0..n).map(|i| a.bones.iter().filter(|b| b.parent == Some(i)).count()).collect();
        for leaf in (0..n).filter(|&i| kids[i] == 0) {
            // Walk up while the chain does not branch.
            let mut chain = vec![leaf];
            let mut cur = leaf;
            while let Some(p) = a.bones[cur].parent {
                if kids[p] != 1 {
                    break;
                }
                chain.push(p);
                cur = p;
            }
            if chain.len() < 3 {
                continue;
            }
            let b = &a.bones[leaf];
            let low = b.head.z.min(b.tail.z) - lo < height * 0.2;
            let wide = (b.head.x - cx).abs() > height * 0.25;
            // The end is the bone above a short toe-like leaf.
            let end = if low && b.head.distance(b.tail) < height * 0.06 && chain.len() >= 4 { chain[1] } else { leaf };
            if low {
                ends.push((end, Role::Foot));
            } else if wide {
                ends.push((end, Role::Hand));
            }
        }
    }

    for (end, role) in ends {
        let Some((upper, lower)) = limb(a, end) else { continue };
        if a.ik.iter().any(|c| c.tip == lower) {
            continue;
        }
        let hip = a.bones[upper].head;
        let knee = a.bones[lower].head;
        let ankle = a.bones[lower].tail;
        // The pole sits out from the joint, in the direction it bends.
        let line = ankle - hip;
        let t = if line.length_squared() > 1e-10 { ((knee - hip).dot(line) / line.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
        let mut bend = knee - (hip + line * t);
        if bend.length() < line.length() * 0.02 {
            // Straight limb: knees forward (−Y), elbows back (+Y).
            bend = if role == Role::Foot { Vec3::NEG_Y } else { Vec3::Y };
        }
        let pole = knee + bend.normalize() * line.length().max(1e-3) * 0.6;
        a.ik.push(IkChain { tip: lower, target: ankle, chain_len: 2, pole_target: Some(pole), ..Default::default() });
        if role == Role::Foot {
            report.legs += 1;
        } else {
            report.arms += 1;
        }
        let side = side_at(end, a);
        let b = &mut a.bones[end];
        if b.shape == BoneShape::Stick {
            b.shape = BoneShape::Box;
            b.shape_size = 1.1;
            b.shape_color = Some(color(side));
            report.shaped += 1;
        }
    }

    // Body controls: the top-most bone of each role along the centre.
    let mut done_hips = false;
    let mut done_head = false;
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| depth(a, i));
    for i in order {
        if a.bones[i].shape != BoneShape::Stick {
            continue;
        }
        let side = side_at(i, a);
        let len = a.bones[i].head.distance(a.bones[i].tail).max(1e-4);
        // Shape size is relative to the bone length: aim at a set fraction
        // of the body height so long and short bones get similar rings.
        let ring = |frac: f32| (height * frac / len).clamp(0.3, 8.0);
        let (shape, size) = match roles[i] {
            Role::Root if a.bones[i].parent.is_none() => (BoneShape::Arrows, ring(0.35)),
            Role::Hips if !done_hips => {
                done_hips = true;
                (BoneShape::Circle, ring(0.4))
            }
            Role::Spine => (BoneShape::Circle, ring(0.3)),
            Role::Neck => (BoneShape::Circle, ring(0.16)),
            Role::Head if !done_head => {
                done_head = true;
                (BoneShape::Sphere, ring(0.12))
            }
            Role::Tail => (BoneShape::Circle, ring(0.1)),
            _ => continue,
        };
        let b = &mut a.bones[i];
        b.shape = shape;
        b.shape_size = size;
        b.shape_color = Some(color(if matches!(roles[i], Role::Tail) { Side::Center } else { side }));
        report.shaped += 1;
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::Bone;

    fn bone(a: &mut Armature, name: &str, parent: Option<usize>, h: Vec3, t: Vec3) -> usize {
        let mut b = Bone::new(name, h, t);
        b.parent = parent;
        a.bones.push(b);
        a.bones.len() - 1
    }

    /// A Mixamo-style person standing at the origin, facing −Y.
    fn person(prefix: &str) -> Armature {
        let mut a = Armature { bones: Vec::new(), ik: Vec::new() };
        let v = Vec3::new;
        let hips = bone(&mut a, &format!("{prefix}Hips"), None, v(0.0, 0.0, 1.0), v(0.0, 0.0, 1.1));
        let sp = bone(&mut a, &format!("{prefix}Spine"), Some(hips), v(0.0, 0.0, 1.1), v(0.0, 0.0, 1.4));
        let neck = bone(&mut a, &format!("{prefix}Neck"), Some(sp), v(0.0, 0.0, 1.5), v(0.0, 0.0, 1.6));
        bone(&mut a, &format!("{prefix}Head"), Some(neck), v(0.0, 0.0, 1.6), v(0.0, 0.0, 1.8));
        for (s, x) in [("Left", 1.0f32), ("Right", -1.0)] {
            let up = bone(&mut a, &format!("{prefix}{s}UpLeg"), Some(hips), v(0.1 * x, 0.0, 1.0), v(0.1 * x, -0.02, 0.55));
            let lo = bone(&mut a, &format!("{prefix}{s}Leg"), Some(up), v(0.1 * x, -0.02, 0.55), v(0.1 * x, 0.0, 0.1));
            let f = bone(&mut a, &format!("{prefix}{s}Foot"), Some(lo), v(0.1 * x, 0.0, 0.1), v(0.1 * x, -0.12, 0.02));
            bone(&mut a, &format!("{prefix}{s}ToeBase"), Some(f), v(0.1 * x, -0.12, 0.02), v(0.1 * x, -0.2, 0.02));
            let arm = bone(&mut a, &format!("{prefix}{s}Arm"), Some(sp), v(0.2 * x, 0.0, 1.4), v(0.45 * x, 0.0, 1.4));
            let fore = bone(&mut a, &format!("{prefix}{s}ForeArm"), Some(arm), v(0.45 * x, 0.0, 1.4), v(0.7 * x, 0.0, 1.4));
            let hand = bone(&mut a, &format!("{prefix}{s}Hand"), Some(fore), v(0.7 * x, 0.0, 1.4), v(0.8 * x, 0.0, 1.4));
            bone(&mut a, &format!("{prefix}{s}HandIndex1"), Some(hand), v(0.8 * x, 0.0, 1.4), v(0.85 * x, 0.0, 1.4));
        }
        a
    }

    #[test]
    fn names_are_split_into_words() {
        assert_eq!(words("mixamorig:LeftUpLeg"), ["left", "up", "leg"]);
        assert_eq!(words("Lizzie_rig:r_BackLeg_Ankle"), ["r", "back", "leg", "ankle"]);
        assert_eq!(words("Spine01"), ["spine", "01"]);
        assert_eq!(side_of("hand.L"), Side::Left);
        assert_eq!(side_of("Bip01 R Foot"), Side::Right);
        assert_eq!(side_of("Lizzie_rig:l_FronLeg_Ball"), Side::Left);
        assert_eq!(side_of("Spine"), Side::Center);
        assert_eq!(side_of("Head"), Side::Center);
    }

    #[test]
    fn roles_from_common_rig_names() {
        assert_eq!(role_of("mixamorig:LeftFoot"), Role::Foot);
        assert_eq!(role_of("Lizzie_rig:r_BackLeg_Ankle"), Role::Foot);
        assert_eq!(role_of("hand_r"), Role::Hand);
        assert_eq!(role_of("Lizzie_rig:r_BackLeg_Knee"), Role::Other, "back leg is not the back");
        assert_eq!(role_of("Lizzie_rig:Neck_AuxSHJnt"), Role::Neck);
        assert_eq!(role_of("upperarm_twist_01_l"), Role::Other);
        assert_eq!(role_of("LeftHandIndex1"), Role::Other);
        assert_eq!(role_of("pelvis"), Role::Hips);
        assert_eq!(role_of("Tail_03"), Role::Tail);
    }

    #[test]
    fn a_mixamo_person_gets_legs_arms_and_body_controls() {
        let mut a = person("mixamorig:");
        let r = add_controls(&mut a);
        assert_eq!((r.legs, r.arms), (2, 2));
        assert!(!r.guessed);
        assert_eq!(a.ik.len(), 4);
        let by = |n: &str| a.bones.iter().position(|b| b.name == format!("mixamorig:{n}")).unwrap();
        // Leg IK: the shin is the tip, the target sits at the ankle.
        let leg = a.ik.iter().find(|c| c.tip == by("LeftLeg")).expect("left leg IK");
        assert!(leg.target.distance(Vec3::new(0.1, 0.0, 0.1)) < 1e-5);
        assert!(leg.pole_target.unwrap().y < -0.1, "knee pole in front");
        let arm = a.ik.iter().find(|c| c.tip == by("RightForeArm")).expect("right arm IK");
        assert!(arm.pole_target.unwrap().y > 0.1, "elbow pole behind");
        // Shapes and side colours.
        assert_eq!(a.bones[by("LeftFoot")].shape, BoneShape::Box);
        assert_eq!(a.bones[by("LeftFoot")].shape_color, Some(LEFT));
        assert_eq!(a.bones[by("RightHand")].shape_color, Some(RIGHT));
        assert_eq!(a.bones[by("Hips")].shape, BoneShape::Circle);
        assert_eq!(a.bones[by("Head")].shape, BoneShape::Sphere);
        assert_eq!(a.bones[by("LeftToeBase")].shape, BoneShape::Stick);
        // The rest pose does not move.
        let before = person("mixamorig:").solved_endpoints();
        for (p, q) in before.iter().zip(a.solved_endpoints()) {
            assert!(p.1.distance(q.1) < 1e-3, "pose moved: {p:?} vs {q:?}");
        }
    }

    #[test]
    fn running_it_twice_adds_nothing_new() {
        let mut a = person("");
        add_controls(&mut a);
        let again = add_controls(&mut a);
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(a.ik.len(), 4);
    }

    #[test]
    fn a_skeleton_without_useful_names_is_read_from_its_shape() {
        let mut a = person("");
        for (i, b) in a.bones.iter_mut().enumerate() {
            b.name = format!("Joint{i}");
        }
        let r = add_controls(&mut a);
        assert!(r.guessed);
        assert_eq!(r.legs, 2, "{r:?}");
        assert_eq!(r.arms, 2, "{r:?}");
    }

    #[test]
    fn the_quadruped_names_find_four_legs() {
        let mut a = crate::quickchar::quadruped_armature(crate::quickchar::QUADRUPED_SIZE);
        a.ik.clear();
        for b in &mut a.bones {
            b.shape = BoneShape::Stick;
            b.shape_color = None;
        }
        let r = add_controls(&mut a);
        assert_eq!(r.legs, 4, "{r:?}");
    }
}
