//! Parametric shapes, water and terrain: the commands that create them and
//! the small floating panel ("Geometry") to change them after creation.
//! Every change rebuilds the piece and is one undo step.

use crate::app::{App, Mode};
use crate::tr;
use atlas_core::mesh::MeshRef;
use atlas_core::scene::{ObjId, ObjKind, Object};
use atlas_core::shapegen::{GeoParams, ShapeKind};
use atlas_core::world::{trees_material, TerrainParams, TerrainPreset, WaterParams, WaterPreset, WorldPiece};
use eframe::egui::{self, RichText};

// ------------------------------------------------------------------ commands

impl App {
    /// A sea / lake / pool / lava surface whose waves follow the timeline.
    pub fn add_water(&mut self, preset: WaterPreset) {
        self.set_object_mode();
        let params = WaterParams::new(preset);
        let mut o = Object::new(0, preset.name(), ObjKind::Mesh(MeshRef::new(params.base_mesh())));
        o.material = preset.default_material();
        o.world = Some(WorldPiece::Water(params));
        self.add_object(o, "Add");
        self.label("Add Water");
        self.ui_state.geo_open = true;
        self.toast(tr("Waves move with the timeline: press Play"));
    }

    /// Hills, snowy mountains, desert or island with painted ground and trees.
    pub fn add_terrain(&mut self, preset: TerrainPreset) {
        self.set_object_mode();
        let params = TerrainParams::new(preset);
        let built = params.build();
        let mut o = Object::new(0, preset.name(), ObjKind::Mesh(MeshRef::new(built.mesh)));
        o.material = built.material;
        o.world = Some(WorldPiece::Terrain(params));
        self.add_object(o, "Add");
        let Some(id) = self.active() else { return };
        if let Some(trees) = built.trees_mesh {
            self.add_trees_child(id, trees);
        }
        self.select_only(id);
        self.label("Add Terrain");
        self.ui_state.geo_open = true;
    }

    fn add_trees_child(&mut self, terrain: ObjId, mesh: atlas_core::mesh::Mesh) {
        let mut t = Object::new(0, "Trees", ObjKind::Mesh(MeshRef::new(mesh)));
        t.material = trees_material();
        t.world = Some(WorldPiece::Trees);
        t.parent = Some(terrain);
        self.scene.add(t);
    }

    fn trees_of(&self, terrain: ObjId) -> Option<ObjId> {
        self.scene.objects.iter().find(|o| o.parent == Some(terrain) && o.world == Some(WorldPiece::Trees)).map(|o| o.id)
    }

    /// Delete the trees that belong to the terrains in `ids` too.
    pub fn with_world_children(&self, ids: &mut Vec<ObjId>) {
        let extra: Vec<ObjId> = ids.iter().filter_map(|id| self.trees_of(*id)).collect();
        ids.extend(extra);
    }

    /// Make the terrain again from its settings (ground, painted texture, trees).
    fn rebuild_terrain(&mut self, id: ObjId, params: TerrainParams) {
        let built = params.build();
        if let Some(o) = self.scene.get_mut(id) {
            o.kind = ObjKind::Mesh(MeshRef::new(built.mesh));
            o.material = built.material;
            o.world = Some(WorldPiece::Terrain(params));
        }
        match (self.trees_of(id), built.trees_mesh) {
            (Some(t), Some(m)) => {
                if let Some(o) = self.scene.get_mut(t) {
                    o.kind = ObjKind::Mesh(MeshRef::new(m));
                }
            }
            (None, Some(m)) => self.add_trees_child(id, m),
            (Some(t), None) => self.scene.remove(&[t]),
            (None, None) => {}
        }
        self.eval.clear();
    }
}

// --------------------------------------------------------------------- panel

fn can_edit(app: &App, id: ObjId) -> bool {
    app.scene.get(id).is_some_and(|o| o.geo.is_some() || matches!(o.world, Some(WorldPiece::Water(_) | WorldPiece::Terrain(_))))
}

/// Does the active object have settings to show?
pub fn has_settings(app: &App) -> bool {
    app.active().is_some_and(|id| can_edit(app, id))
}

fn num_u32(ui: &mut egui::Ui, label: &str, v: &mut u32, lo: u32, hi: u32) {
    ui.label(tr(label));
    ui.add(egui::Slider::new(v, lo..=hi));
    ui.end_row();
}

fn num_f32(ui: &mut egui::Ui, label: &str, v: &mut f32, lo: f32, hi: f32) {
    ui.label(tr(label));
    ui.add(egui::Slider::new(v, lo..=hi).max_decimals(2));
    ui.end_row();
}

fn chip<T: PartialEq + Copy>(ui: &mut egui::Ui, cur: &mut T, v: T, text: &str) {
    ui.selectable_value(cur, v, tr(text));
}

/// Floating settings panel of the active parametric shape, water or terrain.
pub fn geometry_window(app: &mut App, ctx: &egui::Context) {
    if !app.ui_state.geo_open {
        return;
    }
    let Some(id) = app.active() else { return };
    if !can_edit(app, id) {
        return;
    }
    let Some(o) = app.scene.get(id).cloned() else { return };
    let title = match (&o.geo, &o.world) {
        (Some(g), _) => format!("{} - {}", tr("Geometry"), tr(g.kind.name())),
        (_, Some(WorldPiece::Water(_))) => tr("Water").to_string(),
        _ => tr("Terrain").to_string(),
    };
    let mut open = true;
    let max_h = (crate::ui::shell::safe_rect(ctx).height() - 140.0).max(160.0);
    let win = egui::Window::new(title)
        .id(egui::Id::unique("geo_panel"))
        .open(&mut open)
        .default_pos(egui::pos2(190.0, 64.0))
        .default_width(310.0)
        .resizable(false);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| {
            if app.mode != Mode::Object {
                ui.label(RichText::new(tr("Go back to Object Mode to change the geometry.")).weak());
                return;
            }
            egui::ScrollArea::vertical().max_height(max_h).auto_shrink([true, true]).show(ui, |ui| {
                if let Some(g) = &o.geo {
                    geo_ui(app, ui, id, g.clone());
                } else {
                    match &o.world {
                        Some(WorldPiece::Water(w)) => water_ui(app, ui, id, w.clone()),
                        Some(WorldPiece::Terrain(t)) => terrain_ui(app, ui, id, t.clone()),
                        _ => {}
                    }
                }
            });
        });
    app.ui_state.geo_open = open;
}

fn geo_ui(app: &mut App, ui: &mut egui::Ui, id: ObjId, g: GeoParams) {
    let mut n = g.clone();
    let k = g.kind;
    ui.spacing_mut().slider_width = 150.0;
    egui::Grid::new("geo_main").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
        let seg = g.effective_seg();
        let rings = g.effective_rings();
        let mut seg_v = seg;
        let mut rings_v = rings;
        let mut r = n.effective_radius();
        if k.has_height() {
            let mut h = g.effective_height();
            num_f32(ui, if k == ShapeKind::Capsule { "Height" } else { "Depth" }, &mut h, 0.01, 20.0);
            n.height = h;
            num_u32(ui, if k == ShapeKind::Pyramid { "Sides" } else { "Vertices" }, &mut seg_v, 3, 128);
            num_f32(ui, if k.has_top() { "Bottom radius" } else { "Radius" }, &mut r, 0.01, 20.0);
            n.radius = r * 2.0;
            if k.has_top() {
                let mut top = g.effective_top();
                num_f32(ui, "Top radius", &mut top, 0.0, 20.0);
                n.radius2 = top * 2.0;
            }
            num_u32(ui, if k == ShapeKind::Capsule { "Rings" } else { "Height cuts" }, &mut rings_v, 1, 64);
        } else if k == ShapeKind::Plane {
            num_u32(ui, "Divisions X", &mut seg_v, 1, 128);
            num_u32(ui, "Divisions Y", &mut rings_v, 1, 128);
            let mut size = g.radius.clamp(0.02, 40.0);
            num_f32(ui, "Size", &mut size, 0.05, 40.0);
            n.radius = size;
        } else if k == ShapeKind::Cube {
            num_u32(ui, "Divisions", &mut seg_v, 1, 32);
            let mut size = g.radius.clamp(0.02, 40.0);
            num_f32(ui, "Size", &mut size, 0.02, 40.0);
            n.radius = size;
        } else {
            num_u32(ui, "Segments", &mut seg_v, 3, 128);
            if k == ShapeKind::Sphere && g.topo == 1 {
                let mut level = (rings / 6).clamp(1, 5);
                num_u32(ui, "Detail", &mut level, 1, 5);
                rings_v = level * 6;
            } else {
                num_u32(ui, "Rings", &mut rings_v, if k == ShapeKind::Sphere { 2 } else { 3 }, 64);
            }
            num_f32(ui, "Radius", &mut r, 0.01, 20.0);
            n.radius = r * 2.0;
        }
        if seg_v != seg {
            n.seg = seg_v;
        }
        if rings_v != rings {
            n.rings = rings_v;
        }
    });

    ui.add_space(4.0);
    egui::CollapsingHeader::new(RichText::new(tr("Radial deformation")).strong()).default_open(false).show(ui, |ui| {
        egui::Grid::new("geo_def").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            num_f32(ui, "Amount", &mut n.deform, 0.0, 1.0);
            num_u32(ui, "Waves", &mut n.waves, 1, 64);
            num_f32(ui, "Twist (°)", &mut n.twist, -1440.0, 1440.0);
        });
        ui.horizontal_wrapped(|ui| {
            chip(ui, &mut n.sink, true, "Sink");
            chip(ui, &mut n.sink, false, "Extend");
            ui.checkbox(&mut n.mirror, tr("Mirror"));
        });
        ui.horizontal(|ui| {
            ui.label(tr("Axis"));
            chip(ui, &mut n.axis, 0, "X");
            chip(ui, &mut n.axis, 1, "Y");
            chip(ui, &mut n.axis, 2, "Z");
        });
        ui.checkbox(&mut n.holes, tr("Holes (checker)"));
    });
    egui::CollapsingHeader::new(RichText::new(tr("Topology")).strong()).default_open(false).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            chip(ui, &mut n.topo, 0, "Quads");
            chip(ui, &mut n.topo, 1, "Triangles");
            if k.has_rcube() {
                chip(ui, &mut n.topo, 2, "Rounded");
            }
        });
        if k == ShapeKind::Cube && n.topo == 2 {
            egui::Grid::new("geo_round").num_columns(2).show(ui, |ui| num_f32(ui, "Rounding", &mut n.round, 0.02, 0.5));
        }
    });

    ui.add_space(4.0);
    ui.label(RichText::new(tr("Changing the geometry builds the shape again: hand-made edits are lost (Undo brings them back).")).weak().small());
    if ui.button(format!("↩ {}", tr("Make it a plain mesh"))).on_hover_text(tr("Keep the mesh as it is and stop showing these settings")).clicked() {
        if let Some(o) = app.scene.get_mut(id) {
            o.geo = None;
        }
        app.label("Plain Mesh");
    }

    if n != g {
        let mesh = n.build_mesh();
        if let Some(o) = app.scene.get_mut(id) {
            o.kind = ObjKind::Mesh(MeshRef::new(mesh));
            o.geo = Some(n);
        }
        app.label("Geometry");
    }
}

fn water_ui(app: &mut App, ui: &mut egui::Ui, id: ObjId, w: WaterParams) {
    let mut n = w.clone();
    ui.spacing_mut().slider_width = 150.0;
    ui.horizontal_wrapped(|ui| {
        for p in WaterPreset::ALL {
            chip(ui, &mut n.preset, p, p.name());
        }
    });
    egui::Grid::new("water").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
        num_f32(ui, "Wave height", &mut n.amount, 0.0, 5.0);
        num_f32(ui, "Wave speed", &mut n.speed, 0.0, 5.0);
        num_f32(ui, "Size", &mut n.size, 2.0, 200.0);
        num_u32(ui, "Detail", &mut n.subdiv, 8, 128);
    });
    ui.label(RichText::new(tr("Waves move with the timeline: press Play")).weak().small());
    if n != w {
        if let Some(o) = app.scene.get_mut(id) {
            if n.size != w.size || n.subdiv != w.subdiv {
                o.kind = ObjKind::Mesh(MeshRef::new(n.base_mesh()));
            }
            if n.preset != w.preset {
                o.material = n.preset.default_material();
            }
            o.world = Some(WorldPiece::Water(n));
        }
        app.label("Water");
    }
}

fn terrain_ui(app: &mut App, ui: &mut egui::Ui, id: ObjId, t: TerrainParams) {
    let mut n = t.clone();
    ui.spacing_mut().slider_width = 150.0;
    ui.horizontal_wrapped(|ui| {
        for p in TerrainPreset::ALL {
            chip(ui, &mut n.preset, p, p.name());
        }
    });
    egui::Grid::new("terrain").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
        num_f32(ui, "Height", &mut n.amount, 0.1, 4.0);
        ui.label(tr("Seed"));
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut n.seed).update_while_editing(false).range(1..=99999));
            if ui.button(format!("🎲 {}", tr("New"))).clicked() {
                n.seed = n.seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) % 99_999 + 1;
            }
        });
        ui.end_row();
    });
    ui.checkbox(&mut n.trees, tr("Trees"));
    if n.trees {
        egui::Grid::new("trees").num_columns(2).show(ui, |ui| num_f32(ui, "Tree density", &mut n.tree_density, 0.2, 3.0));
    }
    ui.label(RichText::new(tr("Changing the terrain makes it again: sculpting and its colours are replaced (Undo brings them back).")).weak().small());
    if n != t {
        app.rebuild_terrain(id, n);
        app.label("Terrain");
    }
}
