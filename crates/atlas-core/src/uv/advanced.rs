//! Seam topology, SLIM/LSCM parameterization wiring, and Skyline UV packing.
use super::*;
use crate::mesh::{ekey, fast_map_with_capacity, FastHashMap};

fn root(p: &mut [usize], mut i: usize) -> usize {
    while p[i] != i {
        p[i] = p[p[i]];
        i = p[i];
    }
    i
}

impl Mesh {
    // Union corners only through manifold edges. Vertex identity alone would
    // weld the two sides of a slit back together.
    pub(crate) fn uv_topology(
        &self,
        faces: Option<&[usize]>,
        seams: bool,
    ) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
        let list = self.target_faces(faces);
        let mut nodes = vec![Vec::new(); self.faces.len()];
        let mut count = 0;
        let mut edges: FastHashMap<(u32, u32), Vec<(usize, usize)>> =
            fast_map_with_capacity(list.len().saturating_mul(2));
        let face_normals = if seams {
            let mut nrms = vec![Vec3::ZERO; self.faces.len()];
            for &fi in &list {
                nrms[fi] = self.face_normal(&self.faces[fi]);
            }
            Some(nrms)
        } else {
            None
        };
        for &fi in &list {
            let f = &self.faces[fi];
            let flen = f.len();
            nodes[fi] = (count..count + flen).collect();
            count += flen;
            for k in 0..flen {
                let next = if k + 1 < flen { f[k + 1] } else { f[0] };
                edges.entry(ekey(f[k], next)).or_default().push((fi, k));
            }
        }
        let mut parent: Vec<_> = (0..count).collect();
        let mut fp: Vec<_> = (0..self.faces.len()).collect();
        let seam_cos = 88f32.to_radians().cos();
        for (edge, owners) in edges {
            if owners.len() != 2 || (seams && self.seams.contains(&edge)) {
                continue;
            }
            let (a, k) = owners[0];
            let (b, l) = owners[1];
            if let Some(ref nrms) = face_normals {
                if nrms[a].dot(nrms[b]) < seam_cos {
                    continue;
                }
            }
            let fa = &self.faces[a];
            let fb = &self.faces[b];
            let k1 = if k + 1 < fa.len() { k + 1 } else { 0 };
            let l1 = if l + 1 < fb.len() { l + 1 } else { 0 };
            let pairs = if fa[k] == fb[l] && fa[k1] == fb[l1] {
                [(k, l), (k1, l1)]
            } else if fa[k] == fb[l1] && fa[k1] == fb[l] {
                [(k, l1), (k1, l)]
            } else {
                continue;
            };
            if !seams
                && pairs.iter().any(|&(ka, kb)| {
                    self.uv_corner(a, ka)
                        .distance_squared(self.uv_corner(b, kb))
                        > 1e-10
                })
            {
                continue;
            }
            for (ka, kb) in pairs {
                let ra = root(&mut parent, nodes[a][ka]);
                let rb = root(&mut parent, nodes[b][kb]);
                parent[ra] = rb;
            }
            let ra = root(&mut fp, a);
            let rb = root(&mut fp, b);
            fp[ra] = rb;
        }
        let mut groups = std::collections::BTreeMap::<_, Vec<usize>>::new();
        let mut labels: FastHashMap<usize, usize> = fast_map_with_capacity(count);
        for fi in list {
            groups.entry(root(&mut fp, fi)).or_default().push(fi);
            for n in &mut nodes[fi] {
                let r = root(&mut parent, *n);
                let next = labels.len();
                *n = *labels.entry(r).or_insert(next);
            }
        }
        (groups.into_values().collect(), nodes)
    }

    /// Returns the number of islands using the per-face fallback. Closed or
    /// singular pieces are deliberately split rather than silently collapsed.
    pub fn unwrap_seams(&mut self, faces: Option<&[usize]>, margin: f32) -> usize {
        let (islands, nodes) = self.uv_topology(faces, true);
        let cfg = slim::SlimConfig::default();
        let mut packed = Vec::with_capacity(islands.len());
        let mut fallback = 0;
        for isl in islands {
            if self.solve_slim_island(&isl, &nodes, false, cfg).is_some() {
                packed.push(isl);
            } else {
                fallback += 1;
                for fi in isl {
                    let uv = self.planar_face_uv(&self.faces[fi]);
                    self.set_face_uvs_owned(fi, uv);
                    packed.push(vec![fi]);
                }
            }
        }
        self.pack_uv_groups(&packed, margin);
        fallback
    }

    fn uv_areas(&self, fi: usize) -> (f32, f32) {
        let f = &self.faces[fi];
        let (mut a, mut b) = (0.0f32, 0.0f32);
        if f.len() < 3 {
            return (0.0, 0.0);
        }
        self.for_each_face_tri(f, |[i0, i1, i2]| {
            let v0 = self.verts[f[i0] as usize];
            a += (self.verts[f[i1] as usize] - v0)
                .cross(self.verts[f[i2] as usize] - v0)
                .length()
                * 0.5;
            let u0 = self.uv_corner(fi, i0);
            b += (self.uv_corner(fi, i1) - u0)
                .perp_dot(self.uv_corner(fi, i2) - u0)
                .abs()
                * 0.5;
        });
        (a, b)
    }

    fn island_bbox(&self, isl: &[usize]) -> (Vec2, Vec2) {
        let mut lo = Vec2::splat(f32::MAX);
        let mut hi = Vec2::splat(f32::MIN);
        let mut any = false;
        for &fi in isl {
            let n = self.faces[fi].len();
            if n == 0 {
                continue;
            }
            any = true;
            if let Some(u) = self.uvs.get(fi).filter(|u| u.len() == n) {
                for &q in u {
                    lo = lo.min(q);
                    hi = hi.max(q);
                }
            } else {
                for k in 0..n {
                    let q = self.uv_corner(fi, k);
                    lo = lo.min(q);
                    hi = hi.max(q);
                }
            }
        }
        if !any {
            (Vec2::ZERO, Vec2::splat(1e-6))
        } else {
            (lo, (hi - lo).max(Vec2::splat(1e-6)))
        }
    }

    pub fn relax_uv(&mut self, faces: Option<&[usize]>) -> usize {
        let (islands, nodes) = self.uv_topology(faces, false);
        let cfg = slim::SlimConfig::default();
        let mut failed = 0;
        for isl in islands {
            let (lo, size) = self.island_bbox(&isl);
            let area: f32 = isl.iter().map(|&fi| self.uv_areas(fi).1).sum();
            if self.solve_slim_island(&isl, &nodes, true, cfg).is_none() {
                failed += 1;
                continue;
            }
            let (al, az) = self.island_bbox(&isl);
            let aa: f32 = isl.iter().map(|&fi| self.uv_areas(fi).1).sum();
            let scale = if area > 1e-12 {
                (area / aa.max(1e-20)).sqrt()
            } else {
                1.0
            };
            let target_center = lo + size * 0.5;
            let src_center = al + az * 0.5;
            if self.uvs.len() != self.faces.len() {
                self.uvs.resize(self.faces.len(), Vec::new());
            }
            for fi in isl {
                let flen = self.faces[fi].len();
                let u = &mut self.uvs[fi];
                u.resize(flen, Vec2::ZERO);
                for p in u.iter_mut() {
                    *p = target_center + (*p - src_center) * scale;
                }
            }
        }
        failed
    }

    pub fn pack_uv(&mut self, faces: Option<&[usize]>, margin: f32) {
        let _ = self.pack_uv_metrics(faces, margin);
    }

    /// Pack UV islands with Skyline + Rotating Calipers and return packing metrics
    /// (including `bbox_utilization` and `island_count`).
    pub fn pack_uv_metrics(&mut self, faces: Option<&[usize]>, margin: f32) -> pack::PackMetrics {
        let (groups, _) = self.uv_topology(faces, false);
        pack::pack_mesh_islands(self, &groups, margin)
    }

    fn pack_uv_groups(&mut self, groups: &[Vec<usize>], margin: f32) {
        pack::pack_mesh_islands(self, groups, margin);
    }

    /// Automatically mark UV seams on edges sharper than `angle_deg` (dihedral angle
    /// between adjacent face normals). If no sharp edges exist on a closed mesh
    /// (e.g. a smooth sphere), adds a clean split seam along the X=center meridian
    /// so SLIM unwrap can open the surface into a distortion-free chart.
    pub fn auto_mark_seams(&mut self, angle_deg: f32) -> usize {
        let cos_limit = angle_deg.clamp(5.0, 179.0).to_radians().cos();
        let mut edge_faces: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for (fi, f) in self.faces.iter().enumerate() {
            let n = f.len();
            for k in 0..n {
                let a = f[k];
                let b = f[(k + 1) % n];
                let key = (a.min(b), a.max(b));
                edge_faces.entry(key).or_default().push(fi);
            }
        }
        let normals: Vec<Vec3> = self.faces.iter().map(|f| self.face_normal(f)).collect();
        let mut added = 0usize;
        let mut has_boundary = false;
        for (&edge, fs) in &edge_faces {
            if fs.len() == 1 {
                has_boundary = true;
            } else if fs.len() >= 2 {
                let d = normals[fs[0]].dot(normals[fs[1]]);
                if d < cos_limit && self.seams.insert(edge) {
                    added += 1;
                }
            }
        }
        // If the mesh is closed and smooth (no seams and no boundary), cut along the
        // plane passing through its centroid so SLIM has an open chart boundary.
        if self.seams.is_empty() && !has_boundary && !self.verts.is_empty() {
            let center = self
                .bounds()
                .map(|(lo, hi)| (lo + hi) * 0.5)
                .unwrap_or(Vec3::ZERO);
            for (&edge, fs) in &edge_faces {
                if fs.len() >= 2 {
                    let c0 = self.face_center(&self.faces[fs[0]]);
                    let c1 = self.face_center(&self.faces[fs[1]]);
                    if (c0.x < center.x) != (c1.x < center.x) && self.seams.insert(edge) {
                        added += 1;
                    }
                }
            }
        }
        added
    }

    /// Compute current UV space utilization (`0.0..=1.0` total triangle area inside
    /// the unit `[0, 1]^2` tile) and number of negatively oriented (flipped) UV tris.
    pub fn uv_efficiency(&self) -> (f32, usize) {
        if !self.has_uvs() || self.faces.is_empty() {
            return (0.0, 0);
        }
        let mut total_area = 0.0f64;
        let mut flipped = 0usize;
        for (fi, f) in self.faces.iter().enumerate() {
            if f.len() < 3 {
                continue;
            }
            self.for_each_face_tri(f, |[i0, i1, i2]| {
                let u0 = self.uv_corner(fi, i0);
                let u1 = self.uv_corner(fi, i1);
                let u2 = self.uv_corner(fi, i2);
                if u0.is_finite() && u1.is_finite() && u2.is_finite() {
                    let signed = (u1 - u0).perp_dot(u2 - u0) as f64 * 0.5;
                    if signed < -1e-9 {
                        flipped += 1;
                    }
                    total_area += signed.abs();
                }
            });
        }
        ((total_area as f32).clamp(0.0, 1.0), flipped)
    }

    /// Relative UV/model area; Unity's inspection metric (one is average).
    pub fn uv_stretch(&self) -> Vec<f32> {
        let areas: Vec<_> = (0..self.faces.len()).map(|fi| self.uv_areas(fi)).collect();
        let (a, b) = areas.iter().fold((0., 0.), |(a, b), (c, d)| (a + c, b + d));
        areas
            .iter()
            .map(|(c, d)| {
                if *c > 1e-12 && b > 1e-12 {
                    d * a / (c * b)
                } else {
                    1.
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cylinder() -> Mesh {
        let n = 16u32;
        let mut m = Mesh::default();
        for z in [0., 2.] {
            for i in 0..n {
                let t = i as f32 * TAU / n as f32;
                m.verts.push(Vec3::new(t.cos(), t.sin(), z));
            }
        }
        for i in 0..n {
            let j = (i + 1) % n;
            m.faces.push(vec![i, j, j + n, i + n]);
        }
        m.seams.insert((0, n));
        m
    }
    #[test]
    fn slit_cylinder_is_conformal_and_keeps_corner_cut() {
        let mut m = cylinder();
        assert_eq!(m.unwrap_seams(None, 0.02), 0);
        assert!(m.has_uvs());
        assert!(m.uv_corner(0, 0).distance(m.uv_corner(15, 1)) > 0.5);
        let ratios = m.uv_stretch();
        for r in ratios {
            assert!((r - 1.).abs() < 0.005, "{r}");
        }
        // A flattened polygonal cylinder is a rectangle with the real edge ratio.
        let u = &m.uvs[0];
        let ratio = u[1].distance(u[0]) / u[3].distance(u[0]);
        assert!((ratio - (PI / 16.).sin()).abs() < 0.002, "{ratio}");
        let before = m.uvs.clone();
        assert_eq!(m.relax_uv(None), 0);
        assert_eq!(m.uvs.len(), before.len());
    }
    #[test]
    fn disconnected_pack_has_margin_and_equal_density() {
        let mut m = Mesh {
            verts: vec![
                Vec3::ZERO,
                Vec3::X,
                Vec3::Y,
                Vec3::new(3., 0., 0.),
                Vec3::new(5., 0., 0.),
                Vec3::new(3., 2., 0.),
            ],
            faces: vec![vec![0, 1, 2], vec![3, 4, 5]],
            ..Mesh::default()
        };
        assert_eq!(m.unwrap_seams(None, 0.02), 0);
        let (a, b) = m.uv_areas(0);
        let (c, d) = m.uv_areas(1);
        assert!((b / a - d / c).abs() < 1e-5);
        let (l0, s0) = bbox(&m.uvs[0]);
        let (l1, s1) = bbox(&m.uvs[1]);
        let sep_x = (l1.x - (l0.x + s0.x)).max(l0.x - (l1.x + s1.x));
        let sep_y = (l1.y - (l0.y + s0.y)).max(l0.y - (l1.y + s1.y));
        assert!(sep_x.max(sep_y) >= 0.0399, "sep_x={sep_x}, sep_y={sep_y}");
        for u in m.uvs.iter().flatten() {
            assert!(u.min_element() >= 0.0199 && u.max_element() <= 0.9801);
        }
        assert_eq!(m.uv_stretch().len(), 2);
    }
    #[test]
    fn singular_closed_nonmanifold_are_bounded() {
        let mut m = crate::primitives::Primitive::UvSphere.build();
        m.seams.clear();
        m.unwrap_seams(None, 0.02);
        assert!(m.uvs.iter().flatten().all(|p| p.is_finite()));
        let mut m = Mesh {
            verts: vec![Vec3::ZERO; 3],
            faces: vec![vec![0, 1, 2]; 3],
            ..Mesh::default()
        };
        assert_eq!(m.unwrap_seams(None, f32::NAN), 3);
        assert!(m.uvs.iter().flatten().all(|p| p.is_finite()));
        let before = m.uvs.clone();
        assert_eq!(m.relax_uv(None), 3);
        assert_eq!(before, m.uvs);
    }
    #[test]
    fn conformal_corner_uvs_roundtrip_obj_and_glb() {
        use crate::io::{gltf, obj};
        let mut m = cylinder();
        m.unwrap_seams(None, 0.02);
        let text = obj::write(&[("Cylinder".into(), m.clone())]);
        let back = obj::read(&text, "Cylinder").unwrap();
        for (fi, u) in m.uvs.iter().enumerate() {
            for (k, p) in u.iter().enumerate() {
                assert!(p.distance(back[0].mesh.uv_corner(fi, k)) < 1e-5);
            }
        }
        let material = crate::scene::Material::default();
        let bytes = gltf::write_glb(&[gltf::ExportObject {
            name: "Cylinder",
            mesh: m.clone(),
            world: glam::Mat4::IDENTITY,
            material: &material,
            tex_base: None,
            tex_normal: None,
            tex_emit: None,
        }]);
        let back = gltf::read(&bytes, None).unwrap();
        for u in m.uvs.iter().flatten() {
            assert!(back[0]
                .mesh
                .uvs
                .iter()
                .flatten()
                .any(|v| v.distance(*u) < 1e-5));
        }
        assert!(back[0].mesh.has_uvs());
    }
    #[test]
    fn undo_and_scene_reopen_keep_seams_and_corner_uvs() {
        use crate::{history::History, scene::Scene};
        let mut scene = Scene::startup();
        let id = scene.objects[0].id;
        *scene.get_mut(id).unwrap().mesh_mut().unwrap() = cylinder();
        let before = scene.clone();
        let mut h = History::default();
        h.push(before.clone(), "UV");
        scene
            .get_mut(id)
            .unwrap()
            .mesh_mut()
            .unwrap()
            .unwrap_seams(None, 0.02);
        let loaded = Scene::from_json(&scene.to_json()).unwrap();
        assert_eq!(scene, loaded);
        let (back, _) = h.undo(&loaded).unwrap();
        assert_eq!(back, before);
        let (redo, _) = h.redo(&back).unwrap();
        assert_eq!(redo, loaded);
    }
}
