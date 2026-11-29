//! Comfort features that need no GUI: workspaces (which panels to show for a
//! task), editable keyboard shortcuts, quick favorites and pie-menu geometry.
//! The app draws them; the rules live here so they can be tested.

use serde::{Deserialize, Serialize};
use glam::Vec3;
use std::collections::BTreeMap;

// ------------------------------------------------------------- workspaces

/// A ready-made arrangement of panels for one kind of task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Workspace {
    #[default]
    Layout,
    Modeling,
    Sculpting,
    Animation,
    Render,
}

/// Which mode a workspace switches to when it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsMode {
    Object,
    Edit,
    Sculpt,
}

/// Properties tab a workspace brings to the front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsTab {
    Object,
    Modifiers,
    Material,
    Data,
    Scene,
    Render,
}

/// Viewport shading a workspace prefers (`None` keeps the current one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsShading {
    Solid,
    Material,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WsLayout {
    pub toolbar: bool,
    pub sidebar: bool,
    pub timeline: bool,
    pub mode: WsMode,
    pub tab: WsTab,
    pub shading: Option<WsShading>,
}

impl Workspace {
    pub const ALL: [Workspace; 5] = [Workspace::Layout, Workspace::Modeling, Workspace::Sculpting, Workspace::Animation, Workspace::Render];

    /// English name (translate with `tr` when shown).
    pub fn name(self) -> &'static str {
        match self {
            Workspace::Layout => "Layout",
            Workspace::Modeling => "Modeling",
            Workspace::Sculpting => "Sculpting",
            Workspace::Animation => "Animation",
            Workspace::Render => "Render",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Workspace::Layout => "▦",
            Workspace::Modeling => "✏",
            Workspace::Sculpting => "✎",
            Workspace::Animation => "▶",
            Workspace::Render => "📷",
        }
    }

    /// One line that says what the workspace is for.
    pub fn tip(self) -> &'static str {
        match self {
            Workspace::Layout => "General work: tools, properties and timeline",
            Workspace::Modeling => "Edit Mode with the modifiers tab; no timeline",
            Workspace::Sculpting => "Sculpt Mode with brushes; no timeline",
            Workspace::Animation => "Timeline first, keyframes and playback",
            Workspace::Render => "Material preview and render settings; wide viewport",
        }
    }

    pub fn layout(self) -> WsLayout {
        use WsMode::*;
        let base = WsLayout { toolbar: true, sidebar: true, timeline: true, mode: Object, tab: WsTab::Object, shading: None };
        match self {
            Workspace::Layout => base,
            Workspace::Modeling => WsLayout { timeline: false, mode: Edit, tab: WsTab::Modifiers, shading: Some(WsShading::Solid), ..base },
            Workspace::Sculpting => WsLayout { timeline: false, mode: Sculpt, tab: WsTab::Data, shading: Some(WsShading::Solid), ..base },
            Workspace::Animation => WsLayout { toolbar: false, mode: Object, tab: WsTab::Object, shading: Some(WsShading::Solid), ..base },
            Workspace::Render => WsLayout { toolbar: false, timeline: false, tab: WsTab::Render, shading: Some(WsShading::Material), ..base },
        }
    }
}

// ------------------------------------------------------------- shortcuts

/// A key combination as text, e.g. `Ctrl+Shift+Z`. The key part is the
/// egui key name, so the app can turn it back into a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Combo {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: String,
}

impl Combo {
    pub fn new(ctrl: bool, shift: bool, alt: bool, key: &str) -> Self {
        Self { ctrl, shift, alt, key: key.to_string() }
    }

    pub fn parse(text: &str) -> Option<Combo> {
        let mut c = Combo { ctrl: false, shift: false, alt: false, key: String::new() };
        // The key can itself be "+" or end with it, so split on "+" only for
        // the modifier prefixes.
        let mut rest = text.trim();
        loop {
            if let Some(r) = rest.strip_prefix("Ctrl+") {
                c.ctrl = true;
                rest = r;
            } else if let Some(r) = rest.strip_prefix("Shift+") {
                c.shift = true;
                rest = r;
            } else if let Some(r) = rest.strip_prefix("Alt+") {
                c.alt = true;
                rest = r;
            } else {
                break;
            }
        }
        if rest.is_empty() {
            return None;
        }
        c.key = rest.to_string();
        Some(c)
    }

    pub fn text(&self) -> String {
        let mut t = String::new();
        if self.ctrl {
            t += "Ctrl+";
        }
        if self.shift {
            t += "Shift+";
        }
        if self.alt {
            t += "Alt+";
        }
        t + self.key.as_str()
    }
}

/// The user's shortcut changes, keyed by command id. A value of `""` means
/// the command has no shortcut; a missing entry means "use the default".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keymap {
    pub overrides: BTreeMap<String, String>,
}

impl Keymap {
    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty()
    }

    /// `None`: no change, use the default. `Some(None)`: removed.
    /// `Some(Some(c))`: a custom combination.
    pub fn get(&self, id: &str) -> Option<Option<Combo>> {
        self.overrides.get(id).map(|t| Combo::parse(t))
    }

    pub fn set(&mut self, id: &str, combo: &Combo) {
        self.overrides.insert(id.to_string(), combo.text());
    }

    pub fn clear(&mut self, id: &str) {
        self.overrides.insert(id.to_string(), String::new());
    }

    pub fn restore(&mut self, id: &str) {
        self.overrides.remove(id);
    }

    pub fn restore_all(&mut self) {
        self.overrides.clear();
    }

    pub fn is_changed(&self, id: &str) -> bool {
        self.overrides.contains_key(id)
    }
}

// ------------------------------------------------------------- favorites

/// Add `id` to the favorites, or remove it if it is already there.
/// Returns true when it is a favorite afterwards.
pub fn toggle_favorite(list: &mut Vec<String>, id: &str) -> bool {
    if let Some(i) = list.iter().position(|f| f == id) {
        list.remove(i);
        false
    } else {
        list.push(id.to_string());
        true
    }
}

pub fn is_favorite(list: &[String], id: &str) -> bool {
    list.iter().any(|f| f == id)
}

/// Move a favorite one place up (`-1`) or down (`1`).
pub fn move_favorite(list: &mut [String], index: usize, delta: i32) {
    let j = index as i32 + delta;
    if index < list.len() && j >= 0 && (j as usize) < list.len() {
        list.swap(index, j as usize);
    }
}

// ------------------------------------------------------------- viewport overlays

/// Extra things drawn over (or into) the 3D view. Saved with the app settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlays {
    /// Counts of objects, vertices, faces and triangles in the corner.
    pub stats: bool,
    /// Blue where a face looks at you, red where it looks away.
    pub face_orientation: bool,
    /// Draw every edge on top of the shaded surface.
    pub wire_on_top: bool,
    /// Index into `MATCAPS` (0 = normal studio light).
    pub matcap: u8,
    /// Selection outline thickness in tenths of a pixel (0 = no outline).
    #[serde(default = "default_outline")]
    pub outline_tenths: u8,
}

fn default_outline() -> u8 {
    16
}

/// Outline thickness limits (tenths of a pixel).
pub const OUTLINE_MAX: u8 = 60;

/// Lit-sphere looks for Solid shading (English names; 0 is the normal light).
pub const MATCAPS: [&str; 5] = ["Studio Light", "Clay", "Chrome", "Jade", "Red Wax"];

impl Default for Overlays {
    fn default() -> Self {
        Overlays { stats: false, face_orientation: false, wire_on_top: false, matcap: 0, outline_tenths: default_outline() }
    }
}

impl Overlays {
    /// Outline width handed to the renderer (0 = skip the outline pass).
    pub fn outline_width(&self) -> f32 {
        self.outline_tenths.min(OUTLINE_MAX) as f32 / 10.0
    }
    pub fn next_matcap(&mut self) {
        self.matcap = (self.matcap + 1) % MATCAPS.len() as u8;
    }
    pub fn matcap_name(&self) -> &'static str {
        MATCAPS[(self.matcap as usize).min(MATCAPS.len() - 1)]
    }
}

/// Menus the simple interface hides (English names as used in the menu bar).
pub const SIMPLE_HIDDEN_MENUS: [&str; 2] = ["Animation", "Scripting"];

pub fn simple_hides_menu(name: &str) -> bool {
    SIMPLE_HIDDEN_MENUS.contains(&name)
}

// ------------------------------------------------------------- measuring

/// Distance between two points of the ruler.
pub fn ruler_distance(a: Vec3, b: Vec3) -> f32 {
    a.distance(b)
}

/// Angle at `b` between the segments `b->a` and `b->c`, in degrees.
pub fn ruler_angle(a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (u, v) = ((a - b).try_normalize()?, (c - b).try_normalize()?);
    Some(u.dot(v).clamp(-1.0, 1.0).acos().to_degrees())
}

/// Add a point to a freehand stroke unless it is almost on top of the last
/// one (keeps strokes small). `min` is the smallest step in world units.
pub fn push_stroke_point(stroke: &mut Vec<Vec3>, p: Vec3, min: f32) -> bool {
    if stroke.last().is_some_and(|l| l.distance(p) < min) {
        return false;
    }
    stroke.push(p);
    true
}

// ------------------------------------------------------------- pie menus

/// Number of slots of a pie menu (compass points, starting at the top).
pub const PIE_SLOTS: usize = 8;

/// Slot under a pointer offset `(dx, dy)` from the pie center (y grows
/// downwards). Slot 0 is straight up and they go clockwise: N, NE, E, SE,
/// S, SW, W, NW. Inside `dead` distance nothing is picked, so a small
/// movement never chooses by accident.
pub fn pie_slot(dx: f32, dy: f32, dead: f32) -> Option<usize> {
    if dx * dx + dy * dy < dead * dead {
        return None;
    }
    // Angle clockwise from "up", in turns.
    let turns = dx.atan2(-dy) / std::f32::consts::TAU;
    let turns = if turns < 0.0 { turns + 1.0 } else { turns };
    Some(((turns * PIE_SLOTS as f32 + 0.5).floor() as usize) % PIE_SLOTS)
}

/// Direction (unit vector, y down) of a slot.
pub fn pie_dir(slot: usize) -> (f32, f32) {
    let a = slot as f32 / PIE_SLOTS as f32 * std::f32::consts::TAU;
    (a.sin(), -a.cos())
}

#[cfg(test)]
mod tests {
    #[test]
    fn outline_defaults_and_old_files() {
        assert_eq!(Overlays::default().outline_width(), 1.6);
        // A settings file written before the outline existed keeps the default.
        let o: Overlays = serde_json::from_str(r#"{"stats":true}"#).unwrap();
        assert!(o.stats);
        assert_eq!(o.outline_tenths, 16);
        let off = Overlays { outline_tenths: 0, ..Overlays::default() };
        assert_eq!(off.outline_width(), 0.0);
        let big = Overlays { outline_tenths: 255, ..Overlays::default() };
        assert_eq!(big.outline_width(), 6.0);
    }

    #[test]
    fn simple_interface_hides_only_advanced_menus() {
        assert!(simple_hides_menu("Scripting"));
        assert!(!simple_hides_menu("File"));
        assert!(!simple_hides_menu("Help"));
    }

    use super::*;

    #[test]
    fn every_workspace_has_a_distinct_purpose() {
        let mut seen = Vec::new();
        for w in Workspace::ALL {
            let l = w.layout();
            let key = (l.toolbar, l.sidebar, l.timeline, l.mode, l.tab);
            assert!(!seen.contains(&key), "{:?} repeats another workspace", w);
            seen.push(key);
            assert!(!w.name().is_empty() && !w.tip().is_empty());
        }
        assert_eq!(Workspace::Modeling.layout().mode, WsMode::Edit);
        assert_eq!(Workspace::Sculpting.layout().mode, WsMode::Sculpt);
        assert!(Workspace::Animation.layout().timeline);
        assert!(!Workspace::Render.layout().timeline);
        assert_eq!(Workspace::default(), Workspace::Layout);
    }

    #[test]
    fn combo_roundtrip() {
        for t in ["Ctrl+Z", "Ctrl+Shift+S", "Shift+Alt+Tab", "F3", "Space", "."] {
            assert_eq!(Combo::parse(t).unwrap().text(), t);
        }
        let c = Combo::parse("Ctrl+Alt+Num1").unwrap();
        assert!(c.ctrl && c.alt && !c.shift);
        assert_eq!(c.key, "Num1");
        assert!(Combo::parse("").is_none());
        assert!(Combo::parse("Ctrl+").is_none());
    }

    #[test]
    fn keymap_overrides_and_restore() {
        let mut k = Keymap::default();
        assert_eq!(k.get("Save"), None);
        k.set("Save", &Combo::new(true, false, false, "W"));
        assert_eq!(k.get("Save"), Some(Some(Combo::new(true, false, false, "W"))));
        k.clear("Save");
        assert_eq!(k.get("Save"), Some(None));
        assert!(k.is_changed("Save"));
        k.restore("Save");
        assert_eq!(k.get("Save"), None);
        k.clear("A");
        k.clear("B");
        k.restore_all();
        assert!(k.is_empty());
    }

    #[test]
    fn keymap_survives_json_and_old_files() {
        let mut k = Keymap::default();
        k.set("Undo", &Combo::new(true, false, false, "U"));
        let j = serde_json::to_string(&k).unwrap();
        assert_eq!(serde_json::from_str::<Keymap>(&j).unwrap(), k);
        assert!(serde_json::from_str::<Keymap>("{}").unwrap().is_empty());
    }

    #[test]
    fn favorites_toggle_and_reorder() {
        let mut f = Vec::new();
        assert!(toggle_favorite(&mut f, "Undo"));
        assert!(toggle_favorite(&mut f, "Redo"));
        assert!(toggle_favorite(&mut f, "Save"));
        assert!(is_favorite(&f, "Redo"));
        move_favorite(&mut f, 2, -1);
        assert_eq!(f, ["Undo", "Save", "Redo"]);
        move_favorite(&mut f, 0, -1); // already first: nothing happens
        move_favorite(&mut f, 2, 1);
        assert_eq!(f, ["Undo", "Save", "Redo"]);
        assert!(!toggle_favorite(&mut f, "Save"));
        assert_eq!(f, ["Undo", "Redo"]);
    }

    #[test]
    fn pie_slots_follow_the_compass() {
        let r = 60.0;
        assert_eq!(pie_slot(0.0, -r, 10.0), Some(0)); // up
        assert_eq!(pie_slot(r, -r, 10.0), Some(1));
        assert_eq!(pie_slot(r, 0.0, 10.0), Some(2)); // right
        assert_eq!(pie_slot(r, r, 10.0), Some(3));
        assert_eq!(pie_slot(0.0, r, 10.0), Some(4)); // down
        assert_eq!(pie_slot(-r, r, 10.0), Some(5));
        assert_eq!(pie_slot(-r, 0.0, 10.0), Some(6)); // left
        assert_eq!(pie_slot(-r, -r, 10.0), Some(7));
        // Just left of "up" is still the top slot, further is the NW one.
        assert_eq!(pie_slot(-5.0, -r, 10.0), Some(0));
        assert_eq!(pie_slot(-r * 0.6, -r, 10.0), Some(7));
        assert_eq!(pie_slot(3.0, 4.0, 10.0), None); // dead zone
    }

    #[test]
    fn pie_dir_matches_pie_slot() {
        for s in 0..PIE_SLOTS {
            let (x, y) = pie_dir(s);
            assert_eq!(pie_slot(x * 50.0, y * 50.0, 10.0), Some(s));
        }
    }

    #[test]
    fn ruler_measures_distance_and_angle() {
        assert!((ruler_distance(Vec3::ZERO, Vec3::new(3.0, 4.0, 0.0)) - 5.0).abs() < 1e-5);
        let a = ruler_angle(Vec3::X, Vec3::ZERO, Vec3::Y).unwrap();
        assert!((a - 90.0).abs() < 1e-3);
        assert!((ruler_angle(Vec3::X, Vec3::ZERO, -Vec3::X).unwrap() - 180.0).abs() < 1e-3);
        assert!(ruler_angle(Vec3::ZERO, Vec3::ZERO, Vec3::Y).is_none());
    }

    #[test]
    fn strokes_skip_points_that_are_too_close() {
        let mut s = Vec::new();
        assert!(push_stroke_point(&mut s, Vec3::ZERO, 0.1));
        assert!(!push_stroke_point(&mut s, Vec3::new(0.05, 0.0, 0.0), 0.1));
        assert!(push_stroke_point(&mut s, Vec3::new(0.2, 0.0, 0.0), 0.1));
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn overlays_cycle_matcaps_and_default_off() {
        let mut o = Overlays::default();
        assert!(!o.stats && !o.face_orientation && !o.wire_on_top && o.matcap == 0);
        for _ in 0..MATCAPS.len() {
            o.next_matcap();
        }
        assert_eq!(o.matcap, 0);
        o.next_matcap();
        assert_eq!(o.matcap_name(), "Clay");
        let old: Overlays = serde_json::from_str("{}").unwrap();
        assert_eq!(old, Overlays::default());
    }
}
