//! Auto-rig (issue #18): fit the standard humanoid skeleton to a mesh with a
//! few adjustable markers, and map the bone names of imported skeletons
//! (Mixamo, Biped, Blender/Rigify, Unity, Source…) onto the standard names.
//!
//! The standard skeleton is [`crate::quickchar::human_armature`] (T-pose,
//! facing −Y, left side at +X). Automatic weights come from
//! [`crate::rig::Skin::automatic`]; [`crate::retarget`] uses the bone map
//! built here to move animation between characters.

use crate::mesh::Mesh;
use crate::quickchar::human_armature;
use crate::rig::{Armature, Skin};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Default voxel resolution for geodesic auto-weighting (fast on both mobile & desktop).
pub const DEFAULT_GEODESIC_RESOLUTION: usize = 48;

// ---------------------------------------------------------------- markers

/// Joint markers of one character, in the mesh's local space. Everything
/// is given for the **left** side (+X); the right side mirrors across
/// `center_x`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Markers {
    pub center_x: f32,
    pub center_y: f32,
    pub floor: f32,
    pub top: f32,
    pub chin: Vec3,
    pub neck: Vec3,
    pub shoulder: Vec3,
    pub elbow: Vec3,
    pub wrist: Vec3,
    pub groin: Vec3,
    pub knee: Vec3,
    pub ankle: Vec3,
}

/// Names of the markers, in the order of [`Markers::points_mut`].
pub const MARKER_NAMES: [&str; 8] = ["Chin", "Neck", "Shoulder", "Elbow", "Wrist", "Groin", "Knee", "Ankle"];

impl Markers {
    /// Guess the markers from the bounding box of a standing character
    /// (T-pose or A-pose, feet on the floor, facing −Y).
    pub fn from_mesh(mesh: &Mesh, to_arm: Mat4) -> Option<Self> {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for p in &mesh.verts {
            let q = to_arm.transform_point3(*p);
            lo = lo.min(q);
            hi = hi.max(q);
        }
        if !(lo.is_finite() && hi.is_finite()) || hi.z - lo.z < 1e-4 {
            return None;
        }
        Some(Self::from_bounds(lo, hi))
    }

    pub fn from_bounds(lo: Vec3, hi: Vec3) -> Self {
        let h = hi.z - lo.z;
        let s = h / STD_TOP;
        let (cx, cy) = ((lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5);
        let hw = (hi.x - lo.x) * 0.5;
        // A character with arms out is about as wide as it is tall; otherwise
        // the arms hang down and the width says nothing about them.
        let sx = if hw > 0.6 * 0.91 * s && hw < 1.4 * 0.91 * s { hw / 0.91 } else { s };
        let z = |std_z: f32| lo.z + std_z * s;
        let p = |x: f32, std_z: f32| Vec3::new(cx + x, cy, z(std_z));
        Self {
            center_x: cx,
            center_y: cy,
            floor: lo.z,
            top: hi.z,
            chin: p(0.0, 1.52),
            neck: p(0.0, 1.40),
            shoulder: p(0.17 * sx, 1.38),
            elbow: p(0.45 * sx, 1.38),
            wrist: p(0.72 * sx, 1.38),
            groin: p(0.0, 0.95),
            knee: p(0.09 * s, 0.52),
            ankle: p(0.09 * s, 0.08),
        }
    }

    /// The editable points with their names (for the marker panel).
    pub fn points_mut(&mut self) -> [(&'static str, &mut Vec3); 8] {
        [
            (MARKER_NAMES[0], &mut self.chin),
            (MARKER_NAMES[1], &mut self.neck),
            (MARKER_NAMES[2], &mut self.shoulder),
            (MARKER_NAMES[3], &mut self.elbow),
            (MARKER_NAMES[4], &mut self.wrist),
            (MARKER_NAMES[5], &mut self.groin),
            (MARKER_NAMES[6], &mut self.knee),
            (MARKER_NAMES[7], &mut self.ankle),
        ]
    }

    /// Every marker position, both sides, for drawing in the viewport.
    pub fn all_points(&self) -> Vec<Vec3> {
        let mirror = |p: Vec3| Vec3::new(2.0 * self.center_x - p.x, p.y, p.z);
        let mut v = vec![self.chin, self.neck, self.groin, Vec3::new(self.center_x, self.center_y, self.top)];
        for p in [self.shoulder, self.elbow, self.wrist, self.knee, self.ankle] {
            v.push(p);
            v.push(mirror(p));
        }
        v
    }

    /// Keep the markers in a sane order so the fitted skeleton never folds
    /// over itself (heights decrease from head to foot).
    pub fn sanitize(&mut self) {
        let eps = 1e-3;
        self.top = self.top.max(self.floor + 10.0 * eps);
        self.ankle.z = self.ankle.z.max(self.floor + eps).min(self.top - 8.0 * eps);
        self.knee.z = self.knee.z.max(self.ankle.z + eps).min(self.top - 7.0 * eps);
        self.groin.z = self.groin.z.max(self.knee.z + eps).min(self.top - 6.0 * eps);
        self.neck.z = self.neck.z.max(self.groin.z + eps).min(self.top - 2.0 * eps);
        self.chin.z = self.chin.z.max(self.neck.z + eps).min(self.top - eps);
    }
}

const STD_TOP: f32 = 1.75;

// ---------------------------------------------------------------- fitting

fn piecewise(x: f32, knots: &[f32], values: &[f32]) -> f32 {
    let n = knots.len();
    let seg = (1..n - 1).find(|&i| x < knots[i]).unwrap_or(n - 1) - 1;
    let t = (x - knots[seg]) / (knots[seg + 1] - knots[seg]);
    values[seg] + (values[seg + 1] - values[seg]) * t
}

fn lerp_pts(x: f32, knots: &[f32], pts: &[Vec3]) -> Vec3 {
    let n = knots.len();
    let seg = (1..n - 1).find(|&i| x < knots[i]).unwrap_or(n - 1) - 1;
    let t = (x - knots[seg]) / (knots[seg + 1] - knots[seg]);
    pts[seg].lerp(pts[seg + 1], t)
}

/// The standard humanoid skeleton fitted to the markers. All bones keep the
/// standard names, so poses, the walk generator and retargeting work on it.
pub fn fit_human(markers: &Markers) -> Armature {
    let mut m = *markers;
    m.sanitize();
    let s = (m.top - m.floor) / STD_TOP;
    let (cx, cy) = (m.center_x, m.center_y);
    let mut arm = human_armature();

    // Left-side anchor points; the right side mirrors across the centre.
    let leg_z = [0.0, 0.08, 0.52, 0.95];
    let leg_pts = [
        Vec3::new(m.ankle.x - cx, m.ankle.y - cy, m.floor),
        Vec3::new(m.ankle.x - cx, m.ankle.y - cy, m.ankle.z),
        Vec3::new(m.knee.x - cx, m.knee.y - cy, m.knee.z),
        Vec3::new(m.knee.x - cx, m.knee.y - cy, m.groin.z),
    ];
    let arm_x = [0.03, 0.17, 0.45, 0.72, 0.91];
    let hand_dir = (m.wrist - m.elbow) / 0.27;
    let arm_pts = [
        Vec3::new(cx, m.shoulder.y, m.shoulder.z).lerp(m.shoulder, 0.03 / 0.17) - Vec3::new(cx, cy, 0.0),
        m.shoulder - Vec3::new(cx, cy, 0.0),
        m.elbow - Vec3::new(cx, cy, 0.0),
        m.wrist - Vec3::new(cx, cy, 0.0),
        m.wrist + hand_dir * 0.19 - Vec3::new(cx, cy, 0.0),
    ];
    let hand_scale = m.wrist.distance(m.elbow) / 0.27;
    let spine_z = [0.95, 1.40, 1.52, 1.75];
    let spine_v = [m.groin.z, m.neck.z, m.chin.z, m.top];

    for b in &mut arm.bones {
        let name = b.name.as_str();
        let right = name.ends_with(".R");
        let sign = if right { -1.0 } else { 1.0 };
        let is_leg = ["UpperLeg", "LowerLeg", "Foot", "Toe"].iter().any(|p| name.starts_with(p));
        let is_arm = !is_leg && (name.ends_with(".L") || right);
        let map = |p: Vec3| -> Vec3 {
            if is_leg {
                let o = lerp_pts(p.z.clamp(0.0, 0.95), &leg_z, &leg_pts);
                // Only the horizontal extent of the foot is scaled; z is the
                // fitted height above.
                Vec3::new(cx + sign * o.x, cy + o.y + p.y * s, o.z)
            } else if is_arm {
                let o = lerp_ext(p.x.abs(), &arm_x, &arm_pts);
                Vec3::new(cx + sign * o.x, cy + o.y + p.y * hand_scale, o.z + (p.z - 1.38) * hand_scale)
            } else {
                Vec3::new(cx + p.x * s, cy + p.y * s, piecewise(p.z, &spine_z, &spine_v))
            }
        };
        b.head = map(b.head);
        b.tail = map(b.tail);
    }
    arm
}

/// Like [`lerp_pts`] but extends the last segment beyond the final knot.
fn lerp_ext(x: f32, knots: &[f32], pts: &[Vec3]) -> Vec3 {
    lerp_pts(x.max(knots[0]), knots, pts)
}

/// Compute geodesic voxel auto-weights (Dionne & de Lasa, 2013) mapping `mesh` onto `arm`.
pub fn auto_weights_geodesic(
    mesh: &Mesh,
    arm: &Armature,
    mesh_to_arm: Mat4,
    resolution: usize,
) -> BTreeMap<String, Vec<f32>> {
    Skin::automatic_geodesic_weights(mesh, arm, mesh_to_arm, resolution)
}

/// Build a [`Skin`] bound via Geodesic Voxel Binding in armature space.
pub fn bind_geodesic(mesh: &Mesh, arm: &Armature, resolution: usize) -> Skin {
    Skin::automatic_geodesic(mesh, arm, resolution)
}

/// Fit the standard humanoid armature to `markers` and bind `mesh` via Geodesic Voxel Binding.
pub fn auto_rig_human(mesh: &Mesh, markers: &Markers, resolution: usize) -> (Armature, Skin) {
    let arm = fit_human(markers);
    let skin = Skin::automatic_geodesic(mesh, &arm, resolution);
    (arm, skin)
}

// ---------------------------------------------------------------- bone names

const FINGERS: [&str; 5] = ["Thumb", "Index", "Middle", "Ring", "Pinky"];

/// Name of the standard-skeleton bone that `name` stands for, if any.
/// Understands Mixamo (`mixamorig:LeftArm`), 3ds Max Biped (`Bip01 L Thigh`),
/// Blender (`UpperArm.L`, `DEF-thigh.L`), Unity humanoid (`LeftUpperLeg`),
/// Source (`ValveBiped.Bip01_L_Hand`) and similar conventions.
pub fn standard_name(name: &str) -> Option<String> {
    let mut s = name.rsplit(':').next().unwrap_or(name).to_string();
    for prefix in ["mixamorig", "valvebiped", "def-", "def_", "org-", "org_", "mch-", "bip001", "bip01", "bip"] {
        let low = s.to_lowercase();
        if low.starts_with(prefix) {
            s = s[prefix.len()..].to_string();
            // `ValveBiped.Bip01_…` has two prefixes in a row.
            let low = s.trim_start_matches(['.', '_', ' ', '-']).to_lowercase();
            if low.starts_with("bip01") || low.starts_with("bip001") {
                let skip = if low.starts_with("bip001") { 6 } else { 5 };
                s = s.trim_start_matches(['.', '_', ' ', '-'])[skip..].to_string();
            }
        }
    }
    // Side: a standalone L/R token, an L/R suffix after a lowercase letter or
    // digit (`UpperArmL`), or the words left/right.
    let mut side: Option<usize> = None;
    let mut rest = String::new();
    let tokens: Vec<&str> = s.split(['.', '_', ' ', '-']).filter(|t| !t.is_empty()).collect();
    for (i, t) in tokens.iter().enumerate() {
        let low = t.to_lowercase();
        if low == "l" || low == "left" {
            side = side.or(Some(0));
        } else if low == "r" || low == "right" {
            side = side.or(Some(1));
        } else {
            let mut t = (*t).to_string();
            let chars: Vec<char> = t.chars().collect();
            if i == tokens.len() - 1 && chars.len() > 2 {
                let last = chars[chars.len() - 1];
                let prev = chars[chars.len() - 2];
                if (last == 'L' || last == 'R') && (prev.is_ascii_lowercase() || prev.is_ascii_digit()) {
                    side = side.or(Some((last == 'R') as usize));
                    t.pop();
                }
            }
            let lt = t.to_lowercase();
            let lt = if let Some(r) = lt.strip_prefix("left") {
                side = side.or(Some(0));
                r.to_string()
            } else if let Some(r) = lt.strip_prefix("right") {
                side = side.or(Some(1));
                r.to_string()
            } else {
                lt
            };
            rest.push_str(&lt);
        }
    }
    let key = rest;
    if key.is_empty() || ["end", "nub", "tip", "top", "null", "twist", "roll", "helper"].iter().any(|w| key.contains(w)) {
        return None;
    }
    let sfx = side.map(|i| if i == 0 { "L" } else { "R" });
    let limb = |base: &str| sfx.map(|x| format!("{base}.{x}"));

    // Fingers: hand + finger name + segment number.
    for (f, fname) in FINGERS.iter().enumerate() {
        let aliases: &[&str] = match f {
            0 => &["thumb"],
            1 => &["index"],
            2 => &["middle"],
            3 => &["ring"],
            _ => &["pinky", "pinkie", "little"],
        };
        if let Some(a) = aliases.iter().find(|a| key.contains(**a)) {
            let after = &key[key.find(*a)? + a.len()..];
            let digits: String = after.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
            let seg = if !digits.is_empty() {
                digits.parse::<usize>().ok()?
            } else if after.contains("proximal") {
                1
            } else if after.contains("intermediate") {
                2
            } else if after.contains("distal") {
                3
            } else {
                1
            };
            if !(1..=3).contains(&seg) {
                return None;
            }
            return limb(&format!("{fname}{seg}"));
        }
    }
    let has = |w: &[&str]| w.iter().any(|w| key.contains(w));
    let is = |w: &[&str]| w.iter().any(|w| key == *w);
    if is(&["hips", "hip", "pelvis"]) {
        return Some("Hips".into());
    }
    if has(&["upperchest", "chest"]) || is(&["spine1", "spine2", "spine3", "spine02", "spine03", "spine01"]) {
        return Some("Chest".into());
    }
    if is(&["spine", "spine0", "spine00"]) || key.starts_with("spine") {
        return Some("Spine".into());
    }
    if key.starts_with("neck") {
        return Some("Neck".into());
    }
    if key.starts_with("head") {
        return Some("Head".into());
    }
    if has(&["shoulder", "clavicle", "collar"]) {
        return limb("Shoulder");
    }
    if has(&["forearm", "lowerarm", "lowarm", "elbow"]) {
        return limb("LowerArm");
    }
    if has(&["upperarm", "uparm"]) || key == "arm" {
        return limb("UpperArm");
    }
    if key.ends_with("hand") || key == "wrist" {
        return limb("Hand");
    }
    if has(&["upleg", "upperleg", "thigh"]) {
        return limb("UpperLeg");
    }
    if has(&["lowerleg", "lowleg", "calf", "shin"]) || key == "leg" {
        return limb("LowerLeg");
    }
    if key.ends_with("foot") || key == "ankle" {
        return limb("Foot");
    }
    if has(&["toe"]) {
        return limb("Toe");
    }
    None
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

/// For each bone of `arm`, the standard name it stands for. When several
/// bones claim one standard name (Mixamo has `Spine1` and `Spine2`), the one
/// closest to the root wins and the others are left out.
pub fn standard_names(arm: &Armature) -> Vec<Option<String>> {
    let mut out: Vec<Option<String>> = arm.bones.iter().map(|b| standard_name(&b.name)).collect();
    let depths: Vec<usize> = (0..arm.bones.len()).map(|i| depth(arm, i)).collect();
    let mut order: Vec<usize> = (0..arm.bones.len()).collect();
    order.sort_unstable_by_key(|&i| (depths[i], i));
    let mut seen = std::collections::HashSet::with_capacity(arm.bones.len());
    for i in order {
        if let Some(n) = &out[i] {
            if !seen.insert(n.clone()) {
                out[i] = None;
            }
        }
    }
    out
}

/// Pairs (source bone, target bone) that play the same role, matched through
/// the standard names, then by identical names for the rest.
pub fn map_bones(src: &Armature, dst: &Armature) -> Vec<(usize, usize)> {
    let (sn, dn) = (standard_names(src), standard_names(dst));
    let mut dn_by_name: std::collections::HashMap<&str, usize> =
        std::collections::HashMap::with_capacity(dst.bones.len());
    for (j, d) in dn.iter().enumerate() {
        if let Some(name) = d.as_deref() {
            dn_by_name.entry(name).or_insert(j);
        }
    }
    let mut dst_by_name: std::collections::HashMap<&str, usize> =
        std::collections::HashMap::with_capacity(dst.bones.len());
    for (j, b) in dst.bones.iter().enumerate() {
        dst_by_name.entry(b.name.as_str()).or_insert(j);
    }
    let mut out = Vec::with_capacity(src.bones.len().min(dst.bones.len()));
    let mut src_used = vec![false; src.bones.len()];
    let mut dst_used = vec![false; dst.bones.len()];
    for (i, n) in sn.iter().enumerate() {
        if let Some(n) = n.as_deref() {
            if let Some(&j) = dn_by_name.get(n) {
                out.push((i, j));
                src_used[i] = true;
                dst_used[j] = true;
            }
        }
    }
    for (i, b) in src.bones.iter().enumerate() {
        if src_used[i] {
            continue;
        }
        if let Some(&j) = dst_by_name.get(b.name.as_str()) {
            if !dst_used[j] {
                out.push((i, j));
                dst_used[j] = true;
            }
        }
    }
    out.sort_unstable();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_many_conventions() {
        let cases = [
            ("mixamorig:Hips", "Hips"),
            ("mixamorig:LeftUpLeg", "UpperLeg.L"),
            ("mixamorig:RightLeg", "LowerLeg.R"),
            ("mixamorig:LeftToeBase", "Toe.L"),
            ("mixamorig:LeftForeArm", "LowerArm.L"),
            ("mixamorig:RightArm", "UpperArm.R"),
            ("mixamorig:LeftHandIndex2", "Index2.L"),
            ("mixamorig:LeftHandThumb1", "Thumb1.L"),
            ("mixamorig:Spine2", "Chest"),
            ("Bip01 L Thigh", "UpperLeg.L"),
            ("Bip01 R Calf", "LowerLeg.R"),
            ("Bip01 Spine", "Spine"),
            ("ValveBiped.Bip01_L_Hand", "Hand.L"),
            ("UpperArm.L", "UpperArm.L"),
            ("DEF-thigh.R", "UpperLeg.R"),
            ("LeftUpperLeg", "UpperLeg.L"),
            ("RightShoulder", "Shoulder.R"),
            ("Neck", "Neck"),
            ("Head", "Head"),
            ("thumb_01_r", "Thumb1.R"),
            ("UpperArmL", "UpperArm.L"),
        ];
        for (src, want) in cases {
            assert_eq!(standard_name(src).as_deref(), Some(want), "{src}");
        }
        for none in ["mixamorig:HeadTop_End", "mixamorig:LeftHandIndex4", "Camera", "Root", "mixamorig:LeftToe_End"] {
            assert_eq!(standard_name(none), None, "{none}");
        }
    }

    #[test]
    fn standard_skeleton_maps_onto_itself() {
        let a = human_armature();
        for b in &a.bones {
            assert_eq!(standard_name(&b.name).as_deref(), Some(b.name.as_str()), "{}", b.name);
        }
        let pairs = map_bones(&a, &a);
        assert_eq!(pairs.len(), a.bones.len());
        assert!(pairs.iter().all(|p| p.0 == p.1));
    }

    #[test]
    fn duplicate_spine_bones_keep_the_first() {
        let mut a = Armature::new();
        let h = a.add_bone(Vec3::ZERO, Vec3::Z, None);
        a.bones[h].name = "mixamorig:Hips".into();
        let s1 = a.add_bone(Vec3::Z, Vec3::Z * 2.0, Some(h));
        a.bones[s1].name = "mixamorig:Spine1".into();
        let s2 = a.add_bone(Vec3::Z * 2.0, Vec3::Z * 3.0, Some(s1));
        a.bones[s2].name = "mixamorig:Spine2".into();
        let n = standard_names(&a);
        assert_eq!(n[s1].as_deref(), Some("Chest"));
        assert_eq!(n[s2], None);
    }

    fn bounds(a: &Armature) -> (Vec3, Vec3) {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for b in &a.bones {
            for p in [b.head, b.tail] {
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
        (lo, hi)
    }

    #[test]
    fn fitting_to_the_standard_size_changes_nothing_much() {
        let std = human_armature();
        let m = Markers::from_bounds(Vec3::new(-0.91, -0.1, 0.0), Vec3::new(0.91, 0.1, 1.75));
        let fitted = fit_human(&m);
        assert_eq!(fitted.bones.len(), std.bones.len());
        for (a, b) in fitted.bones.iter().zip(&std.bones) {
            assert!(a.head.distance(b.head) < 0.06, "{} {:?} vs {:?}", a.name, a.head, b.head);
        }
    }

    #[test]
    fn fitting_scales_and_moves_the_skeleton() {
        let m = Markers::from_bounds(Vec3::new(9.0, 4.0, 2.0), Vec3::new(13.0, 6.0, 5.5));
        let fitted = fit_human(&m);
        let (lo, hi) = bounds(&fitted);
        assert!((lo.z - 2.0).abs() < 0.05 && (hi.z - 5.5).abs() < 0.05, "{lo:?} {hi:?}");
        assert!(lo.x > 8.5 && hi.x < 13.5, "{lo:?} {hi:?}");
        // Left stays at +X of the centre, right at -X.
        let l = fitted.bones[fitted.find("Hand.L").unwrap()].head;
        let r = fitted.bones[fitted.find("Hand.R").unwrap()].head;
        assert!(l.x > 11.0 && r.x < 11.0);
        // Moving the knee marker moves the knee bone.
        let mut m2 = m;
        m2.knee.z += 0.3;
        let f2 = fit_human(&m2);
        let k = |a: &Armature| a.bones[a.find("LowerLeg.L").unwrap()].head.z;
        assert!((k(&f2) - k(&fitted) - 0.3).abs() < 1e-3);
    }

    #[test]
    fn markers_survive_nonsense() {
        let mut m = Markers::from_bounds(Vec3::ZERO, Vec3::new(1.0, 1.0, 2.0));
        m.knee.z = 99.0;
        m.ankle.z = -9.0;
        let a = fit_human(&m);
        assert!(a.bones.iter().all(|b| b.head.is_finite() && b.tail.is_finite()));
    }

    #[test]
    fn auto_rig_human_geodesic_separates_left_and_right_legs() {
        // Simple humanoid with torso + two close parallel legs separated by a narrow gap.
        let mut mesh = Mesh::default();
        let mut add_part = |mut p: Mesh, t: Mat4| {
            p.transform(t);
            mesh.append(&p);
        };
        add_part(crate::primitives::cube(0.32), Mat4::from_translation(Vec3::new(0.0, 0.0, 1.25)));
        add_part(crate::primitives::uv_sphere(8, 6, 0.12), Mat4::from_translation(Vec3::new(0.0, 0.0, 1.63)));
        // Left (+X) and Right (-X) leg cylinders centered at x = +-0.09, radius = 0.055 (gap = 0.07).
        add_part(crate::primitives::cylinder(10, 0.055, 0.90), Mat4::from_translation(Vec3::new(0.09, 0.0, 0.45)));
        add_part(crate::primitives::cylinder(10, 0.055, 0.90), Mat4::from_translation(Vec3::new(-0.09, 0.0, 0.45)));

        let markers = Markers::from_mesh(&mesh, Mat4::IDENTITY).unwrap();
        let (arm, skin) = auto_rig_human(&mesh, &markers, DEFAULT_GEODESIC_RESOLUTION);
        assert!(!arm.bones.is_empty());

        for v in 0..mesh.verts.len() {
            let sum: f32 = skin.weights.values().map(|c| c[v]).sum();
            assert!((sum - 1.0).abs() < 1e-4, "vertex {v} weight sum = {sum}");
        }

        // Left-leg vertices (+X, low Z) must be driven almost exclusively by `.L` leg bones, not `.R`.
        let mut left_leg_verts = 0;
        let mut right_leg_verts = 0;
        for (v, &p) in mesh.verts.iter().enumerate() {
            if p.z < 0.75 {
                let wl: f32 = skin
                    .weights
                    .iter()
                    .filter(|(k, _)| k.ends_with(".L"))
                    .map(|(_, c)| c[v])
                    .sum();
                let wr: f32 = skin
                    .weights
                    .iter()
                    .filter(|(k, _)| k.ends_with(".R"))
                    .map(|(_, c)| c[v])
                    .sum();
                if p.x > 0.02 {
                    assert!(wl > 0.95, "left leg vert {v} ({p:?}) bled into right leg: L={wl}, R={wr}");
                    left_leg_verts += 1;
                } else if p.x < -0.02 {
                    assert!(wr > 0.95, "right leg vert {v} ({p:?}) bled into left leg: L={wl}, R={wr}");
                    right_leg_verts += 1;
                }
            }
        }
        assert!(left_leg_verts >= 10 && right_leg_verts >= 10);
    }
}
