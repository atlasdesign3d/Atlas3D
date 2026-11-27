//! Seam topology and bounded, matrix-free conformal least squares.
use super::*;
use crate::mesh::ekey;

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
        let mut edges = HashMap::<_, Vec<(usize, usize)>>::new();
        for &fi in &list {
            nodes[fi] = (count..count + self.faces[fi].len()).collect();
            count += self.faces[fi].len();
            for k in 0..self.faces[fi].len() {
                let f = &self.faces[fi];
                edges
                    .entry(ekey(f[k], f[(k + 1) % f.len()]))
                    .or_default()
                    .push((fi, k));
            }
        }
        let mut parent: Vec<_> = (0..count).collect();
        let mut fp: Vec<_> = (0..self.faces.len()).collect();
        for (edge, owners) in edges {
            if owners.len() != 2 || (seams && self.seams.contains(&edge)) {
                continue;
            }
            let (a, k) = owners[0];
            let (b, l) = owners[1];
            if seams
                && self
                    .face_normal(&self.faces[a])
                    .dot(self.face_normal(&self.faces[b]))
                    < 88f32.to_radians().cos()
            {
                continue;
            }
            let pairs: Vec<_> = [k, (k + 1) % self.faces[a].len()]
                .iter()
                .filter_map(|&ka| {
                    [l, (l + 1) % self.faces[b].len()]
                        .iter()
                        .find(|&&kb| self.faces[a][ka] == self.faces[b][kb])
                        .map(|&kb| (ka, kb))
                })
                .collect();
            if pairs.len() != 2
                || (!seams
                    && pairs.iter().any(|&(ka, kb)| {
                        self.uv_corner(a, ka)
                            .distance_squared(self.uv_corner(b, kb))
                            > 1e-10
                    }))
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
        let mut labels = HashMap::new();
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
        let mut packed = Vec::new();
        let mut fallback = 0;
        for isl in islands {
            if self.solve_lscm(&isl, &nodes) {
                packed.push(isl);
            } else {
                fallback += 1;
                for fi in isl {
                    let uv = self.planar_face_uv(&self.faces[fi]);
                    self.set_face_uvs(fi, &uv);
                    packed.push(vec![fi]);
                }
            }
        }
        self.pack_uv_groups(&packed, margin);
        fallback
    }

    fn solve_lscm(&mut self, isl: &[usize], nodes: &[Vec<usize>]) -> bool {
        let mut local = HashMap::new();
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
        let mut tris = Vec::new();
        let mut edges = HashMap::<_, usize>::new();
        for &fi in isl {
            let f = &self.faces[fi];
            for (k, &v) in f.iter().enumerate() {
                let Some(&p) = self.verts.get(v as usize) else {
                    return false;
                };
                if !p.is_finite() {
                    return false;
                }
                pos[local[&nodes[fi][k]]] = p;
                let a = local[&nodes[fi][k]];
                let b = local[&nodes[fi][(k + 1) % f.len()]];
                *edges.entry((a.min(b), a.max(b))).or_default() += 1;
            }
            for k in 1..f.len().saturating_sub(1) {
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
                let q1 = Vec2::new(e.length(), 0.);
                let q2 = Vec2::new(d.dot(e.normalize()), area / e.length());
                let w = [q2 - q1, -q2, q1].map(|v| v / area.sqrt());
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
            let far = *boundary
                .iter()
                .max_by(|&&i, &&j| {
                    pos[i]
                        .distance_squared(pos[from])
                        .total_cmp(&pos[j].distance_squared(pos[from]))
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
        let fixed = |i: usize| i / 2 == a || i / 2 == b;
        let normal = |x: &[f64]| {
            let mut out = vec![0.; 2 * n];
            for (ids, w) in &tris {
                let (mut re, mut im) = (0., 0.);
                for j in 0..3 {
                    let i = 2 * ids[j];
                    let (c, d) = (w[j].x as f64, w[j].y as f64);
                    re += c * x[i] - d * x[i + 1];
                    im += d * x[i] + c * x[i + 1];
                }
                for j in 0..3 {
                    let i = 2 * ids[j];
                    let (c, d) = (w[j].x as f64, w[j].y as f64);
                    out[i] += c * re + d * im;
                    out[i + 1] += -d * re + c * im;
                }
            }
            for (i, v) in out.iter_mut().enumerate() {
                if fixed(i) {
                    *v = 0.;
                }
            }
            out
        };
        let dot = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(a, b)| a * b).sum::<f64>();
        let mut x = vec![0.; 2 * n];
        x[2 * b] = dist;
        let mut r: Vec<_> = normal(&x).iter().map(|v| -v).collect();
        let mut p = r.clone();
        let mut rr = dot(&r, &r);
        let initial = rr;
        for _ in 0..(n * 4).clamp(64, 2000) {
            if rr <= initial * 1e-16 + 1e-24 {
                break;
            }
            let ap = normal(&p);
            let denom = dot(&p, &ap);
            if denom <= 1e-30 {
                break;
            }
            let alpha = rr / denom;
            for i in 0..x.len() {
                x[i] += alpha * p[i];
                r[i] -= alpha * ap[i];
            }
            let next = dot(&r, &r);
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
            self.set_face_uvs(fi, &uv);
        }
        true
    }

    fn uv_areas(&self, fi: usize) -> (f32, f32) {
        let f = &self.faces[fi];
        let (mut a, mut b) = (0., 0.);
        for k in 1..f.len().saturating_sub(1) {
            a += (self.verts[f[k] as usize] - self.verts[f[0] as usize])
                .cross(self.verts[f[k + 1] as usize] - self.verts[f[0] as usize])
                .length()
                * 0.5;
            b += (self.uv_corner(fi, k) - self.uv_corner(fi, 0))
                .perp_dot(self.uv_corner(fi, k + 1) - self.uv_corner(fi, 0))
                .abs()
                * 0.5;
        }
        (a, b)
    }

    pub fn relax_uv(&mut self, faces: Option<&[usize]>) -> usize {
        let (islands, nodes) = self.uv_topology(faces, false);
        let mut failed = 0;
        for isl in islands {
            let before: Vec<_> = isl.iter().flat_map(|&fi| self.face_uvs(fi)).collect();
            let (lo, size) = bbox(&before);
            let area: f32 = isl.iter().map(|&fi| self.uv_areas(fi).1).sum();
            if !self.solve_lscm(&isl, &nodes) {
                failed += 1;
                continue;
            }
            let after: Vec<_> = isl.iter().flat_map(|&fi| self.face_uvs(fi)).collect();
            let (al, az) = bbox(&after);
            let aa: f32 = isl.iter().map(|&fi| self.uv_areas(fi).1).sum();
            let scale = (area / aa.max(1e-20)).sqrt();
            for fi in isl {
                let u = self
                    .face_uvs(fi)
                    .iter()
                    .map(|p| lo + size * 0.5 + (*p - al - az * 0.5) * scale)
                    .collect::<Vec<_>>();
                self.set_face_uvs(fi, &u);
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
        let mut boxes = Vec::new();
        for isl in groups {
            let (a, b) = isl
                .iter()
                .map(|&fi| self.uv_areas(fi))
                .fold((0., 0.), |(a, b), (c, d)| (a + c, b + d));
            let sc = if b > 1e-12 { (a / b).sqrt() } else { 1. };
            for &fi in isl {
                let u = self
                    .face_uvs(fi)
                    .iter()
                    .map(|p| if p.is_finite() { *p * sc } else { Vec2::ZERO })
                    .collect::<Vec<_>>();
                self.set_face_uvs(fi, &u);
            }
            let pts: Vec<_> = isl.iter().flat_map(|&fi| self.face_uvs(fi)).collect();
            boxes.push(if pts.is_empty() {
                (Vec2::ZERO, Vec2::splat(1e-6))
            } else {
                bbox(&pts)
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
            for &fi in isl {
                let u = self
                    .face_uvs(fi)
                    .iter()
                    .map(|p| origin + (*p - boxes[i].0) * scale)
                    .collect::<Vec<_>>();
                self.set_face_uvs(fi, &u);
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
