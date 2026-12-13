//! ATLAS 3D — lightweight 3D modeling and animation (Rust).
//!
//! The crate builds both as a desktop binary (`src/main.rs`) and as an
//! Android `cdylib` (entry point [`android::android_main`]).

mod actions;
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod android_saf;
mod app;
mod camera;
mod file_dialog;
mod dopesheet;
mod graph_editor;
mod media;
mod mesh_tools;
mod onion;
mod paint_tool;
mod pencil_tool;
mod panels;
mod platform;
mod postfx;
mod record;
mod render;
mod save_worker;
mod sculpt_tool;
mod selftest;
mod stability;
mod textures;
mod theme;
mod ui;
mod ui_cinema;
mod render_queue;
mod ui_constraints;
mod ui_nla;
mod ui_lens;
mod ui_nodes;
mod ui_attachments;
mod ui_curve;
mod ui_bake;
mod ui_fx;
mod selftest_format;
mod ui_format;
mod ui_look;
mod ui_outliner;
mod ui_projects;
mod ui_store;
mod ui_batch_backup;
mod ui_quickchar;
mod ui_autorig;
mod ui_select;
mod ui_rig;
mod project_workflows;
mod ui_script;
mod ui_sim;
mod ui_uv;
mod ui_material;
mod ui_surface;
mod ui_world;
mod intro;
mod logo_mesh;
mod ux;
mod viewport;

use std::sync::OnceLock;

pub use atlas_core::i18n::tr;

/// The egui context, for commands that start a modal tool from deep inside.
pub static CTX: OnceLock<eframe::egui::Context> = OnceLock::new();

/// Window and renderer options shared by the desktop and Android entry points.
pub(crate) fn native_options() -> eframe::NativeOptions {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../../docs/icon.png")).ok();
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("ATLAS 3D")
        .with_inner_size([1360.0, 820.0])
        .with_min_inner_size([720.0, 480.0])
        .with_drag_and_drop(true);
    if let Some(size) = selftest::forced_screen() {
        let zoom = std::env::var("ATLAS_ZOOM").ok().and_then(|v| v.parse::<f32>().ok()).filter(|z| z.is_finite() && *z > 0.0).unwrap_or(1.0);
        viewport = viewport.with_min_inner_size([320.0, 240.0]).with_inner_size(size * zoom);
    }
    if let Some(i) = icon {
        viewport = viewport.with_icon(i);
    }
    // Some mobile GPUs have no multisampled EGL configs; without this the
    // app would fail to start there. (Desktop: the quality profile decides, see `perf::Profile`.)
    let multisampling = platform::startup_window_msaa();
    eframe::NativeOptions {
        viewport,
        depth_buffer: 24,
        stencil_buffer: 8,
        multisampling: multisampling.into(),
        renderer: eframe::Renderer::Glow,
        // `ATLAS_BENCH` measures frame time: no waiting for the display.
        glow_options: eframe::egui_glow::GlowConfiguration {
            vsync: std::env::var_os("ATLAS_BENCH").is_none(),
            ..Default::default()
        },
        // Self-check runs keep their settings away from the user's.
        persistence_path: (std::env::var_os("ATLAS_SHOT").or_else(|| std::env::var_os("ATLAS_BENCH"))).map(|_| std::env::temp_dir().join("atlas3d-selftest.ron")),
        ..Default::default()
    }
}

/// Desktop entry point (see `src/main.rs`).
#[cfg(not(target_os = "android"))]
pub fn run() -> eframe::Result {
    stability::install();
    eframe::run_native(app::APP_NAME, native_options(), Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}

#[cfg(test)]
mod tests {
    use atlas_core::i18n::missing;

    /// Text literals passed to `tr(...)`, `label(...)` and `edit_op(...)`.
    fn literals(src: &str) -> Vec<String> {
        let mut out = Vec::new();
        for pat in ["tr(\"", ".label(\"", "edit_op(\""] {
            let mut rest = src;
            while let Some(i) = rest.find(pat) {
                rest = &rest[i + pat.len()..];
                if let Some(end) = rest.find('"') {
                    out.push(rest[..end].to_string());
                }
            }
        }
        out
    }

    #[test]
    fn old_preferences_keep_default_touch_button_size() {
        let old_preferences = serde_json::json!({"ui_scale": 1.25, "first_run_done": true});
        let preferences: crate::app::Prefs = serde_json::from_value(old_preferences).unwrap();
        assert_eq!(preferences.touch_button_size, 48.0);
        assert_eq!(preferences.ui_scale, 1.25);
        assert!(preferences.first_run_done);
    }

    #[test]
    fn command_ids_and_shortcut_names_roundtrip() {
        use crate::actions::{combo_to_shortcut, shortcut_to_combo, Act};
        for a in Act::all() {
            assert_eq!(Act::from_id(&a.id()), Some(a), "{a:?} cannot be found by its id");
            if let Some(s) = a.default_shortcut() {
                let back = combo_to_shortcut(&shortcut_to_combo(&s)).unwrap_or_else(|| panic!("{a:?}: key name does not parse"));
                assert_eq!((back.key, back.mods.shift, back.mods.alt, back.mods.command), (s.key, s.mods.shift, s.mods.alt, s.mods.command));
            }
        }
    }

    #[test]
    fn new_commands_have_clear_names_and_shortcuts() {
        use crate::actions::Act;
        use atlas_core::ux::Workspace;
        assert_eq!(Act::all().iter().filter(|a| matches!(a, Act::Workspace(_))).count(), Workspace::ALL.len());
        for (a, key) in [(Act::PieShading, "Z"), (Act::PieView, "`"), (Act::Favorites, "Q"), (Act::ToggleEdit, "Tab")] {
            assert_eq!(a.shortcut_text(), key, "{a:?}");
        }
        assert_eq!(Act::CycleShading.shortcut_text(), "Shift+Z");
    }

    #[test]
    fn every_ui_text_is_translated() {
        let mut keys: Vec<String> = Vec::new();
        for src in [
            include_str!("actions.rs"),
            include_str!("android.rs"),
            include_str!("app.rs"),
            include_str!("file_dialog.rs"),
            include_str!("panels.rs"),
            include_str!("viewport.rs"),
            include_str!("ui_uv.rs"),
            include_str!("ui_projects.rs"),
            include_str!("ui_store.rs"),
            include_str!("project_workflows.rs"),
            include_str!("ui_material.rs"),
            include_str!("ui_fx.rs"),
            include_str!("ui_look.rs"),
            include_str!("ui_rig.rs"),
            include_str!("ui_cinema.rs"),
            include_str!("render_queue.rs"),
            include_str!("ui_world.rs"),
            include_str!("ui_script.rs"),
            include_str!("ui_sim.rs"),
            include_str!("sculpt_tool.rs"),
            include_str!("paint_tool.rs"),
            include_str!("save_worker.rs"),
            include_str!("stability.rs"),
            include_str!("textures.rs"),
            include_str!("ui_curve.rs"),
            include_str!("graph_editor.rs"),
            include_str!("onion.rs"),
            include_str!("ui_constraints.rs"),
            include_str!("ui_nla.rs"),
            include_str!("ui_lens.rs"),
            include_str!("ui_nodes.rs"),
            include_str!("ui_quickchar.rs"),
            include_str!("ui_autorig.rs"),
            include_str!("ui_select.rs"),
            include_str!("ui_attachments.rs"),
            include_str!("ui_outliner.rs"),
            include_str!("mesh_tools.rs"),
            include_str!("ux.rs"),
            include_str!("ui/fx_rack.rs"),
            include_str!("ui/mobile_deck.rs"),
            include_str!("ui/mode_strip.rs"),
            include_str!("ui/shell.rs"),
            include_str!("ui/status_bar.rs"),
            include_str!("ui/timeline.rs"),
            include_str!("ui/toasts.rs"),
            include_str!("ui/tool_rail.rs"),
            include_str!("ui/top_bar.rs"),
            include_str!("ui/viewport_hud.rs"),
        ] {
            keys.extend(literals(src));
        }
        keys.extend(crate::actions::Act::all().iter().map(|a| a.label().to_string()));
        keys.extend(atlas_core::curve::CurvePreset::ALL.iter().map(|p| p.name().to_string()));
        keys.extend(atlas_core::primitives::Primitive::ALL.iter().map(|p| p.name().to_string()));
        keys.extend(atlas_core::modifiers::ModKind::TEMPLATES.iter().map(|t| t.0.to_string()));
        keys.extend(atlas_core::anim::Interp::ALL.iter().map(|i| i.name().to_string()));
        keys.extend(atlas_core::sculpt::Brush::ALL.iter().flat_map(|b| [b.name().to_string(), b.tip().to_string()]));
        keys.extend(atlas_core::paint::PaintBrush::ALL.iter().flat_map(|b| [b.name().to_string(), b.tip().to_string()]));
        keys.extend(atlas_core::particles::FxPreset::MENU.iter().map(|p| p.name().to_string()));
        keys.extend(atlas_core::camera_fx::ShakeStyle::ALL.iter().flat_map(|s| [s.name().to_string(), s.tip().to_string()]));
        keys.extend(atlas_core::joints::JointKind::ALL.iter().map(|k| k.name().to_string()));
        keys.extend(atlas_core::forces::FieldKind::ALL.iter().map(|k| k.name().to_string()));
        keys.extend(atlas_core::fluid::Quality::ALL.iter().map(|k| k.name().to_string()));
        keys.extend(atlas_core::physics::BodyKind::ALL.iter().map(|b| b.name().to_string()));
        keys.extend(atlas_core::particles::ParticleTex::ALL.iter().map(|t| t.name().to_string()));
        keys.extend(atlas_core::look::LookPreset::ALL.iter().flat_map(|p| [p.name().to_string(), p.tip().to_string()]));
        keys.extend(atlas_core::realism::Issue::ALL.iter().map(|i| i.text().to_string()));
        keys.extend(atlas_core::look::Tonemap::ALL.iter().map(|t| t.name().to_string()));
        keys.extend(atlas_core::lens::ToneLook::ALL.iter().map(|t| t.name().to_string()));
        keys.extend(atlas_core::look::Quality::ALL.iter().map(|q| q.name().to_string()));
        keys.extend(atlas_core::world::WaterPreset::ALL.iter().map(|p| p.name().to_string()));
        keys.extend(atlas_core::quick_anim::QuickAnim::ALL.iter().map(|p| p.name().to_string()));
        keys.extend(atlas_core::quick_anim::PhysicsPreset::ALL.iter().map(|p| p.name().to_string()));
        keys.extend(atlas_core::world::TerrainPreset::ALL.iter().map(|p| p.name().to_string()));
        keys.extend(atlas_core::shapegen::ShapeKind::ALL.iter().map(|k| k.name().to_string()));
        keys.extend(atlas_core::mesh_ops::PropFalloff::ALL.iter().map(|f| f.name().to_string()));
        keys.extend(atlas_core::perf::Profile::ALL.iter().map(|p| p.name().to_string()));
        keys.extend(atlas_core::report::TAGS.iter().map(|t| t.to_string()));
        keys.extend(atlas_core::pattern::PatternKind::ALL.iter().map(|p| p.name().to_string()));
        keys.extend(atlas_core::ux::Workspace::ALL.iter().flat_map(|w| [w.name().to_string(), w.tip().to_string()]));
        keys.extend(atlas_core::nodes::NodeKind::texts().iter().map(|s| s.to_string()));
        keys.extend(atlas_core::fx_macro::FxCategory::ALL.iter().map(|c| c.name().to_string()));
        keys.extend(["Down", "Up", "Emitter"].iter().map(|s| s.to_string()));
        keys.extend(crate::ui_store::texts().iter().map(|s| s.to_string()));
        keys.retain(|k| k.chars().any(|c| c.is_ascii_alphabetic()) && !k.contains('{'));
        keys.sort();
        keys.dedup();
        let miss = missing(keys.iter().map(|s| s.as_str()));
        assert!(miss.is_empty(), "add these to crates/atlas-core/src/lang.txt: {miss:#?}");
    }

    #[test]
    fn shortcuts_are_unique_per_mode() {
        use crate::actions::Act;
        let mut seen = std::collections::HashMap::new();
        for a in Act::all() {
            if let Some(s) = a.shortcut() {
                let key = format!("{:?}{:?}", s.mods, s.key);
                if let Some(prev) = seen.insert(key.clone(), a) {
                    // Same key is allowed only when the two never apply at once.
                    let pairs = [
                        (Act::InsertKey, Act::Inset),
                        (Act::ViewFront, Act::VertexMode),
                        (Act::ViewRight, Act::FaceMode),
                        (Act::Extrude, Act::ExtrudeBone),
                        (Act::ToggleSculpt, Act::Rip),
                        (Act::ClearScale, Act::ShrinkFatten),
                        (Act::SeparateSelection, Act::TogglePaintTexture),
                        (Act::MoveToCollection, Act::MergeCenter),
                        (Act::LoopCut, Act::SculptRemesh),
                        (Act::Fill, Act::SculptRadius),
                        (Act::ClearParent, Act::RunScript),
                        (Act::Bevel, Act::BindCameraToMarker),
                    ];
                    assert!(
                        pairs.iter().any(|(x, y)| (*x == prev && *y == a) || (*x == a && *y == prev)),
                        "{prev:?} and {a:?} share {key}"
                    );
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "linux", feature = "gpu-proof"))]
mod lighting_proof;

#[cfg(all(test, target_os = "linux", feature = "gpu-proof"))]
mod lens_proof;

#[cfg(all(test, target_os = "linux", feature = "gpu-proof"))]
mod render_proof;
