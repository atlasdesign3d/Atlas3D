//! Node editor: material nodes and geometry nodes in one window.
//! Shift+A adds a node (type to search), drag from a socket to connect,
//! Ctrl+J puts the selected nodes in a frame, X deletes. With touch: one
//! finger drags nodes and links (or pans on empty space), two fingers
//! pan and pinch-zoom, and sockets have big hit areas.
//!
//! Material graphs are baked into the object's material textures whenever
//! you finish an edit; geometry graphs run live as a "Geometry Nodes"
//! modifier.

use crate::{app::App, tr};
use atlas_core::{
    modifiers::{ModKind, Modifier},
    nodes::{Domain, NodeGraph, NodeKind, SockTy},
    scene::{Material, ObjId},
};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::collections::HashSet;

const NODE_W: f32 = 180.0;
const HEAD: f32 = 26.0;
const ROW: f32 = 22.0;
const RAMP_H: f32 = 22.0;

enum Drag {
    Move,
    MoveFrame(usize),
    /// A link being drawn. `from_output` tells which end is fixed.
    Link { node: u32, sock: usize, from_output: bool },
    Box(Pos2),
    Pan,
}

struct AddMenu {
    screen: Pos2,
    world: Pos2,
    search: String,
}

pub struct NodeEditor {
    pub open: bool,
    pub tab: Domain,
    pan: Vec2,
    zoom: f32,
    selected: HashSet<u32>,
    active: Option<u32>,
    frame_sel: Option<usize>,
    drag: Option<Drag>,
    add: Option<AddMenu>,
    /// The pointer is over the canvas: node shortcuts win over viewport ones.
    pub hover: bool,
    pub fit: bool,
    bake_pending: bool,
    status: Option<&'static str>,
    obj: Option<ObjId>,
    /// When set, edits the internal `NodeGraph` of `obj.fx_rack[idx]` ("Crack Open").
    pub fx_target: Option<(ObjId, usize)>,
}

impl Default for NodeEditor {
    fn default() -> Self {
        Self {
            open: false,
            tab: Domain::Material,
            pan: Vec2::new(40.0, 40.0),
            zoom: 1.0,
            selected: HashSet::new(),
            active: None,
            frame_sel: None,
            drag: None,
            add: None,
            hover: false,
            fit: true,
            bake_pending: false,
            status: None,
            obj: None,
            fx_target: None,
        }
    }
}

// ------------------------------------------------------------ layout

fn extra_h(n: &atlas_core::nodes::Node) -> f32 {
    if n.kind == NodeKind::ColorRamp { RAMP_H } else { 0.0 }
}

fn rows(kind: NodeKind) -> usize {
    if kind.field_only() { kind.outputs().len().max(1) } else { kind.outputs().len() + kind.inputs().len() }
}

fn node_size(n: &atlas_core::nodes::Node) -> Vec2 {
    Vec2::new(NODE_W, HEAD + ROW * rows(n.kind) as f32 + extra_h(n) + 6.0)
}

fn node_rect(n: &atlas_core::nodes::Node) -> Rect {
    Rect::from_min_size(Pos2::new(n.pos[0], n.pos[1]), node_size(n))
}

/// World position of a socket.
fn sock_pos(n: &atlas_core::nodes::Node, input: bool, i: usize) -> Pos2 {
    let row = if input { n.kind.outputs().len() + i } else { i };
    let x = if input { n.pos[0] } else { n.pos[0] + NODE_W };
    Pos2::new(x, n.pos[1] + HEAD + ROW * (row as f32 + 0.5))
}

fn frame_rect(g: &NodeGraph, f: &atlas_core::nodes::Frame) -> Option<Rect> {
    let mut r: Option<Rect> = None;
    for id in &f.nodes {
        if let Some(n) = g.node(*id) {
            let nr = node_rect(n);
            r = Some(r.map_or(nr, |a| a.union(nr)));
        }
    }
    r.map(|r| Rect::from_min_max(r.min - Vec2::new(16.0, 34.0), r.max + Vec2::splat(16.0)))
}

enum Hit {
    Socket { node: u32, input: bool, sock: usize },
    Node(u32),
    Frame(usize),
    None,
}

fn hit_test(g: &NodeGraph, w: Pos2, zoom: f32, touch: bool) -> Hit {
    // Big hit area for fingers.
    let r = (if touch { 26.0 } else { 14.0 }) / zoom;
    let mut best: Option<(f32, Hit)> = None;
    for n in g.nodes.iter().rev() {
        let ins = if n.kind.field_only() { 0 } else { n.kind.inputs().len() };
        for (input, count) in [(false, n.kind.outputs().len()), (true, ins)] {
            for i in 0..count {
                let d = sock_pos(n, input, i).distance(w);
                if d <= r && best.as_ref().is_none_or(|b| d < b.0) {
                    best = Some((d, Hit::Socket { node: n.id, input, sock: i }));
                }
            }
        }
    }
    if let Some((_, h)) = best {
        return h;
    }
    for n in g.nodes.iter().rev() {
        if node_rect(n).contains(w) {
            return Hit::Node(n.id);
        }
    }
    for (i, f) in g.frames.iter().enumerate().rev() {
        if let Some(fr) = frame_rect(g, f) {
            if Rect::from_min_size(fr.min, Vec2::new(fr.width(), 34.0)).contains(w) {
                return Hit::Frame(i);
            }
        }
    }
    Hit::None
}

fn kind_color(k: NodeKind) -> Color32 {
    match k.category() {
        "Input" | "Group" => Color32::from_rgb(120, 60, 60),
        "Texture" => Color32::from_rgb(150, 100, 40),
        "Color" => Color32::from_rgb(110, 110, 40),
        "Shader" => Color32::from_rgb(40, 120, 70),
        "Mesh" | "Geometry" => Color32::from_rgb(30, 120, 120),
        _ => Color32::from_rgb(70, 80, 140),
    }
}

fn sock_color(t: SockTy) -> Color32 {
    let c = t.color();
    Color32::from_rgb(c[0], c[1], c[2])
}

fn c32(v: [f32; 4]) -> Color32 {
    let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    Color32::from_rgb(b(v[0]), b(v[1]), b(v[2]))
}

// ------------------------------------------------------------ app glue

/// Material graph that starts from the object's current plain material.
fn material_graph_from(m: &Material) -> NodeGraph {
    let mut g = NodeGraph::default_material();
    if let Some(p) = g.nodes.iter_mut().find(|n| n.kind == NodeKind::Principled) {
        p.values[0] = m.base_color;
        p.values[1] = [m.metallic, 0.0, 0.0, 1.0];
        p.values[2] = [m.roughness, 0.0, 0.0, 1.0];
        let s = &m.surface;
        for (i, v) in [s.transmission, s.ior, s.subsurface, s.clearcoat, s.sheen, s.specular].into_iter().enumerate() {
            if let Some(slot) = p.values.get_mut(5 + i) {
                *slot = [v, 0.0, 0.0, 1.0];
            }
        }
        if m.emission > 0.0 {
            p.values[3] = [m.base_color[0], m.base_color[1], m.base_color[2], 1.0];
            p.values[4] = [m.emission, 0.0, 0.0, 1.0];
        }
    }
    g
}

/// Write the graph's result into the plain material (textures + values).
pub fn apply_material(g: &NodeGraph, m: &mut Material) {
    let Some(p) = g.principled() else { return };
    let (base_linked, emit_linked) = (g.is_linked(p.id, 0), g.is_linked(p.id, 3));
    let size = if base_linked || emit_linked { 256 } else { 4 };
    let Some(b) = g.bake(size) else { return };
    let png = |px: &[u8]| atlas_core::pattern::encode_png_rgba(b.size, b.size, px);
    m.base_tex = Default::default();
    if base_linked {
        m.base_tex.embed_force(&png(&b.base), "image/png");
        m.base_color = [1.0; 4];
    } else {
        m.base_color = [b.base[0], b.base[1], b.base[2], b.base[3]].map(|v| v as f32 / 255.0);
    }
    m.emit_tex = Default::default();
    match &b.emission {
        Some(e) => {
            m.emit_tex.embed_force(&png(e), "image/png");
            m.emission = b.emission_strength;
        }
        None => m.emission = 0.0,
    }
    m.metallic = b.metallic;
    m.roughness = b.roughness;
    let [transmission, ior, subsurface, clearcoat, sheen, specular] = b.layers;
    m.surface = atlas_core::surface::Surface { transmission, ior, subsurface, clearcoat, sheen, specular, ..m.surface.clone() }.sanitized();
}

fn geo_graph(o: &atlas_core::scene::Object) -> Option<&NodeGraph> {
    o.modifiers.iter().find_map(|m| match &m.kind {
        ModKind::Nodes { graph } => Some(&**graph),
        _ => None,
    })
}

fn set_geo_graph(o: &mut atlas_core::scene::Object, g: NodeGraph) {
    for m in &mut o.modifiers {
        if let ModKind::Nodes { graph } = &mut m.kind {
            **graph = g;
            return;
        }
    }
}

/// Open the editor on the geometry nodes of the active object.
pub fn open_geometry(app: &mut App) {
    app.node_editor.open = true;
    app.node_editor.tab = Domain::Geometry;
    app.node_editor.fx_target = None;
    app.node_editor.fit = true;
}

/// Open the Node Editor directly on an `.atlas-fx` instance's internal
/// `MaterialGraph` or `GeometryGraph` ("Crack Open" -> "Open in Node Editor").
pub fn open_fx_graph(app: &mut App, id: ObjId, fx_index: usize, domain: Domain) {
    if let Some(fx) = app.scene.get_mut(id).and_then(|o| o.fx_rack.get_mut(fx_index)) {
        fx.sync_values_into_payload();
    }
    app.node_editor.open = true;
    app.node_editor.tab = domain;
    app.node_editor.fx_target = Some((id, fx_index));
    app.node_editor.obj = Some(id);
    app.node_editor.fit = true;
}

// ------------------------------------------------------------ window

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.node_editor.open {
        app.node_editor.hover = false;
        return;
    }
    let mut st = std::mem::take(&mut app.node_editor);
    let mut open = true;
    let win = egui::Window::new(tr("Node Editor"))
        .open(&mut open)
        .default_size([940.0, 560.0])
        .min_size([420.0, 300.0]);
    crate::ui::shell::mobile_constrain_window(ctx, win).show(ctx, |ui| body(app, &mut st, ui));
    st.open = open;
    if !open {
        st.hover = false;
    }
    app.node_editor = st;
}

fn body(app: &mut App, st: &mut NodeEditor, ui: &mut egui::Ui) {
    let Some(id) = app.active().filter(|id| app.scene.get(*id).is_some_and(|o| o.mesh().is_some())) else {
        ui.label(tr("Select a mesh object to edit its nodes."));
        return;
    };
    if st.obj != Some(id) {
        st.obj = Some(id);
        st.selected.clear();
        st.active = None;
        st.frame_sel = None;
        st.fit = true;
    }
    // Tabs + buttons.
    let mut cmd: Option<&'static str> = None;
    ui.horizontal_wrapped(|ui| {
        for (d, label) in [(Domain::Material, tr("Material Nodes")), (Domain::Geometry, tr("Geometry Nodes"))] {
            if ui.add(egui::Button::new(label).selected(st.fx_target.is_none() && st.tab == d).min_size(Vec2::new(0.0, 32.0))).clicked() {
                st.fx_target = None;
                st.tab = d;
                st.selected.clear();
                st.active = None;
                st.frame_sel = None;
                st.fit = true;
            }
        }
        if let Some((fx_obj, fx_idx)) = st.fx_target {
            if fx_obj == id {
                if let Some(fx_name) = app.scene.get(id).and_then(|o| o.fx_rack.get(fx_idx)).map(|fx| fx.package.name.clone()) {
                    ui.label(RichText::new(format!("FX: {fx_name}")).strong());
                } else {
                    st.fx_target = None;
                }
            } else {
                st.fx_target = None;
            }
        }
        ui.separator();
        let is_touch = crate::ui::shell::is_touch_ui(ui.ctx());
        let mut b = |ui: &mut egui::Ui, text: &str, tip: &str, c: &'static str| {
            let r = ui.add(egui::Button::new(text).min_size(Vec2::new(0.0, 32.0)));
            let r = if is_touch { r } else { r.on_hover_text(tip) };
            if r.clicked() {
                cmd = Some(c);
            }
        };
        b(ui, &format!("+ {}", tr("Add")), tr("Add a node (Shift+A)"), "add");
        b(ui, tr("Node Frame"), tr("Put the selected nodes in a frame (Ctrl+J)"), "frame");
        b(ui, tr("Duplicate"), tr("Duplicate the selected nodes (Shift+D)"), "dup");
        b(ui, tr("Delete"), tr("Delete the selected nodes (X)"), "del");
        b(ui, tr("Fit"), tr("Show all nodes (Home)"), "fit");
    });

    let o = app.scene.get(id).unwrap();
    let fx_idx = st.fx_target.and_then(|(oid, idx)| (oid == id).then_some(idx));
    let orig: Option<NodeGraph> = if let Some(idx) = fx_idx {
        o.fx_rack.get(idx).and_then(|fx| fx.graph_with_live_knobs(st.tab))
    } else {
        match st.tab {
            Domain::Material => o.material.nodes.clone(),
            Domain::Geometry => geo_graph(o).cloned(),
        }
    };
    let Some(orig) = orig else {
        ui.add_space(12.0);
        match st.tab {
            Domain::Material => {
                ui.label(tr("This material has no nodes yet. Build it from nodes: noise, patterns, color ramps, mix."));
                if ui.add(egui::Button::new(format!("+ {}", tr("Use Nodes"))).min_size(Vec2::new(160.0, 36.0))).clicked() {
                    let g = material_graph_from(&o.material);
                    app.scene.get_mut(id).unwrap().material.nodes = Some(g);
                    st.fit = true;
                    app.label("Material Nodes");
                }
            }
            Domain::Geometry => {
                ui.label(tr("Geometry nodes build or change the mesh without destroying it: primitives, transform, scatter points, instances."));
                if ui.add(egui::Button::new(format!("+ {}", tr("Add Geometry Nodes"))).min_size(Vec2::new(200.0, 36.0))).clicked() {
                    let o = app.scene.get_mut(id).unwrap();
                    o.modifiers.push(Modifier { kind: ModKind::Nodes { graph: Box::new(NodeGraph::default_geometry()) }, enabled: true });
                    st.fit = true;
                    app.label("Geometry Nodes");
                }
            }
        }
        return;
    };
    let mut g = orig.clone();

    ui.horizontal_top(|ui| {
        let side_w = 230.0f32.min(ui.available_width() * 0.4);
        let size = Vec2::new((ui.available_width() - side_w - 8.0).max(200.0), ui.available_height().max(300.0));
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        canvas(app, st, ui, &mut g, rect, &resp, cmd);
        ui.allocate_ui_with_layout(Vec2::new(side_w, size.y), egui::Layout::top_down(egui::Align::Min), |ui| {
            egui::ScrollArea::vertical().id_salt("node_side").show(ui, |ui| side(st, ui, &mut g));
        });
    });

    if g != orig {
        if let Some(idx) = fx_idx {
            if let Some(fx) = app.scene.get_mut(id).and_then(|o| o.fx_rack.get_mut(idx)) {
                fx.sync_from_node_graph(&g);
                match &mut fx.package.payload {
                    atlas_core::fx_macro::FxPayload::MaterialGraph(dst) => {
                        *dst = g;
                        st.bake_pending = true;
                        app.label("Edit FX Nodes");
                    }
                    atlas_core::fx_macro::FxPayload::GeometryGraph(dst) => {
                        *dst = g;
                        app.eval.remove(&id);
                        app.label("Edit FX Nodes");
                    }
                    _ => {}
                }
            }
        } else {
            let o = app.scene.get_mut(id).unwrap();
            match st.tab {
                Domain::Material => {
                    o.material.nodes = Some(g);
                    st.bake_pending = true;
                    app.label("Material Nodes");
                }
                Domain::Geometry => {
                    set_geo_graph(o, g);
                    app.label("Geometry Nodes");
                }
            }
        }
    }
    // Bake the material when the edit is finished (not while dragging).
    if st.bake_pending && !ui.input(|i| i.pointer.any_down()) {
        st.bake_pending = false;
        if fx_idx.is_some() {
            app.sync_object_surface_fx(id);
        } else if let Some(o) = app.scene.get_mut(id) {
            if let Some(g) = o.material.nodes.clone() {
                apply_material(&g, &mut o.material);
            }
        }
    }
}

// ------------------------------------------------------------ canvas

fn canvas(app: &mut App, st: &mut NodeEditor, ui: &mut egui::Ui, g: &mut NodeGraph, rect: Rect, resp: &egui::Response, cmd: Option<&'static str>) {
    let _ = app;
    let painter = ui.painter_at(rect);
    let (touch, multi, scroll, zoom_d, mods, ptr, middle) = ui.input(|i| {
        (i.any_touches(), i.multi_touch(), i.smooth_scroll_delta(), i.zoom_delta(), i.modifiers, i.pointer.hover_pos(), i.pointer.middle_down())
    });
    st.hover = resp.hovered() || st.drag.is_some();
    let to_screen = |st: &NodeEditor, w: Pos2| rect.min + (w.to_vec2() + st.pan) * st.zoom;
    let to_world = |st: &NodeEditor, s: Pos2| ((s - rect.min) / st.zoom - st.pan).to_pos2();

    // Fit the view to all nodes.
    if st.fit || cmd == Some("fit") {
        st.fit = false;
        let mut r: Option<Rect> = None;
        for n in &g.nodes {
            r = Some(r.map_or(node_rect(n), |a| a.union(node_rect(n))));
        }
        if let Some(r) = r {
            let r = r.expand(30.0);
            st.zoom = (rect.width() / r.width()).min(rect.height() / r.height()).clamp(0.4, 1.2);
            st.pan = rect.size() / st.zoom / 2.0 - r.center().to_vec2();
        }
    }

    // Zoom (wheel, pinch) and pan (two fingers, wheel sideways).
    if resp.hovered() || resp.dragged() {
        let anchor = ptr.unwrap_or(rect.center());
        let before = to_world(st, anchor);
        let mut z = zoom_d;
        if let Some(mt) = multi {
            z *= mt.zoom_delta;
            st.pan += mt.translation_delta / st.zoom;
            st.drag = None;
        } else if scroll.y != 0.0 && zoom_d == 1.0 {
            z *= (scroll.y * 0.003).exp();
        }
        if z != 1.0 {
            st.zoom = (st.zoom * z).clamp(0.3, 2.5);
            let after = to_world(st, anchor);
            st.pan += after.to_vec2() * -1.0 + before.to_vec2();
        }
        if multi.is_none() && scroll.x != 0.0 && zoom_d == 1.0 {
            st.pan.x += scroll.x / st.zoom;
        }
    }

    // Keyboard.
    let mut cmd = cmd;
    if st.hover && ui.memory(|m| m.focused().is_none()) {
        ui.input(|i| {
            use egui::Key;
            if i.key_pressed(Key::A) && i.modifiers.shift {
                cmd = Some("add");
            } else if i.key_pressed(Key::A) && i.modifiers.alt {
                cmd = Some("none");
            } else if i.key_pressed(Key::A) {
                cmd = Some("all");
            } else if i.key_pressed(Key::X) || i.key_pressed(Key::Delete) {
                cmd = Some("del");
            } else if i.key_pressed(Key::D) && i.modifiers.shift {
                cmd = Some("dup");
            } else if i.key_pressed(Key::J) && i.modifiers.command {
                cmd = Some("frame");
            } else if i.key_pressed(Key::Home) {
                cmd = Some("fit");
            }
        });
    }
    match cmd {
        Some("add") => {
            let s = ptr.filter(|p| rect.contains(*p)).unwrap_or(rect.center());
            st.add = Some(AddMenu { screen: s, world: to_world(st, s), search: String::new() });
        }
        Some("all") => st.selected = g.nodes.iter().map(|n| n.id).collect(),
        Some("none") => st.selected.clear(),
        Some("del") => {
            if let Some(f) = st.frame_sel.take() {
                if f < g.frames.len() && st.selected.is_empty() {
                    g.frames.remove(f);
                }
            }
            for id in std::mem::take(&mut st.selected) {
                // Input/output nodes of a graph stay.
                g.remove_node(id);
            }
            st.active = None;
        }
        Some("dup") => {
            let mut new = HashSet::new();
            let old: Vec<u32> = st.selected.iter().copied().collect();
            for id in old {
                if let Some(n) = g.duplicate_node(id) {
                    new.insert(n);
                }
            }
            if !new.is_empty() {
                st.selected = new;
            }
        }
        Some("frame") => {
            let ids: Vec<u32> = st.selected.iter().copied().collect();
            g.add_frame(&ids, tr("Node Frame"));
            st.frame_sel = g.frames.len().checked_sub(1);
        }
        _ => {}
    }
    // Input/output nodes cannot be deleted: put them back if removed.
    ensure_io(g);

    // Pointer interaction.
    let tool_pos = resp.interact_pointer_pos();
    if resp.drag_started() && multi.is_none() {
        if let Some(p) = tool_pos {
            let w = to_world(st, p);
            st.drag = Some(if middle || resp.dragged_by(egui::PointerButton::Secondary) {
                Drag::Pan
            } else {
                match hit_test(g, w, st.zoom, touch) {
                    Hit::Socket { node, input, sock } => {
                        if input {
                            match g.disconnect_input(node, sock) {
                                // Pull the existing link off its input.
                                Some(l) => Drag::Link { node: l.from, sock: l.from_sock, from_output: true },
                                None => Drag::Link { node, sock, from_output: false },
                            }
                        } else {
                            Drag::Link { node, sock, from_output: true }
                        }
                    }
                    Hit::Node(n) => {
                        if !st.selected.contains(&n) {
                            if !mods.shift {
                                st.selected.clear();
                            }
                            st.selected.insert(n);
                        }
                        st.active = Some(n);
                        st.frame_sel = None;
                        Drag::Move
                    }
                    Hit::Frame(f) => {
                        st.frame_sel = Some(f);
                        Drag::MoveFrame(f)
                    }
                    Hit::None if touch => Drag::Pan,
                    Hit::None => Drag::Box(p),
                }
            });
        }
    }
    let delta = ui.input(|i| i.pointer.delta());
    if let Some(d) = st.drag.take() {
        let keep = resp.dragged() && multi.is_none();
        match &d {
            Drag::Pan => st.pan += delta / st.zoom,
            Drag::Move => {
                for n in g.nodes.iter_mut().filter(|n| st.selected.contains(&n.id)) {
                    n.pos[0] += delta.x / st.zoom;
                    n.pos[1] += delta.y / st.zoom;
                }
            }
            Drag::MoveFrame(i) => {
                if let Some(f) = g.frames.get(*i).cloned() {
                    for id in &f.nodes {
                        if let Some(n) = g.node_mut(*id) {
                            n.pos[0] += delta.x / st.zoom;
                            n.pos[1] += delta.y / st.zoom;
                        }
                    }
                }
            }
            Drag::Box(_) | Drag::Link { .. } => {}
        }
        if keep {
            st.drag = Some(d);
        } else if let Some(p) = ptr.or(tool_pos) {
            // Released.
            let w = to_world(st, p);
            match &d {
                Drag::Link { node, sock, from_output } => {
                    if let Hit::Socket { node: n2, input: in2, sock: s2 } = hit_test(g, w, st.zoom, touch) {
                        let r = match (*from_output, in2) {
                            (true, true) => g.connect(*node, *sock, n2, s2),
                            (false, false) => g.connect(n2, s2, *node, *sock),
                            _ => Err("Connect an output to an input"),
                        };
                        st.status = r.err();
                    }
                }
                Drag::Box(s) => {
                    let sel = Rect::from_two_pos(to_world(st, *s), w);
                    if !mods.shift {
                        st.selected.clear();
                    }
                    for n in &g.nodes {
                        if sel.intersects(node_rect(n)) {
                            st.selected.insert(n.id);
                        }
                    }
                    st.active = st.selected.iter().next().copied();
                }
                _ => {}
            }
        }
    } else if resp.clicked() {
        if let Some(p) = tool_pos {
            match hit_test(g, to_world(st, p), st.zoom, touch) {
                Hit::Node(n) | Hit::Socket { node: n, .. } => {
                    if mods.shift && st.selected.contains(&n) {
                        st.selected.remove(&n);
                    } else {
                        if !mods.shift {
                            st.selected.clear();
                        }
                        st.selected.insert(n);
                    }
                    st.active = Some(n);
                    st.frame_sel = None;
                }
                Hit::Frame(f) => {
                    st.frame_sel = Some(f);
                    st.selected.clear();
                }
                Hit::None => {
                    st.selected.clear();
                    st.active = None;
                    st.frame_sel = None;
                    st.status = None;
                }
            }
        }
    }

    // ----- drawing
    painter.rect_filled(rect, 4.0, Color32::from_gray(28));
    let grid = 40.0 * st.zoom;
    if grid > 8.0 {
        let o = to_screen(st, Pos2::ZERO);
        let gc = Color32::from_gray(38);
        let mut x = rect.min.x + (o.x - rect.min.x).rem_euclid(grid);
        while x < rect.max.x {
            painter.line_segment([Pos2::new(x, rect.min.y), Pos2::new(x, rect.max.y)], Stroke::new(1.0, gc));
            x += grid;
        }
        let mut y = rect.min.y + (o.y - rect.min.y).rem_euclid(grid);
        while y < rect.max.y {
            painter.line_segment([Pos2::new(rect.min.x, y), Pos2::new(rect.max.x, y)], Stroke::new(1.0, gc));
            y += grid;
        }
    }
    let z = st.zoom;
    let font = |s: f32| egui::FontId::proportional((s * z).clamp(7.0, 24.0));
    let readable = z >= 0.45;

    for (i, f) in g.frames.iter().enumerate() {
        let Some(fr) = frame_rect(g, f) else { continue };
        let r = Rect::from_min_max(to_screen(st, fr.min), to_screen(st, fr.max));
        let col = Color32::from_rgba_unmultiplied(f.color[0], f.color[1], f.color[2], 60);
        painter.rect_filled(r, 6.0, col);
        let sel = st.frame_sel == Some(i);
        painter.rect_stroke(r, 6.0, Stroke::new(if sel { 2.5 } else { 1.0 }, if sel { Color32::from_rgb(255, 160, 40) } else { Color32::from_gray(110) }), egui::StrokeKind::Inside);
        if readable {
            painter.text(r.min + Vec2::new(8.0, 6.0), egui::Align2::LEFT_TOP, &f.label, font(14.0), Color32::from_gray(225));
        }
    }

    // Links.
    let lw = (3.0 * z).clamp(2.5, 7.0);
    let link_path = |a: Pos2, b: Pos2| {
        let dx = ((b.x - a.x).abs() * 0.5).max(60.0 * z);
        egui::epaint::CubicBezierShape::from_points_stroke([a, a + Vec2::new(dx, 0.0), b - Vec2::new(dx, 0.0), b], false, Color32::TRANSPARENT, Stroke::NONE)
    };
    for l in &g.links {
        let (Some(a), Some(b)) = (g.node(l.from), g.node(l.to)) else { continue };
        let ty = g.socket_ty(l.from, false, l.from_sock).unwrap_or(SockTy::Float);
        let lit = st.selected.contains(&l.from) || st.selected.contains(&l.to);
        let mut sh = link_path(to_screen(st, sock_pos(a, false, l.from_sock)), to_screen(st, sock_pos(b, true, l.to_sock)));
        sh.stroke = Stroke::new(if lit { lw + 1.5 } else { lw }, if lit { Color32::WHITE } else { sock_color(ty) }).into();
        painter.add(sh);
    }
    // The link being dragged.
    if let (Some(Drag::Link { node, sock, from_output }), Some(p)) = (&st.drag, ptr) {
        if let Some(n) = g.node(*node) {
            let fixed = to_screen(st, sock_pos(n, !*from_output, *sock));
            let (a, b) = if *from_output { (fixed, p) } else { (p, fixed) };
            let ty = g.socket_ty(*node, !*from_output, *sock).unwrap_or(SockTy::Float);
            let mut sh = link_path(a, b);
            sh.stroke = Stroke::new(lw, sock_color(ty)).into();
            painter.add(sh);
        }
    }

    // Nodes.
    let sr = (6.5 * z).clamp(5.0, 13.0);
    for n in &g.nodes {
        let r = Rect::from_min_max(to_screen(st, node_rect(n).min), to_screen(st, node_rect(n).max));
        if !r.intersects(rect) {
            continue;
        }
        let sel = st.selected.contains(&n.id);
        painter.rect_filled(r, 6.0 * z, Color32::from_gray(46));
        let head = Rect::from_min_size(r.min, Vec2::new(r.width(), HEAD * z));
        painter.rect_filled(head, 6.0 * z, kind_color(n.kind));
        painter.rect_stroke(r, 6.0 * z, Stroke::new(if sel { 2.5 } else { 1.0 }, if sel { Color32::from_rgb(255, 160, 40) } else { Color32::from_gray(15) }), egui::StrokeKind::Inside);
        if readable {
            painter.text(head.left_center() + Vec2::new(8.0 * z, 0.0), egui::Align2::LEFT_CENTER, tr(n.kind.name()), font(13.0), Color32::WHITE);
        }
        let outs = n.kind.outputs();
        let ins = n.kind.inputs();
        if n.kind.field_only() {
            if n.kind == NodeKind::MacroInputs {
                for (i, (name, _)) in outs.iter().enumerate() {
                    let v = n.values.get(i).copied().unwrap_or([0.5, 0.0, 0.0, 1.0]);
                    let sp = to_screen(st, sock_pos(n, false, i));
                    if readable {
                        let left = Pos2::new(r.min.x + 8.0 * z, sp.y);
                        painter.text(left, egui::Align2::LEFT_CENTER, format!("{:.2}", v[0]), font(11.0), Color32::from_gray(170));
                        painter.text(sp - Vec2::new(sr + 4.0, 0.0), egui::Align2::RIGHT_CENTER, tr(name), font(12.0), Color32::from_gray(220));
                    }
                }
            } else {
                // The value lives in the node itself.
                let v = n.values[0];
                let row = Rect::from_min_size(r.min + Vec2::new(8.0, HEAD * z + 3.0), Vec2::new(r.width() - 16.0, ROW * z - 6.0));
                if n.kind == NodeKind::Rgb {
                    painter.rect_filled(row, 3.0, c32(v));
                } else if readable {
                    painter.text(row.left_center(), egui::Align2::LEFT_CENTER, format!("{:.3}", v[0]), font(12.0), Color32::from_gray(220));
                }
            }
        }
        for (i, (name, ty)) in outs.iter().enumerate() {
            let sp = to_screen(st, sock_pos(n, false, i));
            painter.circle(sp, sr, sock_color(*ty), Stroke::new(1.0, Color32::BLACK));
            if readable && !n.kind.field_only() {
                painter.text(sp - Vec2::new(sr + 4.0, 0.0), egui::Align2::RIGHT_CENTER, tr(name), font(12.0), Color32::from_gray(215));
            }
        }
        if !n.kind.field_only() {
            for (i, d) in ins.iter().enumerate() {
                let sp = to_screen(st, sock_pos(n, true, i));
                painter.circle(sp, sr, sock_color(d.ty), Stroke::new(1.0, Color32::BLACK));
                if !readable {
                    continue;
                }
                painter.text(sp + Vec2::new(sr + 4.0, 0.0), egui::Align2::LEFT_CENTER, tr(d.name), font(12.0), Color32::from_gray(215));
                if !g.is_linked(n.id, i) {
                    let v = n.values.get(i).copied().unwrap_or(d.default);
                    let right = Pos2::new(r.max.x - 8.0 * z, sp.y);
                    match d.ty {
                        SockTy::Color => {
                            painter.rect_filled(Rect::from_center_size(right - Vec2::new(14.0 * z, 0.0), Vec2::new(28.0 * z, 12.0 * z)), 3.0, c32(v));
                        }
                        SockTy::Float => {
                            painter.text(right, egui::Align2::RIGHT_CENTER, format!("{:.2}", v[0]), font(11.0), Color32::from_gray(150));
                        }
                        SockTy::Vector if !matches!(d.name, "Vector") => {
                            painter.text(right, egui::Align2::RIGHT_CENTER, format!("{:.1} {:.1} {:.1}", v[0], v[1], v[2]), font(10.0), Color32::from_gray(150));
                        }
                        _ => {}
                    }
                }
            }
        }
        if n.kind == NodeKind::ColorRamp {
            let y = n.pos[1] + HEAD + ROW * rows(n.kind) as f32 + 2.0;
            let bar = Rect::from_min_max(to_screen(st, Pos2::new(n.pos[0] + 8.0, y)), to_screen(st, Pos2::new(n.pos[0] + NODE_W - 8.0, y + RAMP_H - 6.0)));
            let steps = 24;
            for k in 0..steps {
                let t = (k as f32 + 0.5) / steps as f32;
                let c = ramp_at(&n.ramp, t);
                let x0 = bar.min.x + bar.width() * k as f32 / steps as f32;
                let x1 = bar.min.x + bar.width() * (k + 1) as f32 / steps as f32 + 0.5;
                painter.rect_filled(Rect::from_min_max(Pos2::new(x0, bar.min.y), Pos2::new(x1, bar.max.y)), 0.0, c32(c));
            }
        }
    }

    // Box select.
    if let (Some(Drag::Box(s)), Some(p)) = (&st.drag, ptr) {
        let r = Rect::from_two_pos(*s, p);
        painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(255, 160, 40, 30));
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_rgb(255, 160, 40)), egui::StrokeKind::Inside);
    }
    // Hint + status.
    if g.nodes.len() <= 2 && g.links.len() <= 1 && readable {
        let hint = if crate::ui::shell::is_touch_ui(ui.ctx()) {
            tr("Tap + Add to add a node. Drag from a socket to connect.")
        } else {
            tr("Shift+A or + Add: add a node. Drag from a socket to connect.")
        };
        painter.text(
            rect.center_bottom() - Vec2::new(0.0, 12.0),
            egui::Align2::CENTER_BOTTOM,
            hint,
            egui::FontId::proportional(13.0),
            Color32::from_gray(140),
        );
    }
    if let Some(s) = st.status {
        painter.text(rect.left_bottom() + Vec2::new(10.0, -10.0), egui::Align2::LEFT_BOTTOM, tr(s), egui::FontId::proportional(13.0), Color32::from_rgb(255, 150, 120));
    }

    add_popup(st, ui, g);
}

fn ramp_at(stops: &[(f32, [f32; 4])], t: f32) -> [f32; 4] {
    let mut c = stops.first().map(|s| s.1).unwrap_or([t, t, t, 1.0]);
    for w in stops.windows(2) {
        if t >= w[0].0 {
            let k = ((t - w[0].0) / (w[1].0 - w[0].0).max(1e-6)).clamp(0.0, 1.0);
            for (i, ci) in c.iter_mut().enumerate() {
                *ci = w[0].1[i] + (w[1].1[i] - w[0].1[i]) * k;
            }
        }
    }
    c
}

/// A graph always keeps its input and output nodes.
fn ensure_io(g: &mut NodeGraph) {
    let need: &[NodeKind] = match g.domain {
        Domain::Material => &[NodeKind::MaterialOutput],
        Domain::Geometry => &[NodeKind::GroupInput, NodeKind::GroupOutput],
    };
    for (i, k) in need.iter().enumerate() {
        if !g.nodes.iter().any(|n| n.kind == *k) {
            g.add_node(*k, [i as f32 * 260.0, 0.0]);
        }
    }
}

// ------------------------------------------------------------ add menu

fn add_popup(st: &mut NodeEditor, ui: &mut egui::Ui, g: &mut NodeGraph) {
    let Some(menu) = st.add.as_mut() else { return };
    let ctx = ui.ctx().clone();
    let kinds: Vec<NodeKind> = match g.domain {
        Domain::Material => NodeKind::MATERIAL.to_vec(),
        Domain::Geometry => NodeKind::GEOMETRY.to_vec(),
    };
    let mut chosen = None;
    let mut close = false;
    let area = egui::Area::new(egui::Id::unique("node_add_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(menu.screen)
        .constrain(true)
        .show(&ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(240.0);
                let te = ui.add(egui::TextEdit::singleline(&mut menu.search).hint_text(tr("Search…")).desired_width(f32::INFINITY));
                if !te.has_focus() && !ui.memory(|m| m.focused().is_some()) {
                    te.request_focus();
                }
                let q = menu.search.trim().to_lowercase();
                let matches = |k: &NodeKind| q.is_empty() || k.name().to_lowercase().contains(&q) || tr(k.name()).to_lowercase().contains(&q);
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    let mut last = "";
                    for k in kinds.iter().filter(|k| matches(k)) {
                        // Output/input nodes exist once.
                        if matches!(k, NodeKind::MaterialOutput | NodeKind::GroupOutput | NodeKind::GroupInput) && g.nodes.iter().any(|n| n.kind == *k) {
                            continue;
                        }
                        if q.is_empty() && k.category() != last {
                            last = k.category();
                            ui.label(RichText::new(tr(last)).weak().small());
                        }
                        if ui.add(egui::Button::new(tr(k.name())).min_size(Vec2::new(ui.available_width(), 32.0))).clicked() {
                            chosen = Some(*k);
                        }
                    }
                });
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    chosen = kinds.iter().copied().find(|k| matches(k) && !(matches!(k, NodeKind::MaterialOutput | NodeKind::GroupOutput | NodeKind::GroupInput) && g.nodes.iter().any(|n| n.kind == *k)));
                }
            });
        });
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    if ui.input(|i| i.pointer.any_pressed()) {
        if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
            if !area.response.rect.contains(p) {
                close = true;
            }
        }
    }
    if let Some(k) = chosen {
        let w = menu.world;
        if let Some(id) = g.add_node(k, [w.x, w.y]) {
            st.selected.clear();
            st.selected.insert(id);
            st.active = Some(id);
            st.frame_sel = None;
        }
        close = true;
    }
    if close {
        st.add = None;
    }
}

// ------------------------------------------------------------ side panel

fn side(st: &mut NodeEditor, ui: &mut egui::Ui, g: &mut NodeGraph) {
    if let Some(f) = st.frame_sel.filter(|f| *f < g.frames.len()) {
        ui.heading(tr("Node Frame"));
        ui.add(egui::TextEdit::singleline(&mut g.frames[f].label).desired_width(f32::INFINITY));
        let mut c = g.frames[f].color;
        if ui.color_edit_button_srgb(&mut c).changed() {
            g.frames[f].color = c;
        }
        if ui.button(format!("🗑 {}", tr("Delete Frame"))).clicked() {
            g.frames.remove(f);
            st.frame_sel = None;
        }
        return;
    }
    let Some(id) = st.active.filter(|id| g.node(*id).is_some()) else {
        ui.label(RichText::new(tr("Select a node to edit its values.")).weak());
        help(ui);
        return;
    };
    let kind = g.node(id).unwrap().kind;
    ui.heading(tr(kind.name()));
    let modes = kind.modes();
    if !modes.is_empty() {
        let n = g.node_mut(id).unwrap();
        let cur = (n.mode as usize).min(modes.len() - 1);
        egui::ComboBox::from_id_salt("node_mode").selected_text(tr(modes[cur])).width(ui.available_width() - 8.0).show_ui(ui, |ui| {
            for (i, m) in modes.iter().enumerate() {
                if ui.selectable_label(cur == i, tr(m)).clicked() {
                    n.mode = i as u32;
                }
            }
        });
    }
    let defs = kind.inputs();
    for (i, d) in defs.iter().enumerate() {
        if g.is_linked(id, i) {
            continue;
        }
        let n = g.node_mut(id).unwrap();
        if n.values.len() <= i {
            n.values.resize(i + 1, d.default);
        }
        let v = &mut n.values[i];
        match d.ty {
            SockTy::Float => {
                if matches!(d.name, "Metallic" | "Roughness" | "Factor") {
                    ui.add(egui::Slider::new(&mut v[0], 0.0..=1.0).text(tr(d.name)));
                } else {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut v[0]).update_while_editing(false).speed(0.05));
                        ui.label(tr(d.name));
                    });
                }
            }
            SockTy::Color => {
                ui.horizontal(|ui| {
                    let mut c = [v[0], v[1], v[2]];
                    if ui.color_edit_button_rgb(&mut c).changed() {
                        v[..3].copy_from_slice(&c);
                    }
                    ui.label(tr(d.name));
                });
            }
            SockTy::Vector if d.name != "Vector" => {
                ui.label(tr(d.name));
                ui.horizontal(|ui| {
                    for x in v.iter_mut().take(3) {
                        ui.add(egui::DragValue::new(x).update_while_editing(false).speed(0.05));
                    }
                });
            }
            _ => {}
        }
    }
    if kind == NodeKind::ColorRamp {
        ramp_editor(ui, g.node_mut(id).unwrap());
    }
    help(ui);
}

fn ramp_editor(ui: &mut egui::Ui, n: &mut atlas_core::nodes::Node) {
    ui.separator();
    ui.label(tr("Color stops"));
    let mut remove = None;
    for (i, (pos, col)) in n.ramp.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(pos).update_while_editing(false).speed(0.01).range(0.0..=1.0));
            let mut c = [col[0], col[1], col[2]];
            if ui.color_edit_button_rgb(&mut c).changed() {
                col[..3].copy_from_slice(&c);
            }
            if ui.small_button("✕").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove.filter(|_| n.ramp.len() > 2) {
        n.ramp.remove(i);
    }
    if ui.button(format!("+ {}", tr("Add Stop"))).clicked() && n.ramp.len() < 12 {
        let mid = 0.5;
        let c = ramp_at(&n.ramp, mid);
        n.ramp.push((mid, c));
    }
    n.ramp.sort_by(|a, b| a.0.total_cmp(&b.0));
}

fn help(ui: &mut egui::Ui) {
    if crate::ui::shell::is_touch_ui(ui.ctx()) {
        return;
    }
    ui.add_space(10.0);
    ui.separator();
    ui.label(
        RichText::new(tr("Shift+A add · drag sockets to connect · X delete · Shift+D duplicate · Ctrl+J frame · A select all · wheel or pinch to zoom"))
            .weak()
            .small(),
    );
}
