//! Minecraft models: Blockbench `.bbmodel` projects (textures embedded)
//! and Bedrock `.geo.json` geometry (with its PNG alongside).
//!
//! Cubes and mesh elements become one object per group (bone), placed with
//! the group's world transform; 16 units = 1 metre. UVs and textures are
//! parsed but the scene has no UV/texture channel yet (see issue #3).

use super::{y_to_z_matrix, Imported};
use crate::mesh::Mesh;
use glam::{Mat4, Vec3};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

const U: f32 = 1.0 / 16.0;
const MAX_GROUPS: usize = 100_000;
const MAX_ELEMENTS: usize = 1_000_000;
const MAX_CORNERS: usize = 24_000_000;

/// Parsed texture. Kept so issue #3 (UVs/textures) can use it.
#[allow(dead_code)] // TODO(#3): wire textures into Material.
struct Texture {
    data: Option<Vec<u8>>,
    uv_size: [f64; 2],
}

struct Group {
    name: String,
    origin: [f32; 3],
    rotation: [f32; 3], // degrees, Blockbench ZYX order
    parent: Option<usize>,
    world: Mat4, // Y-up metres
}

struct Face {
    dir: String,
    uv: Option<[f64; 4]>, // pixels: u1 v1 u2 v2
    texture: i64,
    rot: i64,
}

struct Element {
    from: [f64; 3],
    to: [f64; 3],
    origin: [f64; 3],
    rotation: [f64; 3],
    inflate: f64,
    faces: Vec<Face>,
    group: usize,
    // Mesh elements.
    verts: Option<HashMap<String, [f64; 3]>>,
    mfaces: Vec<MeshFace>,
}

struct MeshFace {
    ids: Vec<String>,
    uv: HashMap<String, [f64; 2]>,
    texture: i64,
}

/// One face in world space (Y-up metres), ready for any group.
struct Poly {
    corners: Vec<Vec3>,
    normal: Vec3,
    #[allow(dead_code)] // TODO(#3): per-corner UVs, parsed and normalized.
    uv: Vec<[f32; 2]>,
}

// ---------------------------------------------------------------- JSON helpers

fn num(v: Option<&Value>, d: f64) -> f64 {
    v.and_then(|v| v.as_f64()).unwrap_or(d)
}

fn vec3(v: Option<&Value>) -> [f64; 3] {
    let mut r = [0.0; 3];
    if let Some(a) = v.and_then(|v| v.as_array()) {
        for (i, x) in r.iter_mut().enumerate() {
            *x = num(a.get(i), 0.0);
        }
    }
    r
}

fn vec4(v: Option<&Value>) -> Option<[f64; 4]> {
    let a = v.and_then(|v| v.as_array())?;
    if a.len() < 4 {
        return None;
    }
    Some([num(a.first(), 0.0), num(a.get(1), 0.0), num(a.get(2), 0.0), num(a.get(3), 0.0)])
}

fn str_of<'a>(d: &'a serde_json::Map<String, Value>, k: &str) -> &'a str {
    d.get(k).and_then(|v| v.as_str()).unwrap_or("")
}

// ---------------------------------------------------------------- entry point

pub fn read(bytes: &[u8], dir: Option<&Path>, name: &str) -> Result<Vec<Imported>, String> {
    let root: Value = serde_json::from_slice(bytes).map_err(|_| "not a Blockbench / Minecraft model".to_string())?;
    let root = root.as_object().ok_or_else(|| "not a Blockbench / Minecraft model".to_string())?;
    let mut groups: Vec<Group> = Vec::new();
    let mut elements: Vec<Element> = Vec::new();
    let mut textures: Vec<Texture> = Vec::new();
    let mut uv_size = [16.0, 16.0];
    if root.contains_key("elements") {
        read_bbmodel(root, &mut groups, &mut elements, &mut textures, &mut uv_size)?;
    } else {
        read_bedrock(root, dir, name, &mut groups, &mut elements, &mut textures, &mut uv_size)?;
    }
    if elements.is_empty() {
        return Err("the Minecraft model has no cubes".into());
    }
    build(name, &mut groups, &elements, &textures, uv_size)
}

// ---------------------------------------------------------------- Blockbench project

fn read_bbmodel(
    root: &serde_json::Map<String, Value>,
    groups: &mut Vec<Group>,
    elements: &mut Vec<Element>,
    textures: &mut Vec<Texture>,
    uv_size: &mut [f64; 2],
) -> Result<(), String> {
    if let Some(r) = root.get("resolution").and_then(|v| v.as_object()) {
        uv_size[0] = num(r.get("width"), 16.0);
        uv_size[1] = num(r.get("height"), 16.0);
    }
    let mut by_uuid: HashMap<String, usize> = HashMap::new();
    let list = root.get("elements").and_then(|v| v.as_array()).map(Vec::as_slice).unwrap_or(&[]);
    for e0 in list {
        let Some(e) = e0.as_object() else { continue };
        if e.get("visibility").and_then(|v| v.as_bool()) == Some(false) {
            continue;
        }
        let kind = str_of(e, "type");
        let mut el = Element {
            from: [0.0; 3],
            to: [0.0; 3],
            origin: vec3(e.get("origin")),
            rotation: vec3(e.get("rotation")),
            inflate: 0.0,
            faces: Vec::new(),
            group: usize::MAX,
            verts: None,
            mfaces: Vec::new(),
        };
        if kind == "mesh" {
            let mut verts = HashMap::new();
            if let Some(vs) = e.get("vertices").and_then(|v| v.as_object()) {
                for (k, v) in vs {
                    verts.insert(k.clone(), vec3(Some(v)));
                }
            }
            el.verts = Some(verts);
            if let Some(fs) = e.get("faces").and_then(|v| v.as_object()) {
                for fkv in fs.values() {
                    let Some(f) = fkv.as_object() else { continue };
                    let mut ids = Vec::new();
                    if let Some(vs) = f.get("vertices").and_then(|v| v.as_array()) {
                        for v in vs {
                            ids.push(v.as_str().unwrap_or("").to_string());
                        }
                    }
                    let mut uv = HashMap::new();
                    if let Some(us) = f.get("uv").and_then(|v| v.as_object()) {
                        for (k, v) in us {
                            if let Some(l) = v.as_array() {
                                if l.len() >= 2 {
                                    uv.insert(k.clone(), [num(l.first(), 0.0), num(l.get(1), 0.0)]);
                                }
                            }
                        }
                    }
                    let tex = f.get("texture").and_then(|v| v.as_i64()).unwrap_or(-1);
                    el.mfaces.push(MeshFace { ids, uv, texture: tex });
                }
            }
        } else if kind.is_empty() || kind == "cube" {
            el.from = vec3(e.get("from"));
            el.to = vec3(e.get("to"));
            el.inflate = num(e.get("inflate"), 0.0);
            let box_uv = e.get("box_uv").and_then(|v| v.as_bool()) == Some(true);
            if let Some(fs) = e.get("faces").and_then(|v| v.as_object()) {
                for (dir, fkv) in fs {
                    let Some(f) = fkv.as_object() else { continue };
                    // No texture: the face is not drawn.
                    match f.get("texture") {
                        None => continue,
                        Some(Value::Null | Value::Bool(_)) => continue,
                        _ => {}
                    }
                    el.faces.push(Face {
                        dir: dir.clone(),
                        uv: vec4(f.get("uv")),
                        texture: f.get("texture").and_then(|v| v.as_i64()).unwrap_or(-1),
                        rot: f.get("rotation").and_then(|v| v.as_i64()).unwrap_or(0),
                    });
                }
            }
            if box_uv {
                if let Some(off) = e.get("uv_offset").and_then(|v| v.as_array()) {
                    if off.len() >= 2 {
                        box_uv_faces(&mut el, num(off.first(), 0.0), num(off.get(1), 0.0), false);
                    }
                }
            }
        } else {
            continue; // locators, null objects…
        }
        if elements.len() >= MAX_ELEMENTS {
            return Err("the Minecraft model has too many elements".into());
        }
        elements.push(el);
        let uuid = str_of(e, "uuid");
        if !uuid.is_empty() {
            by_uuid.insert(uuid.to_string(), elements.len() - 1);
        }
    }
    // Blockbench 5 keeps each group's name, pivot and rotation in a
    // top-level «groups» list; the outliner only has its uuid and children.
    let group_props: HashMap<&str, &serde_json::Map<String, Value>> = root
        .get("groups")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|g| g.as_object())
        .filter_map(|g| g.get("uuid").and_then(|u| u.as_str()).map(|u| (u, g)))
        .collect();
    // Groups (bones) from the outliner.
    if let Some(out) = root.get("outliner").and_then(|v| v.as_array()) {
        for n in out {
            outline(n, None, groups, &by_uuid, &group_props, elements, 0)?;
        }
    }
    // Textures: inside the project as data: URLs.
    if let Some(ts) = root.get("textures").and_then(|v| v.as_array()) {
        for t0 in ts {
            let t = t0.as_object();
            let mut png = None;
            if let Some(src) = t.and_then(|t| t.get("source")).and_then(|v| v.as_str()) {
                if let Some(b64) = src.split_once("base64,").map(|x| x.1) {
                    png = super::gltf::base64_decode(b64);
                }
            }
            let tw = t.and_then(|t| t.get("uv_width")).and_then(|v| v.as_f64()).unwrap_or(uv_size[0]);
            let th = t.and_then(|t| t.get("uv_height")).and_then(|v| v.as_f64()).unwrap_or(uv_size[1]);
            textures.push(Texture { data: png, uv_size: [tw, th] });
        }
    }
    Ok(())
}

fn outline(
    n: &Value,
    parent: Option<usize>,
    groups: &mut Vec<Group>,
    by_uuid: &HashMap<String, usize>,
    group_props: &HashMap<&str, &serde_json::Map<String, Value>>,
    elements: &mut [Element],
    depth: usize,
) -> Result<(), String> {
    if depth > 256 {
        return Err("the Minecraft model nests too deep".into());
    }
    if let Some(s) = n.as_str() {
        if let Some(&ei) = by_uuid.get(s) {
            if let Some(p) = parent {
                elements[ei].group = p;
            }
        }
        return Ok(());
    }
    let Some(d) = n.as_object() else { return Ok(()) };
    if groups.len() >= MAX_GROUPS {
        return Err("the Minecraft model has too many groups".into());
    }
    // Blockbench 5: the group's own data is in the top-level «groups» list.
    let props = match group_props.get(str_of(d, "uuid")) {
        Some(g) if d.get("origin").is_none() => *g,
        _ => d,
    };
    let o = vec3(props.get("origin"));
    let r = vec3(props.get("rotation"));
    let mut name = str_of(props, "name").to_string();
    if name.is_empty() {
        name = "bone".into();
    }
    groups.push(Group { name, origin: [o[0] as f32, o[1] as f32, o[2] as f32], rotation: [r[0] as f32, r[1] as f32, r[2] as f32], parent, world: Mat4::IDENTITY });
    let gi = groups.len() - 1;
    if let Some(ch) = d.get("children").and_then(|v| v.as_array()) {
        for c in ch {
            outline(c, Some(gi), groups, by_uuid, group_props, elements, depth + 1)?;
        }
    }
    Ok(())
}

/// Minecraft's box UV: the cube's faces unfolded from one corner.
fn box_uv_faces(el: &mut Element, u: f64, v: f64, mirror: bool) {
    let w = ((el.to[0] - el.from[0]).abs() + 1e-4).floor();
    let h = ((el.to[1] - el.from[1]).abs() + 1e-4).floor();
    let d = ((el.to[2] - el.from[2]).abs() + 1e-4).floor();
    let mut map: Vec<(&str, [f64; 4])> = vec![
        ("east", [u, v + d, u + d, v + d + h]),
        ("north", [u + d, v + d, u + d + w, v + d + h]),
        ("west", [u + d + w, v + d, u + 2.0 * d + w, v + d + h]),
        ("south", [u + 2.0 * d + w, v + d, u + 2.0 * d + 2.0 * w, v + d + h]),
        ("up", [u + d + w, v + d, u + d, v]),
        ("down", [u + d + 2.0 * w, v, u + d + w, v + d]),
    ];
    if mirror {
        for m in &mut map {
            m.1 = [m.1[2], m.1[1], m.1[0], m.1[3]];
        }
        map.swap(0, 2);
    }
    for (dir, uv) in &map {
        if let Some(f) = el.faces.iter_mut().find(|f| &f.dir == dir) {
            if f.uv.is_none() {
                f.uv = Some(*uv);
            }
        } else {
            el.faces.push(Face { dir: dir.to_string(), uv: Some(*uv), texture: 0, rot: 0 });
        }
    }
}

// ---------------------------------------------------------------- Bedrock geometry

fn read_bedrock(
    root: &serde_json::Map<String, Value>,
    dir: Option<&Path>,
    name: &str,
    groups: &mut Vec<Group>,
    elements: &mut Vec<Element>,
    textures: &mut Vec<Texture>,
    uv_size: &mut [f64; 2],
) -> Result<(), String> {
    let mut geo = root
        .get("minecraft:geometry")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_object());
    if geo.is_none() {
        geo = root.iter().find_map(|(k, v)| k.starts_with("geometry.").then_some(v).and_then(|v| v.as_object()));
    }
    let Some(geo) = geo else { return Err("the .json is not a Minecraft geometry".into()) };
    let desc = geo.get("description").and_then(|v| v.as_object());
    if let Some(desc) = desc {
        uv_size[0] = desc.get("texture_width").or_else(|| desc.get("texturewidth")).and_then(|v| v.as_f64()).unwrap_or(64.0);
        uv_size[1] = desc.get("texture_height").or_else(|| desc.get("textureheight")).and_then(|v| v.as_f64()).unwrap_or(64.0);
    }
    let Some(bones) = geo.get("bones").and_then(|v| v.as_array()) else {
        return Err("the Minecraft geometry has no bones".into());
    };
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut parent_of: Vec<(usize, String)> = Vec::new();
    for b0 in bones {
        let Some(b) = b0.as_object() else { continue };
        if groups.len() >= MAX_GROUPS {
            return Err("the Minecraft model has too many groups".into());
        }
        let piv = vec3(b.get("pivot"));
        let rot = vec3(b.get("rotation"));
        // Bedrock X points the other way.
        groups.push(Group {
            name: str_of(b, "name").to_string(),
            origin: [-(piv[0] as f32), piv[1] as f32, piv[2] as f32],
            rotation: [-(rot[0] as f32), -(rot[1] as f32), rot[2] as f32],
            parent: None,
            world: Mat4::IDENTITY,
        });
        let gi = groups.len() - 1;
        by_name.insert(groups[gi].name.clone(), gi);
        parent_of.push((gi, str_of(b, "parent").to_string()));
        let mirror = b.get("mirror").and_then(|v| v.as_bool()) == Some(true);
        let cubes = b.get("cubes").and_then(|v| v.as_array()).map(Vec::as_slice).unwrap_or(&[]);
        for c0 in cubes {
            let Some(c) = c0.as_object() else { continue };
            if elements.len() >= MAX_ELEMENTS {
                return Err("the Minecraft model has too many elements".into());
            }
            let org = vec3(c.get("origin"));
            let size = vec3(c.get("size"));
            let cp = c.get("pivot").map(|v| vec3(Some(v)));
            let cr = vec3(c.get("rotation"));
            let mut el = Element {
                from: [-(org[0] + size[0]), org[1], org[2]],
                to: [-org[0], org[1] + size[1], org[2] + size[2]],
                origin: cp.map(|p| [-p[0], p[1], p[2]]).unwrap_or([0.0; 3]),
                rotation: [-cr[0], -cr[1], cr[2]],
                inflate: num(c.get("inflate"), 0.0),
                faces: Vec::new(),
                group: gi,
                verts: None,
                mfaces: Vec::new(),
            };
            let cm = c.get("mirror").and_then(|v| v.as_bool()).unwrap_or(mirror);
            match c.get("uv") {
                Some(Value::Array(a)) if a.len() >= 2 => {
                    box_uv_faces(&mut el, num(a.first(), 0.0), num(a.get(1), 0.0), cm);
                }
                Some(Value::Object(m)) => {
                    for (key, fkv) in m {
                        let Some(f) = fkv.as_object() else { continue };
                        let (Some(a), Some(b)) = (f.get("uv").and_then(|v| v.as_array()), f.get("uv_size").and_then(|v| v.as_array())) else { continue };
                        if a.len() < 2 || b.len() < 2 {
                            continue;
                        }
                        let (u0, v0) = (num(a.first(), 0.0), num(a.get(1), 0.0));
                        let dir = match key.as_str() {
                            "east" => "west",
                            "west" => "east",
                            d => d,
                        };
                        el.faces.push(Face {
                            dir: dir.to_string(),
                            uv: Some([u0, v0, u0 + num(b.first(), 0.0), v0 + num(b.get(1), 0.0)]),
                            texture: 0,
                            rot: 0,
                        });
                    }
                }
                _ => {}
            }
            elements.push(el);
        }
    }
    for (gi, pn) in &parent_of {
        if pn.is_empty() {
            continue;
        }
        match by_name.get(pn) {
            Some(&p) if p != *gi => groups[*gi].parent = Some(p),
            _ => {}
        }
    }
    // Parents before children.
    let mut order: Vec<usize> = (0..groups.len()).collect();
    order.sort_by_key(|&g| {
        let (mut d, mut p) = (0, groups[g].parent);
        while let Some(q) = p {
            if d >= 64 {
                break;
            }
            d += 1;
            p = groups[q].parent;
        }
        d
    });
    let mut remap = vec![0usize; groups.len()];
    for (n, &o) in order.iter().enumerate() {
        remap[o] = n;
    }
    let mut old = std::mem::take(groups);
    for &o in &order {
        let mut g = std::mem::replace(
            &mut old[o],
            Group { name: String::new(), origin: [0.0; 3], rotation: [0.0; 3], parent: None, world: Mat4::IDENTITY },
        );
        g.parent = g.parent.map(|p| remap[p]);
        groups.push(g);
    }
    for el in elements.iter_mut() {
        el.group = remap[el.group];
    }
    // The texture: a PNG next to the model (same name first).
    textures.push(Texture { data: bedrock_png(dir, name), uv_size: *uv_size });
    Ok(())
}

/// The Bedrock PNG next to the model: same file name first, else any PNG.
fn bedrock_png(dir: Option<&Path>, name: &str) -> Option<Vec<u8>> {
    let dir = dir?;
    let stem = name.strip_suffix(".geo").unwrap_or(name).to_lowercase();
    let mut fallback = None;
    for p in super::files_below(dir, 2000) {
        if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
            continue;
        }
        let this = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
        if this == stem {
            return std::fs::read(p).ok();
        }
        if fallback.is_none() {
            fallback = Some(p);
        }
    }
    fallback.and_then(|p| std::fs::read(p).ok())
}

// ---------------------------------------------------------------- building

/// Blockbench rotation order (ZYX): R = Rz · Ry · Rx.
fn rot_mat(r: [f32; 3]) -> Mat4 {
    Mat4::from_rotation_z(r[2].to_radians()) * Mat4::from_rotation_y(r[1].to_radians()) * Mat4::from_rotation_x(r[0].to_radians())
}

/// Newell's method: face normal, robust for n-gons.
fn newell(pts: &[Vec3]) -> Vec3 {
    let mut n = Vec3::ZERO;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        n.x += (a.y - b.y) * (a.z + b.z);
        n.y += (a.z - b.z) * (a.x + b.x);
        n.z += (a.x - b.x) * (a.y + b.y);
    }
    n.normalize_or_zero()
}

/// Quads come in any order: sort the corners around the centre.
fn sort_quad(ids: &mut [String], pts: &mut [Vec3]) {
    let c = (pts[0] + pts[1] + pts[2] + pts[3]) / 4.0;
    let a = pts[1] - pts[0];
    let b = pts[2] - pts[0];
    let n = a.cross(b);
    let y = n.cross(a);
    let mut order = [0usize, 1, 2, 3];
    order.sort_by(|&i, &j| {
        let ang = |i: usize| {
            let d = pts[i] - c;
            d.dot(y).atan2(d.dot(a))
        };
        ang(i).partial_cmp(&ang(j)).unwrap_or(std::cmp::Ordering::Equal)
    });
    let ni: Vec<String> = order.iter().map(|&i| std::mem::take(&mut ids[i])).collect();
    let np: Vec<Vec3> = order.iter().map(|&i| pts[i]).collect();
    ids.clone_from_slice(&ni);
    pts.clone_from_slice(&np);
}

fn tex_uv_size(textures: &[Texture], uv_size: [f64; 2], t: i64) -> [f64; 2] {
    if t >= 0 && (t as usize) < textures.len() {
        textures[t as usize].uv_size
    } else {
        uv_size
    }
}

fn build(name: &str, groups: &mut Vec<Group>, elements: &[Element], textures: &[Texture], uv_size: [f64; 2]) -> Result<Vec<Imported>, String> {
    let mut elem_group: Vec<usize> = elements.iter().map(|e| e.group).collect();
    let mut root_group = None;
    if elem_group.contains(&usize::MAX) {
        // A root group holds the cubes outside any group.
        for g in groups.iter_mut() {
            g.parent = g.parent.map(|p| p + 1);
        }
        for g in elem_group.iter_mut() {
            if *g != usize::MAX {
                *g += 1;
            }
        }
        groups.insert(0, Group { name: String::new(), origin: [0.0; 3], rotation: [0.0; 3], parent: None, world: Mat4::IDENTITY });
        root_group = Some(0);
        for g in elem_group.iter_mut() {
            if *g == usize::MAX {
                *g = 0;
            }
        }
    }
    // World transforms, parents first (outliner order / depth sort).
    for i in 0..groups.len() {
        let po = groups[i].parent.map(|p| groups[p].origin).unwrap_or([0.0; 3]);
        let t = Vec3::new(groups[i].origin[0] - po[0], groups[i].origin[1] - po[1], groups[i].origin[2] - po[2]) * U;
        let local = Mat4::from_translation(t) * rot_mat(groups[i].rotation);
        groups[i].world = match groups[i].parent {
            Some(p) => groups[p].world * local,
            None => local,
        };
    }
    // Faces in world space (Y-up metres).
    let mut by_group: Vec<Vec<Poly>> = (0..groups.len()).map(|_| Vec::new()).collect();
    let mut corners_total = 0usize;
    for (ei, el) in elements.iter().enumerate() {
        let gi = elem_group[ei];
        let gw = groups[gi].world;
        let go = groups[gi].origin;
        let er = rot_mat([el.rotation[0] as f32, el.rotation[1] as f32, el.rotation[2] as f32]);
        let eo = Vec3::new(el.origin[0] as f32, el.origin[1] as f32, el.origin[2] as f32);
        let go_v = Vec3::new(go[0], go[1], go[2]);
        // Element rotation around its origin, then the bone.
        let place = |p: Vec3| gw.transform_point3((er.transform_vector3(p - eo) + eo - go_v) * U);
        let turn = |nv: Vec3| gw.transform_vector3(er.transform_vector3(nv)).normalize_or(Vec3::Y);
        let mut push = |poly: Poly, by_group: &mut Vec<Vec<Poly>>| -> Result<(), String> {
            corners_total += poly.corners.len();
            if corners_total > MAX_CORNERS {
                return Err("the Minecraft model has too many faces".into());
            }
            by_group[gi].push(poly);
            Ok(())
        };
        if let Some(verts) = &el.verts {
            for mf in &el.mfaces {
                if mf.ids.len() < 3 {
                    continue;
                }
                let mut ids = mf.ids.clone();
                let mut pts: Vec<Vec3> = ids
                    .iter()
                    .map(|id| verts.get(id).copied().unwrap_or([0.0; 3]))
                    .map(|p| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32))
                    .collect();
                if ids.len() == 4 {
                    sort_quad(&mut ids, &mut pts);
                }
                let tw = tex_uv_size(textures, uv_size, mf.texture);
                let mut poly = Poly { corners: Vec::with_capacity(pts.len()), normal: turn(newell(&pts)), uv: Vec::with_capacity(pts.len()) };
                for (k, id) in ids.iter().enumerate() {
                    poly.corners.push(place(pts[k]));
                    let t = mf.uv.get(id).copied().unwrap_or([0.0, 0.0]);
                    poly.uv.push([(t[0] / tw[0]) as f32, (t[1] / tw[1]) as f32]);
                }
                push(poly, &mut by_group)?;
            }
            continue;
        }
        let inf = el.inflate as f32;
        let x0 = el.from[0].min(el.to[0]) as f32 - inf;
        let y0 = el.from[1].min(el.to[1]) as f32 - inf;
        let z0 = el.from[2].min(el.to[2]) as f32 - inf;
        let x1 = el.from[0].max(el.to[0]) as f32 + inf;
        let y1 = el.from[1].max(el.to[1]) as f32 + inf;
        let z1 = el.from[2].max(el.to[2]) as f32 + inf;
        for f in &el.faces {
            // Corners top-left, top-right, bottom-right, bottom-left seen
            // from outside, with the face normal.
            let (c, n) = match f.dir.as_str() {
                "north" => ([[x1, y1, z0], [x0, y1, z0], [x0, y0, z0], [x1, y0, z0]], Vec3::NEG_Z),
                "south" => ([[x0, y1, z1], [x1, y1, z1], [x1, y0, z1], [x0, y0, z1]], Vec3::Z),
                "east" => ([[x1, y1, z1], [x1, y1, z0], [x1, y0, z0], [x1, y0, z1]], Vec3::X),
                "west" => ([[x0, y1, z0], [x0, y1, z1], [x0, y0, z1], [x0, y0, z0]], Vec3::NEG_X),
                "up" => ([[x0, y1, z0], [x1, y1, z0], [x1, y1, z1], [x0, y1, z1]], Vec3::Y),
                "down" => ([[x0, y0, z1], [x1, y0, z1], [x1, y0, z0], [x0, y0, z0]], Vec3::NEG_Y),
                _ => continue,
            };
            let Some(fuv) = f.uv else { continue };
            let tw = tex_uv_size(textures, uv_size, f.texture);
            let cuv = [[fuv[0] / tw[0], fuv[1] / tw[1]], [fuv[2] / tw[0], fuv[1] / tw[1]], [fuv[2] / tw[0], fuv[3] / tw[1]], [fuv[0] / tw[0], fuv[3] / tw[1]]];
            let steps = ((f.rot / 90) % 4 + 4) % 4;
            let mut poly = Poly { corners: Vec::with_capacity(4), normal: turn(n), uv: Vec::with_capacity(4) };
            for (k, corner) in c.iter().enumerate() {
                poly.corners.push(place(Vec3::from_array(*corner)));
                let t = cuv[((k as i64 - steps + 4) % 4) as usize];
                poly.uv.push([t[0] as f32, t[1] as f32]);
            }
            push(poly, &mut by_group)?;
        }
    }
    // One object per group with faces.
    let c = y_to_z_matrix();
    let ci = c.inverse();
    let mut out = Vec::new();
    for (gi, polys) in by_group.iter().enumerate() {
        if polys.is_empty() {
            continue;
        }
        let m = c * groups[gi].world * ci;
        let to_local = m.inverse() * c;
        let total_corners: usize = polys.iter().map(|p| p.corners.len()).sum();
        let mut mesh = Mesh {
            verts: Vec::with_capacity(total_corners),
            faces: Vec::with_capacity(polys.len()),
            ..Default::default()
        };
        for p in polys {
            // Faces are counter-clockwise seen from outside (the C#
            // FixWinding check, per face instead of per triangle).
            let flip = newell(&p.corners).dot(p.normal) < 0.0;
            let base = mesh.verts.len() as u32;
            if flip {
                for v in p.corners.iter().rev() {
                    mesh.verts.push(to_local.transform_point3(*v));
                }
            } else {
                for v in &p.corners {
                    mesh.verts.push(to_local.transform_point3(*v));
                }
            }
            mesh.faces.push((base..base + p.corners.len() as u32).collect());
        }
        mesh.merge_by_distance(1e-6);
        let gname = if Some(gi) == root_group || groups[gi].name.is_empty() { name.to_string() } else { groups[gi].name.clone() };
        out.push(Imported { name: gname, mesh, matrix: m, color: Some([1.0, 1.0, 1.0, 1.0]), material: None });
    }
    if out.is_empty() {
        return Err("the Minecraft model has no faces with a texture".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every face normal must point away from the mesh centre.
    fn assert_outward(m: &Mesh) {
        let (lo, hi) = m.bounds().unwrap();
        let c = (lo + hi) / 2.0;
        for f in &m.faces {
            let n = m.face_normal(f);
            let d = m.face_center(f) - c;
            assert!(n.dot(d) > 1e-6, "inward face: n={n} d={d}");
        }
    }

    const CUBE: &str = r#"{
        "meta": {"format_version": "4.0"},
        "resolution": {"width": 16, "height": 16},
        "elements": [{
            "uuid": "e1", "type": "cube",
            "from": [0, 0, 0], "to": [16, 16, 16],
            "faces": {
                "north": {"uv": [0, 0, 16, 16], "texture": 0},
                "south": {"uv": [0, 0, 16, 16], "texture": 0},
                "east": {"uv": [0, 0, 16, 16], "texture": 0},
                "west": {"uv": [0, 0, 16, 16], "texture": 0},
                "up": {"uv": [0, 0, 16, 16], "texture": 0},
                "down": {"uv": [0, 0, 16, 16], "texture": 0}
            }
        }],
        "outliner": ["e1"],
        "textures": []
    }"#;

    #[test]
    fn bbmodel_cube() {
        let out = read(CUBE.as_bytes(), None, "steve").unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "steve");
        assert_eq!(out[0].color, Some([1.0, 1.0, 1.0, 1.0]));
        let m = &out[0].mesh;
        assert_eq!(m.faces.len(), 6);
        assert_eq!(m.verts.len(), 8);
        assert_outward(m);
        // 16 units = 1 m; Y-up (x, y, z) -> Z-up (x, -z, y).
        let (lo, hi) = m.bounds().unwrap();
        assert!((lo - Vec3::new(0.0, -1.0, 0.0)).length() < 1e-5, "{lo}");
        assert!((hi - Vec3::new(1.0, 0.0, 1.0)).length() < 1e-5, "{hi}");
        assert_eq!(out[0].matrix, Mat4::IDENTITY);
    }

    /// Blockbench 5 writes the group's name, pivot and rotation in a
    /// top-level «groups» list: the result must match the old layout.
    #[test]
    fn bbmodel_v5_groups_list_places_object_like_v4() {
        let v4 = CUBE.replace(r#""outliner": ["e1"]"#, r#""outliner": [{"name": "arm", "origin": [8, 8, 8], "rotation": [0, 90, 0], "children": ["e1"]}]"#);
        let v5 = CUBE.replace(
            r#""outliner": ["e1"]"#,
            r#""groups": [{"uuid": "g1", "name": "arm", "origin": [8, 8, 8], "rotation": [0, 90, 0]}], "outliner": [{"uuid": "g1", "isOpen": true, "children": ["e1"]}]"#,
        );
        let a = read(v4.as_bytes(), None, "steve").unwrap();
        let b = read(v5.as_bytes(), None, "steve").unwrap();
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].name, "arm");
        let world = |o: &Imported| -> Vec<Vec3> { o.mesh.verts.iter().map(|&v| o.matrix.transform_point3(v)).collect() };
        for (p, q) in world(&a[0]).iter().zip(world(&b[0]).iter()) {
            assert!((*p - *q).length() < 1e-5, "{p} vs {q}");
        }
    }

    #[test]
    fn bbmodel_group_rotation_places_object() {
        let doc = CUBE.replace(r#""outliner": ["e1"]"#, r#""outliner": [{"name": "arm", "origin": [8, 8, 8], "rotation": [0, 90, 0], "children": ["e1"]}]"#);
        let out = read(doc.as_bytes(), None, "steve").unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "arm");
        let m = &out[0].mesh;
        assert_eq!(m.faces.len(), 6);
        assert_outward(m);
        // The cube corner (0,0,0) units sits at group-local (-8,-8,-8),
        // rotated 90° about Y to (-8,-8,8), back in world units at
        // (0,0,16) = (0,0,1) m Y-up = (0,-1,0) Z-up scene space.
        let p = out[0].matrix.transform_point3(m.verts[0]);
        let expect = Vec3::new(0.0, -1.0, 0.0);
        let mut best = f32::MAX;
        for v in &m.verts {
            best = best.min(out[0].matrix.transform_point3(*v).distance(expect));
        }
        assert!(best < 1e-4, "corner not found, p={p}");
    }

    #[test]
    fn bbmodel_box_uv_adds_all_faces() {
        // No per-face entries: box UV still unfolds all six.
        let doc = r#"{
            "resolution": {"width": 16, "height": 16},
            "elements": [{
                "uuid": "e1", "type": "cube",
                "from": [0, 0, 0], "to": [16, 8, 8],
                "box_uv": true, "uv_offset": [0, 0],
                "faces": {}
            }],
            "outliner": ["e1"],
            "textures": []
        }"#;
        let out = read(doc.as_bytes(), None, "box").unwrap();
        assert_eq!(out[0].mesh.faces.len(), 6);
        assert_outward(&out[0].mesh);
    }

    #[test]
    fn bbmodel_mesh_element() {
        let doc = r#"{
            "elements": [{
                "uuid": "m1", "type": "mesh",
                "vertices": {"a": [0, 0, 0], "b": [16, 0, 0], "c": [16, 16, 0], "d": [0, 16, 0]},
                "faces": {"f0": {"vertices": ["a", "b", "c", "d"], "uv": {"a": [0, 0], "b": [16, 0], "c": [16, 16], "d": [0, 16]}, "texture": 0}}
            }],
            "outliner": ["m1"],
            "textures": [{"source": "data:image/png;base64,iVBORw0KGgo="}]
        }"#;
        let out = read(doc.as_bytes(), None, "mesh").unwrap();
        assert_eq!(out[0].mesh.faces.len(), 1);
        assert_eq!(out[0].mesh.faces[0].len(), 4);
    }

    #[test]
    fn bbmodel_rejects() {
        assert!(read(b"no json", None, "x").is_err());
        assert!(read(b"{\"a\": 1}", None, "x").is_err());
        // Elements but no textured faces.
        let doc = r#"{"elements": [{"type": "cube", "from": [0,0,0], "to": [1,1,1], "faces": {}}], "outliner": []}"#;
        assert!(read(doc.as_bytes(), None, "x").is_err());
    }

    const GEO: &str = r#"{
        "format_version": "1.12.0",
        "minecraft:geometry": [{
            "description": {"identifier": "geometry.steve", "texture_width": 64, "texture_height": 64},
            "bones": [{
                "name": "body", "pivot": [0, 12, 0],
                "cubes": [{"origin": [-4, 12, -2], "size": [8, 12, 4], "uv": [16, 16]}]
            }]
        }]
    }"#;

    #[test]
    fn bedrock_geo() {
        let out = read(GEO.as_bytes(), None, "steve").unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "body");
        assert_eq!(out[0].mesh.faces.len(), 6);
        assert_outward(&out[0].mesh);
    }

    #[test]
    fn bedrock_per_face_uv() {
        let doc = GEO.replace(
            r#""cubes": [{"origin": [-4, 12, -2], "size": [8, 12, 4], "uv": [16, 16]}]"#,
            r#""cubes": [{"origin": [-4, 12, -2], "size": [8, 12, 4], "uv": {
                "north": {"uv": [0, 0], "uv_size": [8, 12]}, "south": {"uv": [0, 0], "uv_size": [8, 12]},
                "east": {"uv": [0, 0], "uv_size": [4, 12]}, "west": {"uv": [0, 0], "uv_size": [4, 12]},
                "up": {"uv": [0, 0], "uv_size": [8, 4]}, "down": {"uv": [0, 0], "uv_size": [8, 4]}}}]"#,
        );
        let out = read(doc.as_bytes(), None, "steve").unwrap();
        assert_eq!(out[0].mesh.faces.len(), 6);
        assert_outward(&out[0].mesh);
    }
}
