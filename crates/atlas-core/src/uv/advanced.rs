//! Seam topology and bounded, matrix-free conformal least squares.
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
    fn uv_topology(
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
        let mut packed = Vec::with_capacity(islands.len());
        let mut fallback = 0;
        for isl in islands {
            if self.solve_lscm(&isl, &nodes) {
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

    fn solve_lscm(&mut self, isl: &[usize], nodes: &[Vec<usize>]) -> bool {
        let mut local: FastHashMap<usize, usize> =
            fast_map_with_capacity(isl.len().saturating_mul(2));
        for &fi in isl {
            for &n in &nodes[fi] {
                let next = local.len();
                local.entry(n).or_insert(next);
            }
        }
        let n = local.len();
        if !(3..=100_000).contains(&n) {
            return false;
        }
        let mut pos = vec![Vec3::ZERO; n];
        let mut tris: Vec<([usize; 3], [[f64; 2]; 3])> = Vec::with_capacity(isl.len() * 2);
        let mut edges: FastHashMap<(usize, usize), usize> =
            fast_map_with_capacity(isl.len().saturating_mul(2));
        for &fi in isl {
            let f = &self.faces[fi];
            let flen = f.len();
            for (k, &v) in f.iter().enumerate() {
                let Some(&p) = self.verts.get(v as usize) else {
                    return false;
                };
                if !p.is_finite() {
                    return false;
                }
                let a = local[&nodes[fi][k]];
                pos[a] = p;
                let kn = if k + 1 < flen { k + 1 } else { 0 };
                let b = local[&nodes[fi][kn]];
                *edges.entry((a.min(b), a.max(b))).or_default() += 1;
            }
            for k in 1..flen.saturating_sub(1) {
                let ids = [
                    local[&nodes[fi][0]],
                    local[&nodes[fi][k]],
                    local[&nodes[fi][k + 1]],
                ];
                let e = pos[ids[1]] - pos[ids[0]];
                let d = pos[ids[2]] - pos[ids[0]];
                let area = e.cross(d).length();
                if area < 1e-12 {
                    return false;
                }
                let elen = e.length();
                let inv_sqrt_area = 1.0 / area.sqrt();
                let q1 = Vec2::new(elen, 0.);
                let q2 = Vec2::new(d.dot(e / elen), area / elen);
                let w = [q2 - q1, -q2, q1].map(|v| {
                    let s = v * inv_sqrt_area;
                    [s.x as f64, s.y as f64]
                });
                tris.push((ids, w));
            }
        }
        let boundary: Vec<_> = edges
            .iter()
            .filter(|(_, c)| **c == 1)
            .flat_map(|(&(a, b), _)| [a, b])
            .collect();
        if boundary.len() < 2 || tris.is_empty() {
            return false;
        }
        let mut a = boundary[0];
        let mut b = a;
        for pass in 0..2 {
            let from = if pass == 0 { a } else { b };
            let p_from = pos[from];
            let far = *boundary
                .iter()
                .max_by(|&&i, &&j| {
                    pos[i]
                        .distance_squared(p_from)
                        .total_cmp(&pos[j].distance_squared(p_from))
                })
                .unwrap();
            if pass == 0 {
                b = far;
            } else {
                a = far;
            }
        }
        let dist = pos[a].distance(pos[b]) as f64;
        if dist < 1e-9 {
            return false;
        }
        let normal_into = |x: &[f64], out: &mut [f64]| {
            out.fill(0.0);
            for (ids, w) in &tris {
                let (mut re, mut im) = (0.0, 0.0);
                for j in 0..3 {
                    let i = 2 * ids[j];
                    let [c, d] = w[j];
                    re += c * x[i] - d * x[i + 1];
                    im += d * x[i] + c * x[i + 1];
                }
                for j in 0..3 {
                    let i = 2 * ids[j];
                    let [c, d] = w[j];
                    out[i] += c * re + d * im;
                    out[i + 1] += -d * re + c * im;
                }
            }
            out[2 * a] = 0.0;
            out[2 * a + 1] = 0.0;
            out[2 * b] = 0.0;
            out[2 * b + 1] = 0.0;
        };
        let dot = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(u, v)| u * v).sum::<f64>();
        let mut x = vec![0.0; 2 * n];
        x[2 * b] = dist;
        let mut r = vec![0.0; 2 * n];
        normal_into(&x, &mut r);
        for v in &mut r {
            *v = -*v;
        }
        let mut p = r.clone();
        let mut ap = vec![0.0; 2 * n];
        let mut rr = dot(&r, &r);
        let initial = rr;
        for _ in 0..(n * 4).clamp(64, 2000) {
            if rr <= initial * 1e-16 + 1e-24 {
                break;
            }
            normal_into(&p, &mut ap);
            let denom = dot(&p, &ap);
            if denom <= 1e-30 {
                break;
            }
            let alpha = rr / denom;
            let mut next = 0.0;
            for i in 0..x.len() {
                x[i] += alpha * p[i];
                let ri = r[i] - alpha * ap[i];
                r[i] = ri;
                next += ri * ri;
            }
            let beta = next / rr;
            for i in 0..p.len() {
                p[i] = r[i] + beta * p[i];
            }
            rr = next;
        }
        if rr > initial * 1e-8 + 1e-18 || x.iter().any(|v| !v.is_finite() || v.abs() > 1e15) {
            return false;
        }
        let mut orientation = 0f32;
        for (ids, _) in &tris {
            let uv = ids.map(|i| Vec2::new(x[2 * i] as f32, x[2 * i + 1] as f32));
            let cross = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]);
            if cross.abs() < 1e-12 || orientation * cross < 0.0 {
                return false;
            }
            orientation = cross.signum();
        }
        for &fi in isl {
            let uv = nodes[fi]
                .iter()
                .map(|n| {
                    let i = local[n];
                    Vec2::new(x[2 * i] as f32, -x[2 * i + 1] as f32)
                })
                .collect::<Vec<_>>();
            self.set_face_uvs_owned(fi, uv);
        }
        true
    }

    fn uv_areas(&self, fi: usize) -> (f32, f32) {
        let f = &self.faces[fi];
        let (mut a, mut b) = (0., 0.);
        if f.len() < 3 {
            return (0.0, 0.0);
        }
        let v0 = self.verts[f[0] as usize];
        let u0 = self.uv_corner(fi, 0);
        for k in 1..f.len() - 1 {
            a += (self.verts[f[k] as usize] - v0)
                .cross(self.verts[f[k + 1] as usize] - v0)
                .length()
                * 0.5;
            b += (self.uv_corner(fi, k) - u0)
                .perp_dot(self.uv_corner(fi, k + 1) - u0)
                .abs()
                * 0.5;
        }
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
        let mut failed = 0;
        for isl in islands {
            let (lo, size) = self.island_bbox(&isl);
            let area: f32 = isl.iter().map(|&fi| self.uv_areas(fi).1).sum();
            if !self.solve_lscm(&isl, &nodes) {
                failed += 1;
                continue;
            }
            let (al, az) = self.island_bbox(&isl);
            let aa: f32 = isl.iter().map(|&fi| self.uv_areas(fi).1).sum();
            let scale = (area / aa.max(1e-20)).sqrt();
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
        let (groups, _) = self.uv_topology(faces, false);
        self.pack_uv_groups(&groups, margin);
    }

    fn pack_uv_groups(&mut self, groups: &[Vec<usize>], margin: f32) {
        if groups.is_empty() {
            return;
        }
        let margin = if margin.is_finite() {
            margin.clamp(0., 0.1)
        } else {
            0.02
        };
        if self.uvs.len() != self.faces.len() {
            self.uvs.resize(self.faces.len(), Vec::new());
        }
        let mut boxes = Vec::with_capacity(groups.len());
        for isl in groups {
            let (a, b) = isl
                .iter()
                .map(|&fi| self.uv_areas(fi))
                .fold((0., 0.), |(a, b), (c, d)| (a + c, b + d));
            let sc = if b > 1e-12 { (a / b).sqrt() } else { 1. };
            let mut lo = Vec2::splat(f32::MAX);
            let mut hi = Vec2::splat(f32::MIN);
            let mut any = false;
            for &fi in isl {
                let flen = self.faces[fi].len();
                let u = &mut self.uvs[fi];
                u.resize(flen, Vec2::ZERO);
                for p in u.iter_mut() {
                    let q = if p.is_finite() { *p * sc } else { Vec2::ZERO };
                    *p = q;
                    lo = lo.min(q);
                    hi = hi.max(q);
                    any = true;
                }
            }
            boxes.push(if !any {
                (Vec2::ZERO, Vec2::splat(1e-6))
            } else {
                (lo, (hi - lo).max(Vec2::splat(1e-6)))
            });
        }
        // A square grid guarantees a normalized margin even for zero-area
        // pieces; one shared scale retains equal density across all cells.
        let cols = (groups.len() as f32).sqrt().ceil() as usize;
        let cell = 1. / cols as f32;
        let gap = margin.min(cell * 0.25);
        let max = boxes
            .iter()
            .map(|(_, s)| s.max_element())
            .fold(1e-6, f32::max);
        let scale = (cell - 2. * gap) / max;
        for (i, isl) in groups.iter().enumerate() {
            let origin = Vec2::new(
                (i % cols) as f32 * cell + gap,
                (i / cols) as f32 * cell + gap,
            );
            let box_lo = boxes[i].0;
            for &fi in isl {
                for p in &mut self.uvs[fi] {
                    *p = origin + (*p - box_lo) * scale;
                }
            }
        }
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
        let (_, s) = bbox(&m.uvs[0]);
        let (l, _) = bbox(&m.uvs[0]);
        let (r, _) = bbox(&m.uvs[1]);
        assert!(r.x - (l.x + s.x) >= 0.0399);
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
