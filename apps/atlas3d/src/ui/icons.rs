//! Native `egui::Painter` vector icons authored on a 16x16 grid with 1.5px strokes.
//! Zero external SVG dependencies, crisp at any DPI, and 100% pure ASCII source
//! so every icon passes `no_interface_symbol_is_drawn_as_a_square`.

use atlas_core::scene::ObjKind;
use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(dead_code)]
pub enum Icon {
    // Core chrome & navigation
    Menu,
    Plus,
    Close,
    Check,
    ChevronDown,
    ChevronUp,
    ChevronLeft,
    ChevronRight,
    Play,
    Pause,
    Eye,
    EyeOff,
    Search,
    Sheet,
    Undo,
    Redo,
    Home,
    Duplicate,
    Trash,
    Focus,
    Save,
    Render,
    SidebarRight,
    Timeline,
    MultiSelect,
    Pie,
    Star,
    Settings,
    Sliders,
    More,
    Grip,
    Edit,
    Reset,
    Warning,
    ArrowRight,

    // Transform & modeling tools
    Select,
    Move,
    Rotate,
    Scale,
    Extrude,
    Bevel,
    LoopCut,
    Inset,
    Knife,
    Subdivide,
    Brush,
    Smooth,
    Uv,
    Grid,
    Wireframe,
    Snap,
    Sun,
    Audio,

    // 6 distinct Sculpt brushes + tactile rail icons
    BrushDraw,
    BrushSmooth,
    BrushGrab,
    BrushInflate,
    BrushFlatten,
    BrushMask,
    Radius,
    Droplet,

    // All 11 ObjKind silhouettes
    Mesh,
    Curve,
    Text,
    Light,
    Camera,
    Empty,
    Rig,
    Emitter,
    Instance,
    Lattice,
    Metaball,
    Nodes,
    Fx,

    // Outliner & Inspector semantic icons
    Folder,
    FolderPlus,
    Lock,
    Unlock,
    RenderCam,
    Modifiers,
    Constraints,
    Material,
    World,
    Diamond,
    DiamondOutline,
    CheckboxOn,
    CheckboxOff,

    // Timeline & Viewport Navigation
    JumpStart,
    PrevKey,
    NextKey,
    JumpEnd,
    Onion,
    MotionPath,
    Record,
    Pan,
    Zoom,
    Ortho,
    FrameAll,
}

impl Icon {
    /// Map every `ObjKind` variant to its dedicated vector icon silhouette.
    pub const fn for_obj_kind(kind: &ObjKind) -> Icon {
        match kind {
            ObjKind::Mesh(_) => Icon::Mesh,
            ObjKind::Curve(_) => Icon::Curve,
            ObjKind::Text(_) => Icon::Text,
            ObjKind::Light(_) => Icon::Light,
            ObjKind::Camera(_) => Icon::Camera,
            ObjKind::Empty => Icon::Empty,
            ObjKind::Armature(_) => Icon::Rig,
            ObjKind::Emitter(_) => Icon::Emitter,
            ObjKind::CollectionInstance(_) => Icon::Instance,
            ObjKind::Lattice(_) => Icon::Lattice,
            ObjKind::Meta(_) => Icon::Metaball,
            ObjKind::Pencil(_) => Icon::Brush,
        }
    }
}

#[cfg(test)]
impl Icon {
    pub const ALL: [Icon; 98] = [
        Icon::Menu, Icon::Plus, Icon::Close, Icon::Check, Icon::ChevronDown,
        Icon::ChevronUp, Icon::ChevronLeft, Icon::ChevronRight, Icon::Play, Icon::Pause, Icon::Eye,
        Icon::EyeOff, Icon::Search, Icon::Sheet, Icon::Undo, Icon::Redo, Icon::Home,
        Icon::Duplicate, Icon::Trash, Icon::Focus, Icon::Save, Icon::Render,
        Icon::SidebarRight, Icon::Timeline,
        Icon::MultiSelect, Icon::Pie, Icon::Star, Icon::Settings, Icon::Sliders,
        Icon::More, Icon::Grip, Icon::Edit, Icon::Reset, Icon::Warning,
        Icon::ArrowRight, Icon::Select, Icon::Move, Icon::Rotate, Icon::Scale, Icon::Extrude,
        Icon::Bevel, Icon::LoopCut, Icon::Inset, Icon::Knife, Icon::Subdivide, Icon::Brush,
        Icon::Smooth, Icon::Uv, Icon::Grid, Icon::Wireframe, Icon::Snap, Icon::Sun,
        Icon::Audio, Icon::BrushDraw, Icon::BrushSmooth, Icon::BrushGrab, Icon::BrushInflate,
        Icon::BrushFlatten, Icon::BrushMask, Icon::Radius, Icon::Droplet, Icon::Mesh, Icon::Curve, Icon::Text, Icon::Light,
        Icon::Camera, Icon::Empty, Icon::Rig, Icon::Emitter, Icon::Instance, Icon::Lattice,
        Icon::Metaball, Icon::Nodes, Icon::Fx, Icon::Folder, Icon::FolderPlus,
        Icon::Lock, Icon::Unlock, Icon::RenderCam, Icon::Modifiers, Icon::Constraints,
        Icon::Material, Icon::World, Icon::Diamond, Icon::DiamondOutline, Icon::CheckboxOn,
        Icon::CheckboxOff, Icon::JumpStart, Icon::PrevKey, Icon::NextKey, Icon::JumpEnd,
        Icon::Onion, Icon::MotionPath, Icon::Record, Icon::Pan, Icon::Zoom, Icon::Ortho,
        Icon::FrameAll,
    ];
}

/// Paint a crisp 16x16-authored vector icon centered inside `rect`.
pub fn paint(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let side = rect.width().min(rect.height()).max(8.0);
    let s = side / 16.0;
    let o = rect.center() - Vec2::splat(side * 0.5);
    let pt = |x: f32, y: f32| Pos2::new(o.x + x * s, o.y + y * s);
    let sw = (1.5 * s).clamp(1.2, 2.2);
    let st = Stroke::new(sw, color);

    let line = |a: (f32, f32), b: (f32, f32)| {
        painter.line_segment([pt(a.0, a.1), pt(b.0, b.1)], st);
    };
    let poly = |pts: &[(f32, f32)], closed: bool| {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| pt(x, y)).collect();
        if closed {
            painter.add(Shape::closed_line(v, st));
        } else {
            painter.add(Shape::line(v, st));
        }
    };

    match icon {
        Icon::Menu => {
            line((2.8, 4.4), (13.2, 4.4));
            line((2.8, 8.0), (13.2, 8.0));
            line((2.8, 11.6), (13.2, 11.6));
        }
        Icon::Plus => {
            line((8.0, 3.0), (8.0, 13.0));
            line((3.0, 8.0), (13.0, 8.0));
        }
        Icon::Close => {
            line((4.0, 4.0), (12.0, 12.0));
            line((12.0, 4.0), (4.0, 12.0));
        }
        Icon::Check => poly(&[(3.0, 8.4), (6.3, 11.7), (13.0, 4.6)], false),
        Icon::ChevronDown => poly(&[(4.2, 6.0), (8.0, 10.0), (11.8, 6.0)], false),
        Icon::ChevronUp => poly(&[(4.2, 10.0), (8.0, 6.0), (11.8, 10.0)], false),
        Icon::ChevronLeft => poly(&[(10.0, 4.2), (6.0, 8.0), (10.0, 11.8)], false),
        Icon::ChevronRight => poly(&[(6.0, 4.2), (10.0, 8.0), (6.0, 11.8)], false),
        Icon::Play => {
            painter.add(Shape::convex_polygon(
                vec![pt(4.4, 3.0), pt(12.8, 8.0), pt(4.4, 13.0)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Render | Icon::RenderCam => {
            painter.rect_stroke(Rect::from_min_max(pt(2.0, 4.4), pt(14.0, 12.8)), 2.0 * s, st, StrokeKind::Middle);
            poly(&[(5.2, 4.4), (6.4, 2.6), (9.6, 2.6), (10.8, 4.4)], false);
            painter.circle_stroke(pt(8.0, 8.6), 2.3 * s, st);
            painter.circle_filled(pt(12.1, 6.2), 0.7 * s, color);
        }
        Icon::Pause => {
            painter.rect_filled(Rect::from_min_max(pt(4.0, 3.2), pt(6.8, 12.8)), 1.0 * s, color);
            painter.rect_filled(Rect::from_min_max(pt(9.2, 3.2), pt(12.0, 12.8)), 1.0 * s, color);
        }
        Icon::Diamond => {
            painter.add(Shape::convex_polygon(
                vec![pt(8.0, 2.8), pt(13.2, 8.0), pt(8.0, 13.2), pt(2.8, 8.0)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::DiamondOutline => {
            poly(&[(8.0, 3.0), (13.0, 8.0), (8.0, 13.0), (3.0, 8.0)], true);
        }
        Icon::Eye => {
            poly(&[(1.8, 8.0), (4.5, 4.6), (8.0, 3.8), (11.5, 4.6), (14.2, 8.0), (11.5, 11.4), (8.0, 12.2), (4.5, 11.4)], true);
            painter.circle_stroke(pt(8.0, 8.0), 2.0 * s, st);
        }
        Icon::EyeOff => {
            poly(&[(2.4, 8.0), (5.0, 5.2), (8.0, 4.5), (11.0, 5.2), (13.6, 8.0), (11.0, 10.8), (8.0, 11.5), (5.0, 10.8)], true);
            line((2.5, 2.5), (13.5, 13.5));
        }
        Icon::Mesh => {
            poly(&[(8.0, 2.0), (13.8, 5.4), (13.8, 10.6), (8.0, 14.0), (2.2, 10.6), (2.2, 5.4)], true);
            line((8.0, 8.6), (8.0, 14.0));
            line((13.8, 5.4), (8.0, 8.6));
            line((2.2, 5.4), (8.0, 8.6));
        }
        Icon::Curve => {
            poly(&[(3.0, 12.5), (3.6, 8.5), (6.5, 8.0), (9.5, 8.0), (12.4, 7.5), (13.0, 3.5)], false);
            painter.circle_filled(pt(3.0, 12.5), 1.4 * s, color);
            painter.circle_filled(pt(13.0, 3.5), 1.4 * s, color);
        }
        Icon::Text => {
            line((3.0, 3.4), (13.0, 3.4));
            line((8.0, 3.4), (8.0, 13.0));
            line((5.6, 13.0), (10.4, 13.0));
        }
        Icon::Rig => {
            painter.circle_stroke(pt(8.0, 3.3), 1.7 * s, st);
            line((8.0, 5.0), (8.0, 9.6));
            line((4.2, 6.8), (11.8, 6.8));
            line((8.0, 9.6), (5.2, 13.6));
            line((8.0, 9.6), (10.8, 13.6));
        }
        Icon::Light | Icon::Sun => {
            painter.circle_stroke(pt(8.0, 8.0), 2.8 * s, st);
            line((8.0, 2.0), (8.0, 3.7));
            line((8.0, 12.3), (8.0, 14.0));
            line((2.0, 8.0), (3.7, 8.0));
            line((12.3, 8.0), (14.0, 8.0));
            line((3.8, 3.8), (5.0, 5.0));
            line((11.0, 11.0), (12.2, 12.2));
            line((12.2, 3.8), (11.0, 5.0));
            line((5.0, 11.0), (3.8, 12.2));
        }
        Icon::Camera => {
            painter.rect_stroke(Rect::from_min_max(pt(2.0, 4.4), pt(10.2, 11.6)), 1.6 * s, st, StrokeKind::Middle);
            poly(&[(10.2, 6.8), (13.8, 4.9), (13.8, 11.1), (10.2, 9.2)], false);
        }
        Icon::Empty => {
            line((8.0, 2.4), (8.0, 8.4));
            line((8.0, 8.4), (3.0, 12.2));
            line((8.0, 8.4), (13.0, 12.2));
            painter.circle_filled(pt(8.0, 8.4), 1.2 * s, color);
        }
        Icon::Emitter => {
            painter.circle_filled(pt(8.0, 8.0), 1.6 * s, color);
            for &(x, y) in &[(4.0, 4.2), (12.0, 4.2), (3.0, 9.2), (13.0, 9.2), (5.5, 13.0), (10.5, 13.0), (8.0, 2.8)] {
                painter.circle_filled(pt(x, y), 1.0 * s, color);
            }
        }
        Icon::Instance => {
            painter.rect_stroke(Rect::from_min_max(pt(2.4, 5.2), pt(10.0, 13.0)), 1.4 * s, st, StrokeKind::Middle);
            poly(&[(5.8, 5.2), (5.8, 2.8), (13.4, 2.8), (13.4, 10.4), (10.0, 10.4)], false);
            painter.circle_filled(pt(6.2, 9.1), 1.1 * s, color);
        }
        Icon::Lattice => {
            painter.rect_stroke(Rect::from_min_max(pt(2.6, 2.6), pt(13.4, 13.4)), 1.0 * s, st, StrokeKind::Middle);
            line((6.2, 2.6), (6.2, 13.4));
            line((9.8, 2.6), (9.8, 13.4));
            line((2.6, 6.2), (13.4, 6.2));
            line((2.6, 9.8), (13.4, 9.8));
        }
        Icon::Metaball => {
            painter.circle_stroke(pt(6.2, 9.0), 3.6 * s, st);
            painter.circle_stroke(pt(10.6, 6.2), 2.6 * s, st);
        }
        Icon::Nodes => {
            painter.rect_stroke(Rect::from_min_max(pt(1.8, 2.8), pt(6.4, 7.4)), 1.2 * s, st, StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(pt(9.6, 8.6), pt(14.2, 13.2)), 1.2 * s, st, StrokeKind::Middle);
            poly(&[(6.4, 5.1), (8.2, 5.1), (8.2, 10.9), (9.6, 10.9)], false);
        }
        Icon::Fx => {
            line((2.8, 4.4), (13.2, 4.4));
            line((2.8, 8.0), (9.6, 8.0));
            line((2.8, 11.6), (11.2, 11.6));
            painter.circle_stroke(pt(11.6, 8.0), 1.6 * s, st);
        }
        Icon::Search => {
            painter.circle_stroke(pt(7.0, 7.0), 4.1 * s, st);
            line((10.2, 10.2), (13.8, 13.8));
        }
        Icon::Sheet => {
            painter.rect_stroke(Rect::from_min_max(pt(2.4, 2.8), pt(13.6, 13.2)), 2.0 * s, st, StrokeKind::Middle);
            line((2.4, 8.4), (13.6, 8.4));
        }
        Icon::SidebarRight => {
            painter.rect_stroke(Rect::from_min_max(pt(2.2, 2.8), pt(13.8, 13.2)), 2.0 * s, st, StrokeKind::Middle);
            line((9.6, 2.8), (9.6, 13.2));
            line((11.0, 6.2), (12.4, 6.2));
            line((11.0, 9.8), (12.4, 9.8));
        }
        Icon::Timeline => {
            line((2.2, 4.6), (13.8, 4.6));
            painter.rect_filled(Rect::from_min_max(pt(4.8, 2.2), pt(8.0, 4.8)), 0.8 * s, color);
            line((6.4, 4.6), (6.4, 13.6));
            line((2.2, 10.2), (13.8, 10.2));
            painter.add(Shape::convex_polygon(
                vec![pt(11.4, 8.2), pt(13.4, 10.2), pt(11.4, 12.2), pt(9.4, 10.2)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Undo => {
            poly(&[(5.4, 5.4), (10.2, 5.4), (12.6, 6.8), (12.6, 10.6), (10.2, 12.2), (6.6, 12.2)], false);
            poly(&[(7.8, 3.0), (5.0, 5.4), (7.8, 7.8)], false);
        }
        Icon::Redo => {
            poly(&[(10.6, 5.4), (5.8, 5.4), (3.4, 6.8), (3.4, 10.6), (5.8, 12.2), (9.4, 12.2)], false);
            poly(&[(8.2, 3.0), (11.0, 5.4), (8.2, 7.8)], false);
        }
        Icon::Select => {
            poly(&[(3.5, 2.5), (7.5, 13.4), (9.3, 9.3), (13.4, 7.5)], true);
        }
        Icon::Move => {
            line((8.0, 2.2), (8.0, 13.8));
            line((2.2, 8.0), (13.8, 8.0));
            poly(&[(6.0, 4.2), (8.0, 2.2), (10.0, 4.2)], false);
            poly(&[(6.0, 11.8), (8.0, 13.8), (10.0, 11.8)], false);
            poly(&[(4.2, 6.0), (2.2, 8.0), (4.2, 10.0)], false);
            poly(&[(11.8, 6.0), (13.8, 8.0), (11.8, 10.0)], false);
        }
        Icon::Rotate => {
            let mut pts = Vec::with_capacity(14);
            for i in 0..14 {
                let a = -0.35 + (i as f32 / 13.0) * std::f32::consts::PI * 1.55;
                pts.push((8.0 + a.cos() * 4.8, 8.0 + a.sin() * 4.8));
            }
            poly(&pts, false);
            poly(&[(12.5, 3.4), (12.5, 6.4), (9.5, 6.4)], false);
        }
        Icon::Scale => {
            painter.rect_stroke(Rect::from_min_max(pt(2.8, 2.8), pt(13.2, 13.2)), 1.6 * s, st, StrokeKind::Middle);
            line((6.0, 10.0), (10.4, 5.6));
            poly(&[(7.6, 5.6), (10.4, 5.6), (10.4, 8.4)], false);
        }
        Icon::Extrude => {
            painter.rect_stroke(Rect::from_min_max(pt(2.8, 8.2), pt(13.2, 13.4)), 1.2 * s, st, StrokeKind::Middle);
            poly(&[(5.0, 8.2), (5.0, 4.2), (11.0, 4.2), (11.0, 8.2)], false);
            line((8.0, 2.0), (8.0, 4.2));
        }
        Icon::Bevel => {
            poly(&[(3.0, 13.0), (3.0, 6.6), (6.6, 3.0), (13.0, 3.0), (13.0, 13.0)], true);
            line((6.6, 3.0), (6.6, 6.6));
            line((3.0, 6.6), (6.6, 6.6));
        }
        Icon::LoopCut => {
            painter.rect_stroke(Rect::from_min_max(pt(2.8, 2.8), pt(13.2, 13.2)), 1.5 * s, st, StrokeKind::Middle);
            line((8.0, 2.8), (8.0, 13.2));
        }
        Icon::Inset => {
            painter.rect_stroke(Rect::from_min_max(pt(2.4, 2.4), pt(13.6, 13.6)), 1.4 * s, st, StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(pt(5.4, 5.4), pt(10.6, 10.6)), 0.8 * s, st, StrokeKind::Middle);
        }
        Icon::Knife => {
            poly(&[(3.0, 13.0), (11.2, 3.2), (13.2, 5.2), (7.6, 11.4), (3.0, 13.0)], true);
            line((2.4, 13.4), (6.0, 13.4));
        }
        Icon::Subdivide => {
            painter.rect_stroke(Rect::from_min_max(pt(2.4, 2.4), pt(13.6, 13.6)), 1.2 * s, st, StrokeKind::Middle);
            line((6.1, 2.4), (6.1, 13.6));
            line((9.9, 2.4), (9.9, 13.6));
            line((2.4, 6.1), (13.6, 6.1));
            line((2.4, 9.9), (13.6, 9.9));
        }
        Icon::Brush | Icon::Edit => {
            poly(&[(11.6, 2.8), (13.2, 4.4), (7.0, 10.6), (4.6, 11.4), (5.4, 9.0)], true);
            line((3.0, 13.0), (5.2, 12.2));
        }
        Icon::Smooth => {
            poly(&[(2.4, 10.5), (5.0, 5.8), (8.0, 8.2), (11.0, 10.6), (13.6, 5.8)], false);
        }
        Icon::BrushDraw => {
            // Raised ridge arc + chisel tip pointing at crest.
            poly(&[(2.2, 12.4), (5.2, 12.4), (8.0, 8.6), (10.8, 12.4), (13.8, 12.4)], false);
            line((8.0, 2.6), (8.0, 6.8));
            poly(&[(6.2, 5.0), (8.0, 6.8), (9.8, 5.0)], false);
        }
        Icon::BrushSmooth => {
            // Smooth flattened sine contour with calming center bar.
            poly(&[(2.2, 10.6), (4.8, 7.6), (8.0, 7.2), (11.2, 7.6), (13.8, 10.6)], false);
            line((4.4, 12.2), (11.6, 12.2));
        }
        Icon::BrushGrab => {
            // Directional pull arrow stretching a surface arc.
            poly(&[(2.4, 12.2), (6.0, 11.4), (9.8, 7.4), (12.6, 4.6)], false);
            poly(&[(9.4, 4.6), (12.6, 4.6), (12.6, 7.8)], false);
            painter.circle_stroke(pt(6.2, 9.6), 2.2 * s, st);
        }
        Icon::BrushInflate => {
            // Center bubble expanding outward in 4 directions.
            painter.circle_stroke(pt(8.0, 8.0), 2.8 * s, st);
            line((8.0, 2.2), (8.0, 4.0));
            line((8.0, 12.0), (8.0, 13.8));
            line((2.2, 8.0), (4.0, 8.0));
            line((12.0, 8.0), (13.8, 8.0));
        }
        Icon::BrushFlatten => {
            // Horizontal leveling bar pressing down on surface.
            line((2.4, 10.6), (13.6, 10.6));
            line((8.0, 2.6), (8.0, 8.2));
            poly(&[(5.8, 6.2), (8.0, 8.4), (10.2, 6.2)], false);
            line((3.6, 13.0), (12.4, 13.0));
        }
        Icon::BrushMask => {
            // Masked circle with crisp diagonal hatch lines.
            painter.circle_stroke(pt(8.0, 8.0), 5.2 * s, st);
            line((4.6, 11.4), (11.4, 4.6));
            line((3.8, 8.2), (8.2, 3.8));
            line((7.8, 12.2), (12.2, 7.8));
        }
        Icon::Radius => {
            // Crisp concentric brush radius ring with center dot and radius tick.
            painter.circle_stroke(pt(8.0, 8.0), 5.6 * s, st);
            painter.circle_filled(pt(8.0, 8.0), 1.4 * s, color);
            line((8.0, 8.0), (12.2, 5.2));
        }
        Icon::Droplet => {
            // Clean strength / pressure teardrop silhouette.
            poly(
                &[
                    (8.0, 2.2),
                    (11.6, 7.2),
                    (12.2, 9.6),
                    (11.2, 12.0),
                    (9.4, 13.4),
                    (6.6, 13.4),
                    (4.8, 12.0),
                    (3.8, 9.6),
                    (4.4, 7.2),
                ],
                true,
            );
        }
        Icon::Uv | Icon::Grid => {
            painter.rect_stroke(Rect::from_min_max(pt(2.5, 2.5), pt(13.5, 13.5)), 1.4 * s, st, StrokeKind::Middle);
            line((8.0, 2.5), (8.0, 13.5));
            line((2.5, 8.0), (13.5, 8.0));
        }
        Icon::Wireframe => {
            painter.rect_stroke(Rect::from_min_max(pt(2.5, 2.5), pt(13.5, 13.5)), 1.0 * s, st, StrokeKind::Middle);
            line((2.5, 2.5), (13.5, 13.5));
            line((13.5, 2.5), (2.5, 13.5));
        }
        Icon::Snap => {
            poly(&[(4.2, 13.0), (4.2, 7.0), (5.4, 4.2), (8.0, 3.2), (10.6, 4.2), (11.8, 7.0), (11.8, 13.0)], false);
            line((3.2, 11.0), (5.4, 11.0));
            line((10.6, 11.0), (12.8, 11.0));
        }
        Icon::Audio => {
            line((3.0, 7.0), (3.0, 9.5));
            line((5.5, 5.0), (5.5, 11.0));
            line((8.0, 3.2), (8.0, 12.8));
            line((10.5, 5.2), (10.5, 10.8));
            line((13.0, 6.8), (13.0, 9.4));
        }
        Icon::Home => {
            poly(&[(2.6, 7.8), (8.0, 2.8), (13.4, 7.8)], false);
            poly(&[(4.2, 7.4), (4.2, 13.0), (11.8, 13.0), (11.8, 7.4)], false);
        }
        Icon::Duplicate => {
            painter.rect_stroke(Rect::from_min_max(pt(2.5, 5.2), pt(10.2, 13.0)), 1.4 * s, st, StrokeKind::Middle);
            poly(&[(5.6, 5.2), (5.6, 2.8), (13.4, 2.8), (13.4, 10.4), (10.2, 10.4)], false);
        }
        Icon::Trash => {
            line((3.0, 4.6), (13.0, 4.6));
            poly(&[(6.2, 4.6), (6.2, 2.8), (9.8, 2.8), (9.8, 4.6)], false);
            poly(&[(4.4, 4.6), (5.0, 13.0), (11.0, 13.0), (11.6, 4.6)], false);
        }
        Icon::Focus => {
            poly(&[(2.5, 5.5), (2.5, 2.5), (5.5, 2.5)], false);
            poly(&[(10.5, 2.5), (13.5, 2.5), (13.5, 5.5)], false);
            poly(&[(13.5, 10.5), (13.5, 13.5), (10.5, 13.5)], false);
            poly(&[(5.5, 13.5), (2.5, 13.5), (2.5, 10.5)], false);
            painter.circle_filled(pt(8.0, 8.0), 1.6 * s, color);
        }
        Icon::FrameAll => {
            poly(&[(2.4, 5.6), (2.4, 2.4), (5.6, 2.4)], false);
            poly(&[(10.4, 2.4), (13.6, 2.4), (13.6, 5.6)], false);
            poly(&[(13.6, 10.4), (13.6, 13.6), (10.4, 13.6)], false);
            poly(&[(5.6, 13.6), (2.4, 13.6), (2.4, 10.4)], false);
            painter.rect_stroke(Rect::from_min_max(pt(5.8, 5.8), pt(10.2, 10.2)), 0.8 * s, st, StrokeKind::Middle);
        }
        Icon::Save => {
            poly(&[(3.0, 2.6), (11.2, 2.6), (13.2, 4.6), (13.2, 13.2), (3.0, 13.2)], true);
            painter.rect_stroke(Rect::from_min_max(pt(5.2, 2.6), pt(10.2, 6.2)), 0.5 * s, st, StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(pt(5.0, 9.0), pt(11.0, 13.2)), 0.5 * s, st, StrokeKind::Middle);
        }
        Icon::MultiSelect | Icon::CheckboxOn => {
            painter.rect_stroke(Rect::from_min_max(pt(2.6, 2.6), pt(13.4, 13.4)), 2.0 * s, st, StrokeKind::Middle);
            poly(&[(5.0, 8.2), (7.1, 10.3), (11.2, 5.8)], false);
        }
        Icon::CheckboxOff => {
            painter.rect_stroke(Rect::from_min_max(pt(2.6, 2.6), pt(13.4, 13.4)), 2.0 * s, st, StrokeKind::Middle);
        }
        Icon::Pie => {
            painter.circle_stroke(pt(8.0, 8.0), 5.4 * s, st);
            line((8.0, 8.0), (8.0, 2.6));
            line((8.0, 8.0), (13.4, 8.0));
        }
        Icon::Star => {
            poly(
                &[
                    (8.0, 2.2), (9.7, 6.0), (13.8, 6.4), (10.7, 9.1), (11.6, 13.2),
                    (8.0, 11.0), (4.4, 13.2), (5.3, 9.1), (2.2, 6.4), (6.3, 6.0),
                ],
                true,
            );
        }
        Icon::Settings => {
            painter.circle_stroke(pt(8.0, 8.0), 2.5 * s, st);
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                line(
                    (8.0 + a.cos() * 4.2, 8.0 + a.sin() * 4.2),
                    (8.0 + a.cos() * 5.8, 8.0 + a.sin() * 5.8),
                );
            }
        }
        Icon::Folder => {
            poly(&[(2.2, 4.2), (6.4, 4.2), (7.8, 5.8), (13.8, 5.8), (13.8, 12.6), (2.2, 12.6)], true);
        }
        Icon::FolderPlus => {
            poly(&[(2.2, 4.2), (6.2, 4.2), (7.6, 5.8), (13.8, 5.8), (13.8, 12.6), (2.2, 12.6)], true);
            line((8.0, 7.6), (8.0, 11.0));
            line((6.3, 9.3), (9.7, 9.3));
        }
        Icon::Lock => {
            painter.rect_stroke(Rect::from_min_max(pt(3.6, 7.4), pt(12.4, 13.4)), 1.4 * s, st, StrokeKind::Middle);
            poly(&[(5.4, 7.4), (5.4, 5.0), (6.4, 3.4), (9.6, 3.4), (10.6, 5.0), (10.6, 7.4)], false);
        }
        Icon::Unlock => {
            painter.rect_stroke(Rect::from_min_max(pt(3.6, 7.4), pt(12.4, 13.4)), 1.4 * s, st, StrokeKind::Middle);
            poly(&[(5.4, 7.4), (5.4, 4.8), (6.5, 3.2), (9.8, 3.2), (11.0, 4.4)], false);
        }
        Icon::Modifiers => {
            // Precision wrench silhouette.
            line((4.0, 12.0), (9.4, 6.6));
            poly(&[(9.4, 6.6), (8.8, 4.0), (10.8, 2.4), (11.6, 4.2), (13.4, 5.0), (11.8, 7.0), (9.4, 6.6)], false);
            painter.circle_filled(pt(4.0, 12.0), 1.4 * s, color);
        }
        Icon::Constraints => {
            // Two interlocking chain links.
            painter.rect_stroke(Rect::from_min_max(pt(2.4, 6.2), pt(8.8, 11.4)), 2.5 * s, st, StrokeKind::Middle);
            painter.rect_stroke(Rect::from_min_max(pt(7.2, 4.6), pt(13.6, 9.8)), 2.5 * s, st, StrokeKind::Middle);
        }
        Icon::Material => {
            // Shaded material sphere with specular crescent.
            painter.circle_stroke(pt(8.0, 8.0), 5.4 * s, st);
            poly(&[(8.0, 2.6), (10.6, 5.4), (10.6, 10.6), (8.0, 13.4)], false);
            line((8.0, 8.0), (13.2, 8.0));
            painter.circle_filled(pt(5.8, 5.8), 1.1 * s, color);
        }
        Icon::World => {
            painter.circle_stroke(pt(8.0, 8.0), 5.4 * s, st);
            line((2.8, 8.0), (13.2, 8.0));
            poly(&[(8.0, 2.6), (5.8, 5.4), (5.8, 10.6), (8.0, 13.4)], false);
            poly(&[(8.0, 2.6), (10.2, 5.4), (10.2, 10.6), (8.0, 13.4)], false);
        }
        Icon::Sliders => {
            line((2.4, 4.4), (13.6, 4.4));
            line((2.4, 8.0), (13.6, 8.0));
            line((2.4, 11.6), (13.6, 11.6));
            painter.circle_filled(pt(5.6, 4.4), 1.6 * s, color);
            painter.circle_filled(pt(10.6, 8.0), 1.6 * s, color);
            painter.circle_filled(pt(6.6, 11.6), 1.6 * s, color);
        }
        Icon::More => {
            painter.circle_filled(pt(3.8, 8.0), 1.3 * s, color);
            painter.circle_filled(pt(8.0, 8.0), 1.3 * s, color);
            painter.circle_filled(pt(12.2, 8.0), 1.3 * s, color);
        }
        Icon::Grip => {
            for &y in &[4.5, 8.0, 11.5] {
                painter.circle_filled(pt(6.0, y), 1.0 * s, color);
                painter.circle_filled(pt(10.0, y), 1.0 * s, color);
            }
        }
        Icon::Reset => {
            let mut pts = Vec::with_capacity(14);
            for i in 0..14 {
                let a = std::f32::consts::PI * 0.15 + (i as f32 / 13.0) * std::f32::consts::PI * 1.45;
                pts.push((8.0 + a.cos() * 4.8, 8.0 - a.sin() * 4.8));
            }
            poly(&pts, false);
            poly(&[(3.2, 4.0), (3.2, 7.2), (6.4, 7.2)], false);
        }
        Icon::Warning => {
            poly(&[(8.0, 2.4), (13.8, 13.0), (2.2, 13.0)], true);
            line((8.0, 6.2), (8.0, 9.4));
            painter.circle_filled(pt(8.0, 11.2), 0.8 * s, color);
        }
        Icon::ArrowRight => {
            line((2.8, 8.0), (12.8, 8.0));
            poly(&[(9.2, 4.4), (12.8, 8.0), (9.2, 11.6)], false);
        }
        Icon::JumpStart => {
            line((3.4, 3.4), (3.4, 12.6));
            painter.add(Shape::convex_polygon(
                vec![pt(12.6, 3.6), pt(5.4, 8.0), pt(12.6, 12.4)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::JumpEnd => {
            line((12.6, 3.4), (12.6, 12.6));
            painter.add(Shape::convex_polygon(
                vec![pt(3.4, 3.6), pt(10.6, 8.0), pt(3.4, 12.4)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::PrevKey => {
            poly(&[(6.4, 4.4), (2.8, 8.0), (6.4, 11.6)], false);
            painter.add(Shape::convex_polygon(
                vec![pt(10.4, 4.8), pt(13.6, 8.0), pt(10.4, 11.2), pt(7.2, 8.0)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::NextKey => {
            painter.add(Shape::convex_polygon(
                vec![pt(5.6, 4.8), pt(8.8, 8.0), pt(5.6, 11.2), pt(2.4, 8.0)],
                color,
                Stroke::NONE,
            ));
            poly(&[(9.6, 4.4), (13.2, 8.0), (9.6, 11.6)], false);
        }
        Icon::Onion => {
            painter.circle_stroke(pt(6.2, 8.0), 3.8 * s, st);
            painter.circle_stroke(pt(9.8, 8.0), 3.8 * s, st);
        }
        Icon::MotionPath => {
            poly(&[(2.6, 12.2), (5.8, 6.2), (10.2, 5.0), (13.4, 6.2)], false);
            painter.circle_filled(pt(2.6, 12.2), 1.3 * s, color);
            painter.circle_filled(pt(8.0, 5.4), 1.1 * s, color);
            poly(&[(11.2, 3.8), (13.4, 6.2), (10.8, 7.6)], false);
        }
        Icon::Record => {
            painter.circle_stroke(pt(8.0, 8.0), 5.2 * s, st);
            painter.circle_filled(pt(8.0, 8.0), 2.8 * s, color);
        }
        Icon::Pan => {
            // Open palm / 4-finger pan grab icon.
            line((4.4, 4.6), (4.4, 9.6));
            line((6.8, 3.0), (6.8, 9.2));
            line((9.2, 3.2), (9.2, 9.2));
            line((11.6, 5.0), (11.6, 9.6));
            poly(&[(4.4, 9.6), (5.2, 13.0), (10.8, 13.0), (11.6, 9.6)], false);
        }
        Icon::Zoom => {
            painter.circle_stroke(pt(6.8, 6.8), 4.2 * s, st);
            line((10.0, 10.0), (13.6, 13.6));
            line((6.8, 4.8), (6.8, 8.8));
            line((4.8, 6.8), (8.8, 6.8));
        }
        Icon::Ortho => {
            painter.rect_stroke(Rect::from_min_max(pt(2.6, 2.6), pt(13.4, 13.4)), 1.0 * s, st, StrokeKind::Middle);
            line((2.6, 8.0), (13.4, 8.0));
            line((8.0, 2.6), (8.0, 13.4));
            painter.circle_filled(pt(8.0, 8.0), 1.3 * s, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_vector_icon_paints_cleanly() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                for &icon in &Icon::ALL {
                    for sz in [12.0, 16.0, 24.0] {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(sz), egui::Sense::hover());
                        paint(ui.painter(), rect, icon, Color32::WHITE);
                    }
                }
            });
        });
        out.textures_delta.clear();
    }
}
