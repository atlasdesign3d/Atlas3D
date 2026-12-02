//! USD export: `.usda` (text) and `.usdz` (the same plus its textures in an
//! uncompressed zip with 64-byte aligned files, as AR viewers on iOS need).
//! Meshes, UsdPreviewSurface (PBR) materials with textures, hierarchy,
//! cameras, lights and transform animation (time samples).

use super::scene_export::{decompose, unwrap_degrees, unique_ident, ExKind, ExScene, ExTexture, UpAxis};
use crate::backup_import::crc32;
use crate::scene::LightKind;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

/// Text layer plus the texture files it points at (relative paths).
pub struct UsdPackage {
    pub usda: String,
    pub files: Vec<(String, Vec<u8>)>,
}

fn push_f(o: &mut String, v: f32) {
    super::push_f32_trimmed6(o, v);
}

fn push_vec3(o: &mut String, v: glam::Vec3) {
    o.push('(');
    push_f(o, v.x);
    o.push_str(", ");
    push_f(o, v.y);
    o.push_str(", ");
    push_f(o, v.z);
    o.push(')');
}

fn push_vec2(o: &mut String, v: glam::Vec2) {
    o.push('(');
    push_f(o, v.x);
    o.push_str(", ");
    push_f(o, v.y);
    o.push(')');
}

fn f(v: f32) -> String {
    let mut s = String::with_capacity(16);
    push_f(&mut s, v);
    s
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Build the layer. `stem` names the texture files.
pub fn build(scene: &ExScene, stem: &str) -> UsdPackage {
    let mut est = 1024usize;
    for n in &scene.nodes {
        if let ExKind::Mesh { mesh, .. } = &n.kind {
            let corners: usize = mesh.faces.iter().map(Vec::len).sum();
            est += mesh.verts.len() * 32 + corners * 36 + mesh.faces.len() * 4;
            if mesh.has_uvs() {
                est += corners * 22;
            }
        }
    }
    let mut o = String::with_capacity(est);
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let animated = scene.nodes.iter().any(|n| n.anim.len() > 1);
    let _ = writeln!(o, "#usda 1.0\n(");
    let _ = writeln!(o, "    defaultPrim = \"Root\"");
    let _ = writeln!(o, "    metersPerUnit = 1");
    let _ = writeln!(o, "    upAxis = \"{}\"", if scene.up == UpAxis::Y { "Y" } else { "Z" });
    let _ = writeln!(o, "    doc = \"Exported from ATLAS 3D\"");
    if animated {
        let _ = writeln!(o, "    startTimeCode = {}", scene.frame_start);
        let _ = writeln!(o, "    endTimeCode = {}", scene.frame_end);
        let _ = writeln!(o, "    timeCodesPerSecond = {}", f(scene.fps));
        let _ = writeln!(o, "    framesPerSecond = {}", f(scene.fps));
    }
    let _ = writeln!(o, ")\n\ndef Xform \"Root\"\n{{");

    // Materials first, under Root/Materials.
    let mut used = HashSet::new();
    let mat_names: Vec<String> = scene.materials.iter().map(|m| unique_ident(&m.name, &mut used)).collect();
    if !scene.materials.is_empty() {
        let _ = writeln!(o, "    def Scope \"Materials\"\n    {{");
        for (m, name) in scene.materials.iter().zip(&mat_names) {
            let base = format!("/Root/Materials/{name}");
            let mut tex = |t: &Option<ExTexture>, tag: &str| -> Option<String> {
                let t = t.as_ref()?;
                let file = format!("textures/{stem}_{name}_{tag}.{}", t.ext);
                files.push((file.clone(), t.bytes.clone()));
                Some(file)
            };
            let (bt, nt, et) = (tex(&m.base_tex, "base"), tex(&m.normal_tex, "normal"), tex(&m.emit_tex, "emit"));
            let _ = writeln!(o, "        def Material \"{name}\"\n        {{");
            let _ = writeln!(o, "            token outputs:surface.connect = <{base}/Surface.outputs:surface>");
            let _ = writeln!(o, "            def Shader \"Surface\"\n            {{");
            let _ = writeln!(o, "                uniform token info:id = \"UsdPreviewSurface\"");
            match &bt {
                Some(_) => {
                    let _ = writeln!(o, "                color3f inputs:diffuseColor.connect = <{base}/Base.outputs:rgb>");
                }
                None => {
                    o.push_str("                color3f inputs:diffuseColor = ");
                    push_vec3(&mut o, glam::Vec3::new(m.base_color[0], m.base_color[1], m.base_color[2]));
                    o.push('\n');
                }
            }
            match &et {
                Some(_) => {
                    let _ = writeln!(o, "                color3f inputs:emissiveColor.connect = <{base}/Emit.outputs:rgb>");
                }
                None if m.emission > 0.0 => {
                    let e = m.emission;
                    o.push_str("                color3f inputs:emissiveColor = ");
                    push_vec3(&mut o, glam::Vec3::new(m.base_color[0] * e, m.base_color[1] * e, m.base_color[2] * e));
                    o.push('\n');
                }
                None => {}
            }
            if nt.is_some() {
                let _ = writeln!(o, "                normal3f inputs:normal.connect = <{base}/Normal.outputs:rgb>");
            }
            let _ = writeln!(o, "                float inputs:metallic = {}", f(m.metallic));
            let _ = writeln!(o, "                float inputs:roughness = {}", f(m.roughness));
            if m.base_color[3] < 0.999 {
                let _ = writeln!(o, "                float inputs:opacity = {}", f(m.base_color[3]));
            }
            let _ = writeln!(o, "                token outputs:surface\n            }}");
            let _ = writeln!(o, "            def Shader \"UV\"\n            {{");
            let _ = writeln!(o, "                uniform token info:id = \"UsdPrimvarReader_float2\"");
            let _ = writeln!(o, "                token inputs:varname = \"st\"\n                float2 outputs:result\n            }}");
            for (tag, file, srgb) in [("Base", &bt, true), ("Emit", &et, true), ("Normal", &nt, false)] {
                let Some(file) = file else { continue };
                let _ = writeln!(o, "            def Shader \"{tag}\"\n            {{");
                let _ = writeln!(o, "                uniform token info:id = \"UsdUVTexture\"");
                let _ = writeln!(o, "                asset inputs:file = @{file}@");
                let _ = writeln!(o, "                float2 inputs:st.connect = <{base}/UV.outputs:result>");
                let _ = writeln!(o, "                token inputs:sourceColorSpace = \"{}\"", if srgb { "sRGB" } else { "raw" });
                if tag == "Normal" {
                    let _ = writeln!(o, "                float4 inputs:scale = (2, 2, 2, 1)\n                float4 inputs:bias = (-1, -1, -1, 0)");
                }
                let _ = writeln!(o, "                float3 outputs:rgb\n            }}");
            }
            let _ = writeln!(o, "        }}");
        }
        let _ = writeln!(o, "    }}");
    }

    // Names unique among siblings.
    let mut sibling_names: Vec<String> = Vec::with_capacity(scene.nodes.len());
    let mut used_by_parent: std::collections::HashMap<Option<usize>, HashSet<String>> = Default::default();
    used_by_parent.entry(None).or_default().insert("Materials".into());
    for n in &scene.nodes {
        let set = used_by_parent.entry(n.parent).or_default();
        sibling_names.push(unique_ident(&n.name, set));
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); scene.nodes.len()];
    let mut roots = Vec::new();
    for (i, n) in scene.nodes.iter().enumerate() {
        match n.parent {
            Some(p) => children[p].push(i),
            None => roots.push(i),
        }
    }
    for r in roots {
        write_node(&mut o, scene, r, &children, &sibling_names, &mat_names, 1);
    }
    let _ = writeln!(o, "}}");
    UsdPackage { usda: o, files }
}

fn write_node(o: &mut String, scene: &ExScene, i: usize, children: &[Vec<usize>], names: &[String], mats: &[String], depth: usize) {
    let node = &scene.nodes[i];
    let pad = "    ".repeat(depth);
    let ty = match &node.kind {
        ExKind::Mesh { .. } => "Mesh",
        ExKind::Camera(_) => "Camera",
        ExKind::Light(l) => match l.kind {
            LightKind::Sun => "DistantLight",
            _ => "SphereLight",
        },
        ExKind::Empty => "Xform",
    };
    let bind = matches!(node.kind, ExKind::Mesh { .. });
    let mut apis: Vec<&str> = Vec::new();
    if bind {
        apis.push("MaterialBindingAPI");
    }
    if matches!(&node.kind, ExKind::Light(l) if l.kind == LightKind::Spot) {
        apis.push("ShapingAPI");
    }
    if apis.is_empty() {
        let _ = writeln!(o, "{pad}def {ty} \"{}\"\n{pad}{{", names[i]);
    } else {
        let list: Vec<String> = apis.iter().map(|a| quote(a)).collect();
        let _ = writeln!(o, "{pad}def {ty} \"{}\" (\n{pad}    prepend apiSchemas = [{}]\n{pad})\n{pad}{{", names[i], list.join(", "));
    }
    let p2 = format!("{pad}    ");
    // Transform: translate / rotateXYZ / scale, with time samples if animated.
    let (t, r, sc) = decompose(node.local);
    let moving = node.anim.len() > 1;
    if moving {
        let parts: Vec<_> = node.anim.iter().map(|k| decompose(k.local)).collect();
        let mut rots: Vec<glam::Vec3> = parts.iter().map(|x| x.1).collect();
        unwrap_degrees(&mut rots);
        let write_samples = |o: &mut String, label: &str, vals: &mut dyn Iterator<Item = glam::Vec3>| {
            o.push_str(&p2);
            o.push_str(label);
            o.push_str(" = {\n");
            for (k, v) in node.anim.iter().zip(vals) {
                o.push_str(&p2);
                o.push_str("    ");
                push_f(o, k.frame);
                o.push_str(": ");
                push_vec3(o, v);
                o.push_str(",\n");
            }
            o.push_str(&p2);
            o.push_str("}\n");
        };
        write_samples(o, "double3 xformOp:translate.timeSamples", &mut parts.iter().map(|x| x.0));
        write_samples(o, "float3 xformOp:rotateXYZ.timeSamples", &mut rots.into_iter());
        write_samples(o, "float3 xformOp:scale.timeSamples", &mut parts.iter().map(|x| x.2));
    } else {
        o.push_str(&p2);
        o.push_str("double3 xformOp:translate = ");
        push_vec3(o, t);
        o.push('\n');
        o.push_str(&p2);
        o.push_str("float3 xformOp:rotateXYZ = ");
        push_vec3(o, r);
        o.push('\n');
        o.push_str(&p2);
        o.push_str("float3 xformOp:scale = ");
        push_vec3(o, sc);
        o.push('\n');
    }
    let _ = writeln!(o, "{p2}uniform token[] xformOpOrder = [\"xformOp:translate\", \"xformOp:rotateXYZ\", \"xformOp:scale\"]");
    match &node.kind {
        ExKind::Mesh { mesh, material, extra_materials } => {
            let _ = writeln!(o, "{p2}rel material:binding = </Root/Materials/{}>", mats[*material]);
            o.push_str(&p2);
            o.push_str("point3f[] points = [");
            for (vi, &v) in mesh.verts.iter().enumerate() {
                if vi > 0 {
                    o.push_str(", ");
                }
                push_vec3(o, v);
            }
            o.push_str("]\n");

            o.push_str(&p2);
            o.push_str("int[] faceVertexCounts = [");
            for (fi, fc) in mesh.faces.iter().enumerate() {
                if fi > 0 {
                    o.push_str(", ");
                }
                super::push_usize(o, fc.len());
            }
            o.push_str("]\n");

            o.push_str(&p2);
            o.push_str("int[] faceVertexIndices = [");
            let mut first = true;
            for fc in &mesh.faces {
                for &v in fc {
                    if !first {
                        o.push_str(", ");
                    }
                    first = false;
                    super::push_usize(o, v as usize);
                }
            }
            o.push_str("]\n");

            let _ = writeln!(o, "{p2}uniform token subdivisionScheme = \"none\"");
            o.push_str(&p2);
            o.push_str("normal3f[] normals = [");
            if mesh.smooth {
                let vn = mesh.vertex_normals();
                for (vi, &v) in vn.iter().enumerate() {
                    if vi > 0 {
                        o.push_str(", ");
                    }
                    push_vec3(o, v);
                }
                let _ = writeln!(o, "] (\n{p2}    interpolation = \"vertex\"\n{p2})");
            } else {
                let mut first_n = true;
                let mut nstr = String::with_capacity(32);
                for fc in &mesh.faces {
                    nstr.clear();
                    push_vec3(&mut nstr, mesh.face_normal(fc));
                    for _ in 0..fc.len() {
                        if !first_n {
                            o.push_str(", ");
                        }
                        first_n = false;
                        o.push_str(&nstr);
                    }
                }
                let _ = writeln!(o, "] (\n{p2}    interpolation = \"faceVarying\"\n{p2})");
            }
            if mesh.uvs.len() == mesh.faces.len() && mesh.uvs.iter().zip(&mesh.faces).all(|(u, fc)| u.len() == fc.len()) {
                o.push_str(&p2);
                o.push_str("texCoord2f[] primvars:st = [");
                let mut first_u = true;
                for uv_face in &mesh.uvs {
                    for &t in uv_face {
                        if !first_u {
                            o.push_str(", ");
                        }
                        first_u = false;
                        push_vec2(o, t);
                    }
                }
                let _ = writeln!(o, "] (\n{p2}    interpolation = \"faceVarying\"\n{p2})");
            }
            if mesh.has_face_materials() && !extra_materials.is_empty() {
                let slot_count = 1 + extra_materials.len();
                let mut by_slot: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
                for fi in 0..mesh.faces.len() {
                    let raw = mesh.face_material(fi) as usize;
                    let slot = if raw < slot_count { raw } else { 0 };
                    by_slot.entry(slot).or_default().push(fi);
                }
                if by_slot.len() > 1 {
                    let _ = writeln!(o, "{p2}uniform token subset:materialBind:familyType = \"partition\"");
                    let mut used_subsets: HashSet<String> = children[i].iter().map(|&c| names[c].clone()).collect();
                    let p3 = format!("{p2}    ");
                    for (slot, face_ids) in by_slot {
                        let mat_idx = if slot == 0 { *material } else { extra_materials[slot - 1] };
                        let sname = unique_ident(&format!("mat_slot_{slot}"), &mut used_subsets);
                        let _ = writeln!(o, "{p2}def GeomSubset \"{sname}\" (\n{p3}prepend apiSchemas = [\"MaterialBindingAPI\"]\n{p2})\n{p2}{{");
                        let _ = writeln!(o, "{p3}uniform token elementType = \"face\"");
                        let _ = writeln!(o, "{p3}uniform token familyName = \"materialBind\"");
                        o.push_str(&p3);
                        o.push_str("int[] indices = [");
                        for (k, &fi) in face_ids.iter().enumerate() {
                            if k > 0 {
                                o.push_str(", ");
                            }
                            super::push_usize(o, fi);
                        }
                        o.push_str("]\n");
                        let _ = writeln!(o, "{p3}rel material:binding = </Root/Materials/{}>", mats[mat_idx]);
                        let _ = writeln!(o, "{p2}}}");
                    }
                }
            }
        }
        ExKind::Camera(c) => {
            // Blender-style: the field of view is across a 36 mm sensor.
            let h = 36.0f32;
            let focal = h / 2.0 / (c.fov_deg.to_radians() / 2.0).tan().max(1e-4);
            let _ = writeln!(o, "{p2}token projection = \"perspective\"");
            let _ = writeln!(o, "{p2}float focalLength = {}", f(focal));
            let _ = writeln!(o, "{p2}float horizontalAperture = {}", f(h));
            let _ = writeln!(o, "{p2}float verticalAperture = {}", f(h / scene.aspect.max(1e-3)));
            let _ = writeln!(o, "{p2}float2 clippingRange = ({}, {})", f(c.near), f(c.far));
        }
        ExKind::Light(l) => {
            o.push_str(&p2);
            o.push_str("color3f inputs:color = ");
            push_vec3(o, glam::Vec3::new(l.color[0], l.color[1], l.color[2]));
            o.push('\n');
            match l.kind {
                LightKind::Sun => {
                    let _ = writeln!(o, "{p2}float inputs:intensity = {}", f(l.power));
                }
                kind => {
                    // Watts to a UsdLux intensity (approximate).
                    let _ = writeln!(o, "{p2}float inputs:intensity = {}", f(l.power / (4.0 * std::f32::consts::PI * std::f32::consts::PI)));
                    let _ = writeln!(o, "{p2}float inputs:radius = 0.1");
                    if kind == LightKind::Spot {
                        let _ = writeln!(o, "{p2}float inputs:shaping:cone:angle = {}", f(l.spot_angle / 2.0));
                    }
                }
            }
        }
        ExKind::Empty => {}
    }
    for &c in &children[i] {
        write_node(o, scene, c, children, names, mats, depth + 1);
    }
    let _ = writeln!(o, "{pad}}}");
}

// ---------------------------------------------------------------- usdz

/// An uncompressed zip whose file data starts on 64-byte boundaries (the
/// usdz rule): the local-header "extra" field is padded to get there.
pub fn zip_usdz(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut data_est = 22usize;
    let mut cd_est = 0usize;
    for (name, data) in entries {
        data_est += 30 + name.len() + 68 + data.len();
        cd_est += 46 + name.len();
    }
    let mut out: Vec<u8> = Vec::with_capacity(data_est + cd_est);
    let mut central: Vec<u8> = Vec::with_capacity(cd_est);
    for (name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let nb = name.as_bytes();
        let fixed = 30 + nb.len();
        let mut pad = (64 - (out.len() + fixed) % 64) % 64;
        if pad > 0 && pad < 4 {
            pad += 64; // an extra field needs at least its 4-byte header
        }
        let len = data.len() as u32;
        let mut lh = [0u8; 30];
        lh[0..4].copy_from_slice(&0x0403_4b50u32.to_le_bytes());
        lh[4..6].copy_from_slice(&20u16.to_le_bytes());
        lh[12..14].copy_from_slice(&0x21u16.to_le_bytes());
        lh[14..18].copy_from_slice(&crc.to_le_bytes());
        lh[18..22].copy_from_slice(&len.to_le_bytes());
        lh[22..26].copy_from_slice(&len.to_le_bytes());
        lh[26..28].copy_from_slice(&(nb.len() as u16).to_le_bytes());
        lh[28..30].copy_from_slice(&(pad as u16).to_le_bytes());
        out.extend_from_slice(&lh);
        out.extend_from_slice(nb);
        if pad > 0 {
            out.extend_from_slice(&0x1986u16.to_le_bytes());
            out.extend_from_slice(&((pad - 4) as u16).to_le_bytes());
            out.resize(out.len() + pad - 4, 0);
        }
        debug_assert_eq!(out.len() % 64, 0);
        out.extend_from_slice(data);

        let mut ch = [0u8; 46];
        ch[0..4].copy_from_slice(&0x0201_4b50u32.to_le_bytes());
        ch[4..6].copy_from_slice(&20u16.to_le_bytes());
        ch[6..8].copy_from_slice(&20u16.to_le_bytes());
        ch[14..16].copy_from_slice(&0x21u16.to_le_bytes());
        ch[16..20].copy_from_slice(&crc.to_le_bytes());
        ch[20..24].copy_from_slice(&len.to_le_bytes());
        ch[24..28].copy_from_slice(&len.to_le_bytes());
        ch[28..30].copy_from_slice(&(nb.len() as u16).to_le_bytes());
        ch[42..46].copy_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(&ch);
        central.extend_from_slice(nb);
    }
    let cd_at = out.len() as u32;
    out.extend_from_slice(&central);
    let mut eocd = [0u8; 22];
    eocd[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
    eocd[8..10].copy_from_slice(&(entries.len() as u16).to_le_bytes());
    eocd[10..12].copy_from_slice(&(entries.len() as u16).to_le_bytes());
    eocd[12..16].copy_from_slice(&(central.len() as u32).to_le_bytes());
    eocd[16..20].copy_from_slice(&cd_at.to_le_bytes());
    out.extend_from_slice(&eocd);
    out
}

/// The `.usdz` bytes: the layer first, then the textures.
pub fn write_usdz(scene: &ExScene, stem: &str) -> Vec<u8> {
    let pkg = build(scene, stem);
    let mut entries = vec![(format!("{stem}.usda"), pkg.usda.into_bytes())];
    entries.extend(pkg.files);
    zip_usdz(&entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::scene_export::{build as build_scene, ExportOptions};
    use crate::mesh::MeshRef;
    use crate::scene::{Camera, Light, ObjKind, Object, Scene};
    use glam::Vec3;

    fn sample() -> Scene {
        let mut s = Scene::default();
        let mut a = Object::new(0, "My Cube", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(2.0))));
        a.material.metallic = 0.7;
        let a = s.add(a);
        let mut b = Object::new(0, "Child", ObjKind::Mesh(MeshRef::new(crate::primitives::cube(1.0))));
        b.parent = Some(a);
        b.location = Vec3::new(0.0, 0.0, 2.0);
        s.add(b);
        s.add(Object::new(0, "Cam", ObjKind::Camera(Camera { fov_deg: 40.0, near: 0.1, far: 50.0, dof: Default::default(), format: None })));
        s.add(Object::new(0, "Lamp", ObjKind::Light(Light { kind: crate::scene::LightKind::Spot, color: [1.0, 0.9, 0.8], power: 500.0, spot_angle: 60.0 })));
        s
    }

    fn tex() -> ExTexture {
        ExTexture { bytes: (0..200u8).collect(), ext: "png" }
    }

    #[test]
    fn usda_has_hierarchy_materials_and_axis() {
        let s = sample();
        let ex = build_scene(&s, &[], &ExportOptions { up: UpAxis::Z, ..Default::default() }, 1.0, &|_| None);
        let u = build(&ex, "model").usda;
        assert!(u.starts_with("#usda 1.0"));
        assert!(u.contains("upAxis = \"Z\"") && u.contains("defaultPrim = \"Root\""));
        assert!(u.contains("def Mesh \"My_Cube\"") && u.contains("def Mesh \"Child\""));
        assert!(u.contains("def Camera \"Cam\"") && u.contains("def SphereLight \"Lamp\""));
        assert!(u.contains("UsdPreviewSurface") && u.contains("float inputs:metallic = 0.7"));
        assert!(u.contains("rel material:binding = </Root/Materials/My_Cube_mat>"));
        // The child is nested inside its parent.
        let parent_at = u.find("def Mesh \"My_Cube\"").unwrap();
        let child_at = u.find("def Mesh \"Child\"").unwrap();
        let cam_at = u.find("def Camera").unwrap();
        assert!(parent_at < child_at && child_at < cam_at);
        assert!(u.contains("xformOp:translate = (0, 0, 2)"));
        let y = build(&build_scene(&s, &[], &ExportOptions::default(), 1.0, &|_| None), "m").usda;
        assert!(y.contains("upAxis = \"Y\""));
        // Braces balance.
        assert_eq!(u.matches('{').count(), u.matches('}').count());
    }

    #[test]
    fn animation_writes_time_samples() {
        let mut s = sample();
        let o = s.objects.first_mut().unwrap();
        o.key_props(&["location.0"], 1.0, crate::anim::Interp::Linear);
        o.location.x = 5.0;
        o.key_props(&["location.0"], 4.0, crate::anim::Interp::Linear);
        let ex = build_scene(&s, &[], &ExportOptions { up: UpAxis::Z, ..Default::default() }, 1.0, &|_| None);
        let u = build(&ex, "m").usda;
        assert!(u.contains("xformOp:translate.timeSamples"));
        assert!(u.contains("startTimeCode = 1") && u.contains("timeCodesPerSecond = 24"));
        assert!(u.contains("4: (5, 0, 0)"));
    }

    #[test]
    fn textures_become_files_and_usdz_is_aligned_and_stored() {
        let s = sample();
        let ex = build_scene(&s, &[], &ExportOptions::default(), 1.0, &|slot| if slot.empty() { None } else { Some(tex()) });
        // Slots are empty by default: no textures, just the layer.
        assert!(build(&ex, "m").files.is_empty());
        let mut with = build_scene(&s, &[], &ExportOptions::default(), 1.0, &|_| None);
        with.materials[0].base_tex = Some(tex());
        let pkg = build(&with, "m");
        assert_eq!(pkg.files.len(), 1);
        assert!(pkg.usda.contains("@textures/m_My_Cube_mat_base.png@") && pkg.usda.contains("UsdUVTexture"));

        let z = write_usdz(&with, "m");
        // Walk the local headers: stored, 64-byte aligned data, valid CRC.
        let (mut at, mut found) = (0usize, Vec::new());
        while z[at..at + 4] == 0x0403_4b50u32.to_le_bytes() {
            let u16at = |o: usize| u16::from_le_bytes([z[at + o], z[at + o + 1]]) as usize;
            let u32at = |o: usize| u32::from_le_bytes(z[at + o..at + o + 4].try_into().unwrap());
            assert_eq!(u16at(8), 0, "stored, not deflated");
            let (n, x, len) = (u16at(26), u16at(28), u32at(22) as usize);
            let data = at + 30 + n + x;
            assert_eq!(data % 64, 0, "data aligned");
            let name = String::from_utf8(z[at + 30..at + 30 + n].to_vec()).unwrap();
            assert_eq!(crc32(&z[data..data + len]), u32at(14));
            found.push(name);
            at = data + len;
        }
        assert_eq!(found, vec!["m.usda".to_string(), "textures/m_My_Cube_mat_base.png".to_string()]);
        assert_eq!(z[at..at + 4], 0x0201_4b50u32.to_le_bytes(), "central directory follows");
        assert_eq!(z[z.len() - 22..z.len() - 18], 0x0605_4b50u32.to_le_bytes());
    }

    #[test]
    fn crc_matches_known_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn multi_material_emits_geom_subsets_and_distinct_materials() {
        let mut s = Scene::default();
        let mut cube = crate::primitives::cube(2.0);
        cube.assign_material_to_faces(&[2, 3], 1);
        cube.assign_material_to_faces(&[4, 5], 2);
        let mut obj = Object::new(0, "MultiBox", ObjKind::Mesh(MeshRef::new(cube)));
        obj.material.base_color = [1.0, 0.0, 0.0, 1.0];
        obj.material.metallic = 0.2;
        obj.add_material_slot(crate::scene::Material { base_color: [0.0, 1.0, 0.0, 1.0], metallic: 0.5, ..Default::default() });
        obj.add_material_slot(crate::scene::Material { base_color: [0.0, 0.0, 1.0, 1.0], metallic: 0.9, ..Default::default() });
        s.add(obj);

        let ex = build_scene(&s, &[], &ExportOptions { up: UpAxis::Z, ..Default::default() }, 1.0, &|_| None);
        let u = build(&ex, "multi").usda;
        assert!(u.contains("def Material \"MultiBox_mat\""));
        assert!(u.contains("def Material \"MultiBox_mat_1\""));
        assert!(u.contains("def Material \"MultiBox_mat_2\""));
        assert!(u.contains("uniform token subset:materialBind:familyType = \"partition\""));
        assert!(u.contains("def GeomSubset \"mat_slot_0\""));
        assert!(u.contains("def GeomSubset \"mat_slot_1\""));
        assert!(u.contains("def GeomSubset \"mat_slot_2\""));
        assert!(u.contains("uniform token elementType = \"face\""));
        assert!(u.contains("uniform token familyName = \"materialBind\""));
        assert!(u.contains("int[] indices = [0, 1]"));
        assert!(u.contains("int[] indices = [2, 3]"));
        assert!(u.contains("int[] indices = [4, 5]"));
        assert!(u.contains("rel material:binding = </Root/Materials/MultiBox_mat>"));
        assert!(u.contains("rel material:binding = </Root/Materials/MultiBox_mat_1>"));
        assert!(u.contains("rel material:binding = </Root/Materials/MultiBox_mat_2>"));
        assert_eq!(u.matches('{').count(), u.matches('}').count());
    }
}
