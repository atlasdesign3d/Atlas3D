//! Persistent subdivision levels; coarse edits propagate as subdivision deltas.
use crate::mesh::{Mesh, MeshRef};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Multires {
    pub levels: Vec<MeshRef>,
    pub level: usize,
}
impl Multires {
    pub fn switch(&mut self, mesh: &mut Mesh, target: usize) -> bool {
        if self.levels.is_empty() || target >= self.levels.len() || self.level >= self.levels.len() {
            return false;
        }
        let old = self.levels[self.level].get();
        if old.faces != mesh.faces || old.verts.len() != mesh.verts.len() {
            return false;
        }
        // Skip expensive subdivision delta propagation when vertices did not change.
        if old.verts == mesh.verts {
            if *old != *mesh {
                self.levels[self.level] = MeshRef::new(mesh.clone());
            }
            if target != self.level {
                self.level = target;
                *mesh = self.levels[target].get().clone();
            }
            return true;
        }
        let last = self.levels.len() - 1;
        let mut before = old.clone();
        let mut after = mesh.clone();
        self.levels[self.level] = MeshRef::new(after.clone());
        for i in self.level + 1..self.levels.len() {
            before = before.subdivide(true);
            after = after.subdivide(true);
            let need_next = i < last;
            let previous_fine = if need_next { Some(self.levels[i].get().clone()) } else { None };
            let fine = self.levels[i].make_mut();
            if fine.verts.len() != after.verts.len() {
                return false;
            }
            for ((p, a), b) in fine.verts.iter_mut().zip(&after.verts).zip(&before.verts) {
                *p += *a - *b;
            }
            if let Some(prev) = previous_fine {
                before = prev;
                after = self.levels[i].get().clone();
            }
        }
        self.level = target;
        *mesh = self.levels[target].get().clone();
        true
    }
    pub fn add(&mut self, mesh: &mut Mesh) -> bool {
        if mesh.faces.len() > 50_000 || self.levels.len() >= 6 {
            return false;
        }
        if self.levels.is_empty() {
            self.levels.push(MeshRef::new(mesh.clone()));
            self.level = 0;
        }
        if !self.switch(mesh, self.levels.len() - 1) {
            return false;
        }
        *mesh = mesh.subdivide(true);
        self.levels.push(MeshRef::new(mesh.clone()));
        self.level = self.levels.len() - 1;
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{glam::Vec3, primitives};
    #[test]
    fn detail_survives_level_switch_save_and_coarse_edit() {
        let mut mesh = primitives::cube(2.0);
        let mut mr = Multires::default();
        assert!(mr.add(&mut mesh));
        mesh.verts[0].z += 0.37;
        let detailed = mesh.clone();
        assert!(mr.switch(&mut mesh, 0));
        for v in &mut mesh.verts {
            *v += Vec3::X;
        }
        assert!(mr.switch(&mut mesh, 1));
        for (a, b) in mesh.verts.iter().zip(detailed.verts) {
            assert!(a.distance(b + Vec3::X) < 1e-5);
        }
        let saved = serde_json::to_string(&mr).unwrap();
        let mut loaded: Multires = serde_json::from_str(&saved).unwrap();
        assert!(loaded.switch(&mut mesh, 0));
        assert!(loaded.switch(&mut mesh, 1));
        assert_eq!(loaded.level, 1);
    }
}
