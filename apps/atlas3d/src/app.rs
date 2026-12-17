//! Application state and the operations behind every command.

use crate::camera::{Eye, ViewCam};
use crate::render::{RenderMesh, Renderer, Shading};
use crate::tr;
use crate::ui_rig::hash_rig_state;
use crate::viewport::{XKind, Xform};
use atlas_core::anim::Interp;
use atlas_core::curve::CurvePreset;
use atlas_core::glam::{Mat4, Vec3};
use atlas_core::history::History;
use atlas_core::i18n::{self, Lang};
use atlas_core::mesh::{Mesh, MeshRef};
use atlas_core::modifiers::{ModKind, Modifier};
use atlas_core::primitives::Primitive;
use atlas_core::scene::*;
use atlas_core::text3d::TextData;
use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const APP_NAME: &str = "ATLAS 3D";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Object,
    Edit,
    Pose,
    Sculpt,
    /// Texture paint and vertex paint (see `paint_tool`).
    Paint,
    /// Drawing strokes on a pencil object (see `pencil_tool`).
    Draw,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum EditSelMode {
    #[default]
    Vertex,
    Edge,
    Face,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Select,
    Move,
    Rotate,
    Scale,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PropsTab {
    Object,
    Modifiers,
    Constraints,
    Material,
    Data,
    Scene,
    Render,
}

fn yes() -> bool {
    true
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub lang: Lang,
    pub ui_scale: f32,
    pub touch_button_size: f32,
    pub dark: bool,
    pub undo_steps: usize,
    pub autosave_min: u32,
    /// Touch-friendly: bigger buttons, one-finger drag orbits the view.
    pub touch: bool,
    /// Mobile or desktop layout (automatic by default).
    pub ui_style: crate::ui::shell::UiStyle,
    pub panel_width: f32,
    pub timeline_height: f32,
    pub panels_left: bool,
    pub adaptive_side: u8,
    pub adaptive_timeline: bool,
    pub show_toolbar: bool,
    /// Hides the advanced menus and the workspace row.
    pub simple_ui: bool,
    pub show_sidebar: bool,
    pub show_timeline: bool,
    /// Bottom hint bar.
    pub show_status: bool,
    pub toolbar_labels: bool,
    pub recent: Vec<String>,
    pub first_run_done: bool,
    /// Viewport post-processing quality on this device.
    #[serde(default = "crate::platform::default_quality")]
    pub render_quality: atlas_core::look::Quality,
    /// Resolution of the viewport blur effects (0.25–1).
    #[serde(default = "default_post_scale")]
    pub post_scale: f32,
    /// Looks saved by the user (available in every file).
    pub user_looks: Vec<atlas_core::look::NamedLook>,
    /// Onion skin ghosts in the viewport.
    pub onion: atlas_core::onion::OnionSettings,
    /// Automatic version snapshot cadence and history length.
    pub version_every_min: u32,
    pub version_keep: usize,
    /// Quality profile; `None` until one is picked for this device.
    pub quality: Option<atlas_core::perf::Profile>,
    /// The profile is picked for this computer (and lowered if it runs slowly).
    pub quality_auto: bool,
    /// The view never draws more frames per second than this (0 = no limit).
    pub fps_cap: u32,
    /// Fraction of the view's pixels drawn (renders ignore it).
    pub view_res: f32,
    /// The view resolution was put back to 100 % (0.3.37): the light
    /// profiles drew the view at 55-75 % and stretched it, which looked
    /// pixelated while animating.
    #[serde(default)]
    pub view_res_fixed: bool,
    /// The view gets smaller by itself when it runs under ~24 FPS.
    pub auto_res: bool,
    /// Keep the view sharp (full resolution and detail) while the camera
    /// moves. Users found the blur while orbiting / panning annoying; a slow
    /// device still gets help from `auto_res`.
    #[serde(default = "yes")]
    pub sharp_moving: bool,
    /// Redraw a playing animation only as often as its own frame rate.
    pub save_battery: bool,
    /// Particles are drawn in the view (renders always draw them).
    pub view_effects: bool,
    pub show_stats: bool,
    /// Logo animation when the app starts (`intro.rs`).
    pub show_intro: bool,
    /// Picture behind the start screen (a copy in app storage; empty = none).
    pub home_bg: String,
    /// Desktop: bring in models the web browser downloads (off by default).
    pub catch_downloads: bool,
    /// Sketchfab API token (only on this device), to download from the store.
    pub sketchfab_token: String,
    /// Batch backup folder (empty = the default "Copias" folder) and copies to keep per project (0 = all).
    pub backup_dir: String,
    pub backup_keep: u32,
    /// Commands on the Q popup, by `Act::id`.
    pub favorites: Vec<String>,
    /// Shortcuts the user changed.
    pub keymap: atlas_core::ux::Keymap,
    pub workspace: atlas_core::ux::Workspace,
    pub overlays: atlas_core::ux::Overlays,
    /// File names (no extension) of the add-ons the user turned on.
    pub addons_on: Vec<String>,
    /// Add-ons allowed to read/write any file.
    pub addons_files: Vec<String>,
}

/// Effects resolution for preferences files saved before this setting
/// existed (1 = full resolution).
fn default_post_scale() -> f32 {
    1.0
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            lang: Lang::from_system(),
            ui_scale: crate::platform::default_ui_scale(),
            touch_button_size: 48.0,
            dark: true,
            undo_steps: 64,
            autosave_min: 2,
            touch: crate::platform::default_touch(),
            ui_style: Default::default(),
            panel_width: 320.0,
            timeline_height: 170.0,
            panels_left: false,
            adaptive_side: 0,
            adaptive_timeline: false,
            show_toolbar: true,
            simple_ui: false,
            show_sidebar: true,
            show_timeline: true,
            show_status: true,
            toolbar_labels: true,
            recent: Vec::new(),
            first_run_done: false,
            render_quality: crate::platform::default_quality(),
            post_scale: if cfg!(target_os = "android") { 0.5 } else { 1.0 },
            user_looks: Vec::new(),
            onion: Default::default(),
            version_every_min: 3,
            version_keep: 10,
            quality: None,
            quality_auto: true,
            fps_cap: 0,
            view_res: 1.0,
            view_res_fixed: true,
            auto_res: crate::platform::is_mobile(),
            sharp_moving: true,
            save_battery: true,
            view_effects: true,
            show_stats: false,
            show_intro: true,
            home_bg: String::new(),
            catch_downloads: false,
            sketchfab_token: String::new(),
            backup_dir: String::new(),
            backup_keep: 0,
            favorites: Vec::new(),
            keymap: Default::default(),
            workspace: Default::default(),
            overlays: Default::default(),
            addons_on: Vec::new(),
            addons_files: Vec::new(),
        }
    }
}

pub enum Confirm {
    UvTemplate(PathBuf),
    New,
    Open,
    OpenPath(PathBuf),
    Project(String),
    Quit,
}

/// What the collection picker window is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColPick {
    /// Move the selected objects into a collection (M).
    Move,
    /// Place an instance of a collection.
    Instance,
}

pub struct UiState {
    pub col_pick: Option<ColPick>,
    /// Collection being renamed in the scene panel (old name, text).
    pub rename_col: Option<(String, String)>,
    pub sel: crate::ui_select::SelUi,
    /// Collection new objects go into (empty = scene root).
    pub active_col: String,
    /// Collections folded in the scene panel (UI only, not saved).
    pub col_collapsed: HashSet<String>,
    /// Search text of the scene panel.
    pub outliner_filter: String,
    pub palette: Option<String>,
    pub palette_sel: usize,
    pub palette_focus_pending: bool,
    pub prefs_open: bool,
    /// Export format (`fbx`, `usda`, `usdz`) whose options window is open.
    pub export_for: Option<&'static str>,
    pub export: atlas_core::io::scene_export::ExportOptions,
    pub help_open: bool,
    pub about_open: bool,
    pub welcome: bool,
    pub home_open: bool,
    pub home_filter: String,
    pub home_order: usize,
    pub new_project_dialog: Option<String>,
    pub rename_project_dialog: Option<(String, String)>,
    pub delete_project_dialog: Option<String>,
    pub rename_scene_dialog: Option<(usize, String)>,
    pub versions_open: bool,
    pub restore_version_confirm: Option<(PathBuf, String)>,
    pub library_open: bool,
    pub library_filter: String,
    pub save_to_library_dialog: Option<(ObjId, String)>,
    pub delete_library_dialog: Option<(PathBuf, String)>,
    pub downloads_open: bool,
    pub download_url_input: String,
    pub download_status: Option<String>,
    pub downloading: bool,
    pub add_menu_at: Option<egui::Pos2>,
    pub ctx_menu_at: Option<egui::Pos2>,
    pub props_tab: PropsTab,
    pub lat_pt: usize,
    pub rename: Option<(ObjId, String)>,
    pub confirm: Option<Confirm>,
    pub render_view: bool,
    /// Active sub-tab in Render properties: 0 = Output, 1 = Look & Sky, 2 = Advanced.
    pub render_subtab: u8,
    pub help_filter: String,
    /// 0 = manual, 1 = shortcut list.
    pub help_tab: u8,
    /// Topic id open in the manual.
    pub help_topic: String,
    pub allow_close: bool,
    pub sounds_open: bool,
    /// GLB export options window (open while `Some`).
    pub glb_dialog: Option<atlas_core::io::gltf::GlbOptions>,
    /// Options confirmed in that window, used by the next GLB export.
    pub glb_opts: Option<atlas_core::io::gltf::GlbOptions>,
    /// Floating "Geometry" panel of the active shape, water or terrain.
    pub geo_open: bool,
    /// Timeline bottom panel shows the NLA track view.
    pub nla_open: bool,
    /// Active material slot edited in Material tab (0 = base `material`, i >= 1 = `extra_materials[i - 1]`).
    pub active_mat_slot: usize,
    /// Dual-Contouring Remesh voxel size in Object / Edit mode.
    pub remesh_voxel: f32,
    /// Preserve sharp creases/corners during Dual-Contouring Remesh.
    pub remesh_preserve_sharp: bool,
    /// Last computed `(area_utilization_0_to_1, flipped_tris)` for UV editor readout.
    pub uv_last_efficiency: Option<(f32, usize)>,
    pub ux: crate::ux::UxState,
}

/// What an animation render produces (PNG sequence, GIF or MP4).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum RenderKind {
    #[default]
    PngSeq,
    Gif,
    Mp4,
}

/// Non-destructive 360-degree turntable orbit state for a `RenderJob`.
#[derive(Clone, Debug)]
pub struct TurntableJob {
    pub step: u32,
    pub total: u32,
    pub target: Vec3,
    pub radius: f32,
    pub height: f32,
    pub base_yaw: f32,
    pub fov_deg: f32,
}

impl TurntableJob {
    /// Camera eye for the current turntable step (Z-up orbit around `target`).
    pub fn eye(&self, width: f32, height: f32) -> Eye {
        let frac = self.step as f32 / self.total.max(1) as f32;
        let yaw = self.base_yaw + frac * std::f32::consts::TAU;
        let pos = self.target + Vec3::new(yaw.cos() * self.radius, yaw.sin() * self.radius, self.height);
        let view = crate::camera::look_at(pos, self.target, Vec3::Z);
        let aspect = width / height.max(1.0);
        let near = (self.radius * 0.005).clamp(0.01, 0.2);
        let far = (self.radius * 40.0).max(500.0);
        let proj = crate::camera::perspective(self.fov_deg.to_radians(), aspect, near, far);
        Eye::from_matrices(view, proj, false, atlas_core::glam::Vec2::ZERO, atlas_core::glam::Vec2::new(width, height))
    }
}

/// 1-click studio lighting presets for Lookdev & Studio Render.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StudioLightPreset {
    StudioNeutral,
    SoftRim,
    WarmGolden,
    HighContrast,
    ClayCheck,
}

impl StudioLightPreset {
    pub const ALL: [StudioLightPreset; 5] = [
        StudioLightPreset::StudioNeutral,
        StudioLightPreset::SoftRim,
        StudioLightPreset::WarmGolden,
        StudioLightPreset::HighContrast,
        StudioLightPreset::ClayCheck,
    ];

    pub fn name(self) -> &'static str {
        match self {
            StudioLightPreset::StudioNeutral => "Studio Neutral",
            StudioLightPreset::SoftRim => "Soft Rim",
            StudioLightPreset::WarmGolden => "Warm Golden",
            StudioLightPreset::HighContrast => "High Contrast",
            StudioLightPreset::ClayCheck => "Clay Check",
        }
    }
}

pub struct RenderJob {
    pub anim: bool,
    pub frame: i32,
    pub dir: Option<PathBuf>,
    pub waiting: bool,
    pub restore_frame: f32,
    pub kind: RenderKind,
    /// Output file for Gif/Mp4 jobs (`dir` is the folder or temp frames).
    pub out: Option<PathBuf>,
    /// Open GIF encoder (Gif jobs) fed one frame at a time.
    pub gif: Option<atlas_core::io::gif::GifWriter<std::io::BufWriter<std::fs::File>>>,
    /// MP4 mux running on a background thread: output path or error.
    pub encoding: Option<std::sync::mpsc::Receiver<Result<PathBuf, String>>>,
    /// Optional 360-degree turntable camera orbit (leaves scene camera untouched).
    pub turntable: Option<TurntableJob>,
}

pub type RenderSlot = Arc<Mutex<Option<Result<(u32, u32, Vec<u8>), String>>>>;

pub type SlotMeshes = Arc<Vec<(u16, Arc<RenderMesh>)>>;

pub struct EvalEntry {
    key: u64,
    pub mesh: Arc<Mesh>,
    pub render: Arc<RenderMesh>,
    pub slot_meshes: Option<SlotMeshes>,
}

/// Non-destructive effective material plus optional live GPU `.atlas-fx` shader & knobs.
pub type EffectiveMaterial = (
    atlas_core::scene::Material,
    Option<(atlas_core::nodes::GlslMaterial, [[f32; 4]; 4])>,
);

type SculptTintCache = ((usize, u64), u64, Option<std::sync::Arc<crate::render::RenderMesh>>);

pub struct App {
    pub scene: Scene,
    /// Start-up animation (drawn over everything until it ends).
    pub intro: crate::intro::Runner,
    pub history: History,
    pub script: crate::ui_script::State,
    last_snapshot: Scene,
    pub(crate) saved_scene: Scene,
    pub pending_label: Option<String>,
    pub mode: Mode,
    pub tool: Tool,
    /// Selected objects; the last one is the active object.
    pub selection: Vec<ObjId>,
    pub edit_sel: HashSet<u32>,
    /// Selected bones in Pose Mode (indices into the armature).
    pub pose_sel: HashSet<usize>,
    /// Active bone (Pose Mode, or armature Edit Mode).
    pub active_bone: Option<usize>,
    /// Rig tool settings (weight brush bone and value).
    pub rig_ui: crate::ui_rig::RigUi,
    pub sel_mode: EditSelMode,
    pub edit_edges: HashSet<(u32, u32)>,
    pub vert_order: Vec<u32>,
    pub snap: bool,
    pub multi_select: bool,
    /// Touch flow: a tap on the ground puts the active object there.
    pub place_on_tap: bool,
    pub knife_active: bool,
    /// Preferences changed (language…): saved within seconds instead of the
    /// usual 30 s, because Android often closes the app without warning.
    pub prefs_dirty: bool,
    /// Touch: after Extrude, the gizmo moves the new faces only along their
    /// normal (as in Blender), while the same elements stay selected.
    pub extrude_axis: Option<(Vec3, HashSet<u32>)>,
    pub knife_start: Option<egui::Pos2>,
    pub delete_menu: bool,
    pub view: ViewCam,
    pub camera_view: bool,
    pub shading: Shading,
    pub xray: bool,
    pub show_grid: bool,
    /// Clean view: every panel hidden, only the 3D view (not saved).
    pub clean_view: bool,
    pub frame: f32,
    pub playing: bool,
    pub auto_key: bool,
    pub interp: Interp,
    pub xform: Option<Xform>,
    pub file: Option<PathBuf>,
    pub prefs: Prefs,
    pub ui_state: UiState,
    pub toasts: Vec<(String, f64)>,
    pub audio: crate::media::AudioEngine,
    pub recorder: crate::record::VoiceRecorder,
    pub video_cache: crate::media::VideoCache,
    pub eval: HashMap<ObjId, EvalEntry>,
    pub fx_cache: crate::ui_fx::FxCache,
    /// Non-destructive CPU fallback cache for Surface `.atlas-fx` materials,
    /// keyed by `ObjId -> (hash, effective Material)` so `o.material` is never
    /// overwritten when dragging knobs or toggling Surface FX on/off.
    pub surface_fx_cache: HashMap<ObjId, (u64, atlas_core::scene::Material)>,
    pub tex_cache: crate::textures::TextureCache,
    pub renderer: Arc<Mutex<Option<Renderer>>>,
    pub render_job: Option<RenderJob>,
    /// Progressive passes and the render queue (see `render_queue.rs`).
    pub rq: crate::render_queue::State,
    pub render_slot: RenderSlot,
    pub render_image: Option<(u32, u32, Vec<u8>)>,
    pub render_tex: Option<egui::TextureHandle>,
    pub last_eye: Option<Eye>,
    pub last_autosave: f64,
    /// Background binary `.atlas` v2 persistence & recovery worker.
    pub save_worker: crate::save_worker::SaveWorker,
    /// Monotonic edit counter incremented only on real `App::commit()` changes (`B_T18`).
    pub edit_generation: u64,
    /// App time of the most recent real commit (drives 4-second dripfeed debounce).
    pub last_commit_at: f64,
    /// Last `edit_generation` submitted to the A/B recovery ring.
    pub last_recovery_gen: u64,
    /// Unrecovered crash snapshot found on startup, if any.
    pub pending_recovery: Option<(atlas_core::projects::RecoveryMeta, PathBuf)>,
    /// Tracks window focus to flush recovery immediately on focus loss.
    pub last_focused: bool,
    /// Safe-mode boot guard state (`B_T9`).
    pub boot_strikes_cleared: bool,
    pub safe_mode_active: bool,
    /// Active multi-scene bundle for the open project, if any.
    pub project_bundle: Option<atlas_core::projects::ProjectBundle>,
    pub thumbnail_request: Option<(PathBuf, crate::render::FrameDesc)>,
    pub project_thumbnails: HashMap<String, Option<egui::TextureHandle>>,
    pub projects_cache: crate::ui_projects::ProjectsCache,
    pub last_version_at: f64,
    pub last_incoming_check: f64,
    pub download_watcher: atlas_core::incoming::DownloadWatcher,
    pub batch_backup: crate::ui_batch_backup::BatchBackupUi,
    pub download_thread: Option<std::sync::mpsc::Receiver<Result<(String, PathBuf), String>>>,
    /// Sketchfab / SFMLab windows (`ui_store.rs`).
    pub store: crate::ui_store::Store,
    pub play_clock: Option<f64>,
    pub time: f64,
    pub gizmo_hover: Option<crate::viewport::Handle>,
    pub box_sel: Option<egui::Pos2>,
    pub edit_cache: Option<crate::viewport::EditCache>,
    pub base_mesh_cache: crate::render::BaseMeshCache,
    pub drag_key: Option<(f32, f32)>,
    /// Graph Editor (animation curves) state.
    pub graph: crate::graph_editor::GraphState,
    pub dope: crate::dopesheet::DopeState,
    pub uv_open: bool,
    pub uv_stretch: bool,
    pub uv_margin: f32,
    pub material_editor: crate::ui_material::MaterialEditor,
    pub node_editor: crate::ui_nodes::NodeEditor,
    pub fx_ui: crate::ui::fx_rack::FxRackUi,
    pub bake: crate::ui_bake::BakeState,
    /// Selected UV corners (face, corner).
    pub uv_sel: HashSet<(u32, u32)>,
    pub uv_drag: Option<crate::ui_uv::UvDrag>,
    /// Incremental Scale / Rotate sliders of the UV editor.
    pub uv_adjust: (f32, f32),
    pub uv_tex: Option<(String, egui::TextureHandle)>,
    pub tex_handles: HashMap<String, egui::TextureHandle>,
    pub mt: crate::mesh_tools::MeshTools,
    pub sculpt: crate::sculpt_tool::SculptState,
    pub sculpt_stroke: Option<crate::sculpt_tool::SculptStroke>,
    pub sculpt_ring: Option<(egui::Pos2, f32)>,
    pub paint: crate::paint_tool::PaintState,
    pub pencil: crate::pencil_tool::PencilUi,
    /// (mesh identity, mask hash, overlay mesh) for the sculpt mask tint.
    pub sculpt_tint: Option<SculptTintCache>,
    frames: u64,
    /// Frame meter, auto resolution, bug report form, error log hooks.
    pub health: crate::stability::Health,
    /// Android-only: the in-app file browser (rfd has no Android backend).
    #[cfg(target_os = "android")]
    pub file_browser: Option<crate::file_dialog::FileBrowser>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut prefs: Prefs = cc.storage.and_then(|s| eframe::get_value(s, "prefs")).unwrap_or_default();
        if !prefs.view_res_fixed {
            prefs.view_res = 1.0;
            prefs.view_res_fixed = true;
        }
        i18n::set_lang(prefs.lang);
        crate::actions::set_keymap(&prefs.keymap);
        let view: ViewCam = cc.storage.and_then(|s| eframe::get_value(s, "view")).unwrap_or_default();
        let scene = Self::initial_scene();
        let welcome = true;
        let mut app = App {
            intro: crate::intro::Runner::new(&prefs),
            last_snapshot: scene.clone(),
            saved_scene: scene.clone(),
            scene,
            history: History::with_limit(prefs.undo_steps),
            script: Default::default(),
            pending_label: None,
            mode: Mode::Object,
            tool: Tool::Move,
            selection: Vec::new(),
            edit_sel: HashSet::new(),
            pose_sel: HashSet::new(),
            active_bone: None,
            rig_ui: Default::default(),
            sel_mode: EditSelMode::Vertex,
            edit_edges: HashSet::new(),
            vert_order: Vec::new(),
            snap: false,
            multi_select: false,
            place_on_tap: false,
            knife_active: false,
            prefs_dirty: false,
            extrude_axis: None,
            knife_start: None,
            delete_menu: false,
            view,
            camera_view: false,
            shading: Shading::Solid,
            xray: false,
            show_grid: true,
            clean_view: false,
            frame: 1.0,
            playing: false,
            auto_key: false,
            interp: Interp::Bezier,
            xform: None,
            file: None,
            ui_state: UiState {
                col_pick: None,
                rename_col: None,
                sel: Default::default(),
                active_col: String::new(),
                col_collapsed: HashSet::new(),
                outliner_filter: String::new(),
                palette: None,
                palette_sel: 0,
                palette_focus_pending: false,
                prefs_open: false,
                export_for: None,
                export: Default::default(),
                help_open: false,
                about_open: false,
                welcome,
                home_open: false,
                home_filter: String::new(),
                home_order: 0,
                new_project_dialog: None,
                rename_project_dialog: None,
                delete_project_dialog: None,
                rename_scene_dialog: None,
                versions_open: false,
                restore_version_confirm: None,
                library_open: false,
                library_filter: String::new(),
                save_to_library_dialog: None,
                delete_library_dialog: None,
                downloads_open: false,
                download_url_input: String::new(),
                download_status: None,
                downloading: false,
                add_menu_at: None,
                ctx_menu_at: None,
                props_tab: PropsTab::Object,
                lat_pt: 0,
                rename: None,
                confirm: None,
                render_view: false,
                render_subtab: 0,
                help_filter: String::new(),
                help_tab: 0,
                help_topic: String::new(),
                allow_close: false,
                sounds_open: false,
                glb_dialog: None,
                glb_opts: None,
                geo_open: false,
                nla_open: false,
                active_mat_slot: 0,
                remesh_voxel: 0.08,
                remesh_preserve_sharp: true,
                uv_last_efficiency: None,
                ux: Default::default(),
            },
            prefs,
            toasts: Vec::new(),
            audio: crate::media::AudioEngine::new(),
            recorder: crate::record::VoiceRecorder::default(),
            video_cache: crate::media::VideoCache::new(),
            eval: HashMap::new(),
            fx_cache: HashMap::new(),
            surface_fx_cache: HashMap::new(),
            tex_cache: crate::textures::TextureCache::new(),
            renderer: Arc::new(Mutex::new(None)),
            render_job: None,
            rq: Default::default(),
            render_slot: Arc::new(Mutex::new(None)),
            render_image: None,
            render_tex: None,
            last_eye: None,
            last_autosave: 0.0,
            save_worker: crate::save_worker::SaveWorker::spawn(),
            edit_generation: 0,
            last_commit_at: 0.0,
            last_recovery_gen: 0,
            pending_recovery: None,
            last_focused: true,
            boot_strikes_cleared: false,
            safe_mode_active: false,
            project_bundle: None,
            thumbnail_request: None,
            project_thumbnails: HashMap::new(),
            projects_cache: Default::default(),
            last_version_at: 0.0,
            last_incoming_check: 0.0,
            download_watcher: Default::default(),
            batch_backup: Default::default(),
            download_thread: None,
            store: Default::default(),
            play_clock: None,
            time: 0.0,
            gizmo_hover: None,
            box_sel: None,
            edit_cache: None,
            base_mesh_cache: Default::default(),
            drag_key: None,
            graph: Default::default(),
            dope: Default::default(),
            uv_open: false,
            uv_stretch: false,
            uv_margin: 0.02,
            material_editor: crate::ui_material::MaterialEditor::default(),
            node_editor: Default::default(),
            fx_ui: Default::default(),
            bake: Default::default(),
            uv_sel: HashSet::new(),
            uv_drag: None,
            uv_adjust: (1.0, 0.0),
            uv_tex: None,
            tex_handles: HashMap::new(),
            mt: Default::default(),
            sculpt: crate::sculpt_tool::SculptState::default(),
            sculpt_stroke: None,
            sculpt_ring: None,
            paint: crate::paint_tool::PaintState::default(),
            pencil: Default::default(),
            sculpt_tint: None,
            frames: 0,
            health: crate::stability::Health::default(),
            #[cfg(target_os = "android")]
            file_browser: None,
        };
        if let Some(first) = app.scene.objects.first() {
            app.selection = vec![first.id];
        }
        crate::stability::choose_first_profile(&mut app);
        crate::theme::sync_fonts(&cc.egui_ctx, app.prefs.lang);
        crate::theme::apply(&cc.egui_ctx, &app.prefs);
        // Safe-mode boot guard (B_T9) & startup recovery ring check (skip in automated shot/bench runs).
        let automated = std::env::var_os("ATLAS_SHOT").is_some() || std::env::var_os("ATLAS_BENCH").is_some();
        if !automated {
            if let Some(dir) = crate::platform::storage_dir() {
                let strikes = atlas_core::stability::record_boot_start(&dir);
                if atlas_core::stability::is_safe_mode_needed(strikes) {
                    app.safe_mode_active = true;
                    app.prefs.render_quality = atlas_core::look::Quality::Low;
                    app.toast(tr("Safe mode active after repeated crashes"));
                }
            }
            if let Some(rec_dir) = Self::recovery_root() {
                app.pending_recovery = atlas_core::projects::check_pending_recovery(&rec_dir);
            }
        } else {
            app.boot_strikes_cleared = true;
        }
        // Open a file given on the command line (skipped if safe mode tripped).
        if !app.safe_mode_active {
            if let Some(p) = std::env::args().nth(1) {
                app.load_path(PathBuf::from(p));
                app.ui_state.welcome = false;
            }
        }
        app
    }

    // ------------------------------------------------------------ helpers

    pub fn frames_seen(&self) -> u64 {
        self.frames
    }

    /// Copies `path` into app storage and shows it behind the start screen.
    /// The picture stays on the device; only its path goes in the settings.
    pub fn set_home_background(&mut self, path: &std::path::Path) {
        let ok = std::fs::read(path).ok().filter(|b| image::load_from_memory(b).is_ok());
        let (Some(bytes), Some(dir)) = (ok, crate::platform::storage_dir()) else {
            self.toast(tr("Could not open this image."));
            return;
        };
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let dest = dir.join(format!("home-background-{stamp}.{ext}"));
        if std::fs::create_dir_all(&dir).is_err() || std::fs::write(&dest, bytes).is_err() {
            self.toast(tr("Could not open this image."));
            return;
        }
        if !self.prefs.home_bg.is_empty() {
            let _ = std::fs::remove_file(&self.prefs.home_bg);
        }
        self.prefs.home_bg = dest.to_string_lossy().into_owned();
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toasts.push((msg.into(), self.time + 4.0));
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    pub fn active(&self) -> Option<ObjId> {
        self.selection.last().copied()
    }

    pub fn active_object(&self) -> Option<&Object> {
        self.active().and_then(|id| self.scene.get(id))
    }

    pub fn is_dirty(&self) -> bool {
        self.scene != self.saved_scene
    }

    pub fn label(&mut self, l: &str) {
        self.pending_label = Some(l.to_string());
    }

    /// Record an undo step if the scene changed since the last one.
    pub fn commit(&mut self) {
        if self.mode != Mode::Object {
            self.sync_linked_meshes();
        }
        if self.scene != self.last_snapshot {
            let label = self.pending_label.take().unwrap_or_else(|| "Edit".into());
            let prev = std::mem::replace(&mut self.last_snapshot, self.scene.clone());
            // Sculpt / paint strokes keep only the values they changed.
            self.history.push_change(prev, &self.scene, label);
            self.edit_generation = self.edit_generation.saturating_add(1);
            self.last_commit_at = self.time;
        } else {
            self.pending_label = None;
        }
    }

    /// Edit / sculpt made new mesh data for the active object: linked
    /// duplicates (objects still on the old data) follow it.
    fn sync_linked_meshes(&mut self) {
        let Some(id) = self.active() else { return };
        let Some(old) = self.last_snapshot.get(id).and_then(|o| o.mesh_ref()).map(|m| m.ptr()) else { return };
        self.scene.share_mesh_from(id, old);
    }

    fn after_history_jump(&mut self, s: Scene, label: String, undo: bool) {
        self.scene = s;
        // Evaluations from undone imports/deletions must not retain large meshes.
        self.eval.clear();
        self.base_mesh_cache.clear();
        self.edit_cache = None;
        self.last_snapshot = self.scene.clone();
        self.selection.retain(|id| self.scene.get(*id).is_some());
        if self.mode == Mode::Edit && self.active_object().is_some_and(|o| o.armature().is_some()) {
            let n = self.active_object().and_then(|o| o.armature()).map(|a| a.bones.len()).unwrap_or(0);
            self.edit_sel.retain(|&v| (v as usize) < n);
        } else if self.mode == Mode::Pose {
            if !self.active_object().is_some_and(|o| o.armature().is_some()) {
                self.mode = Mode::Object;
            }
        } else if self.mode != Mode::Object {
            let len = if self.mode == Mode::Sculpt {
                self.active_object().and_then(|o| o.mesh()).map(|m| m.verts.len())
            } else {
                self.active_object().and_then(|o| o.edit_len())
            };
            match len {
                Some(n) => self.edit_sel.retain(|&v| v < n as u32),
                None => self.mode = Mode::Object,
            }
            self.sculpt_stroke = None;
            self.edit_edges.clear();
            self.vert_order.clear();
            self.knife_active = false;
            self.knife_start = None;
            self.edit_cache = None;
            self.paint.stroke = None;
        }
        // Bone indices may have shifted: clamp them to the armature.
        let n = self.active_object().and_then(|o| o.armature()).map(|a| a.bones.len()).unwrap_or(0);
        self.pose_sel.retain(|&b| b < n);
        if self.active_bone.is_some_and(|b| b >= n) {
            self.active_bone = None;
        }
        let what = if undo { tr("Undo") } else { tr("Redo") };
        self.toast(format!("{what}: {}", tr(&label)));
    }

    pub fn undo(&mut self) {
        self.commit();
        if let Some((s, l)) = self.history.undo(&self.scene) {
            self.after_history_jump(s, l, true);
        } else if self.history.can_undo() {
            self.toast(tr("This step could not be undone safely."));
        }
    }

    pub fn redo(&mut self) {
        // Pending edits are recorded first (and, as a new change, end the
        // redo list) so a step is never replayed over unrecorded edits.
        self.commit();
        if let Some((s, l)) = self.history.redo(&self.scene) {
            self.after_history_jump(s, l, false);
        } else if self.history.can_redo() {
            self.toast(tr("This step could not be redone safely."));
        }
    }

    /// Evaluated mesh (shapes, skinning, modifiers) and its GPU triangles.
    /// Generated objects (curves, text) rebuild from their parameters when
    /// those change; the key below makes that automatic.
    pub fn eval(&mut self, id: ObjId) -> Option<(Arc<Mesh>, Arc<RenderMesh>)> {
        let o = self.scene.get(id)?;
        let rigged = o.skin.is_some() || !o.shape_keys.is_empty();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match &o.kind {
            ObjKind::Mesh(m) => m.cache_key().hash(&mut h),
            ObjKind::Curve(c) => format!("{c:?}").hash(&mut h),
            ObjKind::Text(t) => format!("{t:?}").hash(&mut h),
            ObjKind::Meta(m) => format!("{m:?}").hash(&mut h),
            _ => return None,
        }
        if o.modifiers.is_empty() {
            0u8.hash(&mut h);
        } else {
            format!("{:?}", o.modifiers).hash(&mut h);
        }
        o.fx_rack.len().hash(&mut h);
        let mut fx_has_subdiv = false;
        let mut fx_animated = false;
        for fx in &o.fx_rack {
            fx.hash_state(&mut h);
            if fx.enabled {
                if let atlas_core::fx_macro::FxPayload::ModifierStack(mods) = &fx.package.payload {
                    if mods.iter().any(|m| matches!(m.kind, ModKind::Subdivision { .. })) {
                        fx_has_subdiv = true;
                    }
                    if mods.iter().any(|m| m.enabled && m.kind.animated()) {
                        fx_animated = true;
                    }
                }
            }
        }
        o.reduction.to_bits().hash(&mut h);
        // Subdivision levels depend on view vs render and on the face limit.
        let quality = self.subdiv_quality();
        if fx_has_subdiv || o.modifiers.iter().any(|m| matches!(m.kind, ModKind::Subdivision { .. })) {
            (quality.render, quality.max_faces).hash(&mut h);
        }
        // A referenced stack may itself depend on another object. Hash the
        // scene's mesh inputs conservatively so nested targets never go stale.
        if o.modifiers.iter().any(|m| m.enabled && m.kind.target().is_some()) {
            self.frame.to_bits().hash(&mut h);
            for target in &self.scene.objects {
                target.id.hash(&mut h);
                if let ObjKind::Mesh(mesh) = &target.kind { mesh.cache_key().hash(&mut h); }
                format!("{:?}", target.modifiers).hash(&mut h);
                target.reduction.to_bits().hash(&mut h);
                self.scene.world_matrix(target.id).to_cols_array().map(f32::to_bits).hash(&mut h);
            }
        }
        if fx_animated || o.sim.cloth.is_some() || o.has_vertex_cache() || o.sim.fluid.is_some() || o.modifiers.iter().any(|m| m.enabled && m.kind.animated()) || rigged {
            self.frame.to_bits().hash(&mut h);
        }
        if o.sim.cloth.is_some() || o.skin.is_some() {
            format!("{:?}",o.sim.cloth).hash(&mut h);
            for collider in &self.scene.objects {
                if collider.sim.secondary_collider.is_some() {
                    format!("{:?}",collider.sim.secondary_collider).hash(&mut h);
                    self.scene.world_matrix(collider.id).to_cols_array().map(f32::to_bits).hash(&mut h);
                }
            }
        }
        if rigged {
            // Poses and shape values animate: hash the rig state numerically
            // (no Debug strings: weight tables can be huge).
            hash_rig_state(&mut h, o);
            if let Some(skin) = &o.skin {
                skin.inverse_bind.len().hash(&mut h);
                for m in [self.scene.world_matrix(id), self.scene.world_matrix(skin.armature)] {
                    for c in m.to_cols_array() {
                        c.to_bits().hash(&mut h);
                    }
                }
                if let Some(a) = self.scene.get(skin.armature).and_then(|a| a.armature()) {
                    for b in &a.bones {
                        b.name.hash(&mut h);
                        for v in [b.head, b.tail, b.loc, b.rot, b.scale] {
                            for c in v.to_array() {
                                c.to_bits().hash(&mut h);
                            }
                        }
                        b.parent.hash(&mut h);
                        if let Some(rm) = b.rest_matrix { rm.to_cols_array().map(f32::to_bits).hash(&mut h); }
                        format!("{:?}",b.spring).hash(&mut h);
                    }
                    for c in &a.ik {
                        c.tip.hash(&mut h);
                        for x in c.target.to_array() {
                            x.to_bits().hash(&mut h);
                        }
                        c.chain_len.hash(&mut h);
                        c.enabled.hash(&mut h);
                        c.solver.hash(&mut h);
                        c.pole_target.is_some().hash(&mut h);
                        if let Some(p) = c.pole_target {
                            for x in p.to_array() {
                                x.to_bits().hash(&mut h);
                            }
                        }
                    }
                }
            }
        }
        // Multi-material slot count affects per-slot RenderMesh splitting.
        o.extra_materials.len().hash(&mut h);
        // Water waves depend on its settings and on the frame.
        let water = matches!(o.world, Some(atlas_core::world::WorldPiece::Water(_)));
        if water {
            format!("{:?}", o.world).hash(&mut h);
            self.frame.to_bits().hash(&mut h);
        }
        let key = h.finish();
        if let Some(e) = self.eval.get(&id) {
            if e.key == key {
                return Some((e.mesh.clone(), e.render.clone()));
            }
        }
        let extra_len = o.extra_materials.len();
        let mesh = Arc::new(self.scene.evaluated_q(id, self.frame, quality).unwrap());
        let render = Arc::new(RenderMesh::build(&mesh));
        let slot_meshes = if extra_len > 0 && mesh.has_face_materials() {
            let split = RenderMesh::build_by_material_slot(&mesh, 1 + extra_len)
                .into_iter()
                .map(|(slot, rm)| (slot, Arc::new(rm)))
                .collect::<Vec<_>>();
            (!split.is_empty()).then(|| Arc::new(split))
        } else {
            None
        };
        self.eval.insert(
            id,
            EvalEntry {
                key,
                mesh: mesh.clone(),
                render: render.clone(),
                slot_meshes,
            },
        );
        Some((mesh, render))
    }

    /// Return cached per-material-slot `RenderMesh` batches for `id` when it has
    /// `extra_materials` and `face_materials`.
    pub fn eval_slot_meshes(&mut self, id: ObjId) -> Option<SlotMeshes> {
        let _ = self.eval(id)?;
        self.eval.get(&id).and_then(|e| e.slot_meshes.clone())
    }

    /// Run Dual-Contouring voxel remesh on the active mesh in Object, Edit, or Sculpt mode.
    pub fn remesh_dual_contour_active(&mut self) {
        let Some(id) = self.active() else { return };
        let voxel = self.ui_state.remesh_voxel.clamp(0.005, 5.0);
        let preserve_sharp = self.ui_state.remesh_preserve_sharp;
        let has_multires = self
            .scene
            .get(id)
            .is_some_and(|o| !o.multires.levels.is_empty());
        if has_multires {
            self.toast(tr("Sculpt operation unavailable: increase voxel size or check topology and level limits"));
            return;
        }
        let res = self
            .scene
            .get(id)
            .and_then(|o| o.mesh())
            .map(|m| atlas_core::remesh::remesh_dual_contour(m, voxel));
        match res {
            Some(Ok(mut remeshed)) => {
                if !preserve_sharp && !remeshed.verts.is_empty() {
                    let n = remeshed.verts.len();
                    let mut acc = vec![Vec3::ZERO; n];
                    let mut cnt = vec![0u32; n];
                    for f in &remeshed.faces {
                        let fl = f.len();
                        for k in 0..fl {
                            let a = f[k] as usize;
                            let b = f[(k + 1) % fl] as usize;
                            if a < n && b < n {
                                acc[a] += remeshed.verts[b];
                                cnt[a] += 1;
                                acc[b] += remeshed.verts[a];
                                cnt[b] += 1;
                            }
                        }
                    }
                    for i in 0..n {
                        if cnt[i] > 0 {
                            let avg = acc[i] / cnt[i] as f32;
                            remeshed.verts[i] = remeshed.verts[i].lerp(avg, 0.35);
                        }
                    }
                }
                let faces_n = remeshed.faces.len();
                if let Some(m) = self.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                    *m = remeshed;
                }
                self.edit_sel.clear();
                self.edit_edges.clear();
                self.base_mesh_cache.clear();
                self.label("Dual Contour Remesh");
                self.toast(format!("{}: {faces_n} {}", tr("Remeshed"), tr("Faces")));
            }
            Some(Err(_)) | None => {
                self.toast(tr("Remesh failed: try a smaller or larger voxel size"));
            }
        }
    }

    /// Invalidate the non-destructive Surface `.atlas-fx` material cache for
    /// `id` without mutating `o.material`, so toggling off or removing a
    /// Surface FX card restores the original material cleanly.
    pub fn sync_object_surface_fx(&mut self, id: ObjId) {
        self.surface_fx_cache.remove(&id);
    }

    /// Evaluate the non-destructive effective material and optional live GPU
    /// `GlslMaterial` + `u_fx_knobs[4]` uniforms for `id` without modifying
    /// `o.material`.
    pub fn effective_object_material(
        &mut self,
        id: ObjId,
        allow_cpu_bake: bool,
    ) -> Option<EffectiveMaterial> {
        let o = self.scene.get(id)?;
        if !o.has_surface_fx() {
            self.surface_fx_cache.remove(&id);
            return Some((o.material.clone(), None));
        }
        let glsl = o.active_surface_fx_glsl();
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for fx in &o.fx_rack {
            fx.hash_state(&mut h);
        }
        o.material.metallic.to_bits().hash(&mut h);
        o.material.roughness.to_bits().hash(&mut h);
        o.material.emission.to_bits().hash(&mut h);
        for c in o.material.base_color {
            c.to_bits().hash(&mut h);
        }
        let key = h.finish();
        if let Some((cached_key, cached_mat)) = self.surface_fx_cache.get(&id) {
            if *cached_key == key {
                return Some((cached_mat.clone(), glsl));
            }
        }
        let mut mat = o.material.clone();
        if allow_cpu_bake {
            let mut last_graph = None;
            for fx in &o.fx_rack {
                if fx.enabled {
                    if let Some(g) = fx.apply_fx_to_material_graph() {
                        last_graph = Some(g);
                    }
                }
            }
            if let Some(g) = last_graph {
                crate::ui_nodes::apply_material(&g, &mut mat);
            }
        }
        for fx in &o.fx_rack {
            if fx.enabled {
                fx.apply_fx_to_material(&mut mat);
            }
        }
        if allow_cpu_bake || glsl.is_none() {
            self.surface_fx_cache.insert(id, (key, mat.clone()));
        }
        Some((mat, glsl))
    }

    /// Execute a `RhaiGenerator` `.atlas-fx` instance in a sandboxed scratch
    /// scene and replace `host_id`'s mesh in-place with the merged generated
    /// geometry (never duplicating spawned objects on re-run).
    pub fn run_generator_fx_on(
        &mut self,
        host_id: ObjId,
        fx: &atlas_core::fx_macro::FxInstance,
        show_toast: bool,
    ) -> bool {
        let Some(src) = fx.rhai_source() else { return false };
        match eval_generator_mesh(fx, self.frame) {
            Ok(Some(merged)) => {
                if let Some(host) = self.scene.get_mut(host_id) {
                    host.kind = ObjKind::Mesh(atlas_core::mesh::MeshRef::new(merged));
                    self.eval.remove(&host_id);
                    self.base_mesh_cache.clear();
                    self.label("Run Generator");
                    if show_toast {
                        self.toast(format!("{}: {}", tr("Generated"), fx.package.name));
                    }
                    return true;
                }
            }
            Ok(None) => {}
            Err(err) => {
                self.toast(format!("{}: {err}", tr("Generator error")));
                return false;
            }
        }
        // Fallback for custom scripts that spawn non-mesh objects or mutate scene state.
        let vars = fx.rhai_vars();
        let opts = atlas_core::script::Options {
            project_dir: None,
            files_anywhere: false,
        };
        let fallback = atlas_core::script::run_with_vars(
            src,
            &vars,
            &self.scene,
            &self.selection,
            self.frame,
            &opts,
        );
        if let Some(err) = fallback.error {
            self.toast(format!("{}: {err}", tr("Generator error")));
            return false;
        }
        self.scene = fallback.scene;
        self.selection = fallback.selection;
        self.eval.clear();
        self.label("Run Generator");
        if show_toast {
            self.toast(format!("{}: {}", tr("Generated"), fx.package.name));
        }
        true
    }

    /// Add an `.atlas-fx` package to the appropriate rack (Scene rack for
    /// `PostFx` / `LookRecipe`, active object rack for `Surface` / `Geometry` /
    /// `Generator` / `Composite`).
    pub fn add_fx_package(&mut self, pkg: atlas_core::fx_macro::FxPackage) {
        let name = pkg.name.clone();
        let is_look = pkg.category == atlas_core::fx_macro::FxCategory::PostFx
            || matches!(pkg.payload, atlas_core::fx_macro::FxPayload::LookRecipe(_));
        let is_generator = pkg.category == atlas_core::fx_macro::FxCategory::Generator
            || matches!(pkg.payload, atlas_core::fx_macro::FxPayload::RhaiGenerator { .. });
        let inst = atlas_core::fx_macro::FxInstance::from_package(pkg);
        if is_look {
            self.scene.fx_rack.push(inst);
            self.scene.look.enabled = true;
            if self.shading != Shading::Material {
                self.shading = Shading::Material;
            }
            self.label("Add FX");
            self.toast(format!("{}: {name}", tr("Added Look FX")));
            return;
        }
        if is_generator {
            match attach_and_run_generator_in_place(
                &mut self.scene,
                &mut self.selection,
                self.frame,
                inst.package.clone(),
            ) {
                Ok(id) => {
                    self.eval.remove(&id);
                    self.base_mesh_cache.clear();
                    self.label("Add FX");
                    self.toast(format!("{}: {name}", tr("Generated")));
                }
                Err(err) => self.toast(format!("{}: {err}", tr("Generator error"))),
            }
            return;
        }
        let Some(id) = self.active() else {
            self.toast(tr("Select an object first"));
            return;
        };
        let is_surface = inst.package.category == atlas_core::fx_macro::FxCategory::Surface
            || matches!(inst.package.payload, atlas_core::fx_macro::FxPayload::MaterialGraph(_));
        if let Some(o) = self.scene.get_mut(id) {
            o.fx_rack.push(inst);
        }
        let mut switched_shading = false;
        if is_surface {
            self.sync_object_surface_fx(id);
            if self.shading != Shading::Material {
                self.shading = Shading::Material;
                switched_shading = true;
            }
        }
        self.eval.remove(&id);
        self.label("Add FX");
        if switched_shading {
            self.toast(format!("{}: {name} ({})", tr("Added FX"), tr("Material Preview")));
        } else {
            self.toast(format!("{}: {name}", tr("Added FX")));
        }
    }

    /// Toggle `cracked_open` on the latest FX card of the active object (or scene).
    pub fn crack_open_active_fx(&mut self) {
        if let Some(id) = self.active() {
            if let Some(last) = self.scene.get_mut(id).and_then(|o| o.fx_rack.last_mut()) {
                last.cracked_open = !last.cracked_open;
                self.ui_state.props_tab = PropsTab::Modifiers;
                self.label("Crack Open FX");
                return;
            }
        }
        if let Some(last) = self.scene.fx_rack.last_mut() {
            last.cracked_open = !last.cracked_open;
            self.ui_state.props_tab = PropsTab::Render;
            self.label("Crack Open FX");
            return;
        }
        self.toast(tr("No FX cards on this object or scene yet"));
    }

    /// Import a portable `.atlas-fx` JSON file from disk and add it to the rack.
    pub fn import_fx_from_disk(&mut self) {
        #[cfg(not(target_os = "android"))]
        {
            let Some(path) = rfd::FileDialog::new()
                .add_filter("ATLAS FX", &["atlas-fx", "json"])
                .pick_file()
            else {
                return;
            };
            match std::fs::read_to_string(&path) {
                Ok(text) => match atlas_core::fx_macro::FxPackage::from_json(&text) {
                    Ok(pkg) => self.add_fx_package(pkg),
                    Err(e) => self.toast(format!("{}: {e}", tr("Invalid FX file"))),
                },
                Err(e) => self.toast(format!("{}: {e}", tr("Could not read file"))),
            }
        }
        #[cfg(target_os = "android")]
        {
            self.toast(tr("Place .atlas-fx files in your project folder"));
        }
    }

    /// Export an `.atlas-fx` package to disk as portable pretty JSON.
    pub fn export_fx_to_disk(&mut self, pkg: &atlas_core::fx_macro::FxPackage) {
        let json = match pkg.to_json_pretty() {
            Ok(j) => j,
            Err(e) => {
                self.toast(format!("{}: {e}", tr("Export failed")));
                return;
            }
        };
        let stem = pkg.id.replace('.', "_");
        #[cfg(not(target_os = "android"))]
        {
            let Some(path) = rfd::FileDialog::new()
                .add_filter("ATLAS FX", &["atlas-fx", "json"])
                .set_file_name(format!("{stem}.atlas-fx"))
                .save_file()
            else {
                return;
            };
            match std::fs::write(&path, json) {
                Ok(()) => self.toast(format!("{}: {}", tr("Exported FX"), path.display())),
                Err(e) => self.toast(format!("{}: {e}", tr("Export failed"))),
            }
        }
        #[cfg(target_os = "android")]
        {
            if let Some(dir) = self.project_dir() {
                let path = dir.join(format!("{stem}.atlas-fx"));
                match std::fs::write(&path, json) {
                    Ok(()) => self.toast(format!("{}: {}", tr("Exported FX"), path.display())),
                    Err(e) => self.toast(format!("{}: {e}", tr("Export failed"))),
                }
            } else {
                self.toast(tr("Save the project first"));
            }
        }
    }

    /// Temporary scene changes (a queue job's settings) are not edits: no undo step.
    pub(crate) fn accept_scene_state(&mut self) {
        self.last_snapshot = self.scene.clone();
    }

    pub fn set_frame(&mut self, f: f32) {
        let f = f.round().clamp(-100_000.0, 100_000.0);
        self.commit();
        self.frame = f;
        self.scene.apply_animation(f);
        self.last_snapshot = self.scene.clone();
    }

    // ------------------------------------------------------------ files

    /// Android opens an empty workspace; desktop keeps its familiar starter scene.
    pub(crate) fn initial_scene() -> Scene {
        if cfg!(target_os = "android") { Scene::default() } else { Scene::startup() }
    }

    pub fn new_scene(&mut self) {
        if self.is_dirty() && self.ui_state.confirm.is_none() {
            self.ui_state.confirm = Some(Confirm::New);
            return;
        }
        self.reset_to(Self::initial_scene(), None);
        self.toast(tr("New scene"));
    }

    pub(crate) fn reset_to(&mut self, s: Scene, file: Option<PathBuf>) {
        self.scene = s;
        // Release view data belonging to the previous scene.
        self.eval.clear();
        self.base_mesh_cache.clear();
        self.edit_cache = None;
        self.last_snapshot = self.scene.clone();
        self.saved_scene = self.scene.clone();
        self.history.clear();
        self.mode = Mode::Object;
        self.selection.clear();
        self.edit_sel.clear();
        self.pose_sel.clear();
        self.active_bone = None;
        self.audio.clear();
        self.video_cache.clear();
        self.fx_cache.clear();
        self.surface_fx_cache.clear();
        self.save_worker.clear_cache();
        self.xform = None;
        self.file = file;
        self.project_bundle = self
            .project_dir()
            .map(|d| atlas_core::projects::load_project_bundle(&d));
        self.frame = self.scene.frame_start as f32;
        self.scene.apply_animation(self.frame);
        self.last_snapshot = self.scene.clone();
        self.saved_scene = self.scene.clone();
    }

    /// Treat the current state as saved (user chose "Don't save").
    pub fn saved_marker(&mut self) {
        self.saved_scene = self.scene.clone();
    }

    pub fn reset_startup(&mut self) {
        self.reset_to(Self::initial_scene(), None);
        if let Some(first) = self.scene.objects.first() {
            self.selection = vec![first.id];
        }
    }

    pub fn open_dialog(&mut self) {
        if self.is_dirty() && self.ui_state.confirm.is_none() {
            self.ui_state.confirm = Some(Confirm::Open);
            return;
        }
        crate::file_dialog::request_open_scene(self);
    }

    pub fn load_path(&mut self, p: PathBuf) {
        match std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| Scene::from_bytes(&b)) {
            Ok(s) => {
                self.reset_to(s, Some(p.clone()));
                self.add_recent(&p);
                self.frame_all();
                self.toast(format!("{} {}", tr("Opened"), p.display()));
            }
            Err(e) => self.toast(format!("{}: {e}", tr("Could not open the file"))),
        }
    }

    fn add_recent(&mut self, p: &std::path::Path) {
        let s = p.display().to_string();
        self.prefs.recent.retain(|r| r != &s);
        self.prefs.recent.insert(0, s);
        self.prefs.recent.truncate(8);
    }

    pub fn save(&mut self, ask: bool) {
        match (&self.file, ask) {
            (Some(p), false) => {
                self.save_to(p.clone());
            }
            _ => crate::file_dialog::request_save_scene(self),
        }
    }

    /// Suggested file name for the save dialog.
    pub fn suggested_scene_name(&self) -> String {
        self.file.as_ref().and_then(|f| f.file_name()).and_then(|f| f.to_str()).unwrap_or("scene.atlas").to_string()
    }

    pub fn save_to(&mut self, p: PathBuf) -> bool {
        self.commit();
        self.embed_small_textures();
        self.scene.saved_by_version = VERSION.to_string();
        let is_managed_project = p.parent().and_then(|d| d.parent())
            == Some(crate::platform::projects_dir().as_path());
        let result: Result<(), String> = if is_managed_project {
            let dir = p.parent().unwrap().to_path_buf();
            let file_name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("scene.atlas")
                .to_string();
            self.save_worker.clear_project_error();
            self.save_worker.submit(crate::save_worker::SaveJob::ProjectSave {
                scene: self.scene.clone(),
                project_dir: dir,
                scene_file: file_name,
                version_label: None,
                version_keep: self.prefs.version_keep,
            });
            let flushed = self
                .save_worker
                .flush_blocking(std::time::Duration::from_secs(5));
            let st = self.save_worker.poll_status();
            if !flushed {
                Err(tr("Save timed out").to_string())
            } else if let Some(e) = st.last_project_error {
                Err(e)
            } else {
                Ok(())
            }
        } else {
            self.scene
                .to_bytes_v2()
                .and_then(|bytes| write_atomic(&p, &bytes).map_err(|e| e.to_string()))
        };
        match result {
            Ok(()) => {
                self.saved_scene = self.scene.clone();
                self.last_snapshot = self.scene.clone();
                self.file = Some(p.clone());
                self.add_recent(&p);
                self.save_project_thumbnail();
                if let Some(rec_dir) = Self::recovery_root() {
                    atlas_core::projects::mark_recovery_clean_exit(&rec_dir);
                }
                self.toast(format!("{} {}", tr("Saved"), p.display()));
                true
            }
            Err(e) => {
                self.toast(format!("{}: {e}", tr("Could not save")));
                false
            }
        }
    }

    /// Embed small file-backed textures so the `.atlas` stays portable, and
    /// populate FNV-1a `content_hash` on all file-backed textures for `B_T26` relinking.
    /// Quiet (no undo step): it only caches bytes/hashes the file already uses.
    pub(crate) fn embed_small_textures(&mut self) {
        let base = self.file.as_ref().and_then(|p| p.parent().map(|p| p.to_path_buf()));
        let mut touched = false;
        for o in &mut self.scene.objects {
            for slot in [
                &mut o.material.base_tex,
                &mut o.material.normal_tex,
                &mut o.material.emit_tex,
                &mut o.material.rough_tex,
                &mut o.material.metal_tex,
                &mut o.material.ao_tex,
                &mut o.material.height_tex,
            ] {
                if slot.path.is_empty() {
                    continue;
                }
                if slot.embedded.is_some() && slot.content_hash != 0 {
                    continue;
                }
                let p = std::path::Path::new(&slot.path);
                let bytes = std::fs::read(p).or_else(|_| match &base {
                    Some(d) => std::fs::read(d.join(p)),
                    None => Err(std::io::Error::other("no base dir")),
                });
                if let Ok(bytes) = bytes {
                    if slot.content_hash == 0 {
                        slot.compute_hash_from_bytes(&bytes);
                        touched = true;
                    }
                    if slot.embedded.is_none() {
                        let mime = atlas_core::texture::mime_for_path(&slot.path).to_string();
                        touched |= slot.embed(&bytes, &mime);
                    }
                }
            }
        }
        if touched {
            self.last_snapshot = self.scene.clone();
        }
    }

    /// Directory for the dual-slot A/B atomic dripfeed recovery ring.
    pub fn recovery_root() -> Option<PathBuf> {
        crate::platform::storage_dir().map(|d| d.join("recovery"))
    }

    /// Submits a non-blocking recovery snapshot to the background `SaveWorker`
    /// (no-op when `edit_generation == 0` to honor the `B_T18` anti-overwrite guard).
    pub fn submit_recovery_snapshot(&mut self) {
        if self.edit_generation == 0 {
            return;
        }
        let Some(root) = Self::recovery_root() else {
            return;
        };
        let meta = atlas_core::projects::RecoveryMeta {
            active_slot: 0,
            project_dir: self.project_dir(),
            project_name: self.project_name().unwrap_or_default(),
            saved_unix: atlas_core::stability::unix_now(),
            edit_generation: self.edit_generation,
            app_version: VERSION.to_string(),
            clean_exit: false,
        };
        self.last_recovery_gen = self.edit_generation;
        self.save_worker.submit(crate::save_worker::SaveJob::Recovery {
            scene: self.scene.clone(),
            root,
            meta,
        });
    }

    pub fn autosave(&mut self) {
        self.embed_small_textures();
        if let Some(project) = self.project_dir() {
            let scene_file = self.active_scene_file();
            self.save_worker.submit(crate::save_worker::SaveJob::ProjectSave {
                scene: self.scene.clone(),
                project_dir: project,
                scene_file,
                version_label: None,
                version_keep: self.prefs.version_keep,
            });
        }
        self.submit_recovery_snapshot();
    }

    pub fn autosave_path() -> Option<PathBuf> {
        if let Some(rec_dir) = Self::recovery_root() {
            if let Some((_, p)) = atlas_core::projects::check_pending_recovery(&rec_dir) {
                return Some(p);
            }
        }
        crate::platform::storage_dir()
            .map(|d| d.join("autosave.atlas"))
            .filter(|p| p.exists())
    }

    pub fn import_dialog(&mut self) {
        crate::file_dialog::request_import(self);
    }

    pub fn import_path(&mut self, p: &std::path::Path) {
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
            self.import_zip_model(p);
            return;
        }
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pcf")) {
            self.import_pcf(p);
            return;
        }
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("atlas")) {
            // Append another ATLAS scene's objects (reads v2 binary and legacy v1 JSON).
            match std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| Scene::from_bytes(&b)) {
                Ok(other) => {
                    self.set_object_mode();
                    self.selection.clear();
                    let mut map = HashMap::new();
                    for o in &other.objects {
                        let id = self.scene.add(o.clone());
                        map.insert(o.id, id);
                        self.selection.push(id);
                    }
                    for (old, new) in &map {
                        let parent = other.get(*old).and_then(|o| o.parent).and_then(|p| map.get(&p).copied());
                        if let Some(o) = self.scene.get_mut(*new) {
                            o.parent = parent;
                        }
                    }
                    self.label("Import");
                    self.frame_selected();
                }
                Err(e) => self.toast(format!("{}: {e}", tr("Could not import"))),
            }
            return;
        }
        // Scene exchange keeps named takes, hierarchy, skins and morphs.
        let extension = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        if matches!(extension.as_str(), "glb" | "gltf" | "fbx") {
            let tm = atlas_core::io::AnimTiming::of(&self.scene);
            let result = std::fs::read(p).map_err(|e| e.to_string()).and_then(|bytes| {
                if extension == "fbx" {
                    atlas_core::io::fbx::read_exchange(&bytes, p.parent(), p.file_stem().and_then(|s| s.to_str()).unwrap_or("Imported"), tm)
                } else { atlas_core::io::gltf::read_exchange(&bytes, p.parent(), tm) }
            });
            match result {
                Ok(exchange) => {
                    self.set_object_mode();
                    let cursor = self.scene.cursor;
                    self.selection = exchange.append(&mut self.scene, cursor);
                    self.label("Import");
                    self.frame_selected();
                    self.show_imported_textures();
                self.hint_controls();
                    self.toast(format!("{} {} {}", tr("Imported"), self.selection.len(), tr("objects")));
                }
                Err(error) => self.toast(format!("{}: {error}", tr("Could not import"))),
            }
            return;
        }
        // Other formats: meshes plus skeletons (FBX, MDL).
        match atlas_core::io::rigged::import_path_rigged(p) {
            Ok(imported) => {
                self.set_object_mode();
                self.selection.clear();
                let list = imported.meshes;
                let n = list.len();
                let mut ids = Vec::with_capacity(n);
                for imp in list {
                    let mut o = Object::new(0, imp.name, ObjKind::Mesh(MeshRef::new(imp.mesh)));
                    o.set_local_matrix(imp.matrix);
                    o.location += self.scene.cursor;
                    if let Some(m) = imp.material {
                        o.material = m;
                    } else if let Some(c) = imp.color {
                        o.material.base_color = c;
                    }
                    let id = self.scene.add(o);
                    self.selection.push(id);
                    ids.push(id);
                }
                // Skeletons from the file: armature + skinned meshes.
                let mut arms = Vec::new();
                for rig in imported.rigs {
                    arms.push(self.add_imported_rig(rig, &ids));
                }
                // Pieces of one model stay together: under its armature, or
                // under an empty named after the model.
                let mut roots = Vec::new();
                for g in imported.groups {
                    let root = match g.rig.and_then(|r| arms.get(r).copied().flatten()) {
                        Some(arm) => arm,
                        None => {
                            let mut e = Object::new(0, g.name, ObjKind::Empty);
                            e.location = self.scene.cursor;
                            self.scene.add(e)
                        }
                    };
                    for i in g.meshes {
                        if let Some(&id) = ids.get(i) {
                            if self.scene.get(id).is_some_and(|o| o.parent.is_none()) {
                                self.scene.set_parent(id, Some(root));
                            }
                        }
                    }
                    roots.push(root);
                }
                self.selection = ids;
                self.selection.extend(roots);
                self.label("Import");
                self.frame_selected();
                self.show_imported_textures();
                self.hint_controls();
                self.toast(format!("{} {n} {}", tr("Imported"), tr("objects")));
            }
            Err(e) => self.toast(format!("{}: {e}", tr("Could not import"))),
        }
    }

    /// A just-imported model with textures would look plain grey in Solid
    /// view (textures are only drawn in Material view), as if they had not
    /// been imported: switch the viewport to Material so they are seen.
    /// An imported character with a bare skeleton: point at the one-tap
    /// controls instead of leaving the user to build IK by hand.
    fn hint_controls(&mut self) {
        let Some(id) = self.target_armature_id() else { return };
        let bare = self.scene.get(id).and_then(|o| o.armature()).is_some_and(|a| a.ik.is_empty() && a.bones.len() > 3);
        if bare {
            self.toast(tr("This model has a skeleton: tap Create Controls (Data tab) to animate it with handles"));
        }
    }

    fn show_imported_textures(&mut self) {
        if self.shading != Shading::Solid {
            return;
        }
        let textured = self.selection.iter().filter_map(|id| self.scene.get(*id)).any(|o| {
            std::iter::once(&o.material).chain(o.extra_materials.iter()).any(|m| !m.base_tex.empty())
        });
        if textured {
            self.shading = Shading::Material;
        }
    }

    /// Open the GLB options window (export → file dialog from there).
    pub fn glb_export_dialog(&mut self) {
        let mut o = self.ui_state.glb_opts.clone().unwrap_or_else(|| atlas_core::io::gltf::GlbOptions::for_scene(&self.scene));
        if self.ui_state.glb_opts.is_none() {
            o.selection_only = !self.selection.is_empty();
        }
        self.ui_state.glb_dialog = Some(o);
    }

    /// GLB with hierarchy, cameras, lights and animation.
    fn export_glb(&mut self, p: &std::path::Path) -> Result<usize, String> {
        let opts = self.ui_state.glb_opts.clone().unwrap_or_else(|| atlas_core::io::gltf::GlbOptions::for_scene(&self.scene));
        let ids: Vec<ObjId> = if opts.selection_only {
            self.selection.iter().copied().filter(|id| self.scene.get(*id).is_some()).collect()
        } else {
            self.scene.objects.iter().filter(|o| o.visible).map(|o| o.id).collect()
        };
        if ids.is_empty() {
            return Err(tr("Nothing to export").to_string());
        }
        let base_dir = self.file.as_ref().and_then(|f| f.parent().map(|q| q.to_path_buf()));
        let lookup = |slot: &atlas_core::texture::TextureSlot| crate::textures::TextureCache::raw_bytes(slot, base_dir.as_deref());
        let glb = atlas_core::io::gltf::try_export_scene(&self.scene, &ids, self.frame, &opts, &lookup)?;
        std::fs::write(p, glb).map_err(|e| e.to_string())?;
        Ok(ids.len())
    }

    pub fn export_dialog(&mut self, ext: &str) {
        crate::file_dialog::request_export(self, ext);
    }

    /// File stem for the suggested export name.
    pub fn export_stem(&self) -> String {
        self.file.as_ref().and_then(|f| f.file_stem()).and_then(|s| s.to_str()).unwrap_or("scene").to_string()
    }

    pub fn export_to(&mut self, ext: &str, mut p: PathBuf) {
        if p.extension().is_none() {
            p.set_extension(ext);
        }
        if ext == "png" {
            // The active object's (painted) base texture.
            match crate::paint_tool::texture_png(self).map(|b| std::fs::write(&p, b).map_err(|e| e.to_string())) {
                Some(Ok(())) => self.toast(format!("{} {}", tr("Exported"), p.display())),
                Some(Err(e)) => self.toast(format!("{}: {e}", tr("Could not export"))),
                None => self.toast(tr("This object has no texture to export")),
            }
            return;
        }
        if matches!(ext, "fbx" | "usda" | "usdz") {
            self.export_scene_format(ext, p);
            return;
        }
        if ext == "glb" {
            match self.export_glb(&p) {
                Ok(n) => self.toast(format!("{} {} ({n} {})", tr("Exported"), p.display(), tr("objects"))),
                Err(e) => self.toast(format!("{}: {e}", tr("Could not export"))),
            }
            return;
        }
        let ids: Vec<ObjId> = {
            let sel: Vec<ObjId> = self.selection.iter().copied().filter(|id| self.scene.get(*id).is_some_and(|o| o.has_surface())).collect();
            if sel.is_empty() {
                self.scene.objects.iter().filter(|o| self.scene.is_obj_visible(o) && o.has_surface()).map(|o| o.id).collect()
            } else {
                sel
            }
        };
        let frame = self.frame;
        let items: Vec<(String, Mesh, Mat4, Material)> = ids
            .iter()
            .filter_map(|&id| {
                let o = self.scene.get(id)?;
                // Full evaluation: what you see (posed, shaped) is what you get.
                Some((o.name.clone(), self.scene.evaluated(id, frame)?, self.scene.world_matrix(id), o.material.clone()))
            })
            .collect();
        let base_dir = self.file.as_ref().and_then(|f| f.parent().map(|q| q.to_path_buf()));
        let result: Result<(), String> = match ext {
            "obj" => self.export_obj(&p, &items, base_dir.as_deref()),
            "ply" => {
                let world: Vec<Mesh> = items
                    .into_iter()
                    .map(|(_, mut m, w, _)| {
                        m.transform(w);
                        m
                    })
                    .collect();
                std::fs::write(&p, atlas_core::io::ply::write(&world)).map_err(|e| e.to_string())
            }
            _ => {
                let world: Vec<Mesh> = items
                    .into_iter()
                    .map(|(_, mut m, w, _)| {
                        m.transform(w);
                        m
                    })
                    .collect();
                std::fs::write(&p, atlas_core::io::stl::write(&world)).map_err(|e| e.to_string())
            }
        };
        match result {
            Ok(()) => self.toast(format!("{} {} ({} {})", tr("Exported"), p.display(), ids.len(), tr("objects"))),
            Err(e) => self.toast(format!("{}: {e}", tr("Could not export"))),
        }
    }

    /// FBX / USD: built from the scene with the options of the export window.
    fn export_scene_format(&mut self, ext: &str, p: PathBuf) {
        use atlas_core::io::{fbx_export, scene_export, usd};
        let base_dir = self.file.as_ref().and_then(|f| f.parent().map(|q| q.to_path_buf()));
        let tex = |slot: &atlas_core::texture::TextureSlot| {
            crate::textures::TextureCache::raw_bytes(slot, base_dir.as_deref())
                .map(|(bytes, mime)| scene_export::ExTexture { bytes, ext: if mime == "image/jpeg" { "jpg" } else { "png" } })
        };
        let ex = scene_export::build(&self.scene, &self.selection, &self.ui_state.export, self.frame, &tex);
        if ex.nodes.is_empty() {
            self.toast(tr("Nothing to export"));
            return;
        }
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("scene").to_string();
        let result: Result<(), String> = match ext {
            "fbx" => std::fs::write(&p, fbx_export::write(&ex)).map_err(|e| e.to_string()),
            "usdz" => std::fs::write(&p, usd::write_usdz(&ex, &stem)).map_err(|e| e.to_string()),
            _ => {
                // Plain text layer, with the textures in a folder next to it.
                let pkg = usd::build(&ex, &stem);
                let dir = p.parent().map(|d| d.to_path_buf()).unwrap_or_default();
                std::fs::write(&p, pkg.usda).map_err(|e| e.to_string()).and_then(|()| {
                    for (name, bytes) in &pkg.files {
                        let path = dir.join(name);
                        if let Some(d) = path.parent() {
                            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                        }
                        std::fs::write(path, bytes).map_err(|e| e.to_string())?;
                    }
                    Ok(())
                })
            }
        };
        match result {
            Ok(()) => self.toast(format!("{} {} ({} {})", tr("Exported"), p.display(), ex.nodes.len(), tr("objects"))),
            Err(e) => self.toast(format!("{}: {e}", tr("Could not export"))),
        }
    }

    /// OBJ + `.mtl` sidecar + texture images next to it.
    fn export_obj(&mut self, p: &std::path::Path, items: &[(String, Mesh, Mat4, Material)], base_dir: Option<&std::path::Path>) -> Result<(), String> {
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("scene").to_string();
        let dir = p.parent();
        let world: Vec<(String, Mesh)> = items
            .iter()
            .map(|(n, m, w, _)| {
                let mut m = m.clone();
                m.transform(*w);
                (n.clone(), m)
            })
            .collect();
        // Resolve textures to sidecar files.
        let mut names: Vec<[Option<String>; 3]> = Vec::new();
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        for (oi, (_, _, _, mat)) in items.iter().enumerate() {
            let mut row: [Option<String>; 3] = [None, None, None];
            for (si, (slot, tag)) in
                [(&mat.base_tex, "base"), (&mat.normal_tex, "normal"), (&mat.emit_tex, "emit")].into_iter().enumerate()
            {
                if let Some((bytes, mime)) = crate::textures::TextureCache::raw_bytes(slot, base_dir) {
                    let fname = format!("{stem}_{oi}_{tag}.{}", if mime == "image/jpeg" { "jpg" } else { "png" });
                    files.push((fname.clone(), bytes));
                    row[si] = Some(fname);
                }
            }
            names.push(row);
        }
        let refs: Vec<atlas_core::io::obj::ObjExport> = world
            .iter()
            .zip(items.iter())
            .zip(names.iter())
            .map(|(((n, m), (_, _, _, mat)), t)| atlas_core::io::obj::ObjExport {
                name: n,
                mesh: m,
                material: Some(mat),
                tex_files: [t[0].as_deref(), t[1].as_deref(), t[2].as_deref()],
            })
            .collect();
        let mtl_name = format!("{stem}.mtl");
        std::fs::write(p, atlas_core::io::obj::write_obj(&refs, Some(&mtl_name))).map_err(|e| e.to_string())?;
        if let Some(dir) = dir {
            std::fs::write(dir.join(&mtl_name), atlas_core::io::obj::write_mtl(&refs)).map_err(|e| e.to_string())?;
            for (fname, bytes) in &files {
                std::fs::write(dir.join(fname), bytes).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ selection

    pub fn select_only(&mut self, id: ObjId) {
        let group = self.scene.get(id).map(|o| o.group.clone()).unwrap_or_default();
        if !group.is_empty() {
            let mut list: Vec<ObjId> = self.scene.objects.iter().filter(|o| o.group == group && o.visible && !o.locked).map(|o| o.id).collect();
            list.retain(|&x| x != id);
            list.push(id);
            self.selection = list;
        } else {
            self.selection = vec![id];
        }
    }

    /// A tap on the view: selects the whole model the touched part belongs
    /// to (its top parent and everything under it), as in the Godot ATLAS,
    /// so a character moves and animates as one. The armature, if there is
    /// one, becomes the active object (double tap → Pose mode); otherwise
    /// the touched part stays active (double tap → Edit mode). Single parts
    /// can still be picked in the Scene list.
    pub fn select_model(&mut self, id: ObjId) {
        let top = |mut x: ObjId| {
            for _ in 0..self.scene.objects.len() {
                match self.scene.get(x).and_then(|o| o.parent) {
                    Some(p) if self.scene.get(p).is_some() => x = p,
                    _ => break,
                }
            }
            x
        };
        let root = top(id);
        let mut all: Vec<ObjId> = std::iter::once(root).chain(self.scene.descendants(root)).collect();
        // The skeleton that deforms the meshes goes with them, even when the
        // file keeps it outside the model's tree.
        let arms: Vec<ObjId> = all.iter().filter_map(|&x| self.scene.get(x)?.skin.as_ref().map(|s| s.armature)).collect();
        for arm in arms {
            let r = top(arm);
            if !all.contains(&r) {
                all.push(r);
                all.extend(self.scene.descendants(r));
            }
        }
        all.sort_unstable();
        all.dedup();
        if all.len() <= 1 {
            self.select_only(id);
            return;
        }
        let mut list: Vec<ObjId> = all.into_iter().filter(|&x| x == id || self.scene.get(x).is_some_and(|o| o.visible && !o.locked)).collect();
        let armature = list.iter().copied().find(|&x| self.scene.get(x).is_some_and(|o| o.armature().is_some()));
        let active = armature.unwrap_or(id);
        list.retain(|&x| x != active);
        list.push(active);
        self.selection = list;
    }

    pub fn toggle_select(&mut self, id: ObjId) {
        let group = self.scene.get(id).map(|o| o.group.clone()).unwrap_or_default();
        let target_ids: Vec<ObjId> = if !group.is_empty() {
            self.scene.objects.iter().filter(|o| o.group == group && o.visible && !o.locked).map(|o| o.id).collect()
        } else {
            vec![id]
        };
        let is_selected = self.selection.contains(&id);
        for tid in target_ids {
            self.selection.retain(|&x| x != tid);
            if !is_selected {
                self.selection.push(tid);
            }
        }
    }

    pub fn select_all(&mut self) {
        if self.mode == Mode::Edit {
            if let Some(m) = self.active_object().and_then(|o| o.mesh()) {
                let sel = (0..m.verts.len() as u32).collect();
                let edges = m.edges().into_iter().map(|[a, b]| atlas_core::mesh_tools::edge_key(a, b)).collect();
                self.edit_sel = sel;
                self.edit_edges = edges;
                self.vert_order.clear();
            } else if let Some(n) = self.active_object().and_then(|o| o.edit_len()) {
                self.edit_sel = (0..n as u32).collect();
            }
        } else {
            self.selection = self.scene.objects.iter().filter(|o| self.scene.is_obj_visible(o) && !o.locked).map(|o| o.id).collect();
        }
    }

    pub fn select_none(&mut self) {
        if self.mode == Mode::Edit {
            self.edit_sel.clear();
            self.edit_edges.clear();
            self.vert_order.clear();
        } else {
            self.selection.clear();
        }
    }

    pub fn select_invert(&mut self) {
        if self.mode == Mode::Edit {
            if let Some(m) = self.active_object().and_then(|o| o.mesh()) {
                if self.sel_mode == EditSelMode::Edge {
                    let edges = m.edges();
                    self.edit_edges = edges.into_iter().map(|[a,b]| atlas_core::mesh_tools::edge_key(a,b)).filter(|e| !self.edit_edges.contains(e)).collect();
                    self.edit_sel = self.edit_edges.iter().flat_map(|&(a,b)| [a,b]).collect();
                } else {
                    self.edit_sel = (0..m.verts.len() as u32).filter(|v| !self.edit_sel.contains(v)).collect();
                }
                self.vert_order.clear();
            } else if let Some(n) = self.active_object().and_then(|o| o.edit_len()) {
                self.edit_sel = (0..n as u32).filter(|v| !self.edit_sel.contains(v)).collect();
            }
        } else {
            let cur: HashSet<ObjId> = self.selection.iter().copied().collect();
            self.selection = self.scene.objects.iter().filter(|o| self.scene.is_obj_visible(o) && !o.locked && !cur.contains(&o.id)).map(|o| o.id).collect();
        }
    }

    pub fn select_linked(&mut self) {
        let Some(m) = self.active_object().and_then(|o| o.mesh()) else { return };
        let mut nb: Vec<Vec<u32>> = vec![Vec::new(); m.verts.len()];
        for [a, b] in m.edges() {
            nb[a as usize].push(b);
            nb[b as usize].push(a);
        }
        let mut stack: Vec<u32> = self.edit_sel.iter().copied().collect();
        let mut sel = self.edit_sel.clone();
        while let Some(v) = stack.pop() {
            for &n in &nb[v as usize] {
                if sel.insert(n) {
                    stack.push(n);
                }
            }
        }
        self.edit_sel = sel;
    }

    // ------------------------------------------------------------ modes

    pub fn set_object_mode(&mut self) {
        if self.rig_ui.stroke.take().is_some() {
            self.label("Paint Bone Weights");
            self.commit();
        }
        self.rig_ui.painting = false;
        self.rig_ui.pick_bone_mode = false;
        self.rig_ui.cursor_px = None;
        self.rig_ui.last_pos = None;
        if self.mode != Mode::Object {
            if self.mode == Mode::Paint {
                crate::paint_tool::leave(self);
            }
            self.pencil.live = None;
            self.pencil.erasing = false;
            self.mode = Mode::Object;
            self.knife_active = false;
            self.knife_start = None;
            self.edit_cache = None;
            self.sculpt_stroke = None;
        }
        self.mode = Mode::Object;
    }

    pub fn toggle_edit(&mut self) {
        if self.mode == Mode::Edit {
            self.set_object_mode();
            return;
        }
        let Some(id) = self.active() else { return };
        if let Some(a) = self.scene.get(id).and_then(|o| o.armature()) {
            self.edit_sel = (0..a.bones.len() as u32).collect();
            self.active_bone = None;
            self.selection = vec![id];
            self.mode = Mode::Edit;
            return;
        }
        let Some(n) = self.scene.get(id).and_then(|o| o.edit_len()) else {
            self.toast(tr("Only meshes, curves and armatures can be edited"));
            return;
        };
        if self.scene.get(id).is_some_and(|o| matches!(o.world, Some(atlas_core::world::WorldPiece::Water(_)))) {
            self.toast(tr("Water is generated: change it in the Geometry panel"));
            return;
        }
        if let Some(m) = self.scene.get(id).and_then(|o| o.mesh()) {
            self.edit_sel = (0..m.verts.len() as u32).collect();
            self.edit_edges = m.edges().into_iter().map(|[a, b]| atlas_core::mesh_tools::edge_key(a, b)).collect();
            self.vert_order.clear();
        } else {
            self.edit_sel = (0..n as u32).collect();
        }
        self.selection = vec![id];
        if self.mode == Mode::Paint {
            crate::paint_tool::leave(self);
        }
        self.mode = Mode::Edit;
    }

    pub fn set_edit_sel_mode(&mut self, mode: EditSelMode) {
        if mode == EditSelMode::Edge && self.sel_mode != mode {
            self.edit_edges = self.active_object().and_then(|o| o.mesh()).map(|m| m.edges().into_iter().filter(|[a,b]| self.edit_sel.contains(a) && self.edit_sel.contains(b)).map(|[a,b]| atlas_core::mesh_tools::edge_key(a,b)).collect()).unwrap_or_default();
        }
        self.sel_mode = mode;
        self.edit_cache = None;
    }

    pub fn group_selection(&mut self) {
        if self.selection.len() < 2 {
            self.toast(tr("Select two or more objects to group them"));
            return;
        }
        let ids = self.selection.clone();
        self.scene.group_objects(&ids);
        self.label("Group Objects");
        self.toast(format!("{} {}: {}", tr("Grouped"), self.selection.len(), tr("touching one selects all")));
    }

    pub fn ungroup_selection(&mut self) {
        let mut count = 0;
        for &id in &self.selection {
            if let Some(o) = self.scene.get_mut(id) {
                if !o.group.is_empty() {
                    o.group.clear();
                    count += 1;
                }
            }
        }
        if count == 0 {
            self.toast(tr("No group to ungroup"));
        } else {
            self.label("Ungroup Objects");
            self.toast(tr("Group removed: each object is independent again"));
        }
    }

    pub fn toggle_snap(&mut self) {
        self.snap = !self.snap;
        if self.snap {
            self.toast(tr("Snap: move 0.25 m, rotate 15°, scale 0.1"));
        } else {
            self.toast(tr("Snap disabled"));
        }
    }

    pub fn toggle_multi_select(&mut self) {
        self.multi_select = !self.multi_select;
        if self.multi_select {
            self.toast(tr("Multi-select: touch objects to add or remove them"));
        } else {
            self.toast(tr("Multi-select disabled"));
        }
    }

    /// Run a mesh operation on the edited object.
    pub fn edit_op(&mut self, label: &str, f: impl FnOnce(&mut Mesh, &mut HashSet<u32>)) {
        if self.mode != Mode::Edit {
            return;
        }
        let Some(id) = self.active() else { return };
        let mut sel = std::mem::take(&mut self.edit_sel);
        if let Some(m) = self.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
            f(m, &mut sel);
            let n = m.verts.len() as u32;
            sel.retain(|&v| v < n);
            // Refresh edge selection to only contain existing edges
            let valid_edges: HashSet<(u32, u32)> = m.edges().into_iter().map(|[a, b]| atlas_core::mesh_tools::edge_key(a, b)).collect();
            self.edit_edges.retain(|e| valid_edges.contains(e));
        }
        self.edit_sel = sel;
        self.vert_order.retain(|v| self.edit_sel.contains(v));
        self.edit_cache = None;
        self.label(label);
    }

    pub fn extrude(&mut self, ctx: &egui::Context) {
        // Direction: average normal of the selected faces (in world space).
        let Some(id) = self.active() else { return };
        let normal = self.scene.get(id).and_then(|o| o.mesh()).map(|m| {
            let faces = m.selected_faces(&self.edit_sel);
            faces.iter().map(|&f| m.face_normal(&m.faces[f])).sum::<Vec3>()
        });
        self.edit_op("Extrude", |m, sel| *sel = m.extrude(sel));
        let w = self.scene.world_matrix(id);
        let axis = normal.map(|n| w.transform_vector3(n).normalize_or_zero()).filter(|n| n.length() > 0.5);
        if crate::ui::shell::is_touch_ui(ctx) {
            // On a touch screen the next tap would confirm a finger-following
            // move at once. The new faces wait instead, and the gizmo (arrows
            // or centre) pushes them straight out along their normal.
            self.extrude_axis = axis.map(|a| (a, self.edit_sel.clone()));
            return;
        }
        self.start_modal(XKind::Move, ctx);
        if let (Some(x), Some(a)) = (self.xform.as_mut(), axis) {
            x.custom_axis = Some(a);
        }
    }

    pub fn subdivide_edit(&mut self) {
        self.edit_op("Subdivide", |m, sel| {
            *m = m.subdivide(false);
            *sel = (0..m.verts.len() as u32).collect();
        });
    }

    /// Subdivision levels the view may use: renders get the render levels
    /// and almost no limit; the editing view keeps to the profile's budget.
    pub fn subdiv_quality(&self) -> atlas_core::modifiers::SubdivQuality {
        if self.render_job.is_some() {
            atlas_core::modifiers::SubdivQuality::RENDER
        } else {
            atlas_core::modifiers::SubdivQuality { render: false, max_faces: self.perf().subdiv_faces }
        }
    }

    /// Raise or lower the subdivision level of the selected meshes (adds a
    /// Subdivision Surface modifier the first time).
    pub fn subdiv_level_step(&mut self, delta: i32) {
        let mut shown = None;
        for id in self.selection.clone() {
            let Some(o) = self.scene.get_mut(id) else { continue };
            if o.mesh().is_none() {
                continue;
            }
            let max = atlas_core::modifiers::MAX_SUBDIV_LEVEL as i32;
            let pos = o.modifiers.iter().position(|m| matches!(m.kind, ModKind::Subdivision { .. }));
            match pos {
                Some(i) => {
                    if let ModKind::Subdivision { levels, render_levels } = &mut o.modifiers[i].kind {
                        let old = *levels as i32;
                        let new = (old + delta).clamp(0, max);
                        // A separate render level keeps its distance to the view's.
                        if let Some(r) = render_levels {
                            *r = (*r as i32 + new - old).clamp(0, max) as u32;
                        }
                        *levels = new as u32;
                        o.modifiers[i].enabled = true;
                        shown = Some(new);
                    }
                }
                None if delta > 0 => {
                    o.modifiers.push(Modifier { kind: ModKind::Subdivision { levels: delta.min(max) as u32, render_levels: None }, enabled: true });
                    shown = Some(delta.min(max));
                }
                None => {}
            }
        }
        if let Some(n) = shown {
            self.toast(format!("{}: {n}", tr("Subdivision level")));
            self.label("Subdivision Level");
        }
    }

    pub fn subdivide_smooth_edit(&mut self) {
        self.edit_op("Subdivide Smooth", |m, sel| {
            *m = m.subdivide(true);
            m.smooth = true;
            *sel = (0..m.verts.len() as u32).collect();
        });
    }

    pub fn bevel_edit(&mut self) {
        let Some(id) = self.active() else { return };
        let bounds_size = self.scene.get(id).and_then(|o| o.mesh()).and_then(|m| m.bounds()).map(|(lo, hi)| (hi - lo).length()).unwrap_or(1.0).max(0.001);
        let width = bounds_size * 0.05;
        self.edit_op("Bevel", |m, sel| {
            atlas_core::mesh_tools::bevel_all(m, width);
            m.sculpt_mask.clear();
            *sel = (0..m.verts.len() as u32).collect();
        });
    }

    pub fn loop_cut_edit(&mut self) {
        if self.sel_mode != EditSelMode::Edge || self.edit_edges.is_empty() {
            self.toast(tr("Switch to Edge mode and select an edge first"));
            return;
        }
        let start = *self.edit_edges.iter().next().unwrap();
        let mut cuts = 0;
        self.edit_op("Loop Cut", |m, _| {
            cuts = atlas_core::mesh_tools::loop_cut(m, start, 0.5);
        });
        if cuts == 0 {
            self.toast(tr("That edge is not across quads: loop cut requires 4-sided faces"));
        } else {
            self.toast(format!("{} {}", cuts, tr("quads cut")));
        }
    }

    pub fn connect_edit(&mut self) {
        if self.vert_order.len() >= 2 {
            let chain = self.vert_order.clone();
            let mut made = 0;
            self.edit_op("Connect Vertices", |m, _| {
                made = atlas_core::mesh_tools::connect_chain(m, &chain);
            });
            if made == 0 {
                self.toast(tr("Those vertices do not share a face (or are already connected)"));
            }
        } else if self.edit_sel.len() >= 2 {
            let mut chain: Vec<u32> = self.edit_sel.iter().copied().collect();
            chain.sort_unstable();
            let mut made = 0;
            self.edit_op("Connect Vertices", |m, _| {
                made = atlas_core::mesh_tools::connect_chain(m, &chain);
            });
            if made == 0 {
                self.toast(tr("Those vertices do not share a face (or are already connected)"));
            }
        } else {
            self.toast(tr("Select (in order) two or more vertices in the same face"));
        }
    }

    pub fn dissolve_edit(&mut self) {
        if self.sel_mode == EditSelMode::Edge && !self.edit_edges.is_empty() {
            let edges: Vec<(u32, u32)> = self.edit_edges.iter().copied().collect();
            self.edit_op("Dissolve Edges", |m, sel| {
                atlas_core::mesh_tools::dissolve_edges(m, &edges);
                sel.clear();
            });
            self.edit_edges.clear();
        } else if !self.edit_sel.is_empty() {
            let verts: Vec<u32> = self.edit_sel.iter().copied().collect();
            self.edit_op("Dissolve Vertices", |m, sel| {
                atlas_core::mesh_tools::dissolve_verts(m, &verts);
                sel.clear();
            });
            self.edit_edges.clear();
            self.vert_order.clear();
        } else {
            self.toast(tr("Select vertices or edges to dissolve them"));
        }
    }

    pub fn fill_holes_edit(&mut self) {
        let mut count = 0;
        let touch: Option<HashSet<u32>> = if self.sel_mode == EditSelMode::Edge && !self.edit_edges.is_empty() {
            let mut s = HashSet::new();
            for &(a, b) in &self.edit_edges {
                s.insert(a);
                s.insert(b);
            }
            Some(s)
        } else if !self.edit_sel.is_empty() {
            Some(self.edit_sel.clone())
        } else {
            None
        };
        self.edit_op("Fill Holes", |m, _| {
            count = atlas_core::mesh_tools::fill_holes(m, touch.as_ref());
        });
        if count == 0 {
            self.toast(if touch.is_some() { tr("Selection is not on a hole border") } else { tr("This shape has no holes") });
        } else {
            self.toast(format!("{} {}", count, tr("holes filled")));
        }
    }

    pub fn bridge_edit(&mut self) {
        if self.sel_mode != EditSelMode::Edge || self.edit_edges.len() < 2 {
            self.toast(tr("Switch to Edge mode and select the borders of two holes"));
            return;
        }
        let edges = self.edit_edges.clone();
        let mut err = None;
        self.edit_op("Bridge Edge Loops", |m, _| {
            if let Err(e) = atlas_core::mesh_tools::bridge(m, &edges) {
                err = Some(e);
            }
        });
        if let Some(msg) = err {
            self.toast(tr(&msg));
        }
    }

    pub fn select_edge_loop(&mut self) {
        if self.sel_mode != EditSelMode::Edge || self.edit_edges.is_empty() {
            self.toast(tr("Switch to Edge mode and select an edge"));
            return;
        }
        let start = *self.edit_edges.iter().next().unwrap();
        let Some(id) = self.active() else { return };
        let Some(m) = self.scene.get(id).and_then(|o| o.mesh()) else { return };
        let l = atlas_core::mesh_tools::loop_edges(m, start);
        for e in &l {
            self.edit_edges.insert(*e);
        }
        self.edit_sel = self.edit_edges.iter().flat_map(|&(a,b)| [a,b]).collect();
        self.edit_cache = None;
        self.toast(format!("{}: {} {}", tr("Loop"), l.len(), tr("edges")));
    }

    pub fn select_edge_ring(&mut self) {
        if self.sel_mode != EditSelMode::Edge || self.edit_edges.is_empty() {
            self.toast(tr("Switch to Edge mode and select an edge"));
            return;
        }
        let start = *self.edit_edges.iter().next().unwrap();
        let Some(id) = self.active() else { return };
        let Some(m) = self.scene.get(id).and_then(|o| o.mesh()) else { return };
        let r = atlas_core::mesh_tools::ring(m, start);
        for e in &r {
            self.edit_edges.insert(*e);
        }
        self.edit_sel = self.edit_edges.iter().flat_map(|&(a,b)| [a,b]).collect();
        self.edit_cache = None;
        self.toast(format!("{}: {} {}", tr("Ring"), r.len(), tr("edges")));
    }

    pub fn recalc_normals(&mut self) {
        self.edit_op("Recalculate Normals", |m, _| {
            let Some((lo, hi)) = m.bounds() else { return };
            let c = (lo + hi) * 0.5;
            for i in 0..m.faces.len() {
                let f = m.faces[i].clone();
                if m.face_normal(&f).dot(m.face_center(&f) - c) < 0.0 {
                    m.flip_face(i);
                }
            }
        });
    }

    pub fn toggle_sculpt(&mut self) {
        if self.mode == Mode::Sculpt {
            self.set_object_mode();
            return;
        }
        let Some(id) = self.active() else { return };
        if self.scene.get(id).and_then(|o| o.mesh()).is_none() {
            self.toast(tr("Only meshes can be sculpted"));
            return;
        }
        if self.scene.get(id).is_some_and(|o| matches!(o.world, Some(atlas_core::world::WorldPiece::Water(_)))) {
            self.toast(tr("Water is generated: change it in the Geometry panel"));
            return;
        }
        if self.mode == Mode::Paint {
            crate::paint_tool::leave(self);
        }
        self.edit_cache = None;
        self.selection = vec![id];
        self.mode = Mode::Sculpt;
    }

    /// Enter sculpt mode if needed and pick a brush (F3 / menus).
    pub fn set_brush(&mut self, b: atlas_core::sculpt::Brush) {
        if self.mode != Mode::Sculpt {
            self.toggle_sculpt();
        }
        if self.mode == Mode::Sculpt {
            self.sculpt.brush = b;
        }
    }

    /// Enter paint mode on `target`, or leave it when already painting that.
    pub fn toggle_paint(&mut self, target: crate::paint_tool::PaintTarget) {
        if self.mode == Mode::Paint && self.paint.target == target {
            self.set_object_mode();
            return;
        }
        let Some(id) = self.active() else { return };
        if self.scene.get(id).and_then(|o| o.mesh()).is_none() {
            self.toast(tr("Only meshes can be painted"));
            return;
        }
        if self.mode == Mode::Paint {
            crate::paint_tool::leave(self);
        }
        self.edit_cache = None;
        self.sculpt_stroke = None;
        self.selection = vec![id];
        self.mode = Mode::Paint;
        self.paint.target = target;
        if target == crate::paint_tool::PaintTarget::Texture {
            // Textures only show in Material Preview.
            self.shading = Shading::Material;
        }
    }

    /// Enter paint mode (if needed) and pick a brush (F3 / menus).
    pub fn set_paint_brush(&mut self, b: atlas_core::paint::PaintBrush) {
        if self.mode != Mode::Paint {
            let t = self.paint.target;
            self.toggle_paint(t);
        }
        if self.mode == Mode::Paint {
            self.paint.brush = b;
        }
    }

    // ------------------------------------------------------------ add

    pub fn add_object(&mut self, mut o: Object, label: &str) {
        self.set_object_mode();
        o.location = self.scene.cursor;
        if o.collection.is_empty() {
            o.collection = self.active_collection();
        }
        let id = self.scene.add(o);
        self.select_only(id);
        self.label(label);
    }

    pub fn add_primitive(&mut self, p: Primitive) {
        if self.mode == Mode::Edit {
            // Add into the edited mesh, like Blender.
            let Some(id) = self.active() else { return };
            let local = self.scene.world_matrix(id).inverse().transform_point3(self.scene.cursor);
            let mut part = p.build();
            for v in &mut part.verts {
                *v += local;
            }
            self.edit_op("Add", |m, sel| {
                let base = m.verts.len() as u32;
                m.append(&part);
                *sel = (base..m.verts.len() as u32).collect();
            });
            return;
        }
        let mut o = Object::new(0, p.name(), ObjKind::Mesh(MeshRef::new(p.build())));
        if let Some(g) = p.geo() {
            // Shapes with settings: their mesh comes from the same numbers.
            o.kind = ObjKind::Mesh(MeshRef::new(g.build_mesh()));
            o.geo = Some(g);
        }
        self.add_object(o, "Add");
    }

    pub fn add_light(&mut self, k: LightKind) {
        let power = if k == LightKind::Sun { 3.0 } else { 1000.0 };
        let name = match k {
            LightKind::Point => "Point",
            LightKind::Sun => "Sun",
            LightKind::Spot => "Spot",
        };
        let mut o = Object::new(0, name, ObjKind::Light(Light { kind: k, color: [1.0; 3], power, spot_angle: 45.0 }));
        if k != LightKind::Point {
            o.rotation = Vec3::new(35.0, 0.0, 30.0);
        }
        self.add_object(o, "Add");
        if let Some(id) = self.active() {
            if let Some(ob) = self.scene.get_mut(id) {
                ob.location += Vec3::new(0.0, 0.0, 3.0);
            }
        }
    }

    pub fn add_camera(&mut self) {
        let o = Object::new(0, "Camera", ObjKind::Camera(Camera { fov_deg: 39.6, near: 0.1, far: 100.0, dof: Default::default(), format: None }));
        self.add_object(o, "Add");
        // Place it where the user is looking from.
        if let Some(id) = self.active() {
            let eye = self.view.eye_pos();
            let world = crate::camera::look_at(eye, self.view.target, self.view.up()).inverse();
            self.scene.set_world_matrix(id, world);
            if self.scene.active_camera.is_none() {
                self.scene.active_camera = Some(id);
            }
        }
    }

    pub fn add_lattice(&mut self) {
        let mut o = Object::new(0, "Lattice", ObjKind::Lattice(Box::new(atlas_core::deform::Lattice::new([3, 3, 3]))));
        o.scale = Vec3::splat(2.0);
        let mut at = None;
        // Lattice around the selected mesh, if any, so it works at once.
        let target = self.active().filter(|&id| self.scene.get(id).is_some_and(|o| o.mesh().is_some()));
        if let Some(id) = target {
            let w = self.scene.world_matrix(id);
            if let Some((lo, hi)) = self.scene.evaluated_mesh(id, self.frame).and_then(|m| m.bounds()) {
                let c = w.transform_point3((lo + hi) * 0.5);
                at = Some(c);
                o.scale = ((hi - lo) * w.to_scale_rotation_translation().0 * 1.1).max(Vec3::splat(0.1));
                o.set_quat(w.to_scale_rotation_translation().1);
            }
        }
        self.add_object(o, "Add");
        if let (Some(lid), Some(c)) = (self.active(), at) {
            if let Some(l) = self.scene.get_mut(lid) {
                l.location = c;
            }
        }
        if let (Some(lid), Some(mid)) = (self.active(), target) {
            if let Some(m) = self.scene.get_mut(mid) {
                m.modifiers.push(Modifier { kind: ModKind::Lattice { target: Some(lid), strength: 1.0 }, enabled: true });
            }
            self.toast(tr("Lattice added: select it and move its points in the Object tab"));
        }
    }

    pub fn add_metaball(&mut self) {
        // Next ball of the same family so they fuse right away.
        let first = self.scene.objects.iter().find(|o| matches!(o.kind, ObjKind::Meta(_))).map(|o| o.name.clone());
        let o = Object::new(0, first.as_deref().map(|n| n.split('.').next().unwrap_or(n)).unwrap_or("Metaball"), ObjKind::Meta(Default::default()));
        let second = first.is_some();
        self.add_object(o, "Add");
        if let (true, Some(id)) = (second, self.active()) {
            if let Some(b) = self.scene.get_mut(id) {
                b.location += Vec3::new(1.2, 0.0, 0.0);
            }
        }
    }

    /// Replace the metaball surface by a normal mesh object.
    pub fn convert_metaball(&mut self) {
        let Some(id) = self.active() else { return };
        let Some(o) = self.scene.get(id) else { return };
        if !matches!(o.kind, ObjKind::Meta(_)) {
            return;
        }
        let fam = self.scene.meta_family(id);
        let mother = fam.first().copied().unwrap_or(id);
        let mesh = self.scene.metaball_mesh(mother);
        let mut mo = self.scene.get(mother).cloned().unwrap();
        mo.kind = ObjKind::Mesh(MeshRef::new(mesh));
        let others: Vec<ObjId> = fam.into_iter().filter(|&f| f != mother).collect();
        if let Some(slot) = self.scene.get_mut(mother) {
            *slot = mo;
        }
        self.scene.remove(&others);
        self.selection = vec![mother];
        self.label("Convert Metaball to Mesh");
    }

    pub fn add_empty(&mut self) {
        self.add_object(Object::new(0, "Empty", ObjKind::Empty), "Add");
    }

    pub fn add_curve(&mut self, p: CurvePreset) {
        let o = Object::new(0, p.name(), ObjKind::Curve(p.build()));
        self.add_object(o, "Add");
    }

    pub fn add_text(&mut self) {
        let o = Object::new(0, "Text", ObjKind::Text(TextData::default()));
        self.add_object(o, "Add");
    }

    /// Bake generated (curve/text) objects into plain meshes, with their
    /// modifier stacks applied: what you see is what you get.
    pub fn convert_to_mesh(&mut self) {
        let frame = self.frame;
        let mut n = 0;
        for id in self.selection.clone() {
            let baked = self.scene.get(id).and_then(|o| match &o.kind {
                ObjKind::Curve(_) | ObjKind::Text(_) => o.evaluated_mesh(frame),
                _ => None,
            });
            if let Some(m) = baked {
                if let Some(o) = self.scene.get_mut(id) {
                    o.kind = ObjKind::Mesh(MeshRef::new(m));
                    o.modifiers.clear();
                    n += 1;
                }
            }
        }
        self.label("Convert to Mesh");
        if n > 0 {
            self.toast(format!("{}: {n}", tr("Converted to mesh")));
        }
    }

    /// Insert a control point after the highest selected one (or at the end).
    pub fn curve_add_point(&mut self) {
        let Some(id) = self.active() else { return };
        let at = self.edit_sel.iter().copied().map(|v| v as usize).max().unwrap_or(usize::MAX);
        if let Some(o) = self.scene.get_mut(id) {
            if let ObjKind::Curve(c) = &mut o.kind {
                let pos = c.insert_point(at);
                self.edit_sel = [pos as u32].into_iter().collect();
                self.label("Add Curve Point");
            }
        }
    }

    /// Remove the selected control points (or the last one), keeping two.
    pub fn curve_remove_point(&mut self) {
        let Some(id) = self.active() else { return };
        if let Some(o) = self.scene.get_mut(id) {
            if let ObjKind::Curve(c) = &mut o.kind {
                let mut gone: Vec<usize> =
                    self.edit_sel.iter().map(|&v| v as usize).filter(|&v| v < c.points.len()).collect();
                if gone.is_empty() {
                    gone.push(c.points.len() - 1);
                }
                gone.sort_unstable();
                while gone.len() + 2 > c.points.len() {
                    gone.pop();
                }
                if gone.is_empty() {
                    self.toast(tr("A curve needs at least two points"));
                    return;
                }
                for &g in gone.iter().rev() {
                    c.points.remove(g);
                }
                self.edit_sel.clear();
                self.label("Remove Curve Point");
            }
        }
    }

    // ------------------------------------------------------------ object ops

    pub fn duplicate(&mut self) {
        if self.mode == Mode::Edit {
            self.edit_op("Duplicate", |m, sel| {
                let faces = m.selected_faces(sel);
                *sel = m.duplicate_faces(&faces);
            });
        } else {
            let ids = self.selection.clone();
            let mut new = Vec::new();
            for id in ids {
                if let Some(o) = self.scene.get(id).cloned() {
                    let mut c = o;
                    // Keep the parent only if it is not duplicated too.
                    let nid = self.scene.add(c.clone());
                    // Shift+D makes an independent copy; Alt+D shares the mesh.
                    self.scene.make_single_user(nid);
                    c.id = nid;
                    new.push(nid);
                }
            }
            self.selection = new;
            self.label("Duplicate");
        }
        if let Some(ctx) = crate::CTX.get() {
            self.start_modal(XKind::Move, ctx);
        }
    }

    /// Alt+D: the copies share the mesh with the originals.
    pub fn duplicate_linked(&mut self) {
        let ids = self.selection.clone();
        let mut new = Vec::new();
        for id in ids {
            if let Some(n) = self.scene.duplicate_linked(id) {
                new.push(n);
            }
        }
        if new.is_empty() {
            return;
        }
        self.selection = new;
        self.label("Duplicate Linked");
        if let Some(ctx) = crate::CTX.get() {
            self.start_modal(XKind::Move, ctx);
        }
    }

    /// Give the selected meshes their own copy of the shared data.
    pub fn make_single_user(&mut self) {
        let mut n = 0;
        for id in self.selection.clone() {
            if self.scene.mesh_users(id) > 1 {
                self.scene.make_single_user(id);
                n += 1;
            }
        }
        if n > 0 {
            self.label("Make Single User");
        }
    }

    // ------------------------------------------------------------ collections

    /// Collection that new objects are added to ("" = scene root).
    pub fn active_collection(&self) -> String {
        let c = &self.ui_state.active_col;
        if self.scene.collection(c).is_some() {
            c.clone()
        } else {
            String::new()
        }
    }

    /// New collection (inside the active one unless `parent` is given); the
    /// scene panel opens its name for editing.
    pub fn new_collection(&mut self, name: Option<&str>, parent: Option<String>) {
        // `Some("")` = top level; `None` = inside the active collection.
        let parent = match parent {
            Some(p) => Some(p).filter(|p| !p.is_empty()),
            None => Some(self.active_collection()).filter(|c| !c.is_empty()),
        };
        let n = self.scene.add_collection(name.unwrap_or("Collection"), parent);
        self.ui_state.active_col = n.clone();
        self.ui_state.rename_col = Some((n.clone(), n));
        self.label("New Collection");
    }

    pub fn rename_collection(&mut self, old: &str, new: &str) {
        let n = new.trim();
        if n.is_empty() || n == old {
            return;
        }
        let unique = self.scene.rename_collection(old, n);
        if self.ui_state.active_col == old {
            self.ui_state.active_col = unique.clone();
        }
        if self.ui_state.col_collapsed.remove(old) {
            self.ui_state.col_collapsed.insert(unique);
        }
        self.label("Rename");
    }

    pub fn delete_collection(&mut self, name: &str, with_objects: bool) {
        let ids: Vec<ObjId> = if with_objects { self.scene.objects.iter().filter(|o| o.collection == name).map(|o| o.id).collect() } else { Vec::new() };
        self.scene.remove_collection(name, with_objects);
        for id in &ids {
            self.eval.remove(id);
        }
        self.selection.retain(|id| self.scene.get(*id).is_some());
        self.ui_state.col_collapsed.remove(name);
        if self.ui_state.active_col == name {
            self.ui_state.active_col.clear();
        }
        self.label("Delete Collection");
    }

    /// Move objects into a collection ("" = scene root).
    pub fn move_to_collection(&mut self, ids: &[ObjId], col: &str) {
        let ids: Vec<ObjId> = ids.iter().copied().filter(|id| self.scene.get(*id).is_some_and(|o| !o.locked)).collect();
        if ids.is_empty() {
            return;
        }
        self.scene.move_to_collection(&ids, col);
        // An instance inside the collection it instances would show itself.
        for id in &ids {
            let bad = matches!(self.scene.get(*id).map(|o| &o.kind), Some(ObjKind::CollectionInstance(t)) if self.scene.collection_tree(t).iter().any(|c| c == col));
            if bad {
                self.scene.move_to_collection(&[*id], "");
            }
        }
        self.label("Move to Collection");
        let shown = if col.is_empty() { tr("Scene Collection").to_string() } else { col.to_string() };
        self.toast(format!("{} → {shown}", tr("Moved")));
    }

    /// Place an instance of a collection at the 3D cursor.
    pub fn add_collection_instance(&mut self, name: &str) {
        if self.scene.collection(name).is_none() {
            return;
        }
        let mut o = Object::new(0, name, ObjKind::CollectionInstance(name.to_string()));
        let active = self.active_collection();
        if !self.scene.collection_tree(name).contains(&active) {
            o.collection = active.clone();
        }
        self.add_object(o, "Add Collection Instance");
    }

    // ------------------------------------------------------------ hierarchy selection

    /// `[`: select the parent of the selected objects.
    pub fn select_parent(&mut self) {
        let mut parents: Vec<ObjId> = Vec::new();
        for id in &self.selection {
            if let Some(p) = self.scene.get(*id).and_then(|o| o.parent).filter(|p| self.scene.get(*p).is_some_and(|o| !o.locked)) {
                if !parents.contains(&p) {
                    parents.push(p);
                }
            }
        }
        if parents.is_empty() {
            self.toast(tr("No parent to select"));
        } else {
            self.selection = parents;
        }
    }

    /// `]` selects the direct children, Shift+G all the levels below.
    pub fn select_children(&mut self, all: bool) {
        let mut out: Vec<ObjId> = Vec::new();
        for id in &self.selection {
            let kids = if all { self.scene.descendants(*id) } else { self.scene.children_of(*id) };
            for k in kids {
                if !out.contains(&k) && self.scene.get(k).is_some_and(|o| !o.locked && self.scene.is_obj_visible(o)) {
                    out.push(k);
                }
            }
        }
        if out.is_empty() {
            self.toast(tr("No children to select"));
        } else {
            self.selection = out;
        }
    }

    /// F2: rename the active object (or the active collection).
    pub fn start_rename(&mut self) {
        if let Some(o) = self.active_object() {
            self.ui_state.rename = Some((o.id, o.name.clone()));
        } else if !self.ui_state.active_col.is_empty() {
            let c = self.ui_state.active_col.clone();
            self.ui_state.rename_col = Some((c.clone(), c));
        }
    }

    pub fn delete(&mut self) {
        if self.mode == Mode::Edit {
            if self.active_object().is_some_and(|o| o.armature().is_some()) {
                self.delete_bones();
                return;
            }
            if self.active_object().is_some_and(|o| matches!(o.kind, ObjKind::Curve(_))) {
                self.curve_remove_point();
                return;
            }
            let face = self.sel_mode == EditSelMode::Face;
            self.edit_op("Delete", |m, sel| {
                if face {
                    m.delete_faces(sel)
                } else {
                    m.delete_verts(sel)
                }
                sel.clear();
            });
            return;
        }
        let mut ids: Vec<ObjId> = self.selection.iter().copied().filter(|id| self.scene.get(*id).is_some_and(|o| !o.locked)).collect();
        if ids.is_empty() {
            return;
        }
        self.with_world_children(&mut ids);
        self.scene.remove(&ids);
        for id in &ids {
            self.eval.remove(id);
        }
        self.selection.clear();
        self.label("Delete");
        self.toast(format!("{} {} {}", tr("Deleted"), ids.len(), tr("objects")));
    }

    pub fn hide_selected(&mut self) {
        for id in self.selection.clone() {
            if let Some(o) = self.scene.get_mut(id) {
                o.visible = false;
            }
        }
        self.selection.clear();
        self.label("Hide Selected");
    }

    pub fn unhide_all(&mut self) {
        self.selection.clear();
        for o in &mut self.scene.objects {
            if !o.visible {
                o.visible = true;
                self.selection.push(o.id);
            }
        }
        self.label("Show Hidden");
    }

    pub fn join(&mut self) {
        let Some(target) = self.active() else { return };
        if self.scene.get(target).and_then(|o| o.mesh()).is_none() {
            self.toast(tr("The active object must be a mesh"));
            return;
        }
        let inv = self.scene.world_matrix(target).inverse();
        let others: Vec<ObjId> = self.selection.iter().copied().filter(|&id| id != target && self.scene.get(id).is_some_and(|o| o.has_surface())).collect();
        let mut parts = Vec::new();
        for &id in &others {
            let mut m = self.scene.evaluated_mesh(id, self.frame).unwrap();
            m.transform(inv * self.scene.world_matrix(id));
            parts.push(m);
        }
        if let Some(m) = self.scene.get_mut(target).and_then(|o| o.mesh_mut()) {
            for p in &parts {
                m.append(p);
            }
        }
        self.scene.remove(&others);
        self.selection = vec![target];
        self.label("Join Objects");
    }

    fn for_selected_meshes(&mut self, f: impl Fn(&mut Object)) {
        for id in self.selection.clone() {
            if let Some(o) = self.scene.get_mut(id) {
                f(o);
            }
        }
    }

    pub fn apply_transform(&mut self) {
        for id in self.selection.clone() {
            let Some(o) = self.scene.get(id) else { continue };
            if !matches!(o.kind, ObjKind::Mesh(_) | ObjKind::Curve(_)) {
                continue;
            }
            let rs = Mat4::from_scale_rotation_translation(o.scale, o.quat(), Vec3::ZERO);
            let kids: Vec<(ObjId, Mat4)> = self.scene.objects.iter().filter(|c| c.parent == Some(id)).map(|c| (c.id, self.scene.world_matrix(c.id))).collect();
            let o = self.scene.get_mut(id).unwrap();
            if let Some(m) = o.mesh_mut() {
                m.transform(rs);
            } else if let ObjKind::Curve(c) = &mut o.kind {
                for p in &mut c.points {
                    *p = rs.transform_point3(*p);
                }
            }
            o.rotation = Vec3::ZERO;
            o.scale = Vec3::ONE;
            for (k, w) in kids {
                self.scene.set_world_matrix(k, w);
            }
        }
        self.label("Apply Transform");
    }

    pub fn apply_location(&mut self) {
        for id in self.selection.clone() {
            let Some(o) = self.scene.get(id) else { continue };
            if !matches!(o.kind, ObjKind::Mesh(_) | ObjKind::Curve(_)) {
                continue;
            }
            let rs = Mat4::from_scale_rotation_translation(
                Vec3::new(
                    if o.scale.x.abs() < 1e-6 { 1.0 } else { o.scale.x },
                    if o.scale.y.abs() < 1e-6 { 1.0 } else { o.scale.y },
                    if o.scale.z.abs() < 1e-6 { 1.0 } else { o.scale.z },
                ),
                o.quat(),
                Vec3::ZERO,
            );
            let local_shift = rs.inverse().transform_vector3(o.location);
            let kids: Vec<(ObjId, Mat4)> = self.scene.objects.iter().filter(|c| c.parent == Some(id)).map(|c| (c.id, self.scene.world_matrix(c.id))).collect();
            let o = self.scene.get_mut(id).unwrap();
            match &mut o.kind {
                ObjKind::Mesh(m) => {
                    for v in &mut m.make_mut().verts {
                        *v += local_shift;
                    }
                }
                ObjKind::Curve(c) => {
                    for p in &mut c.points {
                        *p += local_shift;
                    }
                }
                _ => continue,
            }
            o.location = Vec3::ZERO;
            for (k, w) in kids {
                self.scene.set_world_matrix(k, w);
            }
            self.eval.remove(&id);
        }
        self.label("Apply Location");
    }

    pub fn apply_rotation(&mut self) {
        for id in self.selection.clone() {
            let Some(o) = self.scene.get(id) else { continue };
            if !matches!(o.kind, ObjKind::Mesh(_) | ObjKind::Curve(_)) {
                continue;
            }
            let safe_s = Vec3::new(
                if o.scale.x.abs() < 1e-6 { 1.0 } else { o.scale.x },
                if o.scale.y.abs() < 1e-6 { 1.0 } else { o.scale.y },
                if o.scale.z.abs() < 1e-6 { 1.0 } else { o.scale.z },
            );
            let xform = Mat4::from_scale(safe_s).inverse() * Mat4::from_quat(o.quat()) * Mat4::from_scale(safe_s);
            let kids: Vec<(ObjId, Mat4)> = self.scene.objects.iter().filter(|c| c.parent == Some(id)).map(|c| (c.id, self.scene.world_matrix(c.id))).collect();
            let o = self.scene.get_mut(id).unwrap();
            if let Some(m) = o.mesh_mut() {
                m.transform(xform);
            } else if let ObjKind::Curve(c) = &mut o.kind {
                for p in &mut c.points {
                    *p = xform.transform_point3(*p);
                }
            }
            o.rotation = Vec3::ZERO;
            for (k, w) in kids {
                self.scene.set_world_matrix(k, w);
            }
            self.eval.remove(&id);
        }
        self.label("Apply Rotation");
    }

    pub fn apply_scale(&mut self) {
        for id in self.selection.clone() {
            let Some(o) = self.scene.get(id) else { continue };
            if !matches!(o.kind, ObjKind::Mesh(_) | ObjKind::Curve(_)) {
                continue;
            }
            let xform = Mat4::from_scale(o.scale);
            let kids: Vec<(ObjId, Mat4)> = self.scene.objects.iter().filter(|c| c.parent == Some(id)).map(|c| (c.id, self.scene.world_matrix(c.id))).collect();
            let o = self.scene.get_mut(id).unwrap();
            if let Some(m) = o.mesh_mut() {
                m.transform(xform);
            } else if let ObjKind::Curve(c) = &mut o.kind {
                for p in &mut c.points {
                    *p = xform.transform_point3(*p);
                }
            }
            o.scale = Vec3::ONE;
            for (k, w) in kids {
                self.scene.set_world_matrix(k, w);
            }
            self.eval.remove(&id);
        }
        self.label("Apply Scale");
    }

    pub fn apply_all_transforms(&mut self) {
        for id in self.selection.clone() {
            let Some(o) = self.scene.get(id) else { continue };
            if !matches!(o.kind, ObjKind::Mesh(_) | ObjKind::Curve(_)) {
                continue;
            }
            let xform = o.local_matrix();
            let kids: Vec<(ObjId, Mat4)> = self.scene.objects.iter().filter(|c| c.parent == Some(id)).map(|c| (c.id, self.scene.world_matrix(c.id))).collect();
            let o = self.scene.get_mut(id).unwrap();
            if let Some(m) = o.mesh_mut() {
                m.transform(xform);
            } else if let ObjKind::Curve(c) = &mut o.kind {
                for p in &mut c.points {
                    *p = xform.transform_point3(*p);
                }
            }
            o.location = Vec3::ZERO;
            o.rotation = Vec3::ZERO;
            o.scale = Vec3::ONE;
            for (k, w) in kids {
                self.scene.set_world_matrix(k, w);
            }
            self.eval.remove(&id);
        }
        self.label("Apply All Transforms");
    }

    pub fn origin_to_geometry(&mut self) {
        self.for_selected_meshes(|o| {
            let bounds = match &o.kind {
                ObjKind::Mesh(m) => m.get().bounds(),
                ObjKind::Curve(c) => {
                    let mut it = c.points.iter();
                    it.next().map(|&first| it.fold((first, first), |(lo, hi), &v| (lo.min(v), hi.max(v))))
                }
                _ => None,
            };
            let Some((lo, hi)) = bounds else { return };
            let c = (lo + hi) * 0.5;
            let new_loc = o.local_matrix().transform_point3(c);
            match &mut o.kind {
                ObjKind::Mesh(m) => {
                    for v in &mut m.make_mut().verts {
                        *v -= c;
                    }
                }
                ObjKind::Curve(cd) => {
                    for p in &mut cd.points {
                        *p -= c;
                    }
                }
                _ => return,
            }
            o.location = new_loc;
        });
        self.label("Origin to Geometry");
    }

    /// Move origin of selected meshes/curves to bounding-box min Z / center XY (Z-up).
    pub fn origin_to_bottom(&mut self) {
        for id in self.selection.clone() {
            let Some(o) = self.scene.get(id) else { continue };
            let bounds = match &o.kind {
                ObjKind::Mesh(m) => m.get().bounds(),
                ObjKind::Curve(c) => {
                    let mut it = c.points.iter();
                    it.next().map(|&first| it.fold((first, first), |(lo, hi), &v| (lo.min(v), hi.max(v))))
                }
                _ => None,
            };
            let Some((lo, hi)) = bounds else { continue };
            let c = Vec3::new((lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5, lo.z);
            let kids: Vec<(ObjId, Mat4)> = self.scene.objects.iter().filter(|k| k.parent == Some(id)).map(|k| (k.id, self.scene.world_matrix(k.id))).collect();
            let new_loc = o.local_matrix().transform_point3(c);
            let o = self.scene.get_mut(id).unwrap();
            match &mut o.kind {
                ObjKind::Mesh(m) => {
                    for v in &mut m.make_mut().verts {
                        *v -= c;
                    }
                }
                ObjKind::Curve(cd) => {
                    for p in &mut cd.points {
                        *p -= c;
                    }
                }
                _ => continue,
            }
            o.location = new_loc;
            for (k, w) in kids {
                self.scene.set_world_matrix(k, w);
            }
            self.eval.remove(&id);
        }
        self.label("Origin to Bottom");
    }

    /// Move origin of selected meshes/curves to the 3D Cursor without moving world geometry.
    pub fn origin_to_cursor(&mut self) {
        let cursor = self.scene.cursor;
        for id in self.selection.clone() {
            let Some(o) = self.scene.get(id) else { continue };
            if !matches!(o.kind, ObjKind::Mesh(_) | ObjKind::Curve(_)) {
                continue;
            }
            let world = self.scene.world_matrix(id);
            let c = world.inverse().transform_point3(cursor);
            let kids: Vec<(ObjId, Mat4)> = self.scene.objects.iter().filter(|k| k.parent == Some(id)).map(|k| (k.id, self.scene.world_matrix(k.id))).collect();
            let new_loc = o.local_matrix().transform_point3(c);
            let o = self.scene.get_mut(id).unwrap();
            match &mut o.kind {
                ObjKind::Mesh(m) => {
                    for v in &mut m.make_mut().verts {
                        *v -= c;
                    }
                }
                ObjKind::Curve(cd) => {
                    for p in &mut cd.points {
                        *p -= c;
                    }
                }
                _ => continue,
            }
            o.location = new_loc;
            for (k, w) in kids {
                self.scene.set_world_matrix(k, w);
            }
            self.eval.remove(&id);
        }
        self.label("Origin to 3D Cursor");
    }

    /// Align the active camera (creating one if needed) to the current viewport eye & FOV.
    pub fn align_camera_to_view(&mut self) {
        let cam_id = match self.scene.active_camera.filter(|id| self.scene.get(*id).is_some()) {
            Some(id) => id,
            None => {
                let cam = Object::new(
                    0,
                    "Camera",
                    ObjKind::Camera(Camera {
                        fov_deg: self.view.fov,
                        near: 0.1,
                        far: 1000.0,
                        dof: Default::default(),
                        format: None,
                    }),
                );
                let id = self.scene.add(cam);
                self.scene.active_camera = Some(id);
                id
            }
        };
        let eye = self.view.eye_pos();
        let world = crate::camera::look_at(eye, self.view.target, self.view.up()).inverse();
        self.scene.set_world_matrix(cam_id, world);
        if let Some(ObjKind::Camera(c)) = self.scene.get_mut(cam_id).map(|o| &mut o.kind) {
            c.fov_deg = self.view.fov;
        }
        self.label("Align Camera to View");
        self.toast(tr("Camera aligned to view"));
    }

    /// Apply a 1-click studio lighting rig (Key, Fill, Rim + world sky tint).
    pub fn apply_studio_lighting(&mut self, preset: StudioLightPreset) {
        // Compute a clean focus point and scale around selection or scene.
        let ids: Vec<ObjId> = if self.selection.is_empty() {
            self.scene.objects.iter().filter(|o| o.visible && o.has_surface()).map(|o| o.id).collect()
        } else {
            self.selection.clone()
        };
        let (center, radius) = if let Some((lo, hi)) = self.bounds_of(&ids) {
            ((lo + hi) * 0.5, ((hi - lo).length() * 0.5).max(1.5))
        } else {
            (Vec3::ZERO, 2.5)
        };

        // Replace only previous studio rig lights; never touch user's own objects.
        let old_ids: Vec<ObjId> = self
            .scene
            .objects
            .iter()
            .filter(|o| {
                matches!(o.kind, ObjKind::Light(_))
                    && matches!(o.name.as_str(), "Studio Key" | "Studio Fill" | "Studio Rim")
            })
            .map(|o| o.id)
            .collect();
        if !old_ids.is_empty() {
            self.scene.remove(&old_ids);
            self.selection.retain(|s| !old_ids.contains(s));
        }

        let (key_col, key_pwr, fill_col, fill_pwr, rim_col, rim_pwr, horizon, zenith, sun_col, bg, env_str) =
            match preset {
                StudioLightPreset::StudioNeutral => (
                    [1.0, 0.98, 0.96], 520.0,
                    [0.78, 0.86, 1.0], 210.0,
                    [0.95, 0.97, 1.0], 340.0,
                    [0.26, 0.28, 0.32], [0.10, 0.12, 0.16], [1.0, 0.98, 0.95],
                    [0.14, 0.15, 0.18], 1.0,
                ),
                StudioLightPreset::SoftRim => (
                    [0.95, 0.96, 1.0], 320.0,
                    [0.52, 0.64, 0.85], 120.0,
                    [0.58, 0.86, 1.0], 780.0,
                    [0.14, 0.18, 0.26], [0.04, 0.06, 0.11], [0.70, 0.88, 1.0],
                    [0.06, 0.08, 0.12], 0.85,
                ),
                StudioLightPreset::WarmGolden => (
                    [1.0, 0.82, 0.58], 640.0,
                    [0.62, 0.74, 0.96], 180.0,
                    [1.0, 0.74, 0.44], 420.0,
                    [0.44, 0.28, 0.18], [0.12, 0.15, 0.26], [1.0, 0.82, 0.55],
                    [0.14, 0.11, 0.10], 1.15,
                ),
                StudioLightPreset::HighContrast => (
                    [1.0, 0.99, 0.97], 900.0,
                    [0.38, 0.44, 0.56], 55.0,
                    [0.92, 0.96, 1.0], 620.0,
                    [0.08, 0.09, 0.11], [0.02, 0.02, 0.03], [1.0, 1.0, 1.0],
                    [0.04, 0.04, 0.05], 0.55,
                ),
                StudioLightPreset::ClayCheck => (
                    [1.0, 1.0, 1.0], 440.0,
                    [0.92, 0.94, 0.96], 280.0,
                    [0.96, 0.96, 0.98], 260.0,
                    [0.52, 0.54, 0.56], [0.36, 0.38, 0.42], [1.0, 1.0, 1.0],
                    [0.32, 0.34, 0.37], 1.25,
                ),
            };

        let dist = (radius * 2.4).max(4.5);
        let scale_pwr = (dist / 5.0).powi(2).max(0.5);
        let add_studio_light = |scene: &mut Scene, name: &str, pos: Vec3, color: [f32; 3], power: f32| {
            let l = Light { kind: LightKind::Point, color, power: power * scale_pwr, spot_angle: 45.0 };
            let mut obj = Object::new(0, name, ObjKind::Light(l));
            obj.location = pos;
            scene.add(obj)
        };

        let key_id = add_studio_light(
            &mut self.scene,
            "Studio Key",
            center + Vec3::new(dist * 0.85, -dist * 0.9, dist * 1.05),
            key_col,
            key_pwr,
        );
        add_studio_light(
            &mut self.scene,
            "Studio Fill",
            center + Vec3::new(-dist * 1.1, -dist * 0.55, dist * 0.6),
            fill_col,
            fill_pwr,
        );
        add_studio_light(
            &mut self.scene,
            "Studio Rim",
            center + Vec3::new(-dist * 0.45, dist * 1.15, dist * 0.85),
            rim_col,
            rim_pwr,
        );

        self.scene.world.color = bg;
        self.scene.world.default_light = false;
        self.scene.look.enabled = true;
        self.scene.look.environment = true;
        self.scene.look.horizon = horizon;
        self.scene.look.zenith = zenith;
        self.scene.look.sun_color = sun_col;
        self.scene.look.environment_strength = env_str;
        self.scene.look.shadows = true;
        self.scene.look.shadow_light = Some(key_id);
        if self.shading != Shading::Material {
            self.shading = Shading::Material;
        }
        self.label("Studio Lighting");
        self.toast(format!("{}: {}", tr("Studio Lighting"), tr(preset.name())));
    }

    pub fn set_smooth(&mut self, smooth: bool) {
        self.for_selected_meshes(|o| {
            if o.mesh().is_some_and(|m| m.smooth != smooth) {
                o.mesh_mut().unwrap().smooth = smooth;
            }
        });
        self.label(if smooth { "Shade Smooth" } else { "Shade Flat" });
    }

    pub fn add_modifier(&mut self, index: usize) {
        let Some((_, make)) = atlas_core::modifiers::ModKind::TEMPLATES.get(index) else { return };
        self.for_selected_meshes(|o| { if o.mesh().is_some() { o.modifiers.push(atlas_core::modifiers::Modifier { kind: make(), enabled: true }); } });
        self.ui_state.props_tab = PropsTab::Modifiers;
        self.label("Add Modifier");
    }

    pub fn boolean_operation(&mut self, op: atlas_core::csg::BooleanOp) {
        let Some(id) = self.active() else { return };
        let Some(target) = self.selection.iter().copied().find(|&t| t != id && self.scene.get(t).is_some_and(|o| o.mesh().is_some())) else { return };
        let Some(a) = self.scene.evaluated_mesh(id, self.frame) else { return };
        let Some(b) = self.scene.modifier_target(id, target, self.frame) else { return };
        match atlas_core::csg::boolean(&a, &b, op) {
            Ok(mesh) => {
                let o = self.scene.get_mut(id).unwrap();
                o.kind = ObjKind::Mesh(MeshRef::new(mesh));
                o.modifiers.clear();
                o.reduction = 0.0;
                self.label("Boolean");
            }
            Err(_) => self.toast(tr("Boolean failed: reduce polygons first")),
        }
    }

    pub fn apply_modifiers(&mut self) {
        let baked: Vec<_> = self.selection.iter().filter_map(|&id| self.scene.evaluated_mesh(id, self.frame).map(|m| (id, m))).collect();
        for (id, mesh) in baked {
            let o = self.scene.get_mut(id).unwrap();
            o.kind = ObjKind::Mesh(MeshRef::new(mesh));
            o.modifiers.clear();
            o.reduction = 0.0;
        }
        self.label("Apply Modifiers");
    }

    pub fn parent_to_active(&mut self) {
        let Some(p) = self.active() else { return };
        let mut refused = false;
        for id in self.selection.clone() {
            if id != p && !self.scene.set_parent(id, Some(p)) {
                refused = true;
            }
        }
        if refused {
            self.toast(tr("Some objects could not be parented (loop)"));
        }
        self.label("Parent to Active");
    }

    pub fn clear_parent(&mut self) {
        for id in self.selection.clone() {
            self.scene.set_parent(id, None);
        }
        self.label("Clear Parent");
    }

    pub fn clear_constraints(&mut self) {
        self.for_selected_meshes(|o| {
            o.constraints.clear();
            o.constraint_state.applied = false;
        });
        self.label("Clear Constraints");
    }

    pub fn set_active_camera(&mut self) {
        self.scene.active_camera = self.active();
        self.label("Set Active Camera");
    }

    pub fn clear_transform(&mut self, what: u8) {
        if self.mode == Mode::Pose {
            self.clear_bone_transform(what);
            return;
        }
        self.for_selected_meshes(|o| match what {
            0 => o.location = Vec3::ZERO,
            1 => o.rotation = Vec3::ZERO,
            _ => o.scale = Vec3::ONE,
        });
        self.label(["Clear Location", "Clear Rotation", "Clear Scale"][what as usize]);
    }

    /// World-space positions of what is selected (object origins or vertices).
    pub fn selected_points(&self) -> Vec<Vec3> {
        if self.mode == Mode::Pose {
            return self.bone_pose_points();
        }
        if self.mode == Mode::Edit {
            let Some(id) = self.active() else { return vec![] };
            if self.scene.get(id).is_some_and(|o| o.armature().is_some()) {
                return self.bone_edit_points(id);
            }
            let w = self.scene.world_matrix(id);
            let Some(o) = self.scene.get(id) else { return vec![] };
            self.edit_sel.iter().filter_map(|&v| o.edit_point(v)).map(|p| w.transform_point3(p)).collect()
        } else {
            self.selection.iter().map(|&id| self.scene.world_matrix(id).w_axis.truncate()).collect()
        }
    }

    pub fn cursor_to_selected(&mut self) {
        let pts = self.selected_points();
        if !pts.is_empty() {
            self.scene.cursor = pts.iter().sum::<Vec3>() / pts.len() as f32;
        }
    }

    pub fn selection_to_cursor(&mut self) {
        let c = self.scene.cursor;
        if self.mode == Mode::Edit {
            let pts = self.selected_points();
            if pts.is_empty() {
                return;
            }
            let center = pts.iter().sum::<Vec3>() / pts.len() as f32;
            let Some(id) = self.active() else { return };
            let w = self.scene.world_matrix(id);
            let inv = w.inverse();
            let delta = c - center;
            if self.scene.get(id).is_some_and(|o| o.mesh().is_some()) {
                self.edit_op("Selection to 3D Cursor", |m, sel| {
                    for &v in sel.iter() {
                        let p = w.transform_point3(m.verts[v as usize]) + delta;
                        m.verts[v as usize] = inv.transform_point3(p);
                    }
                });
            } else if let Some(o) = self.scene.get_mut(id) {
                for &v in self.edit_sel.clone().iter() {
                    if let Some(p) = o.edit_point(v) {
                        o.set_edit_point(v, inv.transform_point3(w.transform_point3(p) + delta));
                    }
                }
                self.label("Selection to 3D Cursor");
            }
            return;
        }
        for id in self.selection.clone() {
            let mut w = self.scene.world_matrix(id);
            w.w_axis = c.extend(1.0);
            self.scene.set_world_matrix(id, w);
        }
        self.label("Selection to 3D Cursor");
    }

    // ------------------------------------------------------------ animation

    pub fn insert_key(&mut self) {
        if self.mode == Mode::Pose {
            self.insert_bone_key();
            return;
        }
        let f = self.frame.round();
        let interp = self.interp;
        let mut n = 0;
        for id in self.selection.clone() {
            if let Some(o) = self.scene.get_mut(id) {
                o.key_props(&KEY_LOC, f, interp);
                o.key_props(&KEY_ROT, f, interp);
                o.key_props(&KEY_SCALE, f, interp);
                n += 1;
            }
        }
        if n > 0 {
            self.label("Insert Keyframe");
            self.toast(format!("{} {}", tr("Keyframe inserted at frame"), f));
        }
    }

    pub fn key_property(&mut self, id: ObjId, props: &[&str]) {
        let (f, interp) = (self.frame.round(), self.interp);
        if let Some(o) = self.scene.get_mut(id) {
            o.key_props(props, f, interp);
        }
        self.label("Insert Keyframe");
    }

    pub fn delete_key(&mut self) {
        let f = self.frame.round();
        let mut any = false;
        for id in self.selection.clone() {
            if let Some(o) = self.scene.get_mut(id) {
                any |= o.action.remove_frame(f);
            }
        }
        if any {
            self.label("Delete Keyframe");
        } else {
            self.toast(tr("No keyframe on this frame"));
        }
    }

    pub fn clear_animation(&mut self) {
        self.for_selected_meshes(|o| o.action = Default::default());
        self.label("Clear Animation");
    }

    pub fn key_frames(&self) -> Vec<f32> {
        let ids: Vec<ObjId> = if self.selection.is_empty() { self.scene.objects.iter().map(|o| o.id).collect() } else { self.selection.clone() };
        let mut v: Vec<f32> = ids.iter().filter_map(|&id| self.scene.get(id)).flat_map(|o| o.action.key_frames()).collect();
        v.sort_by(f32::total_cmp);
        v.dedup();
        v
    }

    pub fn jump_key(&mut self, next: bool) {
        let keys = self.key_frames();
        let f = self.frame.round();
        let target = if next { keys.iter().copied().find(|&k| k > f + 0.1) } else { keys.iter().rev().copied().find(|&k| k < f - 0.1) };
        if let Some(t) = target {
            self.set_frame(t);
        }
    }

    // ------------------------------------------------------------ view

    pub fn set_view(&mut self, yaw: f32, pitch: f32) {
        self.camera_view = false;
        self.view.set_view(yaw, pitch);
    }

    pub(crate) fn bounds_of(&mut self, ids: &[ObjId]) -> Option<(Vec3, Vec3)> {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for &id in ids {
            let w = self.scene.world_matrix(id);
            if let Some((a, b)) = self.scene.get(id).and_then(|o| crate::pencil_tool::world_bounds(o, &w)) {
                lo = lo.min(a);
                hi = hi.max(b);
                continue;
            }
            match self.eval(id).and_then(|(m, _)| m.bounds()) {
                Some((a, b)) => {
                    for i in 0..8 {
                        let c = Vec3::new(
                            if i & 1 == 0 { a.x } else { b.x },
                            if i & 2 == 0 { a.y } else { b.y },
                            if i & 4 == 0 { a.z } else { b.z },
                        );
                        let p = w.transform_point3(c);
                        lo = lo.min(p);
                        hi = hi.max(p);
                    }
                }
                None => {
                    let p = w.w_axis.truncate();
                    lo = lo.min(p - Vec3::ONE);
                    hi = hi.max(p + Vec3::ONE);
                }
            }
        }
        (lo.x <= hi.x).then_some((lo, hi))
    }

    pub fn frame_selected(&mut self) {
        self.camera_view = false;
        if self.mode == Mode::Edit {
            let pts = self.selected_points();
            if let Some(first) = pts.first() {
                let (lo, hi) = pts.iter().fold((*first, *first), |(a, b), p| (a.min(*p), b.max(*p)));
                self.view.frame(lo, hi);
            }
            return;
        }
        let ids = self.selection.clone();
        if let Some((lo, hi)) = self.bounds_of(&ids) {
            self.view.frame(lo, hi);
        }
    }

    pub fn frame_all(&mut self) {
        self.camera_view = false;
        let ids: Vec<ObjId> = self.scene.objects.iter().filter(|o| self.scene.is_obj_visible(o)).map(|o| o.id).collect();
        if let Some((lo, hi)) = self.bounds_of(&ids) {
            self.view.frame(lo, hi);
        }
    }

    // ------------------------------------------------------------ render

    pub fn start_render(&mut self, anim: bool) {
        if self.render_job.is_some() {
            return;
        }
        crate::file_dialog::request_begin_render(self, anim);
    }

    /// 1-click Transparent PNG still render.
    pub fn start_render_transparent_png(&mut self) {
        if self.render_job.is_some() {
            return;
        }
        if !self.scene.render.transparent {
            self.scene.render.transparent = true;
            self.label("Render Settings");
        }
        self.start_render(false);
    }

    /// 1-click 360-degree turntable render (36 frames looping GIF in `renders/`).
    pub fn start_render_turntable(&mut self) {
        if self.render_job.is_some() {
            return;
        }
        let ids: Vec<ObjId> = if self.selection.is_empty() {
            self.scene.objects.iter().filter(|o| o.visible && o.has_surface()).map(|o| o.id).collect()
        } else {
            self.selection.clone()
        };
        let (target, extent) = if let Some((lo, hi)) = self.bounds_of(&ids) {
            ((lo + hi) * 0.5, ((hi - lo).length() * 0.5).max(0.5))
        } else {
            (Vec3::ZERO, 1.5)
        };
        let eye_now = self.view.eye_pos();
        let rel = eye_now - target;
        let horiz = Vec3::new(rel.x, rel.y, 0.0).length();
        let radius = if horiz > 0.25 { horiz } else { (extent * 2.8).max(3.5) };
        let height = if horiz > 0.25 { rel.z } else { extent * 1.1 };
        let base_yaw = rel.y.atan2(rel.x);
        let fov_deg = self.view.fov;

        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let out_path = crate::platform::renders_dir().join(format!("turntable_{ts}.gif"));
        let (w, h) = self.scene.render_size();
        let file = match std::fs::File::create(&out_path) {
            Ok(f) => f,
            Err(e) => {
                self.toast(format!("{}: {e}", tr("Could not save")));
                return;
            }
        };
        let gif = match atlas_core::io::gif::GifWriter::new(std::io::BufWriter::new(file), w, h, 18) {
            Ok(g) => g.with_alpha(self.scene.render.transparent),
            Err(e) => {
                self.toast(format!("{}: {e}", tr("Could not save")));
                return;
            }
        };
        self.commit();
        self.render_job = Some(RenderJob {
            anim: true,
            frame: 0,
            dir: None,
            waiting: false,
            restore_frame: self.frame,
            kind: RenderKind::Gif,
            out: Some(out_path),
            gif: Some(gif),
            encoding: None,
            turntable: Some(TurntableJob {
                step: 0,
                total: 36,
                target,
                radius,
                height,
                base_yaw,
                fov_deg,
            }),
        });
        self.toast(tr("Rendering 360 turntable..."));
    }

    /// Quick-save the latest still render as a timestamped PNG into `renders/`.
    pub fn quick_save_render(&mut self) {
        if self.render_image.is_none() {
            return;
        }
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let p = crate::platform::renders_dir().join(format!("render_{ts}.png"));
        self.save_render_to(p);
    }

    pub fn begin_render(&mut self, anim: bool, dir: Option<PathBuf>) {
        if self.scene.active_camera.is_none() {
            self.toast(tr("No camera in the scene: rendering from the current view"));
        }
        self.commit();
        let restore = self.frame;
        if anim {
            self.set_frame(self.scene.frame_start as f32);
        }
        self.render_job = Some(RenderJob { anim, frame: self.frame as i32, dir, waiting: false, restore_frame: restore, kind: RenderKind::PngSeq, out: None, gif: None, encoding: None, turntable: None });
    }

    /// Called every frame: hands render results to the user.
    pub fn poll_render(&mut self, ctx: &egui::Context) {
        // A finished MP4 mux arrives without a new frame.
        if let Some(job) = self.render_job.as_mut() {
            if let Some(rx) = &job.encoding {
                match rx.try_recv() {
                    Ok(Ok(path)) => {
                        let restore = job.restore_frame;
                        self.render_job = None;
                        self.set_frame(restore);
                        self.toast(format!("{} {}", tr("Video saved to"), path.display()));
                    }
                    Ok(Err(e)) => {
                        let restore = job.restore_frame;
                        self.render_job = None;
                        self.set_frame(restore);
                        self.toast(format!("{}: {e}", tr("Could not make the video")));
                    }
                    Err(_) => {}
                }
                return;
            }
        }
        let Some(result) = self.render_slot.lock().unwrap().take() else { return };
        if self.render_job.is_none() {
            return;
        }
        let result = match result {
            Ok((w, h, px)) => match self.accumulate_pass(ctx, w, h, px) {
                Some(px) => Ok((w, h, px)),
                None => return,
            },
            Err(e) => Err(e),
        };
        let Some(job) = self.render_job.as_mut() else { return };
        job.waiting = false;
        match result {
            Err(e) => {
                self.rq.error = Some(e.clone());
                self.render_job = None;
                self.toast(format!("{}: {e}", tr("Render failed")));
            }
            Ok((w, h, px)) if job.anim => {
                let dir = job.dir.clone();
                let f = job.frame;
                let index = (f - self.scene.frame_start).max(0) as usize;
                match job.kind {
                    RenderKind::PngSeq => {
                        let Some(dir) = dir else {
                            self.render_job = None;
                            return;
                        };
                        let path = dir.join(format!("frame_{f:04}.png"));
                        if let Err(e) = image::save_buffer(&path, &px, w, h, image::ExtendedColorType::Rgba8) {
                            self.toast(format!("{}: {e}", tr("Could not save")));
                            self.render_job = None;
                            return;
                        }
                    }
                    RenderKind::Gif => {
                        if let Some(g) = job.gif.as_mut() {
                            if let Err(e) = g.add_frame(&px) {
                                let out = job.out.clone();
                                self.toast(format!("{}: {e}", tr("Could not save")));
                                self.render_job = None;
                                if let Some(p) = out {
                                    let _ = std::fs::remove_file(p);
                                }
                                return;
                            }
                        }
                    }
                    RenderKind::Mp4 => {
                        let Some(dir) = dir else {
                            self.render_job = None;
                            return;
                        };
                        let path = dir.join(format!("f_{index:05}.png"));
                        if let Err(e) = image::save_buffer(&path, &px, w, h, image::ExtendedColorType::Rgba8) {
                            self.toast(format!("{}: {e}", tr("Could not save")));
                            self.render_job = None;
                            return;
                        }
                    }
                }
                if let Some(tt) = job.turntable.as_mut() {
                    tt.step += 1;
                    if tt.step >= tt.total {
                        self.finish_anim_render();
                    }
                } else if f >= self.scene.frame_end {
                    self.finish_anim_render();
                } else {
                    job.frame += 1;
                    let nf = job.frame as f32;
                    self.set_frame(nf);
                }
                self.render_image = Some((w, h, px));
                self.render_tex = None;
            }
            Ok((w, h, px)) => {
                self.render_job = None;
                let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px);
                self.render_tex = Some(ctx.load_texture("render", img, egui::TextureOptions::LINEAR));
                self.render_image = Some((w, h, px));
                self.ui_state.render_view = true;
            }
        }
    }

    pub fn save_render(&mut self) {
        if self.render_image.is_none() {
            return;
        }
        crate::file_dialog::request_save_render(self);
    }

    pub fn save_render_to(&mut self, mut p: PathBuf) {
        let Some((w, h, px)) = &self.render_image else { return };
        if p.extension().is_none() {
            p.set_extension("png");
        }
        match image::save_buffer(&p, px, *w, *h, image::ExtendedColorType::Rgba8) {
            Ok(()) => self.toast(format!("{} {}", tr("Saved"), p.display())),
            Err(e) => self.toast(format!("{}: {e}", tr("Could not save"))),
        }
    }
}

fn write_atomic(p: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = p.with_extension("atlas.tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, p)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let _ = crate::CTX.set(ctx.clone());
        self.time = ctx.input(|i| i.time);
        self.toasts.retain(|(_, t)| *t > self.time);
        self.frames += 1;
        crate::theme::sync_fonts(&ctx, self.prefs.lang);
        crate::stability::frame_begin(self, &ctx);
        crate::selftest::step(self, &ctx, self.frames);

        // Window close with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) && self.is_dirty() && !self.ui_state.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ui_state.confirm = Some(Confirm::Quit);
        }

        // Files dropped on the window are imported/opened.
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        for p in dropped {
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("atlas")) && self.scene.objects.len() <= 3 && !self.is_dirty() {
                self.load_path(p);
            } else {
                self.import_path(&p);
            }
        }

        // Playback.
        if self.playing {
            let now = self.time;
            let last = self.play_clock.unwrap_or(now);
            let (range_start, range_end) = self.scene.playback_range();
            let fps = self.scene.fps.max(1) as f64 * self.scene.play_speed.clamp(0.05, 8.0) as f64;
            let steps = ((now - last) * fps).floor();
            if steps >= 1.0 {
                let mut f = self.frame + steps as f32;
                // While recording the voice the take keeps going past the end
                // (the sound lengthens the animation when it is saved).
                if (f > range_end as f32 && !self.recorder.is_recording()) || f < range_start as f32 {
                    f = range_start as f32;
                }
                self.set_frame(f);
                self.play_clock = Some(last + steps / fps);
            } else if self.play_clock.is_none() {
                self.play_clock = Some(now);
            }
            // Saving battery: wake up for the next animation frame only,
            // not for every display refresh.
            match atlas_core::perf::next_frame_wait(now, self.play_clock.unwrap_or(now), fps.round().max(1.0) as u32).filter(|_| self.prefs.save_battery) {
                Some(wait) => ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait)),
                None => ctx.request_repaint(),
            }
        } else {
            self.play_clock = None;
        }

        self.poll_render(&ctx);
        self.poll_queue();
        crate::ui_bake::poll(self, &ctx);
        if self.render_job.is_some() {
            ctx.request_repaint();
        }
        self.poll_voice_recording(&ctx);
        // Timeline sounds follow playback and scrubbing; silent while rendering.
        self.audio.sync(&self.scene.sounds, self.file.as_deref(), self.playing, self.render_job.is_some(), self.frame, self.scene.fps);
        for f in std::mem::take(&mut self.audio.errors) {
            self.toast(format!("{}: {}", tr("Could not read the audio"), f));
        }

        crate::actions::handle_shortcuts(self, &ctx);
        if crate::actions::Act::Delete.enabled(self)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
            && !ctx.egui_wants_keyboard_input()
            && self.xform.is_none()
            && self.ui_state.ux.capture.is_none()
        {
            self.delete();
        }
        if self.ui_state.ux.capture.is_none() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)) && !ctx.egui_wants_keyboard_input() {
            self.redo();
        }

        self.poll_projects(&ctx);
        crate::panels::show(self, ui);
        crate::ui_projects::show(self, &ctx);
        crate::ui_store::show(self, &ctx);
        crate::intro::show(self, &ctx);

        // Android: in-app file browser on top of everything else.
        #[cfg(target_os = "android")]
        crate::file_dialog::poll_browser(self, &ctx);

        // Undo: one step per finished interaction.
        let busy = self.xform.is_some() || ctx.input(|i| i.pointer.any_down()) || ctx.egui_wants_keyboard_input() && ctx.input(|i| !i.keys_down.is_empty());
        if !busy {
            self.commit();
        }

        // Dripfeed A/B recovery: 4-second debounce after commit(), plus immediate flush on focus loss.
        if self.edit_generation > 0 && self.edit_generation != self.last_recovery_gen {
            let focused = ctx.input(|i| i.focused);
            let lost_focus = self.last_focused && !focused;
            let debounced = (self.time - self.last_commit_at) >= 4.0;
            if lost_focus || debounced {
                self.submit_recovery_snapshot();
            }
            self.last_focused = focused;
        } else {
            self.last_focused = ctx.input(|i| i.focused);
        }

        // Poll background SaveWorker notifications.
        let sw = self.save_worker.poll_status();
        if let Some(err) = sw.last_error {
            self.toast(format!("{}: {err}", tr("Could not save")));
        }

        // Safe-mode boot guard: clear strikes after 10 stable seconds.
        if !self.boot_strikes_cleared && self.time >= 10.0 {
            if let Some(dir) = crate::platform::storage_dir() {
                atlas_core::stability::clear_boot_strikes(&dir);
            }
            self.boot_strikes_cleared = true;
        }

        if self.prefs.version_every_min > 0 && self.time - self.last_version_at >= f64::from(self.prefs.version_every_min) * 60.0 {
            self.last_version_at = self.time;
            if self.project_dir().is_some() && self.is_dirty() { self.keep_version_now(); }
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(2));
        if self.prefs.autosave_min > 0 && self.time - self.last_autosave > self.prefs.autosave_min as f64 * 60.0 {
            self.last_autosave = self.time;
            if self.is_dirty() {
                self.autosave();
            }
        }
        if !self.toasts.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        crate::stability::frame_end(self, &ctx);
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        crate::selftest::inject(self, raw_input);
        if let Some(size) = crate::selftest::forced_screen() {
            raw_input.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size));
        }
    }

    fn auto_save_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(if self.prefs_dirty { 1 } else { 30 })
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if std::env::var_os("ATLAS_SHOT").is_some() {
            return; // self-check runs must not change the user's settings
        }
        eframe::set_value(storage, "prefs", &self.prefs);
        eframe::set_value(storage, "view", &self.view);
        self.prefs_dirty = false;
        // Android / pause safety: submit unrecorded edits and ALWAYS flush if any
        // recovery or project save job is queued or in-flight before suspension.
        if self.edit_generation > 0 && self.edit_generation != self.last_recovery_gen {
            self.submit_recovery_snapshot();
        }
        if self.save_worker.has_pending_work() {
            let _ = self
                .save_worker
                .flush_blocking(std::time::Duration::from_secs(2));
        }
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        crate::stability::on_exit();
        if let Some(dir) = crate::platform::storage_dir() {
            atlas_core::stability::clear_boot_strikes(&dir);
        }
        if self.edit_generation > 0 || self.save_worker.has_pending_work() {
            if self.is_dirty() {
                self.autosave();
            }
            let flushed = self
                .save_worker
                .flush_blocking(std::time::Duration::from_secs(3));
            let st = self.save_worker.poll_status();
            let clean_and_saved =
                flushed && st.last_error.is_none() && st.last_project_error.is_none()
                    && (!self.is_dirty() || self.project_dir().is_some());
            if clean_and_saved {
                if let Some(rec_dir) = Self::recovery_root() {
                    atlas_core::projects::mark_recovery_clean_exit(&rec_dir);
                }
            }
        }
        if let (Some(gl), Some(mut r)) = (gl, self.renderer.lock().unwrap().take()) {
            r.destroy(gl);
        }
    }
}

/// Evaluate a `RhaiGenerator` in a sandboxed scratch scene and merge all
/// spawned mesh geometry into one local-space `Mesh`.
fn eval_generator_mesh(
    fx: &atlas_core::fx_macro::FxInstance,
    frame: f32,
) -> Result<Option<atlas_core::mesh::Mesh>, String> {
    let Some(src) = fx.rhai_source() else { return Ok(None) };
    let vars = fx.rhai_vars();
    let opts = atlas_core::script::Options {
        project_dir: None,
        files_anywhere: false,
    };
    let scratch = Scene::default();
    let out = atlas_core::script::run_with_vars(src, &vars, &scratch, &[], frame, &opts);
    if let Some(err) = out.error {
        return Err(err);
    }
    let mut merged = atlas_core::mesh::Mesh::default();
    for o in &out.scene.objects {
        if let Some(m) = o.evaluated_mesh(frame) {
            let mut part = m;
            let xf = out.scene.world_matrix(o.id);
            part.transform(xf);
            merged.append(&part);
        }
    }
    Ok((!merged.verts.is_empty()).then_some(merged))
}

/// Ensure a host mesh object exists for a Generator FX (creating one when
/// nothing or a non-mesh is selected), attach `fx`, and generate its mesh in-place.
fn attach_and_run_generator_in_place(
    scene: &mut Scene,
    selection: &mut Vec<ObjId>,
    frame: f32,
    pkg: atlas_core::fx_macro::FxPackage,
) -> Result<ObjId, String> {
    let name = pkg.name.clone();
    let inst = atlas_core::fx_macro::FxInstance::from_package(pkg);
    let id = match selection.last().copied().filter(|&aid| {
        scene
            .get(aid)
            .is_some_and(|o| matches!(o.kind, ObjKind::Mesh(_)))
    }) {
        Some(aid) => aid,
        None => {
            let obj = atlas_core::scene::Object::new(
                0,
                name,
                ObjKind::Mesh(atlas_core::mesh::MeshRef::new(atlas_core::mesh::Mesh::default())),
            );
            let new_id = scene.add(obj);
            *selection = vec![new_id];
            new_id
        }
    };
    if let Some(o) = scene.get_mut(id) {
        o.fx_rack.push(inst.clone());
    }
    if let Some(mesh) = eval_generator_mesh(&inst, frame)? {
        if let Some(host) = scene.get_mut(id) {
            host.kind = ObjKind::Mesh(atlas_core::mesh::MeshRef::new(mesh));
        }
    }
    Ok(id)
}

#[cfg(test)]
pub(crate) fn test_app_empty() -> App {
    let mut app = fx_generator_tests::test_app();
    app.scene = Scene::default();
    app.selection.clear();
    app
}

#[cfg(test)]
mod fx_generator_tests {
    use super::*;

    #[test]
    fn generator_auto_runs_without_selection_and_replaces_mesh_in_place() {
        let mut scene = Scene::default();
        let mut selection: Vec<ObjId> = Vec::new();
        assert_eq!(scene.objects.len(), 0);

        // Add Modular Building with NO object selected.
        let pkg = atlas_core::fx_macro::builtin_by_id("atlas.gen.modular_building").unwrap();
        let host_id = attach_and_run_generator_in_place(&mut scene, &mut selection, 1.0, pkg)
            .expect("generator should run cleanly");
        assert_eq!(scene.objects.len(), 1, "must create exactly one host object");
        assert_eq!(selection, vec![host_id]);
        let initial_faces = scene.get(host_id).unwrap().mesh().unwrap().faces.len();
        assert!(initial_faces >= 5 * 6, "5 floors should produce >= 30 faces, got {initial_faces}");

        // Change Floors knob from 5 -> 9 and re-run in-place: mesh updates without duplicating objects!
        let mut fx = scene.get(host_id).unwrap().fx_rack[0].clone();
        fx.set_scalar("floors", 9.0);
        let updated_mesh = eval_generator_mesh(&fx, 1.0).unwrap().expect("updated mesh");
        scene.get_mut(host_id).unwrap().kind =
            ObjKind::Mesh(atlas_core::mesh::MeshRef::new(updated_mesh));
        assert_eq!(scene.objects.len(), 1, "re-running generator must never duplicate objects");
        let updated_faces = scene.get(host_id).unwrap().mesh().unwrap().faces.len();
        assert!(
            updated_faces > initial_faces,
            "9 floors ({updated_faces} faces) must replace 5 floors ({initial_faces} faces)"
        );
    }

    pub(crate) fn test_app() -> App {
        let prefs = Prefs::default();
        let scene = Scene::startup();
        let mut app = App {
            intro: crate::intro::Runner::new(&prefs),
            last_snapshot: scene.clone(),
            saved_scene: scene.clone(),
            scene,
            history: History::with_limit(prefs.undo_steps),
            script: Default::default(),
            pending_label: None,
            mode: Mode::Object,
            tool: Tool::Move,
            selection: Vec::new(),
            edit_sel: HashSet::new(),
            pose_sel: HashSet::new(),
            active_bone: None,
            rig_ui: Default::default(),
            sel_mode: EditSelMode::Vertex,
            edit_edges: HashSet::new(),
            vert_order: Vec::new(),
            snap: false,
            multi_select: false,
            place_on_tap: false,
            knife_active: false,
            prefs_dirty: false,
            extrude_axis: None,
            knife_start: None,
            delete_menu: false,
            view: ViewCam::default(),
            camera_view: false,
            shading: Shading::Solid,
            xray: false,
            show_grid: true,
            clean_view: false,
            frame: 1.0,
            playing: false,
            auto_key: false,
            interp: Interp::Bezier,
            xform: None,
            file: None,
            ui_state: UiState {
                col_pick: None,
                rename_col: None,
                sel: Default::default(),
                active_col: String::new(),
                col_collapsed: HashSet::new(),
                outliner_filter: String::new(),
                palette: None,
                palette_sel: 0,
                palette_focus_pending: false,
                prefs_open: false,
                export_for: None,
                export: Default::default(),
                help_open: false,
                about_open: false,
                welcome: false,
                home_open: false,
                home_filter: String::new(),
                home_order: 0,
                new_project_dialog: None,
                rename_project_dialog: None,
                delete_project_dialog: None,
                rename_scene_dialog: None,
                versions_open: false,
                restore_version_confirm: None,
                library_open: false,
                library_filter: String::new(),
                save_to_library_dialog: None,
                delete_library_dialog: None,
                downloads_open: false,
                download_url_input: String::new(),
                download_status: None,
                downloading: false,
                add_menu_at: None,
                ctx_menu_at: None,
                props_tab: PropsTab::Object,
                lat_pt: 0,
                rename: None,
                confirm: None,
                render_view: false,
                render_subtab: 0,
                help_filter: String::new(),
                help_tab: 0,
                help_topic: String::new(),
                allow_close: false,
                sounds_open: false,
                glb_dialog: None,
                glb_opts: None,
                geo_open: false,
                nla_open: false,
                active_mat_slot: 0,
                remesh_voxel: 0.08,
                remesh_preserve_sharp: true,
                uv_last_efficiency: None,
                ux: Default::default(),
            },
            prefs,
            toasts: Vec::new(),
            audio: crate::media::AudioEngine::new(),
            recorder: crate::record::VoiceRecorder::default(),
            video_cache: crate::media::VideoCache::new(),
            eval: HashMap::new(),
            fx_cache: HashMap::new(),
            surface_fx_cache: HashMap::new(),
            tex_cache: crate::textures::TextureCache::new(),
            renderer: Arc::new(Mutex::new(None)),
            render_job: None,
            rq: Default::default(),
            render_slot: Arc::new(Mutex::new(None)),
            render_image: None,
            render_tex: None,
            last_eye: None,
            last_autosave: 0.0,
            save_worker: crate::save_worker::SaveWorker::spawn(),
            edit_generation: 0,
            last_commit_at: 0.0,
            last_recovery_gen: 0,
            pending_recovery: None,
            last_focused: true,
            boot_strikes_cleared: false,
            safe_mode_active: false,
            project_bundle: None,
            thumbnail_request: None,
            project_thumbnails: HashMap::new(),
            projects_cache: Default::default(),
            last_version_at: 0.0,
            last_incoming_check: 0.0,
            download_watcher: Default::default(),
            batch_backup: Default::default(),
            download_thread: None,
            store: Default::default(),
            play_clock: None,
            time: 0.0,
            gizmo_hover: None,
            box_sel: None,
            edit_cache: None,
            base_mesh_cache: Default::default(),
            drag_key: None,
            graph: Default::default(),
            dope: Default::default(),
            uv_open: false,
            uv_stretch: false,
            uv_margin: 0.02,
            material_editor: crate::ui_material::MaterialEditor::default(),
            node_editor: Default::default(),
            fx_ui: Default::default(),
            bake: Default::default(),
            uv_sel: HashSet::new(),
            uv_drag: None,
            uv_adjust: (1.0, 0.0),
            uv_tex: None,
            tex_handles: HashMap::new(),
            mt: Default::default(),
            sculpt: crate::sculpt_tool::SculptState::default(),
            sculpt_stroke: None,
            sculpt_ring: None,
            paint: crate::paint_tool::PaintState::default(),
            pencil: Default::default(),
            sculpt_tint: None,
            frames: 0,
            health: crate::stability::Health::default(),
            #[cfg(target_os = "android")]
            file_browser: None,
        };
        if let Some(first) = app.scene.objects.first() {
            app.selection = vec![first.id];
        }
        app
    }

    #[test]
    fn align_camera_to_view_matches_z_up_eye_and_auto_creates_camera() {
        let mut app = test_app();
        app.view.target = Vec3::new(1.0, 2.0, 0.5);
        app.view.dist = 8.0;
        app.view.yaw = -60.0;
        app.view.pitch = 20.0;
        app.view.fov = 55.0;

        // Test auto-creating a camera when scene has none active.
        app.scene.active_camera = None;
        app.align_camera_to_view();
        let cam_id = app.scene.active_camera.expect("align creates active camera");
        let cam_world = app.scene.world_matrix(cam_id);
        let cam_pos = cam_world.w_axis.truncate();
        let expected_eye = app.view.eye_pos();
        assert!(
            (cam_pos - expected_eye).length() < 1e-3,
            "camera pos {cam_pos} != view eye {expected_eye}"
        );
        let cam_fwd = -cam_world.z_axis.truncate().normalize();
        let expected_fwd = (app.view.target - expected_eye).normalize();
        assert!(
            cam_fwd.dot(expected_fwd) > 0.999,
            "camera forward {cam_fwd} must point toward target {expected_fwd}"
        );
        let cam_up = cam_world.y_axis.truncate().normalize();
        let expected_up = app.view.up().normalize();
        assert!(
            cam_up.dot(expected_up) > 0.999,
            "camera Z-up vector {cam_up} must match view up {expected_up}"
        );
        match &app.scene.get(cam_id).unwrap().kind {
            ObjKind::Camera(c) => assert!((c.fov_deg - 55.0).abs() < 1e-4),
            other => panic!("expected camera, got {other:?}"),
        }
    }

    #[test]
    fn origin_to_bottom_and_origin_to_cursor_preserve_world_verts_z_up() {
        let mut app = test_app();
        let cube_id = app
            .scene
            .objects
            .iter()
            .find(|o| o.mesh().is_some())
            .unwrap()
            .id;
        {
            let obj = app.scene.get_mut(cube_id).unwrap();
            obj.location = Vec3::new(1.0, 2.0, 3.0);
            obj.rotation = Vec3::new(0.0, 0.0, 0.0);
            obj.scale = Vec3::ONE;
        }
        app.selection = vec![cube_id];

        let world_verts = |app: &App, id: ObjId| -> Vec<Vec3> {
            let wm = app.scene.world_matrix(id);
            app.scene
                .get(id)
                .unwrap()
                .mesh()
                .unwrap()
                .verts
                .iter()
                .map(|&v| wm.transform_point3(v))
                .collect()
        };

        let before = world_verts(&app, cube_id);
        let (lo_before, hi_before) = app.scene.get(cube_id).unwrap().mesh().unwrap().bounds().unwrap();
        let expected_bottom = Vec3::new(
            1.0 + (lo_before.x + hi_before.x) * 0.5,
            2.0 + (lo_before.y + hi_before.y) * 0.5,
            3.0 + lo_before.z,
        );

        app.origin_to_bottom();
        let loc_after_bottom = app.scene.get(cube_id).unwrap().location;
        assert!(
            (loc_after_bottom - expected_bottom).length() < 1e-4,
            "origin_to_bottom loc {loc_after_bottom} != expected {expected_bottom}"
        );
        let (lo_local, _) = app.scene.get(cube_id).unwrap().mesh().unwrap().bounds().unwrap();
        assert!(lo_local.z.abs() < 1e-4, "local min Z must be 0.0 after OriginToBottom, got {}", lo_local.z);
        for (a, b) in before.iter().zip(world_verts(&app, cube_id).iter()) {
            assert!((*a - *b).length() < 1e-4, "world vert moved: {a} -> {b}");
        }

        // Now rotate & scale object and test OriginToCursor.
        {
            let obj = app.scene.get_mut(cube_id).unwrap();
            obj.rotation = Vec3::new(15.0, -25.0, 40.0);
            obj.scale = Vec3::new(1.5, 0.8, 2.0);
        }
        let before_cursor = world_verts(&app, cube_id);
        app.scene.cursor = Vec3::new(4.0, -1.5, 5.25);
        app.origin_to_cursor();
        let loc_after_cursor = app.scene.world_matrix(cube_id).w_axis.truncate();
        assert!(
            (loc_after_cursor - app.scene.cursor).length() < 1e-3,
            "origin_to_cursor world origin {loc_after_cursor} != cursor {}",
            app.scene.cursor
        );
        for (a, b) in before_cursor.iter().zip(world_verts(&app, cube_id).iter()) {
            assert!((*a - *b).length() < 1e-3, "world vert moved on OriginToCursor: {a} -> {b}");
        }
    }

    #[test]
    fn apply_transforms_and_studio_lighting_and_shortcuts_work() {
        let mut app = test_app();
        let cube_id = app.scene.objects.iter().find(|o| o.mesh().is_some()).unwrap().id;
        app.selection = vec![cube_id];
        {
            let obj = app.scene.get_mut(cube_id).unwrap();
            obj.location = Vec3::new(2.0, -1.0, 3.0);
            obj.rotation = Vec3::new(10.0, 20.0, 30.0);
            obj.scale = Vec3::new(2.0, 1.5, 0.5);
        }
        let world_verts = |app: &App, id: ObjId| -> Vec<Vec3> {
            let wm = app.scene.world_matrix(id);
            app.scene.get(id).unwrap().mesh().unwrap().verts.iter().map(|&v| wm.transform_point3(v)).collect()
        };
        let orig = world_verts(&app, cube_id);
        app.apply_location();
        assert_eq!(app.scene.get(cube_id).unwrap().location, Vec3::ZERO);
        for (a, b) in orig.iter().zip(world_verts(&app, cube_id).iter()) {
            assert!((*a - *b).length() < 1e-3);
        }
        app.apply_scale();
        assert_eq!(app.scene.get(cube_id).unwrap().scale, Vec3::ONE);
        for (a, b) in orig.iter().zip(world_verts(&app, cube_id).iter()) {
            assert!((*a - *b).length() < 1e-3);
        }
        app.apply_rotation();
        assert_eq!(app.scene.get(cube_id).unwrap().rotation, Vec3::ZERO);
        for (a, b) in orig.iter().zip(world_verts(&app, cube_id).iter()) {
            assert!((*a - *b).length() < 1e-3);
        }

        // Studio lighting presets replace rig lights cleanly without duplicating.
        let count_before = app.scene.objects.len();
        app.apply_studio_lighting(StudioLightPreset::StudioNeutral);
        let count_after_1 = app.scene.objects.len();
        assert_eq!(count_after_1, count_before + 3);
        app.apply_studio_lighting(StudioLightPreset::WarmGolden);
        assert_eq!(app.scene.objects.len(), count_after_1, "switching presets must replace studio lights cleanly");

        // Verify Wave B shortcuts.
        assert_eq!(crate::actions::Act::IsolateToggle.shortcut_text(), "/");
        assert_eq!(crate::actions::Act::AlignCameraToView.shortcut_text(), "Ctrl+Alt+0");
    }
}

#[cfg(test)]
mod select_model_tests {
    use super::*;
    use atlas_core::mesh::{Mesh, MeshRef};

    #[test]
    fn tap_selects_the_whole_character_with_its_skeleton() {
        let mut app = test_app_empty();
        let root = app.scene.add(Object::new(0, "Root", ObjKind::Empty));
        let mut body = Object::new(0, "Body", ObjKind::Mesh(MeshRef::new(Mesh::default())));
        body.parent = Some(root);
        let arm = app.scene.add(Object::new(0, "Rig", ObjKind::Armature(Default::default())));
        body.skin = Some(atlas_core::rig::Skin { armature: arm, weights: Default::default(), inverse_bind: Vec::new() });
        let body = app.scene.add(body);
        let mut head = Object::new(0, "Head", ObjKind::Mesh(MeshRef::new(Mesh::default())));
        head.parent = Some(root);
        let head = app.scene.add(head);
        let lone = app.scene.add(Object::new(0, "Cube", ObjKind::Mesh(MeshRef::new(Mesh::default()))));

        app.select_model(head);
        let mut got = app.selection.clone();
        assert_eq!(app.active(), Some(arm), "the skeleton is active, ready to pose");
        got.sort_unstable();
        let mut want = vec![root, body, head, arm];
        want.sort_unstable();
        assert_eq!(got, want);

        // A loose object is selected alone, as before.
        app.select_model(lone);
        assert_eq!(app.selection, vec![lone]);
    }
}

#[cfg(test)]
mod pose_rotate_tests {
    use super::*;
    use atlas_core::glam::{Mat4, Quat, Vec3};
    use atlas_core::rig::{Armature, Bone};

    /// Upper arm + forearm both selected and turned 30°: the forearm must
    /// follow its parent, not turn another 30° on top (the arm «broke»).
    #[test]
    fn rotating_a_chain_does_not_bend_it_twice() {
        let mut app = test_app_empty();
        let mut a = Armature::new();
        a.bones.clear();
        a.bones.push(Bone::new("upper", Vec3::ZERO, Vec3::X));
        let mut fore = Bone::new("fore", Vec3::X, Vec3::X * 2.0);
        fore.parent = Some(0);
        a.bones.push(fore);
        let arm = app.scene.add(Object::new(0, "Rig", ObjKind::Armature(a)));
        let start = vec![(Vec3::ZERO, Quat::IDENTITY, Vec3::ONE); 2];
        let d = Mat4::from_quat(Quat::from_rotation_z(30f32.to_radians()));
        // Several drag frames with the same total rotation: no build-up either.
        for _ in 0..3 {
            app.pose_bones(crate::viewport::XKind::Rotate, arm, &[0, 1], &start, d);
        }
        let a = app.scene.get(arm).unwrap().armature().unwrap();
        assert!(a.bones[1].quat().angle_between(Quat::IDENTITY) < 1e-4, "forearm keeps its own pose");
        assert!((a.bones[0].quat().angle_between(Quat::IDENTITY) - 30f32.to_radians()).abs() < 1e-3);
    }
}

#[cfg(test)]
mod shown_pose_tests {
    use super::*;

    /// On an animated skeleton the bones are drawn in the pose being edited
    /// (the one the skinned mesh follows), not the keyed one.
    #[test]
    fn bones_show_the_pose_being_edited_on_an_animated_rig() {
        let mut app = test_app_empty();
        app.add_human_rig();
        let id = app.active().unwrap();
        app.toggle_pose();
        let hand = app.scene.get(id).unwrap().armature().unwrap().bones.iter().position(|b| b.name == "Hand.L").unwrap();
        app.active_bone = Some(hand);
        app.pose_sel = [hand].into_iter().collect();
        app.insert_bone_key();
        app.set_frame(10.0);
        app.insert_bone_key();
        let before = app.bone_world_endpoints(id, false).unwrap()[hand];
        app.scene.get_mut(id).unwrap().armature_mut().unwrap().bones[hand].rot = glam::Vec3::new(0.0, 0.0, 70.0);
        let after = app.bone_world_endpoints(id, false).unwrap()[hand];
        assert!(before.1.distance(after.1) > 0.02, "the drawn hand did not follow the edit");
        let a = app.scene.get(id).unwrap().armature().unwrap().clone();
        let w = app.scene.world_matrix(id);
        let mesh_side = w.transform_point3(a.solved_endpoints()[hand].1);
        assert!(mesh_side.distance(after.1) < 1e-5, "bones and skinned mesh use the same pose");
    }
}

#[cfg(test)]
mod animal_rig_tests {
    use super::*;

    fn body(size: glam::Vec3) -> App {
        let mut app = test_app_empty();
        let mut m = atlas_core::primitives::cube(1.0);
        for p in &mut m.verts {
            *p = *p * size + glam::Vec3::new(0.0, 0.0, size.z * 0.5 + 0.3);
        }
        let id = app.scene.add(Object::new(0, "Body", ObjKind::Mesh(atlas_core::mesh::MeshRef::new(m))));
        app.select_only(id);
        app
    }

    fn rig(app: &App) -> &Object {
        let id = app.active().unwrap();
        let o = app.scene.get(id).unwrap();
        assert!(o.armature().is_some(), "the new active object is the skeleton");
        o
    }

    #[test]
    fn the_animal_skeleton_fits_a_model_facing_y() {
        let mut app = body(glam::Vec3::new(0.4, 2.0, 1.0));
        app.add_animal_rig();
        let o = rig(&app);
        assert_eq!(o.rotation, glam::Vec3::ZERO);
        assert!((o.location.z - 0.3).abs() < 1e-4, "feet on the model's lowest point");
        let n = o.armature().unwrap().bones.len();
        assert!(n > 20, "full animal skeleton, got {n} bones");
    }

    #[test]
    fn the_animal_skeleton_turns_along_a_model_lying_on_x() {
        let mut app = body(glam::Vec3::new(2.0, 0.4, 1.0));
        app.add_animal_rig();
        let o = rig(&app);
        assert!((o.rotation.z - 90.0).abs() < 1e-4);
        // The skeleton covers the body's length along X.
        let w = app.scene.world_matrix(o.id);
        let xs: Vec<f32> = o.armature().unwrap().bones.iter().flat_map(|b| [b.head, b.tail]).map(|p| w.transform_point3(p).x).collect();
        let (lo, hi) = xs.iter().fold((f32::MAX, f32::MIN), |(a, b), &x| (a.min(x), b.max(x)));
        assert!(lo < -0.8 && hi > 0.8, "skeleton spans {lo}..{hi}");
    }

    #[test]
    fn without_a_model_the_skeleton_uses_the_default_size() {
        let mut app = test_app_empty();
        app.add_animal_rig();
        assert_eq!(rig(&app).location, app.scene.cursor);
    }
}

#[cfg(test)]
mod import_texture_view_tests {
    use super::*;
    use atlas_core::io::gltf::{write_glb, ExportObject, ExportTex};

    fn import_glb(textured: bool) -> App {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mat = atlas_core::scene::Material::default();
        let obj = ExportObject {
            name: "Cube",
            mesh: atlas_core::primitives::cube(2.0),
            world: glam::Mat4::IDENTITY,
            material: &mat,
            tex_base: textured.then_some(ExportTex { bytes: &png, mime: "image/png" }),
            tex_normal: None,
            tex_emit: None,
        };
        let path = std::env::temp_dir().join(format!("atlas_tex_view_{textured}_{}.glb", std::process::id()));
        std::fs::write(&path, write_glb(&[obj])).unwrap();
        let mut app = test_app_empty();
        app.import_path(&path);
        let _ = std::fs::remove_file(&path);
        app
    }

    #[test]
    fn importing_a_textured_model_shows_its_textures() {
        let app = import_glb(true);
        assert!(!app.selection.is_empty(), "the model must be imported");
        assert_eq!(app.shading, Shading::Material, "textures are only drawn in Material view");
    }

    #[test]
    fn importing_an_untextured_model_keeps_the_solid_view() {
        let app = import_glb(false);
        assert!(!app.selection.is_empty(), "the model must be imported");
        assert_eq!(app.shading, Shading::Solid);
    }
}
