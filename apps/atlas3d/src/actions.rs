//! Every command of the app in one list. Menus, toolbar buttons, the search
//! box (F3) and keyboard shortcuts all run the same `Act`, so a feature is
//! always findable in more than one way.

use crate::app::{App, Mode, Tool};
use atlas_core::look::LookPreset;
use atlas_core::curve::CurvePreset;
use atlas_core::camera_fx::ShakeStyle;
use atlas_core::anim::Interp;
use atlas_core::mesh_ops::AlignAxis;
use crate::tr;
use atlas_core::particles::FxPreset;
use atlas_core::primitives::Primitive;
use atlas_core::scene::{LightKind, ObjKind};
use atlas_core::world::{TerrainPreset, WaterPreset};
use atlas_core::ux::{Combo, Keymap, Workspace as Ws};
use atlas_core::forces::FieldKind;
use atlas_core::joints::JointKind;
use eframe::egui::{Key, Modifiers};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Home,
    SaveVersion,
    Versions,
    Library,
    SaveToLibrary,
    Downloads,
    Sketchfab,
    Sfmlab,
    ExportBackup,
    BatchBackup,
    ImportBackup,
    ImportUnity,
    New,
    Open,
    Save,
    SaveAs,
    Import,
    ImportPcf,
    ExportGlb,
    ExportObj,
    ExportStl,
    ExportFbx,
    ExportUsd,
    ExportUsdz,
    ExportPly,
    Quit,
    Undo,
    Redo,
    Search,
    Preferences,
    SelectAll,
    SelectNone,
    SelectInvert,
    SelectionTools,
    SelectSameKind,
    SelectSameColor,
    SelectByName,
    IsolateToggle,
    SaveSelectionSet,
    DropToSurface,
    MaskSmooth,
    SelectLinked,
    SelectParent,
    SelectChildren,
    SelectDescendants,
    MakeSingleUser,
    AddInstance,
    Duplicate,
    DuplicateLinked,
    Delete,
    DeleteMenu,
    Rename,
    MoveToCollection,
    NewCollection,
    Hide,
    UnhideAll,
    Join,
    ApplyTransform,
    ApplyLocation,
    ApplyRotation,
    ApplyScale,
    ApplyAllTransforms,
    OriginToGeometry,
    OriginToBottom,
    OriginToCursor,
    ShadeSmooth,
    ShadeFlat,
    ApplyModifiers,
    AddModifier(usize),
    AddFx,
    NewFx,
    CrackOpenFx,
    Boolean(atlas_core::csg::BooleanOp),
    ReducePolygons,
    Parent,
    ClearParent,
    ClearConstraints,
    SetActiveCamera,
    AlignCameraToView,
    ClearLocation,
    ClearRotation,
    ClearScale,
    CursorToSelected,
    SelectionToCursor,
    CursorToOrigin,
    Grab,
    Rotate,
    Scale,
    ToolSelect,
    ToolMove,
    ToolRotate,
    ToolScale,
    ToggleEdit,
    VertexMode,
    EdgeMode,
    FaceMode,
    SelectEdgeLoop,
    SelectEdgeRing,
    Extrude,
    Inset,
    Bevel,
    LoopCut,
    Knife,
    Connect,
    Dissolve,
    FillHoles,
    BridgeEdgeLoops,
    Subdivide,
    SubdivideSmooth,
    SubdivLevelUp,
    SubdivLevelDown,
    Group,
    Ungroup,
    ToggleSnap,
    ToggleMultiSelect,
    MergeCenter,
    MergeByDistance,
    Fill,
    FlipNormals,
    RecalcNormals,
    Spin,
    Screw,
    Rip,
    SeparateSelection,
    SeparateLoose,
    SlideVertex,
    ShrinkFatten,
    FlattenX,
    FlattenY,
    FlattenZ,
    SmoothVertices,
    MarkSeam,
    ClearSeam,
    MarkSharp,
    ClearSharp,
    ToggleProportional,
    GroupNew,
    GroupAssign,
    GroupRemove,
    GroupSelect,
    GroupDeselect,
    UvEditor,
    MaterialEditor,
    NodeEditor,
    CartoonPreset,
    AnimePreset,
    PosterPreset,
    UnwrapSmart,
    UnwrapBox,
    UnwrapPlanar,
    UnwrapCylindrical,
    UnwrapSpherical,
    UvClear,
    UnwrapSeams,
    UnwrapSlim,
    UvAutoSeam,
    UvRelax,
    UvPack,
    UvStretch,
    UvTemplate,
    ToggleSculpt,
    SculptDraw,
    SculptSmooth,
    SculptGrab,
    SculptInflate,
    SculptFlatten,
    SculptMask,
    SculptClayStrips,
    SculptPinch,
    SculptCrease,
    SculptSnakeHook,
    SculptLayer,
    SculptScrape,
    SculptStamp,
    SculptRemesh,
    RemeshDualContour,
    SculptDynamic,
    MultiresAdd,
    MultiresLower,
    MultiresHigher,
    SculptRadius,
    SculptStrength,

    MaskClear,
    MaskInvert,
    TogglePaintTexture,
    TogglePaintVertex,
    PaintDraw,
    PaintErase,
    PaintBlur,
    PaintClone,
    PaintFill,
    PaintNewTexture,
    PaintExportPng,
    PaintFillAll,
    PaintClearColors,
    AddMenu,
    AddPrim(Primitive),
    AddCurve(CurvePreset),
    AddText,
    ConvertToMesh,
    CurveAddPoint,
    CurveRemovePoint,
    AddLight(LightKind),
    AddCamera,
    AddEmpty,
    AddArmature,
    TogglePose,
    AddBone,
    ExtrudeBone,
    ParentBone,
    ParentArmature,
    AddIk,
    AddShapeKey,
    AddHumanRig, AddAnimalRig, CreateControls, GenerateWalk, ClearWalk, SavePoseSlider,
    PaintWeights, WeightAdd, WeightSubtract, WeightSmooth, WeightSet,
    WeightNormalizeAll, WeightLimit4, WeightSmoothAll, WeightMirrorX,
    CopyPose, PastePose, PastePoseMirrored, ResetPose,
    SaveExpression, ApplyExpression, BakeImportedClip,
    AssignWeight,
    RemoveWeight,
    AutoRigStart, AutoRigGenerate, RetargetAnimation,
    AddLattice,
    AddMetaball,
    ConvertMetaball,
    AddPencil, New2DAnimation, ToggleDraw, PenDraw, PenFill, PenErase, PenEraseStroke,
    PencilAddLayer, PencilInsertKey, PencilCopyKey, PencilDeleteKey, PencilClearFrame, PencilToMesh,
    AddEffect(FxPreset),
    AddWater(WaterPreset),
    QuickAnimate(atlas_core::quick_anim::QuickAnim),
    PhysicsPreset(atlas_core::quick_anim::PhysicsPreset),
    AddTerrain(TerrainPreset),
    Geometry,
    AddJoint(JointKind),
    AddForceField(FieldKind),
    FrameSelected,
    FrameAll,
    ViewFront,
    ViewBack,
    ViewRight,
    ViewLeft,
    ViewTop,
    ViewBottom,
    ViewCamera,
    ToggleOrtho,
    ToggleFrameThirds,
    ToggleSafeZone,
    ToggleXray,
    ShadingWire,
    ShadingSolid,
    ShadingMaterial,
    CycleShading,
    ToggleToolbar,
    ToggleSidebar,
    ToggleTimeline,
    ToggleStatusBar,
    CleanView,
    ShowAllPanels,
    InsertKey,
    DeleteKey,
    SaveAction,
    AddAction,
    BakeActions,
    AttachHere,
    ReleaseHere,
    BakeAttachments,
    GenerateLipSync,
    ClearAnimation,
    ToggleOnion,
    GraphEditor,
    GraphFrameAll,
    GraphFrameSelected,
    GraphSelectAll,
    GraphDeleteKeys,
    GraphAutoHandles,
    DopeSheet,
    DopeFrameAll,
    DopeSelectAll,
    DopeGrab,
    DopeScale,
    DopeDuplicate,
    AddMarker,
    DeleteMarker,
    RenameMarker,
    BindCameraToMarker,
    UnbindCameraFromMarker,
    PrevMarker,
    NextMarker,
    TogglePreviewRange,
    ToggleMotionPaths,
    GraphInterp(Interp),
    BakePhysics,
    CameraShake(ShakeStyle),
    ShakeOff,
    LookAtSelected,
    FollowSelected,
    ClearLookFollow,
    EnableCloth,
    EnableSprings,
    AddSecondaryCollider,
    BakeSecondary,
    ClearSimCache,
    FluidToMesh,
    FluidToPoints,
    PlayPause,
    JumpStart,
    JumpEnd,
    PrevFrame,
    NextFrame,
    PrevKey,
    NextKey,
    ToggleAutoKey,
    AddSound,
    RecordVoice,
    StopRecording,
    Sounds,
    AddVideoPlane,
    RenderImage,
    RenderTransparentPng,
    RenderTurntable,
    BakeTextures,
    RenderAnimation,
    RenderGif,
    RenderMp4,
    RenderWebm,
    RenderQueue,
    ApplyLook(LookPreset),
    ToggleLook,
    LoadPanorama,
    HomeBackground,
    ClearHomeBackground,
    SaveLook,
    LookSettings,
    FixRealism,
    FocusOnSelected,
    Shortcuts,
    Help,
    ToggleSimpleUi,
    About,
    Welcome,
    PlayIntro,
    ToggleLanguage,
    ReportBug,
    ToggleStats,
    ToggleToaster,
    FreeMemory,
    ObjectMode,
    PieMain,
    PieMode,
    PieShading,
    PieView,
    Favorites,
    UndoHistory,
    ToggleFaceOrientation,
    ToggleWireOnTop,
    CycleMatcap,
    ToolRuler,
    ToolAnnotate,
    ClearAnnotations,
    ScriptEditor,
    ScriptConsole,
    RunScript,
    Addons,
    ReloadAddons,
    Workspace(Ws),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub mods: Modifiers,
    pub key: Key,
}

const fn sc(mods: Modifiers, key: Key) -> Option<Shortcut> {
    Some(Shortcut { mods, key })
}
const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::SHIFT;
const ALT: Modifiers = Modifiers::ALT;
const CTRL_ALT: Modifiers = Modifiers { alt: true, ctrl: false, shift: false, mac_cmd: false, command: true };
const CTRL_SHIFT: Modifiers = Modifiers { alt: false, ctrl: false, shift: true, mac_cmd: false, command: true };
const ALT_SHIFT: Modifiers = Modifiers { alt: true, ctrl: false, shift: true, mac_cmd: false, command: false };

impl Act {
    pub fn all() -> Vec<Act> {
        use Act::*;
        let mut v = vec![
            ImportUnity, Home, SaveVersion, Versions, Library, SaveToLibrary, Downloads, Sketchfab, Sfmlab, ExportBackup, BatchBackup, ImportBackup, New, Open, Save, SaveAs, Import, ImportPcf, ExportGlb, ExportObj, ExportStl, ExportPly, ExportFbx, ExportUsd, ExportUsdz, Quit, Undo, Redo, Search, Preferences,
            SelectAll, SelectNone, SelectInvert, SelectionTools, SelectSameKind, SelectSameColor, SelectByName, IsolateToggle, SaveSelectionSet, DropToSurface, MaskSmooth, SelectLinked, SelectParent, SelectChildren, SelectDescendants, Duplicate, DuplicateLinked, MakeSingleUser, AddInstance, Delete, DeleteMenu, Rename, MoveToCollection, NewCollection, Hide, UnhideAll, Join,
            ApplyTransform, ApplyLocation, ApplyRotation, ApplyScale, ApplyAllTransforms, OriginToGeometry, OriginToBottom, OriginToCursor, ShadeSmooth, ShadeFlat, ApplyModifiers, Parent, ClearParent, ClearConstraints,
            SetActiveCamera, AlignCameraToView, ClearLocation, ClearRotation, ClearScale, CursorToSelected, SelectionToCursor,
            CursorToOrigin, Grab, Rotate, Scale, ToolSelect, ToolMove, ToolRotate, ToolScale, ToggleEdit,
            VertexMode, EdgeMode, FaceMode, SelectEdgeLoop, SelectEdgeRing, Extrude, Inset, Bevel, LoopCut,
            Knife, Connect, Dissolve, FillHoles, BridgeEdgeLoops, Subdivide, SubdivideSmooth, SubdivLevelUp, SubdivLevelDown, Group, Ungroup, ToggleSnap, ToggleMultiSelect,
            Spin, Screw, Rip, SeparateSelection, SeparateLoose, SlideVertex, ShrinkFatten, FlattenX, FlattenY, FlattenZ, SmoothVertices,
            MarkSeam, ClearSeam, MarkSharp, ClearSharp, ToggleProportional, GroupNew, GroupAssign, GroupRemove, GroupSelect, GroupDeselect,
            MergeCenter, MergeByDistance, Fill, FlipNormals,
            RecalcNormals, MaterialEditor, NodeEditor, CartoonPreset, AnimePreset, PosterPreset, UvEditor, UnwrapSmart, UnwrapBox, UnwrapPlanar, UnwrapCylindrical, UnwrapSpherical,
            UnwrapSeams, UnwrapSlim, UvAutoSeam, UvRelax, UvPack, UvStretch, UvTemplate, UvClear, ToggleSculpt, SculptDraw, SculptSmooth, SculptGrab, SculptInflate, SculptFlatten, SculptMask,
            MaskClear, MaskInvert, TogglePaintTexture, TogglePaintVertex, PaintDraw, PaintErase, PaintBlur,
            PaintClone, PaintFill, PaintNewTexture, PaintExportPng, PaintFillAll, PaintClearColors,
            SculptClayStrips, SculptPinch, SculptCrease, SculptSnakeHook, SculptLayer, SculptScrape, SculptStamp, SculptRemesh, RemeshDualContour, SculptDynamic, MultiresAdd, MultiresLower, MultiresHigher, SculptRadius, SculptStrength, AddMenu,
        ];
        v.extend((0..atlas_core::modifiers::ModKind::TEMPLATES.len()).map(AddModifier));
        v.extend([AddFx, NewFx, CrackOpenFx]);
        v.extend(atlas_core::csg::BooleanOp::ALL.map(Boolean));
        v.push(ReducePolygons);
        v.extend(Primitive::ALL.iter().map(|p| AddPrim(*p)));
        v.extend([AddLight(LightKind::Point), AddLight(LightKind::Sun), AddLight(LightKind::Spot), AddCamera, AddEmpty, AddArmature]);
        v.extend([
            PaintWeights, WeightAdd, WeightSubtract, WeightSmooth, WeightSet,
            WeightNormalizeAll, WeightLimit4, WeightSmoothAll, WeightMirrorX,
            CopyPose, PastePose, PastePoseMirrored, ResetPose,
            SaveExpression, ApplyExpression, BakeImportedClip,
        ]);
        v.extend([TogglePose, AddBone, ExtrudeBone, ParentBone, ParentArmature, AddIk, AddShapeKey, AssignWeight, RemoveWeight, AddHumanRig, AddAnimalRig, CreateControls, GenerateWalk, ClearWalk, SavePoseSlider, AutoRigStart, AutoRigGenerate, RetargetAnimation]);
        v.extend(CurvePreset::ALL.iter().map(|p| AddCurve(*p)));
        v.extend([AddText, ConvertToMesh, CurveAddPoint, CurveRemovePoint]);
        v.extend([AddLight(LightKind::Point), AddLight(LightKind::Sun), AddLight(LightKind::Spot), AddCamera, AddEmpty, AddLattice, AddMetaball, ConvertMetaball]);
        v.extend([AddPencil, New2DAnimation, ToggleDraw, PenDraw, PenFill, PenErase, PenEraseStroke, PencilAddLayer, PencilInsertKey, PencilCopyKey, PencilDeleteKey, PencilClearFrame, PencilToMesh]);
        v.extend(FxPreset::MENU.iter().map(|p| AddEffect(*p)));
        v.extend(ShakeStyle::ALL.iter().map(|s| CameraShake(*s)));
        v.extend([ShakeOff, LookAtSelected, FollowSelected, ClearLookFollow]);
        v.extend(WaterPreset::ALL.iter().map(|p| AddWater(*p)));
        v.extend(atlas_core::quick_anim::QuickAnim::ALL.iter().map(|a| QuickAnimate(*a)));
        v.extend(atlas_core::quick_anim::PhysicsPreset::ALL.iter().map(|a| PhysicsPreset(*a)));
        v.extend(TerrainPreset::ALL.iter().map(|p| AddTerrain(*p)));
        v.push(Geometry);
        v.extend(JointKind::ALL.iter().map(|k| AddJoint(*k)));
        v.extend(FieldKind::ALL.iter().map(|k| AddForceField(*k)));
        v.extend([EnableCloth, EnableSprings, AddSecondaryCollider, BakeSecondary, ClearSimCache, FluidToMesh, FluidToPoints]);
        v.extend([
            FrameSelected, FrameAll, ViewFront, ViewBack, ViewRight, ViewLeft, ViewTop, ViewBottom, ViewCamera,
            ToggleOrtho, ToggleFrameThirds, ToggleSafeZone, ToggleXray, ShadingWire, ShadingSolid, ShadingMaterial, CycleShading, ToggleToolbar,
            ToggleSidebar, ToggleTimeline, ToggleStatusBar, CleanView, ShowAllPanels, SaveAction, AddAction, BakeActions, AttachHere, ReleaseHere, BakeAttachments, GenerateLipSync, InsertKey, DeleteKey, ClearAnimation, BakePhysics, PlayPause, JumpStart, JumpEnd,
            PrevFrame, NextFrame, PrevKey, NextKey, ToggleAutoKey, AddSound, RecordVoice, StopRecording, Sounds, AddVideoPlane, RenderImage,
            RenderTransparentPng, RenderTurntable,
            BakeTextures,
            RenderAnimation, RenderGif, RenderMp4, RenderWebm, RenderQueue, Shortcuts, Help, ToggleSimpleUi, About, Welcome, PlayIntro, ToggleLanguage, ObjectMode,
            ToggleOnion, GraphEditor, GraphFrameAll, GraphFrameSelected, GraphSelectAll, GraphDeleteKeys, GraphAutoHandles,
            DopeSheet, DopeFrameAll, DopeSelectAll, DopeGrab, DopeScale, DopeDuplicate, AddMarker, DeleteMarker, RenameMarker, BindCameraToMarker, UnbindCameraFromMarker, PrevMarker, NextMarker, TogglePreviewRange, ToggleMotionPaths,
            ReportBug, ToggleStats, ToggleToaster, FreeMemory,
            PieMain, PieMode, PieShading, PieView, Favorites, UndoHistory,
            ToggleFaceOrientation, ToggleWireOnTop, CycleMatcap, ToolRuler, ToolAnnotate, ClearAnnotations,
            ScriptEditor, ScriptConsole, RunScript, Addons, ReloadAddons,
        ]);
        v.extend(Ws::ALL.iter().map(|w| Workspace(*w)));
        v.extend(LookPreset::ALL.iter().map(|p| ApplyLook(*p)));
        v.extend([HomeBackground, ClearHomeBackground, LoadPanorama, ToggleLook, SaveLook, LookSettings, FixRealism, FocusOnSelected]);
        v.extend(Interp::ALL.iter().map(|i| GraphInterp(*i)));
        v
    }

    /// Stable name of the command, used to save favorites and shortcuts.
    pub fn id(self) -> String {
        format!("{self:?}")
    }

    pub fn from_id(id: &str) -> Option<Act> {
        static MAP: OnceLock<HashMap<String, Act>> = OnceLock::new();
        MAP.get_or_init(|| Act::all().into_iter().map(|a| (a.id(), a)).collect()).get(id).copied()
    }

    /// Two commands may use the same key when they never apply at once
    /// (I is Inset in Edit Mode and Insert Keyframe in Object Mode).
    pub fn may_share_key(self, other: Act) -> bool {
        use Act::*;
        [(InsertKey, Inset), (ViewFront, VertexMode), (ViewRight, FaceMode)]
            .iter()
            .any(|(x, y)| (*x == self && *y == other) || (*x == other && *y == self))
    }

    /// English label (translated with `tr` when shown).
    pub fn label(self) -> &'static str {
        use Act::*;
        match self {
            SaveVersion => "Save a version now",
            Home => "Projects Home",
            Versions => "Previous Versions",
            Library => "Model Library",
            SaveToLibrary => "Save to My Models",
            Downloads => "Direct Downloads",
            Sketchfab => "Sketchfab…",
            Sfmlab => "SFMLab…",
            ExportBackup => "Export Project Backup…",
            BatchBackup => "Batch Backup…",
            ImportBackup => "Import Project Backup…",
            ImportUnity => "Import Unity Project…",
            New => "New Project",
            Open => "Open…",
            Save => "Save",
            SaveAs => "Save As…",
            Import => "Import Model…",
            ImportPcf => "Import SFM Particles (.pcf)…",
            ExportGlb => "Export glTF (.glb)…",
            ExportObj => "Export OBJ…",
            ExportStl => "Export STL…",
            ExportFbx => "Export FBX…",
            ExportUsd => "Export USD (.usda)…",
            ExportUsdz => "Export USDZ (iOS / AR)…",
            ExportPly => "Export PLY (with vertex colors)…",
            Quit => "Quit",
            Undo => "Undo",
            Redo => "Redo",
            Search => "Search Commands…",
            Preferences => "Preferences…",
            SelectAll => "Select All",
            SelectNone => "Select None",
            SelectInvert => "Invert Selection",
            SelectionTools => "Advanced Selection",
            SelectSameKind => "Select Same Type",
            SelectSameColor => "Select Same Colour",
            SelectByName => "Select by Name",
            IsolateToggle => "Isolate / Show All",
            SaveSelectionSet => "Save Selection Set",
            DropToSurface => "Drop to Surface",
            MaskSmooth => "Smooth Sculpt Mask",
            SelectLinked => "Select Linked",
            SelectParent => "Select Parent",
            SelectChildren => "Select Children",
            SelectDescendants => "Select All Children",
            MakeSingleUser => "Make Single User",
            AddInstance => "Collection Instance…",
            Duplicate => "Duplicate",
            DuplicateLinked => "Duplicate Linked",
            Delete => "Delete",
            DeleteMenu => "Delete or dissolve",
            Rename => "Rename",
            MoveToCollection => "Move to Collection",
            NewCollection => "New Collection",
            Hide => "Hide Selected",
            UnhideAll => "Show Hidden",
            Join => "Join Objects",
            ApplyTransform => "Apply Transform",
            ApplyLocation => "Apply Location",
            ApplyRotation => "Apply Rotation",
            ApplyScale => "Apply Scale",
            ApplyAllTransforms => "Apply All",
            OriginToGeometry => "Origin to Geometry",
            OriginToBottom => "Origin to Bottom",
            OriginToCursor => "Origin to 3D Cursor",
            ShadeSmooth => "Shade Smooth",
            ShadeFlat => "Shade Flat",
            ApplyModifiers => "Apply Modifiers",
            AddModifier(i) => atlas_core::modifiers::ModKind::TEMPLATES[i].0,
            AddFx => "Add FX",
            NewFx => "Create Effect",
            CrackOpenFx => "Crack Open FX",
            Boolean(atlas_core::csg::BooleanOp::Union) => "Boolean Union",
            Boolean(atlas_core::csg::BooleanOp::Difference) => "Boolean Difference",
            Boolean(atlas_core::csg::BooleanOp::Intersection) => "Boolean Intersection",
            ReducePolygons => "Reduce polygons",
            Parent => "Parent to Active",
            ClearParent => "Clear Parent",
            ClearConstraints => "Clear Constraints",
            SetActiveCamera => "Set Active Camera",
            AlignCameraToView => "Align Camera to View",
            ClearLocation => "Clear Location",
            ClearRotation => "Clear Rotation",
            ClearScale => "Clear Scale",
            CursorToSelected => "3D Cursor to Selected",
            SelectionToCursor => "Selection to 3D Cursor",
            CursorToOrigin => "3D Cursor to World Origin",
            Grab => "Move",
            Rotate => "Rotate",
            Scale => "Scale",
            ToolSelect => "Select Tool",
            ToolMove => "Move Tool",
            ToolRotate => "Rotate Tool",
            ToolScale => "Scale Tool",
            ToggleEdit => "Toggle Edit Mode",
            VertexMode => "Vertex Select",
            EdgeMode => "Edge Select",
            FaceMode => "Face Select",
            SelectEdgeLoop => "Select Edge Loop",
            SelectEdgeRing => "Select Edge Ring",
            Extrude => "Extrude",
            Inset => "Inset Faces",
            Bevel => "Bevel",
            LoopCut => "Loop Cut",
            Knife => "Knife",
            Connect => "Connect Vertices",
            Dissolve => "Dissolve",
            FillHoles => "Fill Holes",
            BridgeEdgeLoops => "Bridge Edge Loops",
            Subdivide => "Subdivide",
            SubdivideSmooth => "Subdivide Smooth (Catmull-Clark)",
            SubdivLevelUp => "Subdivision Level +",
            SubdivLevelDown => "Subdivision Level -",
            Group => "Group Objects",
            Ungroup => "Ungroup Objects",
            ToggleSnap => "Toggle Snap",
            ToggleMultiSelect => "Multi-Select",
            MergeCenter => "Merge at Center",
            MergeByDistance => "Merge by Distance",
            Fill => "Fill (Make Face)",
            FlipNormals => "Flip Normals",
            RecalcNormals => "Recalculate Normals",
            Spin => "Spin…",
            Screw => "Screw…",
            Rip => "Rip",
            SeparateSelection => "Separate Selection",
            SeparateLoose => "Separate by Loose Parts",
            SlideVertex => "Slide Vertex",
            ShrinkFatten => "Shrink / Fatten",
            FlattenX => "Flatten X (scale to zero)",
            FlattenY => "Flatten Y (scale to zero)",
            FlattenZ => "Flatten Z (scale to zero)",
            SmoothVertices => "Smooth Vertices",
            MarkSeam => "Mark Seam",
            ClearSeam => "Clear Seam",
            MarkSharp => "Mark Sharp",
            ClearSharp => "Clear Sharp",
            ToggleProportional => "Proportional Editing",
            GroupNew => "New Vertex Group",
            GroupAssign => "Assign to Group",
            GroupRemove => "Remove from Group",
            GroupSelect => "Select Group",
            GroupDeselect => "Deselect Group",
            MaterialEditor => "Material Editor",
            NodeEditor => "Node Editor",
            CartoonPreset => "Cartoon preset",
            AnimePreset => "Anime preset",
            PosterPreset => "Poster preset",
            UvEditor => "UV Editor",
            UnwrapSmart => "Smart UV Unwrap",
            UnwrapBox => "Box UV Unwrap",
            UnwrapPlanar => "Planar UV Unwrap",
            UnwrapCylindrical => "Cylindrical UV Unwrap",
            UnwrapSpherical => "Spherical UV Unwrap",
            UvClear => "Clear UVs",
            UnwrapSeams => "Seam LSCM Unwrap",
            UnwrapSlim => "SLIM Unwrap",
            UvAutoSeam => "Auto-Seam",
            UvRelax => "Relax UVs",
            UvPack => "Pack UV Islands",
            UvStretch => "Inspect UV Stretch",
            UvTemplate => "Export UV Template…",
            ToggleSculpt => "Toggle Sculpt Mode",
            SculptDraw => "Sculpt Brush: Draw",
            SculptSmooth => "Sculpt Brush: Smooth",
            SculptGrab => "Sculpt Brush: Grab",
            SculptInflate => "Sculpt Brush: Inflate",
            SculptFlatten => "Sculpt Brush: Flatten",
            SculptMask => "Sculpt Brush: Mask",
            SculptClayStrips => "Sculpt Brush: Clay Strips",
            SculptPinch => "Sculpt Brush: Pinch",
            SculptCrease => "Sculpt Brush: Crease",
            SculptSnakeHook => "Sculpt Brush: Snake Hook",
            SculptLayer => "Sculpt Brush: Layer",
            SculptScrape => "Sculpt Brush: Scrape",
            SculptStamp => "Sculpt Brush: Alpha Stamp",
            SculptRemesh => "Voxel Remesh",
            RemeshDualContour => "Dual Contour Remesh",
            SculptDynamic => "Toggle Dynamic Topology",
            MultiresAdd => "Add Multires Level",
            MultiresLower => "Lower Multires Level",
            MultiresHigher => "Higher Multires Level",
            SculptRadius => "Adjust Brush Radius",
            SculptStrength => "Adjust Brush Strength",

            MaskClear => "Clear Sculpt Mask",
            MaskInvert => "Invert Sculpt Mask",
            TogglePaintTexture => "Toggle Texture Paint Mode",
            TogglePaintVertex => "Toggle Vertex Paint Mode",
            PaintDraw => "Paint Brush: Draw",
            PaintErase => "Paint Brush: Erase",
            PaintBlur => "Paint Brush: Blur",
            PaintClone => "Paint Brush: Clone",
            PaintFill => "Paint Brush: Fill",
            PaintNewTexture => "New Paint Texture",
            PaintExportPng => "Export Texture as PNG…",
            PaintFillAll => "Fill All Vertices",
            PaintClearColors => "Clear Vertex Colors",
            AddMenu => "Add…",
            AddPrim(p) => p.name(),
            AddCurve(p) => p.name(),
            AddText => "Text",
            ConvertToMesh => "Convert to Mesh",
            CurveAddPoint => "Add Curve Point",
            CurveRemovePoint => "Remove Curve Point",
            AddLight(LightKind::Point) => "Point Light",
            AddLight(LightKind::Sun) => "Sun",
            AddLight(LightKind::Spot) => "Spot Light",
            AddCamera => "Camera",
            AddEmpty => "Empty",
            AddArmature => "Armature",
            TogglePose => "Toggle Pose Mode",
            AddBone => "Add Bone",
            ExtrudeBone => "Extrude Bone",
            ParentBone => "Parent Bone to Active",
            ParentArmature => "Parent to Armature (Automatic Weights)",
            AddIk => "Add IK Constraint",
            AddShapeKey => "Add Shape Key",
            AddHumanRig => "Human Skeleton",
            CreateControls => "Create Controls (one tap)",
            AddAnimalRig => "Animal Skeleton (4 legs)",
            GenerateWalk => "Generate Walk",
            ClearWalk => "Clear Walk Keys",
            SavePoseSlider => "Save Pose as Slider",
            PaintWeights => "Paint Bone Weights",
            WeightAdd => "Weight Brush: Add",
            WeightSubtract => "Weight Brush: Subtract",
            WeightSmooth => "Weight Brush: Smooth",
            WeightSet => "Weight Brush: Set",
            WeightNormalizeAll => "Normalize All",
            WeightLimit4 => "Limit 4 Bones",
            WeightSmoothAll => "Smooth Weights",
            WeightMirrorX => "Mirror X (L <-> R)",
            CopyPose => "Copy Pose",
            PastePose => "Paste Pose",
            PastePoseMirrored => "Paste Pose Mirrored",
            ResetPose => "Reset Pose",
            SaveExpression => "Save Facial Expression",
            ApplyExpression => "Apply Facial Expression",
            BakeImportedClip => "Bake Imported Clip to New Copy",
            AutoRigStart => "Auto-Rig Character",
            AutoRigGenerate => "Generate Rig",
            RetargetAnimation => "Retarget Animation",
            AssignWeight => "Assign Weight to Bone",
            RemoveWeight => "Remove Weight from Bone",
            AddLattice => "Lattice",
            AddMetaball => "Metaball",
            ConvertMetaball => "Convert Metaball to Mesh",
            AddPencil => "Drawing (2D pencil)",
            New2DAnimation => "New 2D Animation",
            ToggleDraw => "Draw Mode",
            PenDraw => "Pencil: Draw",
            PenFill => "Pencil: Fill",
            PenErase => "Pencil: Erase",
            PenEraseStroke => "Pencil: Erase Stroke",
            PencilAddLayer => "Add Drawing Layer",
            PencilInsertKey => "New Drawing Here (blank)",
            PencilCopyKey => "New Drawing Here (copy)",
            PencilDeleteKey => "Delete Drawing Key",
            PencilClearFrame => "Clear Drawing",
            PencilToMesh => "Convert Drawing to Mesh",
            AddEffect(p) => p.name(),
            QuickAnimate(a) => a.name(),
            PhysicsPreset(p) => p.name(),
            AddWater(WaterPreset::Sea) => "Water: Sea",
            AddWater(WaterPreset::Lake) => "Water: Lake",
            AddWater(WaterPreset::Pool) => "Water: Pool",
            AddWater(WaterPreset::Lava) => "Water: Lava",
            AddTerrain(TerrainPreset::Hills) => "Terrain: Hills",
            AddTerrain(TerrainPreset::Mountains) => "Terrain: Snowy Mountains",
            AddTerrain(TerrainPreset::Desert) => "Terrain: Desert",
            AddTerrain(TerrainPreset::Island) => "Terrain: Island",
            Geometry => "Geometry Settings",
            AddJoint(k) => k.name(),
            AddForceField(FieldKind::Wind) => "Wind Field",
            AddForceField(FieldKind::Vortex) => "Vortex Field",
            AddForceField(FieldKind::Turbulence) => "Turbulence Field",
            AddForceField(FieldKind::Attractor) => "Attractor Field",
            FrameSelected => "Frame Selected",
            FrameAll => "Frame All",
            ViewFront => "Front View",
            ViewBack => "Back View",
            ViewRight => "Right View",
            ViewLeft => "Left View",
            ViewTop => "Top View",
            ViewBottom => "Bottom View",
            ViewCamera => "Camera View",
            ToggleOrtho => "Perspective / Orthographic",
            ToggleFrameThirds => "Thirds Guides",
            ToggleSafeZone => "Safe Zone",
            ToggleXray => "X-Ray",
            ShadingWire => "Wireframe",
            ShadingSolid => "Solid",
            ShadingMaterial => "Material Preview",
            CycleShading => "Next Shading Mode",
            ToggleToolbar => "Show Toolbar",
            ToggleSidebar => "Show Properties",
            ToggleTimeline => "Show Timeline",
            ToggleStatusBar => "Show Status Bar",
            CleanView => "Clean View (hide all panels)",
            ShowAllPanels => "Show All Panels",
            InsertKey => "Insert Keyframe",
            DeleteKey => "Delete Keyframe",
            SaveAction => "Save Action",
            AddAction => "Add Action",
            BakeActions => "Bake Actions",
            AttachHere => "Attach Here",
            ReleaseHere => "Release Here",
            BakeAttachments => "Bake Attachments to New Copy",
            GenerateLipSync => "Generate Lip Sync Copy",
            ClearAnimation => "Clear Animation",
            ToggleOnion => "Onion Skin",
            GraphEditor => "Graph Editor",
            GraphFrameAll => "Frame All Keys",
            GraphFrameSelected => "Frame Selected Keys",
            GraphSelectAll => "Select All Keys",
            GraphDeleteKeys => "Delete Selected Keys",
            GraphAutoHandles => "Auto Handles",
            DopeSheet => "Dope Sheet",
            DopeFrameAll => "Frame All Keys in Dope Sheet",
            DopeSelectAll => "Select All Keys in Dope Sheet",
            DopeGrab => "Move Keys",
            DopeScale => "Scale Keys",
            DopeDuplicate => "Duplicate Keys",
            AddMarker => "Add Marker",
            DeleteMarker => "Delete Marker",
            RenameMarker => "Rename Marker",
            BindCameraToMarker => "Bind Camera to Marker",
            UnbindCameraFromMarker => "Unbind Camera from Marker",
            PrevMarker => "Previous Marker",
            NextMarker => "Next Marker",
            TogglePreviewRange => "Preview Range",
            ToggleMotionPaths => "Motion Paths",
            GraphInterp(i) => match i {
                Interp::Constant => "Key Interpolation: Constant",
                Interp::Linear => "Key Interpolation: Linear",
                Interp::Bezier => "Key Interpolation: Bezier",
                Interp::EaseIn => "Key Interpolation: Ease In",
                Interp::EaseOut => "Key Interpolation: Ease Out",
                Interp::Bounce => "Key Interpolation: Bounce",
                Interp::Elastic => "Key Interpolation: Elastic",
            },
            BakePhysics => "Bake Physics to Keyframes",
            CameraShake(ShakeStyle::Handheld) => "Camera Shake: Handheld",
            CameraShake(ShakeStyle::Walking) => "Camera Shake: Walking",
            CameraShake(ShakeStyle::Earthquake) => "Camera Shake: Earthquake",
            CameraShake(ShakeStyle::Explosion) => "Camera Shake: Explosion",
            ShakeOff => "Remove Camera Shake",
            LookAtSelected => "Camera Looks at Selected",
            FollowSelected => "Camera Follows Selected",
            ClearLookFollow => "Clear Look At / Follow",
            EnableCloth => "Enable Cloth",
            EnableSprings => "Enable Spring Chain",
            AddSecondaryCollider => "Add Cloth Collider",
            BakeSecondary => "Bake Secondary to Copies",
            ClearSimCache => "Clear Baked Simulation",
            FluidToMesh => "Fluid to Mesh",
            FluidToPoints => "Fluid to Points",
            PlayPause => "Play / Pause",
            JumpStart => "Jump to Start",
            JumpEnd => "Jump to End",
            PrevFrame => "Previous Frame",
            NextFrame => "Next Frame",
            PrevKey => "Previous Keyframe",
            NextKey => "Next Keyframe",
            ToggleAutoKey => "Auto Keying",
            AddSound => "Add Sound…",
            RecordVoice => "Record Voice",
            StopRecording => "Stop Recording",
            Sounds => "Sounds…",
            AddVideoPlane => "Video Plane…",
            RenderImage => "Render Image",
            RenderTransparentPng => "Transparent PNG",
            RenderTurntable => "Turntable 360",
            BakeTextures => "Bake Textures…",
            RenderAnimation => "Render Animation…",
            RenderGif => "Render Animation as GIF…",
            RenderMp4 => "Render Animation as MP4…",
            RenderWebm => "Render Animation as WebM (transparent)…",
            RenderQueue => "Render Queue…",
            ApplyLook(p) => match p {
                LookPreset::Natural => "Look: Natural",
                LookPreset::Cinematic => "Look: Cinematic",
                LookPreset::Dream => "Look: Dream",
                LookPreset::Night => "Look: Night",
                LookPreset::Retro => "Look: Retro",
                LookPreset::Comic => "Look: Comic",
                LookPreset::Rainy => "Look: Rainy",
                LookPreset::Misty => "Look: Misty",
                LookPreset::RealCamera => "Look: Real Camera",
                LookPreset::Realistic => "Look: Realistic",
            },
            ToggleLook => "Look Effects On/Off",
            LoadPanorama => "Load panorama…",
            HomeBackground => "Start Screen Background Image…",
            ClearHomeBackground => "Remove Start Screen Background",
            SaveLook => "Save Look…",
            LookSettings => "Look Settings",
            FixRealism => "Make Scene More Realistic",
            FocusOnSelected => "Camera Focus on Selected",
            Shortcuts => "Keyboard Shortcuts",
            Help => "Help and Manual",
            ToggleSimpleUi => "Simple Interface",
            About => "About ATLAS 3D",
            Welcome => "Welcome Screen",
            PlayIntro => "Play Start-up Animation",
            ToggleLanguage => "Language: English / Español",
            ReportBug => "Report a Bug…",
            ToggleStats => "Statistics Overlay",
            ToggleToaster => "Toaster Mode (low-end phone)",
            FreeMemory => "Free Memory",
            ObjectMode => "Object Mode",
            PieMain => "Quick Menu (Pie)",
            PieMode => "Mode Menu (Pie)",
            PieShading => "Shading Menu (Pie)",
            PieView => "View Menu (Pie)",
            Favorites => "Favorites",
            UndoHistory => "Undo History…",
            ToggleFaceOrientation => "Face Orientation Overlay",
            ToggleWireOnTop => "Wireframe on Top",
            CycleMatcap => "Next Matcap Look",
            ToolRuler => "Ruler (Measure)",
            ToolAnnotate => "Annotate (Draw)",
            ClearAnnotations => "Clear Annotations and Ruler",
            Workspace(w) => match w {
                Ws::Layout => "Workspace: Layout",
                Ws::Modeling => "Workspace: Modeling",
                Ws::Sculpting => "Workspace: Sculpting",
                Ws::Animation => "Workspace: Animation",
                Ws::Render => "Workspace: Render",
            },
            ScriptEditor => "Script Editor…",
            ScriptConsole => "Script Console",
            RunScript => "Run Script",
            Addons => "Manage Add-ons…",
            ReloadAddons => "Reload Add-ons",
        }
    }

    pub fn icon(self) -> &'static str {
        use Act::*;
        match self {
            New => "🗋",
            Open => "🗁",
            Save | SaveAs => "💾",
            Import | ImportPcf => "📥",
            ExportGlb | ExportObj | ExportStl | ExportFbx | ExportUsd | ExportUsdz | ExportPly | PaintExportPng => "📤",
            Quit => "⏻",
            Undo => "⟲",
            Redo => "⟳",
            Search => "🔍",
            Preferences => "⚙",
            Duplicate => "❐",
            Delete | DeleteMenu => "🗑",
            DuplicateLinked => "⎘",
            Rename => "✏",
            MoveToCollection => "🗀",
            NewCollection => "🗀",
            SelectParent => "▲",
            SelectChildren => "⏷",
            SelectDescendants => "⏬",
            MakeSingleUser => "✂",
            AddInstance => "📦",
            Hide => "👁",
            Grab | ToolMove => "✥",
            Rotate | ToolRotate => "⟳",
            Scale | ToolScale => "⇲",
            ToolSelect => "⬚",
            ToggleEdit => "✏",
            VertexMode => "•",
            EdgeMode => "╱",
            FaceMode => "◼",
            SelectEdgeLoop | SelectEdgeRing => "≡",
            Extrude => "⇧",
            Inset => "⊡",
            Bevel => "⬡",
            LoopCut => "❐",
            Knife => "✂",
            Connect => "☍",
            Dissolve => "✕",
            FillHoles => "▨",
            BridgeEdgeLoops => "⇔",
            Subdivide | SubdivideSmooth => "❖",
            SubdivLevelUp => "⊞",
            SubdivLevelDown => "⊟",
            Group => "🔗",
            Ungroup => "🔓",
            ToggleSnap => "∩",
            ToggleMultiSelect => "☑",
            MergeCenter | MergeByDistance => "⊕",
            Fill => "◼",
            Spin | Screw => "↻",
            Rip => "✂",
            SeparateSelection | SeparateLoose => "⇱",
            SlideVertex => "⇔",
            ShrinkFatten => "⇹",
            FlattenX | FlattenY | FlattenZ => "▭",
            SmoothVertices => "≈",
            MarkSeam | ClearSeam => "┄",
            MarkSharp | ClearSharp => "◢",
            ToggleProportional => "◎",
            GroupNew | GroupAssign | GroupRemove | GroupSelect | GroupDeselect => "▤",
            FlipNormals | RecalcNormals => "⇅",
            UnwrapSeams | UvRelax | UvPack | UvStretch | UvTemplate | MaterialEditor | NodeEditor | UvEditor | UnwrapSmart | UnwrapBox | UnwrapPlanar | UnwrapCylindrical | UnwrapSpherical | UvClear => "◩",
            ToggleSculpt | SculptDraw | SculptSmooth | SculptGrab | SculptInflate | SculptFlatten | SculptMask => "✎",
            SculptClayStrips | SculptPinch | SculptCrease | SculptSnakeHook | SculptLayer | SculptScrape | SculptStamp | SculptRemesh | SculptDynamic | MultiresAdd | MultiresLower | MultiresHigher | SculptRadius | SculptStrength => "✎",
            MaskClear | MaskInvert | MaskSmooth => "◍",
            SelectionTools | SelectSameKind | SelectSameColor | SelectByName => "⛶",
            IsolateToggle => "◎",
            SaveSelectionSet => "💾",
            DropToSurface => "⇓",
            TogglePaintTexture | TogglePaintVertex | PaintDraw | PaintErase | PaintBlur | PaintClone | PaintFill => "🖌",
            PaintNewTexture => "➕",
            PaintFillAll => "▣",
            PaintClearColors => "⟲",
            AddMenu => "➕",
            AddPrim(p) => p.icon(),
            AddCurve(_) => "∿",
            AddText => "¶",
            ConvertToMesh => "▲",
            CurveAddPoint => "➕",
            CurveRemovePoint => "−",
            AddLight(_) => "💡",
            AddCamera | SetActiveCamera | ViewCamera => "🎥",
            AddEmpty => "✚",
            AddArmature | TogglePose => "☠",
            AddBone => "➕",
            ExtrudeBone => "⇧",
            ParentBone | ParentArmature => "»",
            AddIk => "🎯",
            AddShapeKey => "◉",
            AddHumanRig => "👤",
            CreateControls => "🎮",
            AddAnimalRig => "🐾",
            GenerateWalk => "🚶",
            ClearWalk => "⌧",
            SavePoseSlider => "🎚",
            AutoRigStart | AutoRigGenerate => "👤",
            RetargetAnimation => "🔁",
            AssignWeight => "➕",
            RemoveWeight => "➖",
            AddLattice => "▦",
            AddMetaball | ConvertMetaball => "◍",
            AddPencil | New2DAnimation | ToggleDraw | PenDraw | PenFill | PenErase | PenEraseStroke | PencilAddLayer | PencilInsertKey | PencilCopyKey | PencilDeleteKey | PencilClearFrame | PencilToMesh => "✏",
            AddEffect(_) => "◎",
            AddWater(_) => "🌊",
            QuickAnimate(_) => "✨",
            PhysicsPreset(_) => "↓",
            AddTerrain(_) => "▲",
            Geometry => "⚙",
            BakePhysics => "↓",
            CameraShake(_) | ShakeOff => "🎬",
            LookAtSelected => "👁",
            FollowSelected => "→",
            ClearLookFollow => "×",
            AddJoint(_) => "🔗",
            AddForceField(_) => "🌀",
            EnableCloth | EnableSprings | AddSecondaryCollider | BakeSecondary => "≈",
            ClearSimCache => "✖",
            FluidToMesh | FluidToPoints => "💧",
            FrameSelected | FrameAll => "⛶",
            InsertKey => "◆",
            DeleteKey => "◇",
            PlayPause => "▶",
            JumpStart => "⏮",
            JumpEnd => "⏭",
            PrevFrame => "◀",
            NextFrame => "▶",
            ToggleAutoKey => "⏺",
            AddSound | Sounds => "♪",
            RecordVoice => "🎙",
            StopRecording => "■",
            AddVideoPlane => "🎬",
            RenderImage | RenderAnimation => "📷",
            BakeTextures => "🔥",
            RenderGif => "🎞",
            RenderMp4 => "🎥",
            RenderWebm => "🎥",
            RenderQueue => "📷",
            HomeBackground | ClearHomeBackground => "🖼",
            ApplyLook(_) | ToggleLook | LoadPanorama | SaveLook | LookSettings | FixRealism => crate::ui_look::ICON,
            FocusOnSelected => "◎",
            Shortcuts | Help | About | Welcome => "❓",
            PlayIntro => "▶",
            ToggleSimpleUi => "◧",
            ToggleLanguage => "🌐",
            ReportBug => "🐞",
            ToggleStats => "📊",
            ToggleToaster => "🍞",
            CleanView => "⛶",
            ShowAllPanels => "▦",
            FreeMemory => "⌧",
            ScriptEditor | ScriptConsole | Addons | ReloadAddons => "✎",
            RunScript => "▶",
            ShadingWire => "◯",
            ShadingSolid => "⬤",
            ShadingMaterial => "🌕",
            ToggleXray | ToggleOnion => "◐",
            ClearConstraints => "⊡",
            GraphEditor | GraphInterp(_) => "〰",
            GraphFrameAll | GraphFrameSelected => "⛶",
            GraphSelectAll => "⬚",
            GraphDeleteKeys => "🗑",
            GraphAutoHandles => "〰",
            DopeSheet => "▤",
            DopeFrameAll => "⛶",
            DopeSelectAll => "⬚",
            DopeGrab => "↔",
            DopeScale => "⇲",
            DopeDuplicate => "❐",
            AddMarker | DeleteMarker | RenameMarker | PrevMarker | NextMarker => "🔖",
            BindCameraToMarker | UnbindCameraFromMarker => "🎥",
            TogglePreviewRange => "⟲",
            ToggleMotionPaths => "↝",
            ObjectMode => "⬢",
            PieMain | PieMode | PieShading | PieView => "◔",
            Favorites => "★",
            UndoHistory => "🕘",
            ToggleFaceOrientation => "◩",
            ToggleWireOnTop => "▦",
            CycleMatcap => "🔆",
            ToolRuler => "📏",
            ToolAnnotate => "✏",
            ClearAnnotations => "⌧",
            Workspace(w) => w.icon(),
            _ => "•",
        }
    }

    /// The shortcut in use: the user's own if they changed it, else the default.
    pub fn shortcut(self) -> Option<Shortcut> {
        if HAS_CUSTOM.load(Ordering::Relaxed) {
            if let Some(custom) = KEYMAP.read().ok().and_then(|k| k.get(&self.id())) {
                return custom.and_then(|c| combo_to_shortcut(&c));
            }
        }
        self.default_shortcut()
    }

    pub fn default_shortcut(self) -> Option<Shortcut> {
        use Act::*;
        match self {
            New => sc(CTRL, Key::N),
            Open => sc(CTRL, Key::O),
            Save => sc(CTRL, Key::S),
            SaveAs => sc(CTRL_SHIFT, Key::S),
            SaveVersion => sc(CTRL_ALT, Key::S),
            Import => sc(CTRL_SHIFT, Key::I),
            Quit => sc(CTRL, Key::Q),
            Undo => sc(CTRL, Key::Z),
            Redo => sc(CTRL_SHIFT, Key::Z),
            Search => sc(NONE, Key::F3),
            Preferences => sc(CTRL, Key::Comma),
            SelectAll => sc(NONE, Key::A),
            SelectNone => sc(ALT, Key::A),
            SelectInvert => sc(CTRL, Key::I),
            SelectLinked => sc(CTRL, Key::L),
            SelectParent => sc(NONE, Key::OpenBracket),
            SelectChildren => sc(NONE, Key::CloseBracket),
            SelectDescendants => sc(SHIFT, Key::G),
            Duplicate => sc(SHIFT, Key::D),
            DeleteMenu => sc(NONE, Key::X),
            DuplicateLinked => sc(ALT, Key::D),
            Rename => sc(NONE, Key::F2),
            MoveToCollection => sc(NONE, Key::M),
            IsolateToggle => sc(NONE, Key::Slash),
            Hide => sc(NONE, Key::H),
            UnhideAll => sc(ALT, Key::H),
            Join => sc(CTRL, Key::J),
            ApplyTransform => sc(CTRL, Key::A),
            Parent => sc(CTRL, Key::P),
            ClearParent => sc(ALT, Key::P),
            RunScript => sc(ALT, Key::P),
            ClearLocation => sc(ALT, Key::G),
            ClearRotation => sc(ALT, Key::R),
            ClearScale => sc(ALT, Key::S),
            Grab => sc(NONE, Key::G),
            Rotate => sc(NONE, Key::R),
            Scale => sc(NONE, Key::S),
            ToolSelect => sc(NONE, Key::W),
            ToggleEdit => sc(NONE, Key::Tab),
            TogglePose => sc(CTRL, Key::Tab),
            CopyPose => sc(CTRL, Key::C),
            PastePose => sc(CTRL, Key::V),
            PastePoseMirrored => sc(CTRL_SHIFT, Key::V),
            ResetPose => sc(ALT_SHIFT, Key::R),
            ExtrudeBone => sc(NONE, Key::E),
            VertexMode => sc(NONE, Key::Num1),
            EdgeMode => sc(NONE, Key::Num2),
            FaceMode => sc(NONE, Key::Num3),
            SelectEdgeLoop => sc(ALT, Key::L),
            SelectEdgeRing => sc(CTRL_SHIFT, Key::R),
            Extrude => sc(NONE, Key::E),
            Inset => sc(NONE, Key::I),
            Bevel => sc(CTRL, Key::B),
            LoopCut => sc(CTRL, Key::R),
            Knife => sc(NONE, Key::K),
            Connect => sc(NONE, Key::J),
            Dissolve => sc(CTRL, Key::X),
            Group => sc(CTRL, Key::G),
            Ungroup => sc(CTRL_SHIFT, Key::G),
            ToggleSnap => sc(SHIFT, Key::Tab),
            SubdivLevelUp => sc(CTRL, Key::Equals),
            SubdivLevelDown => sc(CTRL, Key::Minus),
            MergeCenter => sc(NONE, Key::M),
            Fill => sc(NONE, Key::F),
            Rip => sc(NONE, Key::V),
            SeparateSelection => sc(NONE, Key::P),
            SlideVertex => sc(SHIFT, Key::V),
            ShrinkFatten => sc(ALT, Key::S),
            ToggleProportional => sc(NONE, Key::O),
            RecalcNormals => sc(SHIFT, Key::N),
            MaterialEditor => sc(ALT, Key::M),
            NodeEditor => sc(ALT, Key::N),
            UvEditor => sc(NONE, Key::U),
            UnwrapSmart => sc(SHIFT, Key::U),
            SculptRemesh => sc(CTRL, Key::R),
            SculptRadius => sc(NONE, Key::F),
            SculptStrength => sc(SHIFT, Key::F),
            ToggleSculpt => sc(NONE, Key::V),
            TogglePaintTexture => sc(NONE, Key::P),
            TogglePaintVertex => sc(SHIFT, Key::P),
            AddMenu => sc(SHIFT, Key::A),
            FrameSelected => sc(NONE, Key::Period),
            FrameAll => sc(NONE, Key::Home),
            ViewFront => sc(NONE, Key::Num1),
            ViewBack => sc(CTRL, Key::Num1),
            ViewRight => sc(NONE, Key::Num3),
            ViewLeft => sc(CTRL, Key::Num3),
            ViewTop => sc(NONE, Key::Num7),
            ViewBottom => sc(CTRL, Key::Num7),
            ViewCamera => sc(NONE, Key::Num0),
            AlignCameraToView => sc(CTRL_ALT, Key::Num0),
            ToggleOrtho => sc(NONE, Key::Num5),
            ToggleXray => sc(ALT, Key::Z),
            CycleShading => sc(SHIFT, Key::Z),
            PieShading => sc(NONE, Key::Z),
            PieView => sc(NONE, Key::Backtick),
            PieMode => sc(CTRL_SHIFT, Key::Tab),
            Favorites => sc(NONE, Key::Q),
            ToggleToolbar => sc(NONE, Key::T),
            ToggleSidebar => sc(NONE, Key::N),
            CleanView => sc(NONE, Key::F11),
            InsertKey => sc(NONE, Key::I),
            DeleteKey => sc(ALT, Key::I),
            PlayPause => sc(NONE, Key::Space),
            JumpStart => sc(SHIFT, Key::ArrowLeft),
            JumpEnd => sc(SHIFT, Key::ArrowRight),
            PrevFrame => sc(NONE, Key::ArrowLeft),
            NextFrame => sc(NONE, Key::ArrowRight),
            PrevKey => sc(NONE, Key::ArrowDown),
            NextKey => sc(NONE, Key::ArrowUp),
            ToggleOnion => sc(SHIFT, Key::O),
            GraphEditor => sc(SHIFT, Key::F6),
            DopeSheet => sc(SHIFT, Key::F12),
            BindCameraToMarker => sc(CTRL, Key::B),
            RenderImage => sc(NONE, Key::F12),
            RenderAnimation => sc(CTRL, Key::F12),
            BakeTextures => sc(CTRL_SHIFT, Key::B),
            Help => sc(NONE, Key::F1),
            Shortcuts => sc(SHIFT, Key::F1),
            _ => None,
        }
    }

    pub fn shortcut_text(self) -> String {
        let Some(s) = self.shortcut() else { return String::new() };
        let mut t = String::new();
        if s.mods.command || s.mods.ctrl {
            t += "Ctrl+";
        }
        if s.mods.shift {
            t += "Shift+";
        }
        if s.mods.alt {
            t += "Alt+";
        }
        t += match s.key {
            Key::Num0 => "0",
            Key::Num1 => "1",
            Key::Num2 => "2",
            Key::Num3 => "3",
            Key::Num5 => "5",
            Key::Num7 => "7",
            Key::Period => ".",
            Key::Comma => ",",
            Key::Slash => "/",
            Key::ArrowLeft => "←",
            Key::ArrowRight => "→",
            Key::ArrowUp => "↑",
            Key::ArrowDown => "↓",
            Key::Backtick => "`",
            k => k.name(),
        };
        t
    }

    /// Can it run right now? Disabled commands are greyed out, never hidden.
    pub fn enabled(self, app: &App) -> bool {
        use Act::*;
        if self == SaveToLibrary { return app.active_object().is_some(); }
        if matches!(self, SculptClayStrips | SculptPinch | SculptCrease | SculptSnakeHook | SculptLayer | SculptScrape | SculptStamp | SculptRemesh | SculptDynamic | MultiresAdd | MultiresLower | MultiresHigher | SculptRadius | SculptStrength) {
            if app.mode != Mode::Sculpt || app.sculpt_stroke.is_some() { return false; }
            let Some(o) = app.active_object() else { return false; };
            if o.mesh().is_none() { return false; }
            return match self {
                SculptRemesh | SculptDynamic => o.multires.levels.is_empty(),
                MultiresAdd => !app.sculpt.dynamic,
                MultiresLower => o.multires.level > 0,
                MultiresHigher => o.multires.level+1 < o.multires.levels.len(),
                _ => true,
            };
        }
        let edit = app.mode == Mode::Edit;
        let pose = app.mode == Mode::Pose;
        // Sculpt and paint modes share the "brush modes" rules below.
        let sculpt = matches!(app.mode, Mode::Sculpt | Mode::Paint | Mode::Draw);
        let has_sel = !app.selection.is_empty();
        let edit_sel = edit && !app.edit_sel.is_empty();
        let arm_edit = edit && app.active_object().is_some_and(|o| o.armature().is_some());
        let mesh_edit = edit && !arm_edit;
        let bone_sel = pose && (!app.pose_sel.is_empty() || app.active_bone.is_some());
        let active_mesh = app.active_object().is_some_and(|o| o.mesh().is_some());
        let active_curve = app.active_object().is_some_and(|o| matches!(o.kind, ObjKind::Curve(_)));
        let active_generated = app.active_object().is_some_and(|o| matches!(o.kind, ObjKind::Curve(_) | ObjKind::Text(_)));
        // Sculpt mode keeps brushes, masks and UV tools; object/edit
        // transforms are disabled while a stroke could be in flight.
        if sculpt {
            return match self {
                UnwrapSeams | UnwrapSlim | UvAutoSeam | UvRelax | UvPack | UvStretch | UvTemplate | MaterialEditor | NodeEditor | UvEditor | UnwrapSmart | UnwrapBox | UnwrapPlanar | UnwrapCylindrical | UnwrapSpherical | UvClear => {
                    app.active_object().is_some_and(|o| o.mesh().is_some())
                }
                RemeshDualContour => app.active_object().is_some_and(|o| o.mesh().is_some() && o.multires.levels.is_empty()),
                ToggleSculpt | SculptDraw | SculptSmooth | SculptGrab | SculptInflate | SculptFlatten | SculptMask | MaskClear | MaskInvert | MaskSmooth => true,
                TogglePaintTexture | TogglePaintVertex | PaintDraw | PaintErase | PaintBlur | PaintClone | PaintFill | PaintNewTexture => true,
                PaintExportPng => crate::paint_tool::has_texture(app),
                PaintFillAll | PaintClearColors => app.active_object().is_some_and(|o| o.mesh().is_some()),
                Duplicate | Delete | DeleteMenu | Hide | Join | ApplyTransform | ApplyLocation | ApplyRotation | ApplyScale | ApplyAllTransforms | OriginToGeometry | OriginToBottom | OriginToCursor | ShadeSmooth | ShadeFlat
                | ApplyModifiers | AddModifier(_) | Boolean(_) | ReducePolygons | Parent | ClearParent | ClearConstraints | SetActiveCamera | ClearLocation | ClearRotation | ClearScale
                | CursorToSelected | SelectionToCursor | Grab | Rotate | Scale | ToolSelect | ToolMove | ToolRotate
                | ToolScale | VertexMode | EdgeMode | FaceMode | Extrude | Inset | Subdivide | SubdivideSmooth | MergeCenter | MergeByDistance
                | Fill | FlipNormals | RecalcNormals | SelectLinked | Bevel | LoopCut | Knife | Connect | Dissolve
                | FillHoles | BridgeEdgeLoops | SelectEdgeLoop | SelectEdgeRing | Group | Ungroup
                | Spin | Screw | Rip | SeparateSelection | SeparateLoose | SlideVertex | ShrinkFatten | FlattenX | FlattenY | FlattenZ | SmoothVertices
                | MarkSeam | ClearSeam | MarkSharp | ClearSharp | ToggleProportional | GroupNew | GroupAssign | GroupRemove | GroupSelect | GroupDeselect
                | SelectParent | SelectChildren | SelectDescendants | MakeSingleUser | AddInstance | Rename | MoveToCollection | NewCollection
                | TogglePose | AddBone | ExtrudeBone | ParentBone
                | CopyPose | PastePose | PastePoseMirrored | ResetPose
                | PaintWeights | WeightAdd | WeightSubtract | WeightSmooth | WeightSet
                | WeightNormalizeAll | WeightLimit4 | WeightSmoothAll | WeightMirrorX
                | SelectSameKind | SelectSameColor | SelectByName | IsolateToggle | SaveSelectionSet | DropToSurface
                | ParentArmature | AddIk | AddShapeKey | AssignWeight | RemoveWeight => false,
                _ => true,
            };
        }
        match self {
            SubdivLevelUp | SubdivLevelDown => !sculpt && active_mesh,
            AddModifier(_) | ReducePolygons => !edit && !sculpt && app.active_object().is_some_and(|o| o.mesh().is_some()),
            Boolean(_) => !edit && !sculpt && app.selection.iter().filter(|&&id| app.scene.get(id).is_some_and(|o| o.mesh().is_some())).count() == 2 && app.active_object().is_some_and(|o| o.mesh().is_some()),
            UnwrapSeams | UnwrapSlim | UvAutoSeam | UvRelax | UvPack | UvStretch | UvTemplate | MaterialEditor | NodeEditor | UvEditor | UnwrapSmart | UnwrapBox | UnwrapPlanar | UnwrapCylindrical | UnwrapSpherical | UvClear | ToggleSculpt | SculptDraw | SculptSmooth | SculptGrab | SculptInflate | SculptFlatten | SculptMask | MaskClear | MaskInvert | MaskSmooth => {
                app.active_object().is_some_and(|o| o.mesh().is_some())
            }
            RemeshDualContour => app.active_object().is_some_and(|o| o.mesh().is_some() && o.multires.levels.is_empty()),
            TogglePaintTexture | TogglePaintVertex => {
                !edit && app.active_object().is_some_and(|o| o.mesh().is_some())
            }
            PaintDraw | PaintErase | PaintBlur | PaintClone | PaintFill | PaintNewTexture | PaintFillAll | PaintClearColors => {
                app.active_object().is_some_and(|o| o.mesh().is_some())
            }
            PaintExportPng => crate::paint_tool::has_texture(app),
            SelectInvert | SelectionTools => true,
            SelectSameKind | SelectSameColor | SaveSelectionSet | DropToSurface => !edit && !pose && has_sel,
            SelectByName => !edit && !pose,
            IsolateToggle => !edit && !pose && (has_sel || !app.scene.isolated_hidden.is_empty()),
            Undo => app.history.can_undo(),
            Redo => app.history.can_redo(),
            Duplicate | Hide | ApplyTransform | ApplyLocation | ApplyRotation | ApplyScale | ApplyAllTransforms | OriginToGeometry | OriginToBottom | OriginToCursor | ShadeSmooth | ShadeFlat | ApplyModifiers | ClearParent | ClearConstraints | ClearAnimation => {
                !edit && !pose && has_sel
            }
            ClearLocation | ClearRotation | ClearScale | InsertKey | DeleteKey => {
                (pose && bone_sel) || (!edit && !pose && has_sel)
            }
            CursorToSelected => {
                if edit {
                    edit_sel
                } else if pose {
                    bone_sel
                } else {
                    has_sel
                }
            }
            SelectionToCursor => {
                if pose {
                    false
                } else if edit {
                    edit_sel
                } else {
                    has_sel
                }
            }
            Delete | DeleteMenu => if edit { edit_sel || !app.edit_edges.is_empty() } else if pose { false } else { has_sel },
            Grab | Rotate | Scale => {
                if edit {
                    edit_sel || !app.edit_edges.is_empty()
                } else if pose {
                    bone_sel
                } else {
                    has_sel
                }
            }
            Join | Parent | Group => !edit && !pose && app.selection.len() >= 2,
            Ungroup => !edit && !pose && app.selection.iter().any(|&id| app.scene.get(id).is_some_and(|o| !o.group.is_empty())),
            Rename => !edit && app.active().is_some(),
            NewCollection => true,
            SelectParent => !edit && app.active_object().is_some_and(|o| o.parent.is_some()),
            SelectChildren | SelectDescendants => !edit && app.active().is_some_and(|id| app.scene.objects.iter().any(|o| o.parent == Some(id))),
            MakeSingleUser => !edit && app.active().is_some_and(|id| app.scene.mesh_users(id) > 1),
            AddInstance => !edit && !app.scene.collections.is_empty(),
            SetActiveCamera => !edit && !pose && app.active_object().is_some_and(|o| matches!(o.kind, atlas_core::scene::ObjKind::Camera(_))),
            ToggleEdit => edit || pose || app.active_object().is_some_and(|o| o.edit_len().is_some() || o.armature().is_some()),
            TogglePose => pose || app.active_object().is_some_and(|o| o.armature().is_some()),
            VertexMode | EdgeMode | FaceMode | SelectLinked | MergeByDistance | RecalcNormals => mesh_edit && active_mesh,
            SelectEdgeLoop | SelectEdgeRing | LoopCut | BridgeEdgeLoops => mesh_edit && active_mesh,
            Bevel | Knife | Connect | Dissolve | FillHoles | SubdivideSmooth => mesh_edit && active_mesh,
            Extrude | Inset | MergeCenter | Fill | FlipNormals | Subdivide => {
                active_mesh && ((mesh_edit && (edit_sel || !app.edit_edges.is_empty())) || (mesh_edit && self == Subdivide))
            }
            AddBone => arm_edit,
            ExtrudeBone => arm_edit && !app.edit_sel.is_empty(),
            ParentBone => arm_edit && app.active_bone.is_some() && app.edit_sel.len() >= 2,
            ParentArmature => {
                !edit && !pose && app.selection.len() >= 2 && app.active_object().is_some_and(|o| o.armature().is_some())
            }
            AddIk => {
                (pose && app.active_bone.is_some()) || (arm_edit && app.edit_sel.len() == 1)
            }
            AddShapeKey => app.active_object().is_some_and(|o| o.mesh().is_some()),
            GenerateWalk | ClearWalk | SavePoseSlider => app.active_armature_id().is_some(),
            AutoRigStart => app.active_object().is_some_and(|o| o.mesh().is_some()),
            AutoRigGenerate => app.rig_ui.auto.markers.is_some(),
            RetargetAnimation => app.active_armature_id().is_some() && app.rig_ui.auto.source.is_some(),
            PaintWeights => app.rig_ui.painting || app.skinned_mesh_for_rig().is_some(),
            WeightAdd | WeightSubtract | WeightSmooth | WeightSet
            | WeightNormalizeAll | WeightLimit4 | WeightSmoothAll | WeightMirrorX => {
                app.skinned_mesh_for_rig().is_some()
            }
            CopyPose | ResetPose => pose && app.active_armature_id().is_some(),
            PastePose | PastePoseMirrored => {
                pose && app.active_armature_id().is_some() && !app.rig_ui.pose_clipboard.bones.is_empty()
            }
            SaveExpression | ApplyExpression => app.active_object().is_some(),
            BakeImportedClip => app.active().is_some_and(|id| app.scene.actions.get(app.rig_ui.clip_index).is_some_and(|a| a.target == Some(id) && a.clip.is_some())),
            AssignWeight | RemoveWeight => {
                mesh_edit && edit_sel && app.rig_ui.weight_bone.is_some() && app.active_object().is_some_and(|o| o.skin.is_some())
            }
            ToggleSnap | ToggleMultiSelect => true,
            Spin | Screw | Rip | SeparateSelection | SlideVertex | ShrinkFatten | FlattenX | FlattenY | FlattenZ | SmoothVertices
            | MarkSeam | ClearSeam | MarkSharp | ClearSharp | GroupAssign | GroupRemove => mesh_edit && active_mesh && edit_sel,
            SeparateLoose | ToggleProportional | GroupNew | GroupSelect | GroupDeselect => mesh_edit && active_mesh,
            BakeTextures => !edit && !pose && app.active_object().is_some_and(|o| o.mesh().is_some()),
            ViewFront | ViewBack | ViewRight | ViewLeft | ViewTop | ViewBottom | ViewCamera | ToggleOrtho => !edit || !matches!(self, ViewFront | ViewRight),
            ConvertToMesh => !edit && !pose && active_generated,
            CurveAddPoint => active_curve,
            CurveRemovePoint => active_curve && app.active_object().is_some_and(|o| matches!(&o.kind, ObjKind::Curve(c) if c.points.len() > 2)),
            AddPrim(_) | AddCurve(_) | AddText | AddLight(_) | AddCamera | AddEmpty | AddArmature | AddMenu | AddLattice | AddMetaball => true,
            ConvertMetaball => !edit && app.active_object().is_some_and(|o| matches!(o.kind, atlas_core::scene::ObjKind::Meta(_))),
            AddPencil | New2DAnimation => true,
            ToggleDraw | PenDraw | PenFill | PenErase | PenEraseStroke | PencilAddLayer | PencilInsertKey | PencilCopyKey | PencilDeleteKey | PencilClearFrame | PencilToMesh => !edit && !pose && app.active_pencil().is_some(),
            AddEffect(_) | AddWater(_) | AddTerrain(_) => !edit,
            QuickAnimate(_) | PhysicsPreset(_) => !edit && !app.selection.is_empty(),
            AddJoint(_) | AddForceField(_) => !edit,
            Geometry => !edit && crate::ui_world::has_settings(app),
            RecordVoice => !app.recorder.busy(),
            StopRecording => app.recorder.busy(),
            FocusOnSelected => app.focus_target().is_some(),
            CameraShake(_) | ShakeOff | ClearLookFollow => !edit && (has_sel || app.scene.active_camera.is_some()),
            LookAtSelected | FollowSelected => {
                !edit && app.scene.active_camera.is_some_and(|c| app.active().is_some_and(|a| a != c))
            }
            GraphFrameAll | GraphSelectAll => crate::graph_editor::has_curves(app),
            DopeGrab | DopeScale | DopeDuplicate | DopeSelectAll | DopeFrameAll => app.scene.objects.iter().any(|o| !o.action.is_empty()),
            DeleteMarker | RenameMarker | UnbindCameraFromMarker => !app.scene.markers.is_empty(),
            PrevMarker | NextMarker => !app.scene.markers.is_empty(),
            GraphFrameSelected | GraphDeleteKeys | GraphAutoHandles | GraphInterp(_) => !app.graph.selected.is_empty(),
            BakePhysics => {
                !edit && app.scene.objects.iter().any(|o| o.physics == atlas_core::physics::BodyKind::Active && o.has_surface())
            }
            EnableCloth => !edit && app.active().and_then(|id| app.scene.get(id)).is_some_and(|o|o.mesh().is_some() && o.skin.is_none() && o.sim.soft.is_none() && o.sim.fluid.is_none()),
            EnableSprings => !edit && app.active().and_then(|id| app.scene.get(id)).is_some_and(|o|o.armature().is_some()),
            AddSecondaryCollider | BakeSecondary => !edit,
            ClearSimCache => !edit && app.scene.objects.iter().any(|o| o.sim.cache.is_some()),
            FluidToMesh | FluidToPoints => !edit && app.active_object().is_some_and(|o| o.fluid_points(app.frame).is_some()),
            _ => true,
        }
    }

    /// Shortcut also depends on the mode (I = inset in Edit, keyframe in Object).
    pub fn shortcut_active(self, app: &App) -> bool {
        use Act::*;
        let edit = app.mode == Mode::Edit;
        let arm_edit = edit && app.active_object().is_some_and(|o| o.armature().is_some());
        match self {
            InsertKey | ViewFront | ViewRight | MoveToCollection | DuplicateLinked => !edit,
            Extrude => edit && !arm_edit,
            ExtrudeBone => arm_edit,
            Inset | VertexMode | EdgeMode | FaceMode | MergeCenter | Fill | RecalcNormals | Rip | SeparateSelection | SlideVertex
            | ShrinkFatten | ToggleProportional => edit && !arm_edit,
            // V is Rip in Edit Mode and Sculpt in Object Mode; Alt+S likewise.
            ToggleSculpt | ClearScale | BindCameraToMarker => !edit,
            Bevel => edit,
            SculptRadius | SculptStrength => app.mode == Mode::Sculpt,
            CopyPose | PastePose | PastePoseMirrored | ResetPose => app.mode == Mode::Pose,
            // Alt+P runs the script while the script window is open, otherwise it clears the parent.
            RunScript => app.script.open,
            ClearParent => !app.script.open,
            SelectInvert => true,
            _ => true,
        }
    }

    pub fn run(self, app: &mut App, ctx: &eframe::egui::Context) {
        use Act::*;
        match self {
            Home => { if app.project_dir().is_some() && app.is_dirty() { app.save(false); } app.ui_state.home_open = true; },
            SaveVersion => app.keep_version_now(),
            Versions => app.ui_state.versions_open = true,
            Library => app.ui_state.library_open = true,
            Downloads => app.ui_state.downloads_open = true,
            Sketchfab => {
                let token = app.prefs.sketchfab_token.clone();
                app.store.open_site(crate::ui_store::Site::Sketchfab, &token);
            }
            Sfmlab => app.store.open_site(crate::ui_store::Site::Sfmlab, ""),
            SaveToLibrary => { if let Some(o) = app.active_object() { app.ui_state.save_to_library_dialog = Some((o.id, o.name.clone())); } },
            ExportBackup => crate::file_dialog::request_backup(app, true),
            BatchBackup => crate::ui_batch_backup::open(app),
            ImportBackup => crate::file_dialog::request_backup(app, false),
            ImportUnity => crate::file_dialog::request_unity(app),
            New => app.ui_state.new_project_dialog = Some(atlas_core::projects::unique_project_name(&crate::platform::projects_dir(), crate::tr("Project"))),
            Open => app.open_dialog(),
            Save => app.save(false),
            SaveAs => app.save(true),
            Import => app.import_dialog(),
            ImportPcf => app.import_pcf_dialog(),
            ExportGlb => app.glb_export_dialog(),
            ExportObj => app.export_dialog("obj"),
            ExportStl => app.export_dialog("stl"),
            // These formats first ask for their options (see panels.rs).
            ExportFbx => app.ui_state.export_for = Some("fbx"),
            ExportUsd => app.ui_state.export_for = Some("usda"),
            ExportUsdz => app.ui_state.export_for = Some("usdz"),
            ExportPly => app.export_dialog("ply"),
            Quit => ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Close),
            Undo => app.undo(),
            Redo => app.redo(),
            Search => {
                app.ui_state.palette = Some(String::new());
                app.ui_state.palette_sel = 0;
                app.ui_state.palette_focus_pending = true;
            }
            Preferences => app.ui_state.prefs_open = true,
            SelectAll => app.select_all(),
            SelectNone => app.select_none(),
            SelectInvert => app.select_invert(),
            SelectionTools => app.ui_state.sel.open = !app.ui_state.sel.open,
            SelectSameKind => app.select_same_kind(),
            SelectSameColor => app.select_same_color(),
            SelectByName => { app.ui_state.sel.open = true; app.ui_state.sel.focus_name = true; }
            IsolateToggle => app.toggle_isolate(),
            SaveSelectionSet => app.save_selection_set(),
            DropToSurface => app.drop_selection_to_surface(),
            MaskSmooth => {
                if let Some(id) = app.active() {
                    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                        m.mask_smooth(1);
                    }
                    app.label("Smooth Sculpt Mask");
                }
            }
            SelectLinked => app.select_linked(),
            SelectParent => app.select_parent(),
            SelectChildren => app.select_children(false),
            SelectDescendants => app.select_children(true),
            MakeSingleUser => app.make_single_user(),
            AddInstance => app.ui_state.col_pick = Some(crate::app::ColPick::Instance),
            Duplicate => app.duplicate(),
            DuplicateLinked => app.duplicate_linked(),
            Delete => app.delete(),
            DeleteMenu => { if app.mode == Mode::Edit { app.delete_menu = true; } else { app.delete(); } },
            Rename => app.start_rename(),
            MoveToCollection => app.ui_state.col_pick = Some(crate::app::ColPick::Move),
            NewCollection => app.new_collection(None, None),
            Hide => app.hide_selected(),
            UnhideAll => app.unhide_all(),
            Join => app.join(),
            ApplyTransform => app.apply_transform(),
            ApplyLocation => app.apply_location(),
            ApplyRotation => app.apply_rotation(),
            ApplyScale => app.apply_scale(),
            ApplyAllTransforms => app.apply_all_transforms(),
            OriginToGeometry => app.origin_to_geometry(),
            OriginToBottom => app.origin_to_bottom(),
            OriginToCursor => app.origin_to_cursor(),
            ShadeSmooth => app.set_smooth(true),
            ShadeFlat => app.set_smooth(false),
            ApplyModifiers => app.apply_modifiers(),
            AddModifier(i) => app.add_modifier(i),
            AddFx => {
                app.fx_ui.browser_open = true;
            }
            NewFx => {
                let src = match app.ui_state.props_tab {
                    crate::app::PropsTab::Material => crate::ui::fx_rack::FxMakerSource::Material,
                    crate::app::PropsTab::Render | crate::app::PropsTab::Scene => {
                        crate::ui::fx_rack::FxMakerSource::Look
                    }
                    _ => crate::ui::fx_rack::FxMakerSource::Modifiers,
                };
                crate::ui::fx_rack::open_maker(app, src);
            }
            CrackOpenFx => app.crack_open_active_fx(),
            Boolean(op) => app.boolean_operation(op),
            ReducePolygons => app.ui_state.props_tab = crate::app::PropsTab::Modifiers,
            Parent => app.parent_to_active(),
            ClearParent => app.clear_parent(),
            ClearConstraints => app.clear_constraints(),
            SetActiveCamera => app.set_active_camera(),
            AlignCameraToView => app.align_camera_to_view(),
            ClearLocation => app.clear_transform(0),
            ClearRotation => app.clear_transform(1),
            ClearScale => app.clear_transform(2),
            CursorToSelected => app.cursor_to_selected(),
            SelectionToCursor => app.selection_to_cursor(),
            CursorToOrigin => app.scene.cursor = atlas_core::glam::Vec3::ZERO,
            Grab => app.start_modal(crate::viewport::XKind::Move, ctx),
            Rotate => app.start_modal(crate::viewport::XKind::Rotate, ctx),
            Scale => app.start_modal(crate::viewport::XKind::Scale, ctx),
            ToolSelect => app.tool = Tool::Select,
            ToolMove => app.tool = Tool::Move,
            ToolRotate => app.tool = Tool::Rotate,
            ToolScale => app.tool = Tool::Scale,
            ToggleEdit => app.toggle_edit(),
            VertexMode => app.set_edit_sel_mode(crate::app::EditSelMode::Vertex),
            EdgeMode => app.set_edit_sel_mode(crate::app::EditSelMode::Edge),
            FaceMode => app.set_edit_sel_mode(crate::app::EditSelMode::Face),
            SelectEdgeLoop => app.select_edge_loop(),
            SelectEdgeRing => app.select_edge_ring(),
            Extrude => app.extrude(ctx),
            Inset => app.edit_op("Inset Faces", |m, sel| *sel = m.inset(sel, 0.25)),
            Bevel => app.bevel_edit(),
            LoopCut => app.loop_cut_edit(),
            Knife => {
                if app.mode == Mode::Edit {
                    if app.sel_mode == crate::app::EditSelMode::Vertex && app.vert_order.len() >= 2 {
                        app.connect_edit();
                    } else {
                        app.knife_active = !app.knife_active;
                        if app.knife_active {
                            app.toast(crate::tr("Knife: cut across chosen vertices or drag a line"));
                        }
                    }
                }
            }
            Connect => app.connect_edit(),
            Dissolve => app.dissolve_edit(),
            FillHoles => app.fill_holes_edit(),
            BridgeEdgeLoops => app.bridge_edit(),
            Subdivide => app.subdivide_edit(),
            SubdivideSmooth => app.subdivide_smooth_edit(),
            SubdivLevelUp => app.subdiv_level_step(1),
            SubdivLevelDown => app.subdiv_level_step(-1),
            Group => app.group_selection(),
            Ungroup => app.ungroup_selection(),
            ToggleSnap => app.toggle_snap(),
            ToggleMultiSelect => app.toggle_multi_select(),
            MergeCenter => app.edit_op("Merge at Center", |m, sel| {
                *sel = m.merge_at_center(sel).into_iter().collect();
            }),
            MergeByDistance => {
                let mut n = 0;
                app.edit_op("Merge by Distance", |m, sel| {
                    n = m.merge_by_distance(0.0001);
                    sel.clear();
                });
                app.toast(format!("{} {}", n, crate::tr("vertices removed")));
            }
            Fill => app.edit_op("Fill (Make Face)", |m, sel| {
                m.fill(sel);
            }),
            FlipNormals => app.edit_op("Flip Normals", |m, sel| m.flip_faces(sel)),
            RecalcNormals => app.recalc_normals(),
            Spin => app.open_spin(false),
            Screw => app.open_spin(true),
            Rip => app.rip_edit(ctx),
            SeparateSelection => app.separate(false),
            SeparateLoose => app.separate(true),
            SlideVertex => app.start_special(crate::mesh_tools::XOp::Slide, ctx),
            ShrinkFatten => app.start_special(crate::mesh_tools::XOp::Fatten, ctx),
            FlattenX => app.flatten_edit(AlignAxis::X),
            FlattenY => app.flatten_edit(AlignAxis::Y),
            FlattenZ => app.flatten_edit(AlignAxis::Z),
            SmoothVertices => app.smooth_edit(),
            MarkSeam => app.mark_edit(true, true),
            ClearSeam => app.mark_edit(true, false),
            MarkSharp => app.mark_edit(false, true),
            ClearSharp => app.mark_edit(false, false),
            ToggleProportional => app.mt.prop_on = !app.mt.prop_on,
            GroupNew => app.group_new(),
            GroupAssign => app.group_assign(),
            GroupRemove => app.group_remove(),
            GroupSelect => app.group_select(true),
            GroupDeselect => app.group_select(false),
            CartoonPreset | AnimePreset | PosterPreset => {
                let style = match self { CartoonPreset => 1, AnimePreset => 2, _ => 3 };
                for id in app.selection.clone() {
                    if let Some(o) = app.scene.get_mut(id) {
                        o.material.toon_style = atlas_core::scene::ToonStyle::preset(style);
                    }
                }
                app.label("Material");
            },
            MaterialEditor => { app.material_editor.open = !app.material_editor.open; },
            NodeEditor => { app.node_editor.open = !app.node_editor.open; app.node_editor.fit = true; },
            UvEditor => app.uv_open = !app.uv_open,
            UnwrapSmart => crate::ui_uv::unwrap(app, crate::ui_uv::UnwrapKind::Smart),
            UnwrapBox => crate::ui_uv::unwrap(app, crate::ui_uv::UnwrapKind::Box),
            UnwrapPlanar => crate::ui_uv::unwrap(app, crate::ui_uv::UnwrapKind::Planar),
            UnwrapCylindrical => crate::ui_uv::unwrap(app, crate::ui_uv::UnwrapKind::Cylindrical),
            UnwrapSpherical => crate::ui_uv::unwrap(app, crate::ui_uv::UnwrapKind::Spherical),
            UnwrapSeams | UnwrapSlim | UvAutoSeam | UvRelax | UvPack => crate::ui_uv::advanced(app, self),
            UvStretch => { app.uv_stretch = !app.uv_stretch; app.uv_open = true; },
            UvTemplate => crate::file_dialog::request_uv_template(app),
            UvClear => {
                if let Some(id) = app.active() {
                    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                        m.clear_uvs();
                    }
                    app.label("Clear UVs");
                    app.uv_sel.clear();
                }
            }
            ToggleSculpt => app.toggle_sculpt(),
            SculptDraw => app.set_brush(atlas_core::sculpt::Brush::Draw),
            SculptSmooth => app.set_brush(atlas_core::sculpt::Brush::Smooth),
            SculptGrab => app.set_brush(atlas_core::sculpt::Brush::Grab),
            SculptInflate => app.set_brush(atlas_core::sculpt::Brush::Inflate),
            SculptFlatten => app.set_brush(atlas_core::sculpt::Brush::Flatten),
            SculptMask => app.set_brush(atlas_core::sculpt::Brush::Mask),
            SculptClayStrips => app.set_brush(atlas_core::sculpt::Brush::ClayStrips),
            SculptPinch => app.set_brush(atlas_core::sculpt::Brush::Pinch),
            SculptCrease => app.set_brush(atlas_core::sculpt::Brush::Crease),
            SculptSnakeHook => app.set_brush(atlas_core::sculpt::Brush::SnakeHook),
            SculptLayer => app.set_brush(atlas_core::sculpt::Brush::Layer),
            SculptScrape => app.set_brush(atlas_core::sculpt::Brush::Scrape),
            SculptStamp => app.set_brush(atlas_core::sculpt::Brush::Stamp),
            SculptRemesh | MultiresAdd | MultiresLower | MultiresHigher => crate::sculpt_tool::topology_action(app, self),
            RemeshDualContour => app.remesh_dual_contour_active(),
            SculptDynamic => app.sculpt.dynamic = !app.sculpt.dynamic,
            SculptRadius | SculptStrength => {
                let strength = self == SculptStrength;
                app.sculpt.adjust = Some((strength, ctx.input(|i| i.pointer.latest_pos().map_or(0.0, |p| p.x)), if strength { app.sculpt.strength } else { app.sculpt.radius }));
            }

            MaskClear => {
                if let Some(id) = app.active() {
                    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                        m.mask_clear();
                    }
                    app.label("Clear Sculpt Mask");
                }
            }
            MaskInvert => {
                if let Some(id) = app.active() {
                    if let Some(m) = app.scene.get_mut(id).and_then(|o| o.mesh_mut()) {
                        m.mask_invert();
                    }
                    app.label("Invert Sculpt Mask");
                }
            }
            TogglePaintTexture => app.toggle_paint(crate::paint_tool::PaintTarget::Texture),
            TogglePaintVertex => app.toggle_paint(crate::paint_tool::PaintTarget::Vertex),
            PaintDraw => app.set_paint_brush(atlas_core::paint::PaintBrush::Draw),
            PaintErase => app.set_paint_brush(atlas_core::paint::PaintBrush::Erase),
            PaintBlur => app.set_paint_brush(atlas_core::paint::PaintBrush::Blur),
            PaintClone => app.set_paint_brush(atlas_core::paint::PaintBrush::Clone),
            PaintFill => app.set_paint_brush(atlas_core::paint::PaintBrush::Fill),
            PaintNewTexture => {
                if app.mode != Mode::Paint {
                    app.toggle_paint(crate::paint_tool::PaintTarget::Texture);
                }
                if let Some(id) = app.active() {
                    crate::paint_tool::new_texture(app, id);
                }
            }
            PaintExportPng => app.export_dialog("png"),
            PaintFillAll => crate::paint_tool::fill_all_vertices(app),
            PaintClearColors => crate::paint_tool::clear_vertex_colors(app),
            AddMenu => app.ui_state.add_menu_at = ctx.pointer_latest_pos().or(Some(ctx.content_rect().center())),
            AddPrim(p) => app.add_primitive(p),
            AddCurve(p) => app.add_curve(p),
            AddText => app.add_text(),
            ConvertToMesh => app.convert_to_mesh(),
            CurveAddPoint => app.curve_add_point(),
            CurveRemovePoint => app.curve_remove_point(),
            AddLight(k) => app.add_light(k),
            AddCamera => app.add_camera(),
            AddEmpty => app.add_empty(),
            AddArmature => app.add_armature(),
            TogglePose => app.toggle_pose(),
            AddBone => app.add_bone(),
            ExtrudeBone => app.extrude_bone(),
            ParentBone => app.parent_bone_to_active(),
            ParentArmature => app.parent_selection_to_armature(),
            AddIk => app.add_ik(),
            AddShapeKey => app.add_shape_key(),
            AddHumanRig => app.add_human_rig(),
            CreateControls => app.create_controls(),
            AddAnimalRig => app.add_animal_rig(),
            AutoRigStart => app.auto_rig_start(),
            AutoRigGenerate => app.auto_rig_generate(),
            RetargetAnimation => app.retarget_animation(),
            GenerateWalk => app.generate_walk(),
            ClearWalk => app.clear_walk(),
            SavePoseSlider => app.save_pose_slider(),
            PaintWeights => app.toggle_weight_paint(),
            WeightAdd => app.rig_ui.brush = atlas_core::weights::Brush::Add,
            WeightSubtract => app.rig_ui.brush = atlas_core::weights::Brush::Subtract,
            WeightSmooth => app.rig_ui.brush = atlas_core::weights::Brush::Smooth,
            WeightSet => app.rig_ui.brush = atlas_core::weights::Brush::Set,
            WeightNormalizeAll => app.weight_normalize_all(),
            WeightLimit4 => app.weight_limit_4(),
            WeightSmoothAll => app.weight_smooth_all(),
            WeightMirrorX => app.weight_mirror_x(),
            CopyPose => app.copy_pose(),
            PastePose => app.paste_pose(false),
            PastePoseMirrored => app.paste_pose(true),
            ResetPose => app.reset_pose(),
            SaveExpression => { if let Some(id) = app.active() { let name = app.rig_ui.expression_name.clone(); if app.scene.capture_expression(id, &name) { app.label("Save Facial Expression"); app.commit(); } } },
            ApplyExpression => { if let Some(id) = app.active() { if let Some(e) = app.scene.get(id).and_then(|o| o.expressions.get(app.rig_ui.expression_index)).cloned() { let missing = app.scene.apply_expression(id, &e); if !missing.is_empty() { app.toast(format!("{}: {}", tr("Unmatched channels"), missing.join(", "))); } app.label("Apply Facial Expression"); app.commit(); } } },
            BakeImportedClip => { if let Some(id) = app.active() { if let Some(new) = app.scene.bake_imported_clip(id, app.rig_ui.clip_index) { app.select_only(new); app.label("Bake Imported Clip to New Copy"); app.commit(); } } },
            AssignWeight => app.assign_weight(true),
            RemoveWeight => app.assign_weight(false),
            AddLattice => app.add_lattice(),
            AddMetaball => app.add_metaball(),
            ConvertMetaball => app.convert_metaball(),
            AddPencil => app.add_pencil(),
            New2DAnimation => app.new_2d_animation(),
            ToggleDraw => app.toggle_draw(),
            PenDraw => app.set_pen_tool(crate::pencil_tool::PenTool::Draw),
            PenFill => app.set_pen_tool(crate::pencil_tool::PenTool::Fill),
            PenErase => app.set_pen_tool(crate::pencil_tool::PenTool::Erase),
            PenEraseStroke => app.set_pen_tool(crate::pencil_tool::PenTool::EraseStroke),
            PencilAddLayer => app.pencil_add_layer(),
            PencilInsertKey => app.pencil_insert_key(false),
            PencilCopyKey => app.pencil_insert_key(true),
            PencilDeleteKey => app.pencil_delete_key(),
            PencilClearFrame => app.pencil_clear_frame(),
            PencilToMesh => app.pencil_to_mesh(),
            AddEffect(p) => app.add_effect(p),
            QuickAnimate(a) => app.quick_animate(a),
            PhysicsPreset(p) => app.physics_preset(p),
            AddJoint(k) => app.add_joint(k),
            AddForceField(k) => app.add_force_field(k),
            AddWater(p) => app.add_water(p),
            AddTerrain(p) => app.add_terrain(p),
            Geometry => app.ui_state.geo_open = !app.ui_state.geo_open,
            FrameSelected => app.frame_selected(),
            FrameAll => app.frame_all(),
            ViewFront => app.set_view(-90.0, 0.0),
            ViewBack => app.set_view(90.0, 0.0),
            ViewRight => app.set_view(0.0, 0.0),
            ViewLeft => app.set_view(180.0, 0.0),
            ViewTop => app.set_view(-90.0, 90.0),
            ViewBottom => app.set_view(-90.0, -90.0),
            ViewCamera => app.camera_view = !app.camera_view && app.scene.active_camera.is_some(),
            ToggleOrtho => {
                app.camera_view = false;
                app.view.ortho = !app.view.ortho
            }
            ToggleFrameThirds => app.scene.frame_guides.thirds = !app.scene.frame_guides.thirds,
            ToggleSafeZone => app.scene.frame_guides.safe = !app.scene.frame_guides.safe,
            ToggleXray => app.xray = !app.xray,
            ShadingWire => app.shading = crate::render::Shading::Wireframe,
            ShadingSolid => app.shading = crate::render::Shading::Solid,
            ShadingMaterial => app.shading = crate::render::Shading::Material,
            CycleShading => {
                use crate::render::Shading::*;
                app.shading = match app.shading {
                    Wireframe => Solid,
                    Solid => Material,
                    Material => Wireframe,
                }
            }
            ToggleToolbar => app.prefs.show_toolbar = !app.prefs.show_toolbar,
            ToggleSidebar => app.prefs.show_sidebar = !app.prefs.show_sidebar,
            ToggleTimeline => {
                let next = !app.prefs.adaptive_timeline;
                app.prefs.show_timeline = next;
                app.prefs.adaptive_timeline = next;
            }
            ToggleStatusBar => app.prefs.show_status = !app.prefs.show_status,
            CleanView => app.clean_view = !app.clean_view,
            ShowAllPanels => {
                app.clean_view = false;
                app.prefs.show_toolbar = true;
                app.prefs.show_sidebar = true;
                app.prefs.show_timeline = true;
                app.prefs.adaptive_timeline = true;
                app.prefs.show_status = true;
            }
            InsertKey => app.insert_key(),
            DeleteKey => app.delete_key(),
            SaveAction => { if let Some(id) = app.active() { app.scene.save_action(id); app.commit(); } },
            AddAction => { if let Some(id) = app.active() { app.scene.add_strip(id, 0, app.frame); app.scene.apply_animation(app.frame); app.commit(); } },
            BakeActions => { if let Some(id) = app.active() { app.scene.bake_strips(id); app.scene.apply_animation(app.frame); app.commit(); } },
            AttachHere | ReleaseHere | BakeAttachments | GenerateLipSync => crate::ui_attachments::run(app, self),
            ClearAnimation => app.clear_animation(),
            ToggleOnion => app.prefs.onion.enabled = !app.prefs.onion.enabled,
            GraphEditor => {
                app.graph.open = !app.graph.open;
                app.dope.open = false;
            }
            DopeSheet => {
                if app.dope.open && !app.graph.open { app.dope.open = false } else { crate::dopesheet::open(app) }
            }
            DopeFrameAll => { crate::dopesheet::open(app); crate::dopesheet::frame_all(app) }
            DopeSelectAll => crate::dopesheet::select_all(app),
            DopeGrab => crate::dopesheet::begin(app, crate::dopesheet::Op::Grab),
            DopeScale => crate::dopesheet::begin(app, crate::dopesheet::Op::Scale),
            DopeDuplicate => crate::dopesheet::begin(app, crate::dopesheet::Op::Duplicate),
            AddMarker => crate::dopesheet::add_marker(app),
            DeleteMarker => crate::dopesheet::delete_marker(app),
            RenameMarker => { if app.dope.marker.is_none() { crate::dopesheet::add_marker(app); } app.dope.rename = true }
            BindCameraToMarker => crate::dopesheet::bind_camera(app),
            UnbindCameraFromMarker => crate::dopesheet::unbind_camera(app),
            PrevMarker => crate::dopesheet::jump_marker(app, false),
            NextMarker => crate::dopesheet::jump_marker(app, true),
            TogglePreviewRange => crate::dopesheet::toggle_preview_range(app),
            ToggleMotionPaths => app.dope.paths = !app.dope.paths,
            GraphFrameAll => crate::graph_editor::frame_all(app),
            GraphFrameSelected => crate::graph_editor::frame_selected(app),
            GraphSelectAll => crate::graph_editor::select_all(app),
            GraphDeleteKeys => crate::graph_editor::delete_selected(app),
            GraphAutoHandles => crate::graph_editor::auto_handles(app),
            GraphInterp(i) => crate::graph_editor::set_interp(app, i),
            BakePhysics => app.bake_physics(),
            EnableCloth | EnableSprings | AddSecondaryCollider | BakeSecondary => app.secondary_command(self),
            ClearSimCache => app.clear_sim_cache(),
            FluidToMesh => app.fluid_to_mesh(false),
            FluidToPoints => app.fluid_to_mesh(true),
            CameraShake(s) => app.set_shake(Some(s)),
            ShakeOff => app.set_shake(None),
            LookAtSelected => app.camera_rig_to_active(false),
            FollowSelected => app.camera_rig_to_active(true),
            ClearLookFollow => app.clear_look_follow(),
            PlayPause => app.playing = !app.playing,
            JumpStart => app.set_frame(app.scene.playback_range().0 as f32),
            JumpEnd => app.set_frame(app.scene.playback_range().1 as f32),
            PrevFrame => app.set_frame(app.frame.round() - 1.0),
            NextFrame => app.set_frame(app.frame.round() + 1.0),
            PrevKey => app.jump_key(false),
            NextKey => app.jump_key(true),
            ToggleAutoKey => app.auto_key = !app.auto_key,
            AddSound => app.add_sound_dialog(),
            RecordVoice => app.start_voice_recording(),
            StopRecording => app.stop_voice_recording(),
            Sounds => app.ui_state.sounds_open = true,
            AddVideoPlane => app.add_video_plane_dialog(),
            RenderImage => app.start_render(false),
            RenderTransparentPng => app.start_render_transparent_png(),
            RenderTurntable => app.start_render_turntable(),
            BakeTextures => crate::ui_bake::open(app),
            RenderAnimation => app.start_render(true),
            RenderGif => app.start_render_gif(),
            RenderMp4 => app.start_render_mp4(),
            RenderWebm => app.start_render_webm(),
            RenderQueue => app.rq.open = true,
            ApplyLook(p) => app.apply_look(p),
            ToggleLook => app.toggle_look(),
            LoadPanorama => crate::file_dialog::request_panorama(app),
            HomeBackground => crate::file_dialog::request_home_background(app),
            ClearHomeBackground => {
                if !app.prefs.home_bg.is_empty() {
                    let _ = std::fs::remove_file(&app.prefs.home_bg);
                    app.prefs.home_bg.clear();
                }
            }
            SaveLook => crate::ui_look::ask_save(app, ctx),
            LookSettings => crate::ui_look::open_settings(app),
            FixRealism => app.fix_realism(None),
            FocusOnSelected => app.focus_on_selected(),
            Shortcuts => {
                app.ui_state.help_open = true;
                app.ui_state.help_tab = 1;
            }
            Help => {
                app.ui_state.help_open = true;
                app.ui_state.help_tab = 0;
            }
            ToggleSimpleUi => app.prefs.simple_ui = !app.prefs.simple_ui,
            About => app.ui_state.about_open = true,
            Welcome => Act::Home.run(app, ctx),
            PlayIntro => app.intro.replay(),
            ScriptEditor => crate::ui_script::open_editor(app, false),
            ScriptConsole => crate::ui_script::open_editor(app, true),
            RunScript => crate::ui_script::run_editor(app),
            Addons => app.ui_state.prefs_open = true,
            ReloadAddons => {
                crate::ui_script::reload(app);
                app.toast(format!("{} {}", app.script.addons.len(), crate::tr("add-ons found")));
            }
            ToggleLanguage => {
                let next = app.prefs.lang.next();
                app.prefs.lang = next;
                atlas_core::i18n::set_lang(next);
                app.prefs_dirty = true;
            }
            ReportBug => app.open_bug_report(ctx),
            ToggleStats => app.prefs.show_stats = !app.prefs.show_stats,
            ToggleToaster => {
                use atlas_core::perf::Profile;
                let on = app.prefs.quality == Some(Profile::Toaster);
                app.prefs.quality_auto = false;
                crate::stability::apply_profile(app, if on { Profile::Balanced } else { Profile::Toaster });
                app.toast(tr(if on { "Toaster mode off." } else { "Toaster mode on: lower resolution and effects in the view, no shadows, small textures and 30 FPS. The final render keeps full quality." }));
            }
            FreeMemory => {
                crate::stability::free_memory(app, ctx);
                app.toast(tr("Memory freed. Your work was auto-saved."));
            },
            ObjectMode => app.set_object_mode(),
            PieMain => crate::ux::open_pie(app, ctx, crate::ux::PieKind::Main, None),
            PieMode => crate::ux::open_pie(app, ctx, crate::ux::PieKind::Mode, None),
            PieShading => crate::ux::open_pie(app, ctx, crate::ux::PieKind::Shading, None),
            PieView => crate::ux::open_pie(app, ctx, crate::ux::PieKind::View, None),
            Favorites => app.ui_state.ux.favorites_at = Some(crate::ux::popup_pos(app, ctx)),
            UndoHistory => app.ui_state.ux.history_open = true,
            ToggleFaceOrientation => app.prefs.overlays.face_orientation ^= true,
            ToggleWireOnTop => app.prefs.overlays.wire_on_top ^= true,
            CycleMatcap => {
                app.prefs.overlays.next_matcap();
                app.shading = crate::render::Shading::Solid;
                let name = app.prefs.overlays.matcap_name();
                app.toast(format!("{}: {}", crate::tr("Matcap"), crate::tr(name)));
            }
            ToolRuler => crate::ux::toggle_tool(app, crate::ux::DrawTool::Ruler),
            ToolAnnotate => crate::ux::toggle_tool(app, crate::ux::DrawTool::Annotate),
            ClearAnnotations => crate::ux::clear_marks(app),
            Workspace(w) => crate::ux::apply_workspace(app, w),
        }
    }
}

static KEYMAP: RwLock<Keymap> = RwLock::new(Keymap { overrides: std::collections::BTreeMap::new() });
static HAS_CUSTOM: AtomicBool = AtomicBool::new(false);

/// Make `keymap` (from the preferences) the one the shortcuts follow.
pub fn set_keymap(keymap: &Keymap) {
    HAS_CUSTOM.store(!keymap.is_empty(), Ordering::Relaxed);
    if let Ok(mut k) = KEYMAP.write() {
        *k = keymap.clone();
    }
}

pub fn combo_to_shortcut(c: &Combo) -> Option<Shortcut> {
    let key = Key::from_name(&c.key)?;
    let mods = Modifiers { alt: c.alt, ctrl: false, shift: c.shift, mac_cmd: false, command: c.ctrl };
    Some(Shortcut { mods, key })
}

pub fn shortcut_to_combo(s: &Shortcut) -> Combo {
    Combo::new(s.mods.command || s.mods.ctrl, s.mods.shift, s.mods.alt, s.key.name())
}

/// Run shortcuts for this frame (skipped while typing in a text field).
pub fn handle_shortcuts(app: &mut App, ctx: &eframe::egui::Context) {
    crate::ux::tab_hold_step(app, ctx);
    if ctx.input(|i| i.key_pressed(Key::Q)) { eprintln!("DBG q: kb={} x={} pal={} blocked={}", ctx.egui_wants_keyboard_input(), app.xform.is_some(), app.ui_state.palette.is_some(), crate::ux::shortcuts_blocked(app, ctx)); }
    if ctx.egui_wants_keyboard_input() || app.xform.is_some() || app.ui_state.palette.is_some() || crate::ux::shortcuts_blocked(app, ctx) {
        return;
    }
    if crate::dopesheet::keys(app, ctx) {
        return;
    }
    let mut acts: Vec<Act> = Act::all().into_iter().filter(|a| a.shortcut().is_some()).collect();
    // Check combos with more modifiers first (Shift+D before D).
    acts.sort_by_key(|a| {
        let m = a.shortcut().unwrap().mods;
        std::cmp::Reverse(m.shift as u8 + m.alt as u8 + (m.command || m.ctrl) as u8)
    });
    for a in acts {
        if !a.shortcut_active(app) || !a.enabled(app) {
            continue;
        }
        let s = a.shortcut().unwrap();
        if ctx.input_mut(|i| i.consume_key(s.mods, s.key)) {
            if a == Act::ToggleEdit {
                // Tap: Edit Mode. Hold: the Mode pie menu.
                crate::ux::start_tab_hold(app, ctx, s.key);
            } else {
                a.run(app, ctx);
                crate::ux::after_shortcut(app, a, s.key);
            }
            break;
        }
    }
}
