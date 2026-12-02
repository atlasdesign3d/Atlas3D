//! FBX export (binary 7.4): meshes with normals and UVs, basic materials
//! (and the base-colour texture, embedded), node hierarchy, cameras, lights
//! and baked transform animation. Bones will join when skinning lands.

use super::scene_export::{decompose, unwrap_degrees, ExKind, ExScene, ExTexture, UpAxis};
use glam::{Mat4, Vec3};

/// FBX time ticks per second.
const TICKS: f64 = 46_186_158_000.0;

enum V {
    I32(i32),
    I64(i64),
    F64(f64),
    Str(String),
    Raw(Vec<u8>),
    I32A(Vec<i32>),
    I64A(Vec<i64>),
    F64A(Vec<f64>),
    F32A(Vec<f32>),
}

struct N {
    name: &'static str,
    props: Vec<V>,
    kids: Vec<N>,
}

fn n(name: &'static str, props: Vec<V>, kids: Vec<N>) -> N {
    N { name, props, kids }
}

fn s(v: &str) -> V {
    V::Str(v.to_string())
}

/// `P: "name", "type", "label", "flags", values…` row.
fn p(name: &str, ty: &str, label: &str, flags: &str, vals: Vec<V>) -> N {
    let mut props = vec![s(name), s(ty), s(label), s(flags)];
    props.extend(vals);
    n("P", props, vec![])
}

fn pv3(name: &str, v: Vec3) -> N {
    p(name, name, "", "A", vec![V::F64(v.x as f64), V::F64(v.y as f64), V::F64(v.z as f64)])
}

fn pcolor(name: &str, c: [f32; 3]) -> N {
    p(name, "Color", "", "A", c.iter().map(|&x| V::F64(x as f64)).collect())
}

fn pnum(name: &str, v: f64) -> N {
    p(name, "Number", "", "A", vec![V::F64(v)])
}

fn pint(name: &str, v: i32) -> N {
    p(name, "int", "Integer", "", vec![V::I32(v)])
}

fn props70(rows: Vec<N>) -> N {
    n("Properties70", vec![], rows)
}

fn le32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn array(out: &mut Vec<u8>, code: u8, count: usize, raw: &[u8]) {
    out.push(code);
    le32(out, count as u32);
    if raw.len() > 256 {
        let z = miniz_oxide::deflate::compress_to_vec_zlib(raw, 1);
        le32(out, 1);
        le32(out, z.len() as u32);
        out.extend_from_slice(&z);
    } else {
        le32(out, 0);
        le32(out, raw.len() as u32);
        out.extend_from_slice(raw);
    }
}

fn write_prop(out: &mut Vec<u8>, v: &V, scratch: &mut Vec<u8>) {
    match v {
        V::I32(x) => {
            out.push(b'I');
            out.extend_from_slice(&x.to_le_bytes());
        }
        V::I64(x) => {
            out.push(b'L');
            out.extend_from_slice(&x.to_le_bytes());
        }
        V::F64(x) => {
            out.push(b'D');
            out.extend_from_slice(&x.to_le_bytes());
        }
        V::Str(t) => {
            out.push(b'S');
            le32(out, t.len() as u32);
            out.extend_from_slice(t.as_bytes());
        }
        V::Raw(b) => {
            out.push(b'R');
            le32(out, b.len() as u32);
            out.extend_from_slice(b);
        }
        V::I32A(a) => {
            scratch.clear();
            scratch.reserve(a.len() * 4);
            for x in a {
                scratch.extend_from_slice(&x.to_le_bytes());
            }
            array(out, b'i', a.len(), scratch);
        }
        V::I64A(a) => {
            scratch.clear();
            scratch.reserve(a.len() * 8);
            for x in a {
                scratch.extend_from_slice(&x.to_le_bytes());
            }
            array(out, b'l', a.len(), scratch);
        }
        V::F64A(a) => {
            scratch.clear();
            scratch.reserve(a.len() * 8);
            for x in a {
                scratch.extend_from_slice(&x.to_le_bytes());
            }
            array(out, b'd', a.len(), scratch);
        }
        V::F32A(a) => {
            scratch.clear();
            scratch.reserve(a.len() * 4);
            for x in a {
                scratch.extend_from_slice(&x.to_le_bytes());
            }
            array(out, b'f', a.len(), scratch);
        }
    }
}

fn write_node(out: &mut Vec<u8>, node: &N, scratch: &mut Vec<u8>) {
    let start = out.len();
    out.extend_from_slice(&[0u8; 12]);
    out.push(node.name.len() as u8);
    out.extend_from_slice(node.name.as_bytes());
    let props_at = out.len();
    for v in &node.props {
        write_prop(out, v, scratch);
    }
    let props_len = out.len() - props_at;
    for k in &node.kids {
        write_node(out, k, scratch);
    }
    if !node.kids.is_empty() {
        out.extend_from_slice(&[0u8; 13]);
    }
    let end = out.len() as u32;
    out[start..start + 4].copy_from_slice(&end.to_le_bytes());
    out[start + 4..start + 8].copy_from_slice(&(node.props.len() as u32).to_le_bytes());
    out[start + 8..start + 12].copy_from_slice(&(props_len as u32).to_le_bytes());
}

/// `Name\0\x01Class`, the way the binary format spells object names.
fn oname(name: &str, class: &str) -> V {
    V::Str(format!("{name}\0\x01{class}"))
}

fn ticks(frame: f32, start: i32, fps: f32) -> i64 {
    (((frame - start as f32) / fps) as f64 * TICKS).round() as i64
}

struct Ids(i64);
impl Ids {
    fn next(&mut self) -> i64 {
        self.0 += 1;
        self.0
    }
}

fn texture_nodes(tex: &ExTexture, name: &str, ids: &mut Ids, conns: &mut Vec<(&'static str, i64, i64, Option<&'static str>)>, mat: i64, prop: &'static str) -> (N, N) {
    let (vid, tid) = (ids.next(), ids.next());
    let file = format!("{name}.{}", tex.ext);
    let video = n(
        "Video",
        vec![V::I64(vid), oname(name, "Video"), s("Clip")],
        vec![
            n("Type", vec![s("Clip")], vec![]),
            props70(vec![p("Path", "KString", "XRefUrl", "", vec![s(&file)])]),
            n("UseMipMap", vec![V::I32(0)], vec![]),
            n("Filename", vec![s(&file)], vec![]),
            n("RelativeFilename", vec![s(&file)], vec![]),
            n("Content", vec![V::Raw(tex.bytes.clone())], vec![]),
        ],
    );
    let texture = n(
        "Texture",
        vec![V::I64(tid), oname(name, "Texture"), s("")],
        vec![
            n("Type", vec![s("TextureVideoClip")], vec![]),
            n("Version", vec![V::I32(202)], vec![]),
            n("TextureName", vec![oname(name, "Texture")], vec![]),
            props70(vec![
                p("UseMaterial", "bool", "", "", vec![V::I32(1)]),
                p("FileName", "KString", "", "", vec![s(&file)]),
                p("RelativeFilename", "KString", "", "", vec![s(&file)]),
            ]),
            n("Media", vec![oname(name, "Video")], vec![]),
            n("FileName", vec![s(&file)], vec![]),
            n("RelativeFilename", vec![s(&file)], vec![]),
        ],
    );
    conns.push(("OO", vid, tid, None));
    conns.push(("OP", tid, mat, Some(prop)));
    (video, texture)
}

/// Binary FBX 7.4 bytes for the scene.
pub fn write(scene: &ExScene) -> Vec<u8> {
    let mut ids = Ids(1000);
    let mut conns: Vec<(&'static str, i64, i64, Option<&'static str>)> = Vec::new();
    let mut objects: Vec<N> = Vec::new();
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    let bump = |k: &'static str, counts: &mut Vec<(&'static str, usize)>| match counts.iter_mut().find(|c| c.0 == k) {
        Some(c) => c.1 += 1,
        None => counts.push((k, 1)),
    };

    let model_ids: Vec<i64> = scene.nodes.iter().map(|_| ids.next()).collect();
    // Materials, one per mesh object.
    let mut mat_ids = Vec::new();
    let mut extra: Vec<N> = Vec::new();
    for (mi, m) in scene.materials.iter().enumerate() {
        let id = ids.next();
        mat_ids.push(id);
        let a = m.base_color[3];
        let shin = ((1.0 - m.roughness.clamp(0.0, 1.0)).powi(2) * 100.0) as f64;
        objects.push(n(
            "Material",
            vec![V::I64(id), oname(&m.name, "Material"), s("")],
            vec![
                n("Version", vec![V::I32(102)], vec![]),
                n("ShadingModel", vec![s("phong")], vec![]),
                n("MultiLayer", vec![V::I32(0)], vec![]),
                props70(vec![
                    pcolor("DiffuseColor", [m.base_color[0], m.base_color[1], m.base_color[2]]),
                    pnum("DiffuseFactor", 1.0),
                    pcolor("EmissiveColor", [m.base_color[0] * m.emission, m.base_color[1] * m.emission, m.base_color[2] * m.emission]),
                    pnum("EmissiveFactor", 1.0),
                    pnum("TransparencyFactor", (1.0 - a) as f64),
                    pnum("Opacity", a as f64),
                    pnum("Shininess", shin),
                    pnum("ReflectionFactor", m.metallic as f64),
                ]),
            ],
        ));
        bump("Material", &mut counts);
        if let Some(t) = &m.base_tex {
            let (v, t) = texture_nodes(t, &format!("{}_base", m.name), &mut ids, &mut conns, id, "DiffuseColor");
            extra.push(v);
            extra.push(t);
            bump("Video", &mut counts);
            bump("Texture", &mut counts);
        }
        let _ = mi;
    }
    objects.extend(extra);

    for (i, node) in scene.nodes.iter().enumerate() {
        let class = match &node.kind {
            ExKind::Mesh { .. } => "Mesh",
            ExKind::Light(_) => "Light",
            ExKind::Camera(_) => "Camera",
            ExKind::Empty => "Null",
        };
        let fix = fbx_orient_fix(&node.kind);
        let (t, r, sc) = decompose(node.local * fix);
        objects.push(n(
            "Model",
            vec![V::I64(model_ids[i]), oname(&node.name, "Model"), s(class)],
            vec![
                n("Version", vec![V::I32(232)], vec![]),
                props70(vec![
                    p("RotationOrder", "enum", "", "", vec![V::I32(0)]),
                    pv3("Lcl Translation", t),
                    pv3("Lcl Rotation", r),
                    pv3("Lcl Scaling", sc),
                ]),
                n("Shading", vec![V::I32(1)], vec![]),
                n("Culling", vec![s("CullingOff")], vec![]),
            ],
        ));
        bump("Model", &mut counts);
        match node.parent {
            Some(pi) => conns.push(("OO", model_ids[i], model_ids[pi], None)),
            None => conns.push(("OO", model_ids[i], 0, None)),
        }
        match &node.kind {
            ExKind::Mesh { mesh, material, extra_materials } => {
                let gid = ids.next();
                let multi = mesh.has_face_materials() && !extra_materials.is_empty();
                let mat_count = if multi { 1 + extra_materials.len() } else { 1 };
                objects.push(geometry(gid, &node.name, mesh, mat_count));
                bump("Geometry", &mut counts);
                conns.push(("OO", gid, model_ids[i], None));
                conns.push(("OO", mat_ids[*material], model_ids[i], None));
                if multi {
                    for &em in extra_materials {
                        conns.push(("OO", mat_ids[em], model_ids[i], None));
                    }
                }
            }
            ExKind::Camera(c) => {
                let aid = ids.next();
                // FBX stores the horizontal field of view in degrees.
                objects.push(n(
                    "NodeAttribute",
                    vec![V::I64(aid), oname(&node.name, "NodeAttribute"), s("Camera")],
                    vec![
                        props70(vec![
                            pnum("FieldOfView", c.fov_deg as f64),
                            pnum("NearPlane", c.near as f64),
                            pnum("FarPlane", c.far as f64),
                            pnum("AspectWidth", scene.aspect as f64 * 100.0),
                            pnum("AspectHeight", 100.0),
                            p("AspectRatioMode", "enum", "", "", vec![V::I32(2)]),
                        ]),
                        n("TypeFlags", vec![s("Camera")], vec![]),
                        n("GeometryVersion", vec![V::I32(124)], vec![]),
                    ],
                ));
                bump("NodeAttribute", &mut counts);
                conns.push(("OO", aid, model_ids[i], None));
            }
            ExKind::Light(l) => {
                let aid = ids.next();
                let kind = match l.kind {
                    crate::scene::LightKind::Point => 0,
                    crate::scene::LightKind::Sun => 1,
                    crate::scene::LightKind::Spot => 2,
                };
                objects.push(n(
                    "NodeAttribute",
                    vec![V::I64(aid), oname(&node.name, "NodeAttribute"), s("Light")],
                    vec![
                        props70(vec![
                            p("LightType", "enum", "", "", vec![V::I32(kind)]),
                            pcolor("Color", l.color),
                            // FBX intensity is a percentage.
                            pnum("Intensity", (l.power as f64).min(100_000.0)),
                            pnum("OuterAngle", l.spot_angle as f64),
                            pnum("InnerAngle", l.spot_angle as f64 * 0.8),
                        ]),
                        n("TypeFlags", vec![s("Light")], vec![]),
                        n("GeometryVersion", vec![V::I32(124)], vec![]),
                    ],
                ));
                bump("NodeAttribute", &mut counts);
                conns.push(("OO", aid, model_ids[i], None));
            }
            ExKind::Empty => {}
        }
    }

    // Animation: one stack, one layer, three curve nodes per moving node.
    let moving: Vec<usize> = (0..scene.nodes.len()).filter(|&i| scene.nodes[i].anim.len() > 1).collect();
    if !moving.is_empty() {
        let (stack, layer) = (ids.next(), ids.next());
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for &i in &moving {
            for k in &scene.nodes[i].anim {
                lo = lo.min(k.frame);
                hi = hi.max(k.frame);
            }
        }
        let (t0, t1) = (ticks(lo, scene.frame_start, scene.fps), ticks(hi, scene.frame_start, scene.fps));
        objects.push(n(
            "AnimationStack",
            vec![V::I64(stack), oname("Take 001", "AnimStack"), s("")],
            vec![props70(vec![
                p("LocalStart", "KTime", "Time", "", vec![V::I64(t0)]),
                p("LocalStop", "KTime", "Time", "", vec![V::I64(t1)]),
                p("ReferenceStart", "KTime", "Time", "", vec![V::I64(t0)]),
                p("ReferenceStop", "KTime", "Time", "", vec![V::I64(t1)]),
            ])],
        ));
        objects.push(n("AnimationLayer", vec![V::I64(layer), oname("BaseLayer", "AnimLayer"), s("")], vec![]));
        bump("AnimationStack", &mut counts);
        bump("AnimationLayer", &mut counts);
        conns.push(("OO", layer, stack, None));
        for &i in &moving {
            let node = &scene.nodes[i];
            let fix = fbx_orient_fix(&node.kind);
            let parts: Vec<(Vec3, Vec3, Vec3)> = node.anim.iter().map(|k| decompose(k.local * fix)).collect();
            let mut rots: Vec<Vec3> = parts.iter().map(|p| p.1).collect();
            unwrap_degrees(&mut rots);
            let times: Vec<i64> = node.anim.iter().map(|k| ticks(k.frame, scene.frame_start, scene.fps)).collect();
            let channels: [(&str, &'static str, Vec<Vec3>, f64); 3] = [
                ("T", "Lcl Translation", parts.iter().map(|p| p.0).collect(), 0.0),
                ("R", "Lcl Rotation", rots, 0.0),
                ("S", "Lcl Scaling", parts.iter().map(|p| p.2).collect(), 1.0),
            ];
            for (tag, prop, vals, def) in channels {
                let cn = ids.next();
                objects.push(n(
                    "AnimationCurveNode",
                    vec![V::I64(cn), oname(tag, "AnimCurveNode"), s("")],
                    vec![props70(vec![
                        p("d|X", "Number", "", "A", vec![V::F64(def)]),
                        p("d|Y", "Number", "", "A", vec![V::F64(def)]),
                        p("d|Z", "Number", "", "A", vec![V::F64(def)]),
                    ])],
                ));
                bump("AnimationCurveNode", &mut counts);
                conns.push(("OO", cn, layer, None));
                conns.push(("OP", cn, model_ids[i], Some(prop)));
                for (axis, chan) in ["d|X", "d|Y", "d|Z"].into_iter().enumerate() {
                    let cu = ids.next();
                    let values: Vec<f32> = vals.iter().map(|v| v[axis]).collect();
                    objects.push(n(
                        "AnimationCurve",
                        vec![V::I64(cu), oname("", "AnimCurve"), s("")],
                        vec![
                            n("Default", vec![V::F64(def)], vec![]),
                            n("KeyVer", vec![V::I32(4009)], vec![]),
                            n("KeyTime", vec![V::I64A(times.clone())], vec![]),
                            n("KeyValueFloat", vec![V::F32A(values)], vec![]),
                            n("KeyAttrFlags", vec![V::I32A(vec![2308])], vec![]),
                            n("KeyAttrDataFloat", vec![V::F32A(vec![0.0; 4])], vec![]),
                            n("KeyAttrRefCount", vec![V::I32A(vec![times.len() as i32])], vec![]),
                        ],
                    ));
                    bump("AnimationCurve", &mut counts);
                    conns.push(("OP", cu, cn, Some(chan)));
                }
            }
        }
    }

    // ---- assemble the document
    let (up, front) = match scene.up {
        UpAxis::Y => (1, (2, 1)),
        UpAxis::Z => (2, (1, -1)),
    };
    let global = n(
        "GlobalSettings",
        vec![],
        vec![
            n("Version", vec![V::I32(1000)], vec![]),
            props70(vec![
                pint("UpAxis", up),
                pint("UpAxisSign", 1),
                pint("FrontAxis", front.0),
                pint("FrontAxisSign", front.1),
                pint("CoordAxis", 0),
                pint("CoordAxisSign", 1),
                p("UnitScaleFactor", "double", "Number", "", vec![V::F64(100.0)]),
                p("OriginalUnitScaleFactor", "double", "Number", "", vec![V::F64(100.0)]),
                p("TimeMode", "enum", "", "", vec![V::I32(14)]),
                p("CustomFrameRate", "double", "Number", "", vec![V::F64(scene.fps as f64)]),
            ]),
        ],
    );
    let mut defs = vec![n("Version", vec![V::I32(100)], vec![]), n("Count", vec![V::I32(objects.len() as i32 + 1)], vec![])];
    defs.push(n("ObjectType", vec![s("GlobalSettings")], vec![n("Count", vec![V::I32(1)], vec![])]));
    for (k, c) in &counts {
        defs.push(n("ObjectType", vec![s(k)], vec![n("Count", vec![V::I32(*c as i32)], vec![])]));
    }
    let doc_id = ids.next();
    let documents = n(
        "Documents",
        vec![],
        vec![
            n("Count", vec![V::I32(1)], vec![]),
            n(
                "Document",
                vec![V::I64(doc_id), s("Scene"), s("Scene")],
                vec![props70(vec![p("SourceObject", "object", "", "", vec![])]), n("RootNode", vec![V::I64(0)], vec![])],
            ),
        ],
    );
    let connections = n(
        "Connections",
        vec![],
        conns
            .into_iter()
            .map(|(kind, a, b, prop)| {
                let mut props = vec![s(kind), V::I64(a), V::I64(b)];
                if let Some(pn) = prop {
                    props.push(s(pn));
                }
                n("C", props, vec![])
            })
            .collect(),
    );
    let header = n(
        "FBXHeaderExtension",
        vec![],
        vec![
            n("FBXHeaderVersion", vec![V::I32(1003)], vec![]),
            n("FBXVersion", vec![V::I32(7400)], vec![]),
            n("Creator", vec![s("ATLAS 3D")], vec![]),
        ],
    );
    let mut out = Vec::with_capacity(4096);
    let mut scratch = Vec::new();
    out.extend_from_slice(b"Kaydara FBX Binary  \0\x1a\0");
    le32(&mut out, 7400);
    for top in [
        header,
        global,
        documents,
        n("References", vec![], vec![]),
        n("Definitions", vec![], defs),
        n("Objects", vec![], objects),
        connections,
    ] {
        write_node(&mut out, &top, &mut scratch);
    }
    out.extend_from_slice(&[0u8; 13]);
    // Footer, as other exporters write it.
    out.extend_from_slice(&[0xfa, 0xbc, 0xab, 0x09, 0xd0, 0xc8, 0xd4, 0x66, 0xb1, 0x76, 0xfb, 0x83, 0x1c, 0xf7, 0x26, 0x7e]);
    out.extend_from_slice(&[0u8; 4]);
    let pad = (16 - out.len() % 16) % 16;
    out.extend(std::iter::repeat_n(0u8, pad));
    le32(&mut out, 7400);
    out.extend_from_slice(&[0u8; 120]);
    out.extend_from_slice(&[0xf8, 0x5a, 0x8c, 0x6a, 0xde, 0xf5, 0xd9, 0x7e, 0xec, 0xe9, 0x0c, 0xe3, 0x75, 0x8f, 0x29, 0x0b]);
    out
}

/// FBX cameras look along +X and lights along -Y; ours look along -Z.
fn fbx_orient_fix(kind: &ExKind) -> Mat4 {
    match kind {
        ExKind::Camera(_) => Mat4::from_rotation_y(90f32.to_radians()),
        ExKind::Light(_) => Mat4::from_rotation_x(90f32.to_radians()),
        _ => Mat4::IDENTITY,
    }
}

fn geometry(id: i64, name: &str, mesh: &crate::mesh::Mesh, mat_count: usize) -> N {
    let mut verts = Vec::with_capacity(mesh.verts.len() * 3);
    for v in &mesh.verts {
        verts.extend_from_slice(&[v.x as f64, v.y as f64, v.z as f64]);
    }
    let corners: usize = mesh.faces.iter().map(Vec::len).sum();
    let has_uv = mesh.uvs.len() == mesh.faces.len() && mesh.uvs.iter().zip(&mesh.faces).all(|(u, f)| u.len() == f.len());
    let mut index: Vec<i32> = Vec::with_capacity(corners);
    let mut normals: Vec<f64> = Vec::with_capacity(corners * 3);
    let mut uv: Vec<f64> = if has_uv { Vec::with_capacity(corners * 2) } else { Vec::new() };
    if mesh.smooth {
        let vn = mesh.vertex_normals();
        for (fi, f) in mesh.faces.iter().enumerate() {
            let last = f.len().saturating_sub(1);
            for (k, &vi) in f.iter().enumerate() {
                index.push(if k == last { !(vi as i32) } else { vi as i32 });
                let nrm = vn[vi as usize];
                normals.extend_from_slice(&[nrm.x as f64, nrm.y as f64, nrm.z as f64]);
                if has_uv {
                    let t = mesh.uvs[fi][k];
                    uv.extend_from_slice(&[t.x as f64, t.y as f64]);
                }
            }
        }
    } else {
        for (fi, f) in mesh.faces.iter().enumerate() {
            let fnrm = mesh.face_normal(f);
            let nrm = [fnrm.x as f64, fnrm.y as f64, fnrm.z as f64];
            let last = f.len().saturating_sub(1);
            for (k, &vi) in f.iter().enumerate() {
                index.push(if k == last { !(vi as i32) } else { vi as i32 });
                normals.extend_from_slice(&nrm);
                if has_uv {
                    let t = mesh.uvs[fi][k];
                    uv.extend_from_slice(&[t.x as f64, t.y as f64]);
                }
            }
        }
    }
    let layer_el = |name: &'static str, map: &str, reference: &str, mut extra: Vec<N>| {
        let mut kids = vec![
            n("Version", vec![V::I32(101)], vec![]),
            n("Name", vec![s("")], vec![]),
            n("MappingInformationType", vec![s(map)], vec![]),
            n("ReferenceInformationType", vec![s(reference)], vec![]),
        ];
        kids.append(&mut extra);
        n(name, vec![V::I32(0)], kids)
    };
    let mut kids = vec![
        n("GeometryVersion", vec![V::I32(124)], vec![]),
        n("Vertices", vec![V::F64A(verts)], vec![]),
        n("PolygonVertexIndex", vec![V::I32A(index)], vec![]),
        layer_el("LayerElementNormal", "ByPolygonVertex", "Direct", vec![n("Normals", vec![V::F64A(normals)], vec![])]),
    ];
    let mut layer = vec![
        n("Version", vec![V::I32(100)], vec![]),
        n("LayerElement", vec![], vec![n("Type", vec![s("LayerElementNormal")], vec![]), n("TypedIndex", vec![V::I32(0)], vec![])]),
    ];
    if has_uv {
        kids.push(layer_el("LayerElementUV", "ByPolygonVertex", "Direct", vec![n("UV", vec![V::F64A(uv)], vec![])]));
        layer.push(n("LayerElement", vec![], vec![n("Type", vec![s("LayerElementUV")], vec![]), n("TypedIndex", vec![V::I32(0)], vec![])]));
    }
    let mat_layer = if mat_count > 1 && mesh.has_face_materials() {
        let poly_mats: Vec<i32> = (0..mesh.faces.len())
            .map(|fi| {
                let s = mesh.face_material(fi) as usize;
                if s < mat_count { s as i32 } else { 0 }
            })
            .collect();
        layer_el("LayerElementMaterial", "ByPolygon", "IndexToDirect", vec![n("Materials", vec![V::I32A(poly_mats)], vec![])])
    } else {
        layer_el("LayerElementMaterial", "AllSame", "IndexToDirect", vec![n("Materials", vec![V::I32A(vec![0])], vec![])])
    };
    kids.push(mat_layer);
    layer.push(n("LayerElement", vec![], vec![n("Type", vec![s("LayerElementMaterial")], vec![]), n("TypedIndex", vec![V::I32(0)], vec![])]));
    kids.push(n("Layer", vec![V::I32(0)], layer));
    n("Geometry", vec![V::I64(id), oname(name, "Geometry"), s("Mesh")], kids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::fbx;
    use crate::io::scene_export::{build, ExportOptions, ExTexture};
    use crate::mesh::MeshRef;
    use crate::scene::{Camera, Light, LightKind, ObjKind, Object, Scene};

    fn export(s: &Scene, sel: &[u64], opts: &ExportOptions) -> Vec<u8> {
        write(&build(s, sel, opts, 1.0, &|_| None))
    }

    /// Vertex order is the importer's own (first use), so compare sorted.
    fn sorted(mut v: Vec<Vec3>) -> Vec<Vec3> {
        v.sort_by(|a, b| a.to_array().map(|x| (x * 1000.0).round()).partial_cmp(&b.to_array().map(|x| (x * 1000.0).round())).unwrap());
        v
    }

    fn world_verts(i: &crate::io::Imported) -> Vec<Vec3> {
        sorted(i.mesh.verts.iter().map(|&v| i.matrix.transform_point3(v)).collect())
    }

    fn scene_world_verts(s: &Scene, id: u64) -> Vec<Vec3> {
        let w = s.world_matrix(id);
        sorted(s.get(id).unwrap().mesh().unwrap().verts.iter().map(|&v| w.transform_point3(v)).collect())
    }

    fn sample() -> (Scene, u64, u64) {
        let mut s = Scene::default();
        let mut a = Object::new(0, "Base", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(2.0))));
        a.location = Vec3::new(1.0, 2.0, 3.0);
        a.rotation = Vec3::new(10.0, 20.0, 30.0);
        a.scale = Vec3::new(1.0, 2.0, 0.5);
        a.material.base_color = [0.25, 0.5, 0.75, 1.0];
        let a = s.add(a);
        let mut b = Object::new(0, "Child", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(1.0))));
        b.parent = Some(a);
        b.location = Vec3::new(0.0, 1.0, 0.0);
        b.rotation = Vec3::new(0.0, 0.0, 45.0);
        let b = s.add(b);
        (s, a, b)
    }

    #[test]
    fn roundtrip_through_the_importer_both_axes() {
        let (s, a, b) = sample();
        for up in [UpAxis::Y, UpAxis::Z] {
            let bytes = export(&s, &[], &ExportOptions { up, ..Default::default() });
            assert!(bytes.starts_with(b"Kaydara FBX Binary"));
            let list = fbx::read(&bytes, None, "x").expect("importer reads our file");
            assert_eq!(list.len(), 2);
            for (imp, id) in list.iter().zip([a, b]) {
                assert_eq!(imp.name, s.get(id).unwrap().name);
                let (got, want) = (world_verts(imp), scene_world_verts(&s, id));
                assert_eq!(got.len(), want.len());
                for (g, w) in got.iter().zip(&want) {
                    assert!((*g - *w).length() < 1e-3, "{up:?}: {g} vs {w}");
                }
                assert_eq!(imp.mesh.faces.len(), s.get(id).unwrap().mesh().unwrap().faces.len());
            }
            let c = list[0].color.expect("diffuse colour survives");
            assert!((c[0] - 0.25).abs() < 1e-4 && (c[2] - 0.75).abs() < 1e-4);
        }
    }

    #[test]
    fn scale_option_and_selection_only() {
        let (mut s, a, b) = sample();
        // A sheared world matrix (non-uniform parent, rotated child) cannot
        // be a plain TRS, so keep the parent uniform here.
        s.get_mut(a).unwrap().scale = Vec3::splat(1.5);
        let opts = ExportOptions { selection_only: true, scale: 100.0, up: UpAxis::Z, ..Default::default() };
        let list = fbx::read(&export(&s, &[b], &opts), None, "x").unwrap();
        assert_eq!(list.len(), 1);
        let want: Vec<Vec3> = scene_world_verts(&s, b).iter().map(|v| *v * 100.0).collect();
        let got = world_verts(&list[0]);
        assert_eq!(got.len(), want.len());
        for g in &got {
            assert!(want.iter().any(|w| (*g - *w).length() < 1e-2), "{g} not found");
        }
    }

    #[test]
    fn camera_light_animation_and_texture_are_written() {
        let (mut s, a, _) = sample();
        s.add(Object::new(0, "Cam", ObjKind::Camera(Camera { fov_deg: 40.0, near: 0.1, far: 50.0, dof: Default::default(), format: None })));
        s.add(Object::new(0, "Sun", ObjKind::Light(Light { kind: LightKind::Sun, color: [1.0; 3], power: 3.0, spot_angle: 45.0 })));
        let o = s.get_mut(a).unwrap();
        o.location.x = 0.0;
        o.key_props(&["location.0"], 1.0, crate::anim::Interp::Linear);
        o.location.x = 3.0;
        o.key_props(&["location.0"], 10.0, crate::anim::Interp::Linear);
        let tex = ExTexture { bytes: vec![0x89, b'P', b'N', b'G', 1, 2, 3], ext: "png" };
        let ex = build(&s, &[], &ExportOptions::default(), 1.0, &|_| Some(tex.clone()));
        let bytes = write(&ex);
        let find = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        assert!(find(b"AnimationCurveNode") && find(b"KeyValueFloat"));
        assert!(find(b"NodeAttribute") && find(b"FieldOfView") && find(b"LightType"));
        assert!(find(&tex.bytes), "texture is embedded");
        // Still a readable file for the importer (meshes only).
        assert_eq!(fbx::read(&bytes, None, "x").unwrap().len(), 2);
        // The curve has one key per baked frame.
        assert_eq!(ex.nodes[0].anim.len(), 10);
    }

    #[test]
    fn multi_material_by_polygon_roundtrips_through_fbx_importer() {
        let mut s = Scene::default();
        let mut cube = crate::primitives::cube(2.0);
        cube.assign_material_to_faces(&[2, 3], 1);
        cube.assign_material_to_faces(&[4, 5], 2);
        let mut obj = Object::new(0, "TriBox", ObjKind::Mesh(MeshRef::new(cube)));
        obj.material.base_color = [1.0, 0.0, 0.0, 1.0];
        obj.material.metallic = 0.2;
        obj.add_material_slot(crate::scene::Material { base_color: [0.0, 1.0, 0.0, 1.0], metallic: 0.5, ..Default::default() });
        obj.add_material_slot(crate::scene::Material { base_color: [0.0, 0.0, 1.0, 1.0], metallic: 0.9, ..Default::default() });
        s.add(obj);

        let bytes = export(&s, &[], &ExportOptions::default());
        assert!(bytes.windows(b"ByPolygon".len()).any(|w| w == b"ByPolygon"));

        // Legacy `fbx::read` splits into 3 parts with their distinct colours.
        let split = fbx::read(&bytes, None, "tri").unwrap();
        assert_eq!(split.len(), 3);
        assert!((split[0].color.unwrap()[0] - 1.0).abs() < 1e-4);
        assert!((split[1].color.unwrap()[1] - 1.0).abs() < 1e-4);
        assert!((split[2].color.unwrap()[2] - 1.0).abs() < 1e-4);

        // `fbx::read_nodes` & `fbx::read_exchange` preserve 1 merged mesh with 3 slots.
        let nodes = fbx::read_nodes(&bytes, None, "tri").unwrap();
        assert_eq!(nodes.len(), 1);
        let mut back = Scene::default();
        let ids = crate::io::add_to_scene(&mut back, nodes, Vec3::ZERO);
        let got = back.get(ids[0]).unwrap();
        assert_eq!(got.material_slot_count(), 3);
        assert!((got.material_at(0).base_color[0] - 1.0).abs() < 1e-4);
        assert!((got.material_at(1).base_color[1] - 1.0).abs() < 1e-4);
        assert!((got.material_at(2).base_color[2] - 1.0).abs() < 1e-4);
        assert!((got.material_at(2).metallic - 0.9).abs() < 1e-4);
        assert_eq!(got.mesh().unwrap().face_materials, vec![0, 0, 1, 1, 2, 2]);
    }
}
