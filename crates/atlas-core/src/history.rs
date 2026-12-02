//! Undo / redo with whole-scene snapshots. Meshes are shared (`Arc`), so a
//! snapshot only copies what changed.

use crate::scene::Scene;
use std::collections::VecDeque;

pub struct History {
    undo: VecDeque<(Scene, String)>,
    redo: Vec<(Scene, String)>,
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self { undo: VecDeque::new(), redo: Vec::new(), limit: 64 }
    }
}

impl History {
    pub fn with_limit(limit: usize) -> Self {
        Self { limit: limit.max(1), ..Default::default() }
    }

    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit.max(1);
        while self.undo.len() > self.limit {
            self.undo.pop_front();
        }
    }

    /// Record the state *before* a change.
    pub fn push(&mut self, before: Scene, label: impl Into<String>) {
        self.undo.push_back((before, label.into()));
        if self.undo.len() > self.limit {
            self.undo.pop_front();
        }
        self.redo.clear();
    }

    pub fn undo(&mut self, current: &Scene) -> Option<(Scene, String)> {
        let (s, l) = self.undo.pop_back()?;
        self.redo.push((current.clone(), l.clone()));
        Some((s, l))
    }

    pub fn redo(&mut self, current: &Scene) -> Option<(Scene, String)> {
        let (s, l) = self.redo.pop()?;
        self.undo.push_back((current.clone(), l.clone()));
        Some((s, l))
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.undo.iter().map(|(_, l)| l.as_str())
    }
    /// Steps that were undone and can be redone, the next one first.
    pub fn redo_labels(&self) -> impl Iterator<Item = &str> {
        self.redo.iter().rev().map(|(_, l)| l.as_str())
    }
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_redo() {
        let mut h = History::default();
        let a = Scene::startup();
        let mut b = a.clone();
        b.frame_end = 50;
        h.push(a.clone(), "edit");
        let (back, _) = h.undo(&b).unwrap();
        assert_eq!(back, a);
        let (fwd, _) = h.redo(&back).unwrap();
        assert_eq!(fwd, b);
    }

    #[test]
    fn labels_list_both_sides() {
        let mut h = History::default();
        let mut s = Scene::startup();
        for l in ["one", "two", "three"] {
            h.push(s.clone(), l);
            s.frame_end += 1;
        }
        assert_eq!(h.labels().collect::<Vec<_>>(), ["one", "two", "three"]);
        let (s2, _) = h.undo(&s).unwrap();
        let (_s3, _) = h.undo(&s2).unwrap();
        assert_eq!(h.labels().collect::<Vec<_>>(), ["one"]);
        // The step undone last is the next one to redo.
        assert_eq!(h.redo_labels().collect::<Vec<_>>(), ["two", "three"]);
    }
}
