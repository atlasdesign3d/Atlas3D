//! `.atlas-fx` Dual-Plane Plugin, Macro & Pre-Made Effects Architecture
//! ("Sesh Surface, Septabee Ceiling").
//!
//! Unifies ATLAS 3D's four native engines (material/geometry `NodeGraph`,
//! `Modifier` stack, `Look` / `ScreenFilter` post-processing, and sandboxed
//! Rhai generators) under one portable, 100% dogfooded JSON package format.

use crate::look::{Look, Tonemap};
use crate::modifiers::{ModKind, Modifier};
use crate::nodes::{Domain, NodeGraph, NodeKind};
use crate::scene::Material;
use crate::screen_fx::FilterKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

/// Current `.atlas-fx` package schema version.
pub const FX_FORMAT_VERSION: u32 = 1;

fn default_format_version() -> u32 {
    FX_FORMAT_VERSION
}

fn default_one() -> f32 {
    1.0
}

fn default_true() -> bool {
    true
}

fn default_knob_val() -> [f32; 4] {
    [0.5, 0.0, 0.0, 1.0]
}

/// High-level category of an `.atlas-fx` package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FxCategory {
    #[default]
    Surface,
    Geometry,
    PostFx,
    Generator,
    Composite,
}

impl FxCategory {
    pub const ALL: [FxCategory; 5] = [
        FxCategory::Surface,
        FxCategory::Geometry,
        FxCategory::PostFx,
        FxCategory::Generator,
        FxCategory::Composite,
    ];

    pub const BROWSER_TABS: [FxCategory; 4] = [
        FxCategory::Surface,
        FxCategory::Geometry,
        FxCategory::PostFx,
        FxCategory::Generator,
    ];

    pub fn name(self) -> &'static str {
        match self {
            FxCategory::Surface => "Surface",
            FxCategory::Geometry => "Geometry",
            FxCategory::PostFx => "Look",
            FxCategory::Generator => "Generator",
            FxCategory::Composite => "Composite",
        }
    }
}

/// Control kind rendered on an FX card for an [`ExposedKnob`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum KnobKind {
    #[default]
    Float,
    Int,
    ColorRgb,
    Toggle,
    Choice(Vec<String>),
}

/// Destination parameter driven by a [`KnobBinding`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum BindingTarget {
    NodeInput { node_id: u32, sock: u32 },
    ModifierField { mod_index: usize, field: String },
    LookField { field: String },
    MaterialField { field: String },
    RhaiVar { name: String },
}

/// One-to-many mapping from a knob to a target parameter with power-curve remap.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KnobBinding {
    pub target: BindingTarget,
    pub out_min: f32,
    pub out_max: f32,
    #[serde(default = "default_one")]
    pub curve: f32,
}

impl KnobBinding {
    pub fn new(target: BindingTarget, out_min: f32, out_max: f32) -> Self {
        Self { target, out_min, out_max, curve: 1.0 }
    }

    pub fn curved(target: BindingTarget, out_min: f32, out_max: f32, curve: f32) -> Self {
        Self { target, out_min, out_max, curve }
    }
}

/// Curated user-facing knob exposed on an FX card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExposedKnob {
    pub id: String,
    pub label: String,
    pub kind: KnobKind,
    pub default: [f32; 4],
    pub soft_min: f32,
    pub soft_max: f32,
    pub hard_min: Option<f32>,
    pub hard_max: Option<f32>,
    pub allow_unclamped: bool,
    pub featured: bool,
    pub bindings: Vec<KnobBinding>,
}

impl Default for ExposedKnob {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            kind: KnobKind::Float,
            default: default_knob_val(),
            soft_min: 0.0,
            soft_max: 1.0,
            hard_min: None,
            hard_max: None,
            allow_unclamped: true,
            featured: true,
            bindings: Vec::new(),
        }
    }
}

impl ExposedKnob {
    pub fn float(
        id: &str,
        label: &str,
        default: f32,
        soft_min: f32,
        soft_max: f32,
        bindings: Vec<KnobBinding>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind: KnobKind::Float,
            default: [default, 0.0, 0.0, 1.0],
            soft_min,
            soft_max,
            hard_min: None,
            hard_max: None,
            allow_unclamped: true,
            featured: true,
            bindings,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn int(
        id: &str,
        label: &str,
        default: i32,
        soft_min: i32,
        soft_max: i32,
        hard_min: i32,
        hard_max: i32,
        bindings: Vec<KnobBinding>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind: KnobKind::Int,
            default: [default as f32, 0.0, 0.0, 1.0],
            soft_min: soft_min as f32,
            soft_max: soft_max as f32,
            hard_min: Some(hard_min as f32),
            hard_max: Some(hard_max as f32),
            allow_unclamped: true,
            featured: true,
            bindings,
        }
    }

    pub fn color(id: &str, label: &str, rgb: [f32; 3], bindings: Vec<KnobBinding>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind: KnobKind::ColorRgb,
            default: [rgb[0], rgb[1], rgb[2], 1.0],
            soft_min: 0.0,
            soft_max: 1.0,
            hard_min: Some(0.0),
            hard_max: Some(1.0),
            allow_unclamped: false,
            featured: true,
            bindings,
        }
    }

    pub fn toggle(id: &str, label: &str, on: bool, bindings: Vec<KnobBinding>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind: KnobKind::Toggle,
            default: [if on { 1.0 } else { 0.0 }, 0.0, 0.0, 1.0],
            soft_min: 0.0,
            soft_max: 1.0,
            hard_min: Some(0.0),
            hard_max: Some(1.0),
            allow_unclamped: false,
            featured: true,
            bindings,
        }
    }

    pub fn with_hard(mut self, lo: f32, hi: f32) -> Self {
        self.hard_min = Some(lo);
        self.hard_max = Some(hi);
        self
    }

    pub fn advanced(mut self) -> Self {
        self.featured = false;
        self
    }
}

/// Declarative optional overrides over [`crate::look::Look`] and
/// [`crate::screen_fx::ScreenFilter`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LookPatch {
    pub enabled: Option<bool>,
    pub tonemap: Option<Tonemap>,
    pub exposure: Option<f32>,
    pub contrast: Option<f32>,
    pub saturation: Option<f32>,
    pub warmth: Option<f32>,
    pub temperature: Option<f32>,
    pub bloom: Option<bool>,
    pub bloom_intensity: Option<f32>,
    pub bloom_threshold: Option<f32>,
    pub bloom_radius: Option<f32>,
    pub vignette: Option<bool>,
    pub vignette_amount: Option<f32>,
    pub vignette_size: Option<f32>,
    pub grain: Option<bool>,
    pub grain_amount: Option<f32>,
    pub chroma: Option<bool>,
    pub chroma_amount: Option<f32>,
    pub fog: Option<bool>,
    pub fog_world_color: Option<bool>,
    pub fog_color: Option<[f32; 3]>,
    pub fog_density: Option<f32>,
    pub fog_start: Option<f32>,
    pub volumetric: Option<bool>,
    pub volumetric_density: Option<f32>,
    pub screen_filter: Option<FilterKind>,
    pub screen_amount: Option<f32>,
    pub screen_size: Option<f32>,
    pub screen_shadow: Option<[f32; 3]>,
    pub screen_highlight: Option<[f32; 3]>,
}

impl LookPatch {
    /// Snapshot the current [`Look`] state into a declarative [`LookPatch`].
    pub fn from_look(look: &Look) -> Self {
        Self {
            enabled: Some(true),
            tonemap: Some(look.tonemap),
            exposure: Some(look.exposure),
            contrast: Some(look.contrast),
            saturation: Some(look.saturation),
            warmth: Some(look.warmth),
            temperature: Some(look.temperature),
            bloom: Some(look.bloom),
            bloom_intensity: Some(look.bloom_intensity),
            bloom_threshold: Some(look.bloom_threshold),
            bloom_radius: Some(look.bloom_radius),
            vignette: Some(look.vignette),
            vignette_amount: Some(look.vignette_amount),
            vignette_size: Some(look.vignette_size),
            grain: Some(look.grain),
            grain_amount: Some(look.grain_amount),
            chroma: Some(look.chroma),
            chroma_amount: Some(look.chroma_amount),
            fog: Some(look.fog),
            fog_world_color: Some(look.fog_world_color),
            fog_color: Some(look.fog_color),
            fog_density: Some(look.fog_density),
            fog_start: Some(look.fog_start),
            volumetric: Some(look.volumetric),
            volumetric_density: Some(look.volumetric_density),
            screen_filter: Some(look.screen.kind),
            screen_amount: Some(look.screen.amount),
            screen_size: Some(look.screen.size),
            screen_shadow: Some(look.screen.shadow),
            screen_highlight: Some(look.screen.highlight),
        }
    }

    pub fn apply_to(&self, look: &mut Look) {
        if let Some(v) = self.enabled {
            look.enabled = v;
        }
        if let Some(v) = self.tonemap {
            look.tonemap = v;
        }
        if let Some(v) = self.exposure {
            look.exposure = v;
        }
        if let Some(v) = self.contrast {
            look.contrast = v;
        }
        if let Some(v) = self.saturation {
            look.saturation = v;
        }
        if let Some(v) = self.warmth {
            look.warmth = v;
        }
        if let Some(v) = self.temperature {
            look.temperature = v;
        }
        if let Some(v) = self.bloom {
            look.bloom = v;
        }
        if let Some(v) = self.bloom_intensity {
            look.bloom_intensity = v;
        }
        if let Some(v) = self.bloom_threshold {
            look.bloom_threshold = v;
        }
        if let Some(v) = self.bloom_radius {
            look.bloom_radius = v;
        }
        if let Some(v) = self.vignette {
            look.vignette = v;
        }
        if let Some(v) = self.vignette_amount {
            look.vignette_amount = v;
        }
        if let Some(v) = self.vignette_size {
            look.vignette_size = v;
        }
        if let Some(v) = self.grain {
            look.grain = v;
        }
        if let Some(v) = self.grain_amount {
            look.grain_amount = v;
        }
        if let Some(v) = self.chroma {
            look.chroma = v;
        }
        if let Some(v) = self.chroma_amount {
            look.chroma_amount = v;
        }
        if let Some(v) = self.fog {
            look.fog = v;
        }
        if let Some(v) = self.fog_world_color {
            look.fog_world_color = v;
        }
        if let Some(v) = self.fog_color {
            look.fog_color = v;
        }
        if let Some(v) = self.fog_density {
            look.fog_density = v;
        }
        if let Some(v) = self.fog_start {
            look.fog_start = v;
        }
        if let Some(v) = self.volumetric {
            look.volumetric = v;
        }
        if let Some(v) = self.volumetric_density {
            look.volumetric_density = v;
        }
        if let Some(v) = self.screen_filter {
            look.screen.kind = v;
        }
        if let Some(v) = self.screen_amount {
            look.screen.amount = v;
        }
        if let Some(v) = self.screen_size {
            look.screen.size = v;
        }
        if let Some(v) = self.screen_shadow {
            look.screen.shadow = v;
        }
        if let Some(v) = self.screen_highlight {
            look.screen.highlight = v;
        }
    }
}

/// Internal engine payload revealed when a user clicks "Crack Open".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FxPayload {
    MaterialGraph(NodeGraph),
    GeometryGraph(NodeGraph),
    ModifierStack(Vec<Modifier>),
    LookRecipe(LookPatch),
    RhaiGenerator { source: String },
    Composite(Vec<FxPayload>),
}

impl Default for FxPayload {
    fn default() -> Self {
        FxPayload::ModifierStack(Vec::new())
    }
}

/// Portable `.atlas-fx` package definition (used identically for built-in and
/// user-authored effects).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FxPackage {
    #[serde(default = "default_format_version")]
    pub format_version: u32,
    pub id: String,
    pub name: String,
    pub category: FxCategory,
    pub author: String,
    pub description: String,
    pub tags: Vec<String>,
    pub builtin: bool,
    pub knobs: Vec<ExposedKnob>,
    pub payload: FxPayload,
}

impl Default for FxPackage {
    fn default() -> Self {
        Self {
            format_version: FX_FORMAT_VERSION,
            id: String::new(),
            name: String::new(),
            category: FxCategory::Surface,
            author: "ATLAS 3D".into(),
            description: String::new(),
            tags: Vec::new(),
            builtin: false,
            knobs: Vec::new(),
            payload: FxPayload::default(),
        }
    }
}

impl FxPackage {
    /// Serialize this package as formatted `.atlas-fx` JSON.
    pub fn to_json_pretty(&self) -> Result<String, String> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|e| format!("Failed to serialize .atlas-fx: {e}"))
    }

    /// Deserialize and validate an `.atlas-fx` JSON string.
    pub fn from_json(s: &str) -> Result<Self, String> {
        let pkg: Self = serde_json::from_str(s).map_err(|e| format!("Invalid .atlas-fx JSON: {e}"))?;
        pkg.validate()?;
        Ok(pkg)
    }

    /// Validate schema version and required metadata.
    pub fn validate(&self) -> Result<(), String> {
        if self.format_version == 0 || self.format_version > FX_FORMAT_VERSION {
            return Err(format!(
                "Unsupported .atlas-fx format_version {} (supported: 1..={FX_FORMAT_VERSION})",
                self.format_version
            ));
        }
        if self.id.trim().is_empty() {
            return Err(".atlas-fx package id must not be empty".into());
        }
        if self.name.trim().is_empty() {
            return Err(".atlas-fx package name must not be empty".into());
        }
        Ok(())
    }

    /// Featured knobs shown on the collapsed Sesh-style card (at most 4).
    pub fn featured_knobs(&self) -> Vec<&ExposedKnob> {
        self.knobs.iter().filter(|k| k.featured).take(4).collect()
    }
}

/// Live instance of an [`FxPackage`] embedded non-destructively on an `Object`
/// or `Scene` (`fx_rack`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FxInstance {
    pub package: FxPackage,
    pub values: BTreeMap<String, [f32; 4]>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub cracked_open: bool,
    pub unlocked_knobs: Vec<String>,
}

impl Default for FxInstance {
    fn default() -> Self {
        Self {
            package: FxPackage::default(),
            values: BTreeMap::new(),
            enabled: true,
            cracked_open: false,
            unlocked_knobs: Vec::new(),
        }
    }
}

impl FxInstance {
    /// Instantiate an `.atlas-fx` package with all knob defaults populated.
    pub fn from_package(pkg: FxPackage) -> Self {
        let mut values = BTreeMap::new();
        for knob in &pkg.knobs {
            values.insert(knob.id.clone(), knob.default);
        }
        Self {
            package: pkg,
            values,
            enabled: true,
            cracked_open: false,
            unlocked_knobs: Vec::new(),
        }
    }

    /// Look up the full 4-component value of a knob (falling back to default).
    pub fn get_value(&self, knob_id: &str) -> [f32; 4] {
        if let Some(v) = self.values.get(knob_id) {
            return *v;
        }
        self.package
            .knobs
            .iter()
            .find(|k| k.id == knob_id)
            .map_or([0.0, 0.0, 0.0, 1.0], |k| k.default)
    }

    /// Read the primary scalar component of `knob_id`.
    pub fn get_scalar(&self, knob_id: &str) -> f32 {
        self.get_value(knob_id)[0]
    }

    /// Whether `knob_id` currently has its soft range unlocked (double-click).
    pub fn is_unlocked(&self, knob_id: &str) -> bool {
        self.unlocked_knobs.iter().any(|k| k == knob_id)
    }

    /// Toggle unlocked range for `knob_id` if the knob permits `allow_unclamped`.
    /// Returns the new unlocked state.
    pub fn toggle_unlock(&mut self, knob_id: &str) -> bool {
        let allowed = self
            .package
            .knobs
            .iter()
            .find(|k| k.id == knob_id)
            .is_some_and(|k| k.allow_unclamped);
        if !allowed {
            return false;
        }
        if let Some(pos) = self.unlocked_knobs.iter().position(|k| k == knob_id) {
            self.unlocked_knobs.remove(pos);
            let cur = self.get_scalar(knob_id);
            self.set_scalar(knob_id, cur);
            false
        } else {
            self.unlocked_knobs.push(knob_id.to_string());
            true
        }
    }

    /// Set a knob's scalar value, respecting `hard_min..=hard_max` always and
    /// `soft_min..=soft_max` unless unlocked + `allow_unclamped`.
    pub fn set_scalar(&mut self, knob_id: &str, v: f32) {
        let mut clamped = if v.is_finite() { v } else { 0.0 };
        if let Some(knob) = self.package.knobs.iter().find(|k| k.id == knob_id) {
            let unlocked = knob.allow_unclamped && self.is_unlocked(knob_id);
            if !unlocked {
                let lo = knob.soft_min.min(knob.soft_max);
                let hi = knob.soft_min.max(knob.soft_max);
                clamped = clamped.clamp(lo, hi);
            }
            if let Some(hmin) = knob.hard_min {
                clamped = clamped.max(hmin);
            }
            if let Some(hmax) = knob.hard_max {
                clamped = clamped.min(hmax);
            }
            if matches!(knob.kind, KnobKind::Int) {
                clamped = clamped.round();
            } else if matches!(knob.kind, KnobKind::Toggle) {
                clamped = if clamped >= 0.5 { 1.0 } else { 0.0 };
            }
        }
        let mut cur = self.get_value(knob_id);
        cur[0] = clamped;
        self.values.insert(knob_id.to_string(), cur);
    }

    /// Set a `ColorRgb` knob's RGB channels (clamped to `0..=1`).
    pub fn set_color(&mut self, knob_id: &str, rgb: [f32; 3]) {
        let c = [
            rgb[0].clamp(0.0, 1.0),
            rgb[1].clamp(0.0, 1.0),
            rgb[2].clamp(0.0, 1.0),
            1.0,
        ];
        self.values.insert(knob_id.to_string(), c);
    }

    /// Evaluate a binding from normalized `[0, 1]` input using power-curve remap.
    /// Values outside `[0, 1]` (from unlocked knobs) extrapolate smoothly.
    #[inline]
    pub fn eval_binding(norm_01: f32, binding: &KnobBinding) -> f32 {
        let c = binding.curve.max(0.01);
        let t = if norm_01 >= 0.0 {
            norm_01.powf(c)
        } else {
            -(-norm_01).powf(c)
        };
        let out = binding.out_min + (binding.out_max - binding.out_min) * t;
        if out.is_finite() { out } else { binding.out_min }
    }

    fn invert_binding(out_val: f32, binding: &KnobBinding) -> Option<f32> {
        let span = binding.out_max - binding.out_min;
        if span.abs() <= 1e-6 || !out_val.is_finite() {
            return None;
        }
        let t = (out_val - binding.out_min) / span;
        let inv_c = 1.0 / binding.curve.max(0.01);
        let norm = if t >= 0.0 {
            t.powf(inv_c)
        } else {
            -(-t).powf(inv_c)
        };
        norm.is_finite().then_some(norm)
    }

    fn normalized_knob(&self, knob: &ExposedKnob) -> f32 {
        let val = self.get_scalar(&knob.id);
        let span = knob.soft_max - knob.soft_min;
        if span.abs() > 1e-6 {
            (val - knob.soft_min) / span
        } else {
            0.0
        }
    }

    fn eval_knob_binding(&self, knob: &ExposedKnob, binding: &KnobBinding) -> f32 {
        Self::eval_binding(self.normalized_knob(knob), binding)
    }

    /// Packed `u_fx_knobs[4]` uniform values for zero-recompile GPU updates
    /// matching `uniform vec4 u_fx_knobs[4];` in [`crate::nodes::NodeGraph::to_glsl_pbr`].
    pub fn knob_uniform_array(&self) -> [[f32; 4]; 4] {
        let mut out = [[0.0f32; 4]; 4];
        for (slot, k) in self.package.knobs.iter().filter(|k| k.featured).take(4).enumerate() {
            let v = self.get_value(&k.id);
            out[slot] = match k.kind {
                KnobKind::ColorRgb => [v[0], v[1], v[2], 1.0],
                _ => [v[0], v[0], v[0], 1.0],
            };
        }
        out
    }

    /// Returns `true` if any knob targets a `MaterialField`.
    pub fn has_material_bindings(&self) -> bool {
        self.package.knobs.iter().any(|k| {
            k.bindings
                .iter()
                .any(|b| matches!(b.target, BindingTarget::MaterialField { .. }))
        })
    }

    /// Clone the internal `MaterialGraph` or `GeometryGraph` with live knob
    /// values injected (even if currently disabled, for Node Editor inspection).
    pub fn graph_with_live_knobs(&self, domain: Domain) -> Option<NodeGraph> {
        let mut g = find_payload_graph(&self.package.payload, domain)?.clone();
        self.inject_node_bindings(&mut g);
        Some(g)
    }

    /// Push live `self.values` into the stored payload (`MaterialGraph`,
    /// `GeometryGraph`, or `ModifierStack`) so Crack Open and Node Editor always
    /// open showing the current knob-driven parameters.
    pub fn sync_values_into_payload(&mut self) {
        let snapshot = self.clone();
        match &mut self.package.payload {
            FxPayload::MaterialGraph(g) | FxPayload::GeometryGraph(g) => {
                snapshot.inject_node_bindings(g);
            }
            FxPayload::ModifierStack(mods) => {
                for knob in &snapshot.package.knobs {
                    for binding in &knob.bindings {
                        if let BindingTarget::ModifierField { mod_index, field } = &binding.target {
                            if let Some(m) = mods.get_mut(*mod_index) {
                                let val = snapshot.eval_knob_binding(knob, binding);
                                apply_modifier_field(m, field, val);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Synchronize manual Node Editor edits back into `self.values` / bindings
    /// so subsequent FX evaluations never clobber the user's manual edits.
    pub fn sync_from_node_graph(&mut self, edited: &NodeGraph) {
        let featured_ids: Vec<(String, KnobKind)> = self
            .package
            .knobs
            .iter()
            .filter(|k| k.featured)
            .take(4)
            .map(|k| (k.id.clone(), k.kind.clone()))
            .collect();
        if let Some(macro_node) = edited.nodes.iter().find(|n| n.kind == NodeKind::MacroInputs) {
            for (slot, (kid, kind)) in featured_ids.iter().enumerate() {
                if let Some(&new_val) = macro_node.values.get(slot) {
                    let cur = self.get_value(kid);
                    if (new_val[0] - cur[0]).abs() > 1e-5
                        || (new_val[1] - cur[1]).abs() > 1e-5
                        || (new_val[2] - cur[2]).abs() > 1e-5
                    {
                        match kind {
                            KnobKind::ColorRgb => self.set_color(kid, [new_val[0], new_val[1], new_val[2]]),
                            _ => self.set_scalar(kid, new_val[0]),
                        }
                    }
                }
            }
        }

        // For explicit NodeInput bindings: if the user linked the socket or
        // edited its literal value away from the bound value, reverse-map into
        // the knob (when unambiguous) or detach that binding so it is not clobbered.
        let mut updates: Vec<(String, KnobKind, [f32; 4])> = Vec::new();
        let mut detach: Vec<(usize, usize)> = Vec::new();
        for (ki, knob) in self.package.knobs.iter().enumerate() {
            for (bi, binding) in knob.bindings.iter().enumerate() {
                let BindingTarget::NodeInput { node_id, sock } = &binding.target else {
                    continue;
                };
                if edited.is_linked(*node_id, *sock as usize) {
                    detach.push((ki, bi));
                    continue;
                }
                let Some(node) = edited.node(*node_id) else {
                    detach.push((ki, bi));
                    continue;
                };
                let Some(&val) = node.values.get(*sock as usize) else {
                    continue;
                };
                match knob.kind {
                    KnobKind::ColorRgb => {
                        let cur = self.get_value(&knob.id);
                        if (val[0] - cur[0]).abs() > 1e-4
                            || (val[1] - cur[1]).abs() > 1e-4
                            || (val[2] - cur[2]).abs() > 1e-4
                        {
                            if knob.bindings.len() == 1 {
                                updates.push((knob.id.clone(), KnobKind::ColorRgb, val));
                            } else {
                                detach.push((ki, bi));
                            }
                        }
                    }
                    _ => {
                        let expected = self.eval_knob_binding(knob, binding);
                        if (val[0] - expected).abs() > 1e-4 {
                            let inverted = Self::invert_binding(val[0], binding).map(|norm| {
                                knob.soft_min + norm * (knob.soft_max - knob.soft_min)
                            });
                            if knob.bindings.len() == 1 {
                                if let Some(scalar) = inverted {
                                    updates.push((knob.id.clone(), knob.kind.clone(), [scalar, 0.0, 0.0, 1.0]));
                                } else {
                                    detach.push((ki, bi));
                                }
                            } else {
                                detach.push((ki, bi));
                            }
                        }
                    }
                }
            }
        }
        for (kid, kind, val) in updates {
            match kind {
                KnobKind::ColorRgb => self.set_color(&kid, [val[0], val[1], val[2]]),
                _ => self.set_scalar(&kid, val[0]),
            }
        }
        for (ki, bi) in detach.into_iter().rev() {
            if let Some(k) = self.package.knobs.get_mut(ki) {
                if bi < k.bindings.len() {
                    k.bindings.remove(bi);
                }
            }
        }
    }

    /// Synchronize a manual edit made inside the Cracked Open `ModifierStack`
    /// back into the bound knob (or detach the conflicting binding) so
    /// `apply_fx_to_modifiers` never overwrites the manual change.
    pub fn sync_from_cracked_modifier(&mut self, mod_index: usize, field: &str, new_val: f32) {
        let mut updates: Vec<(String, f32)> = Vec::new();
        let mut detach: Vec<(usize, usize)> = Vec::new();
        for (ki, knob) in self.package.knobs.iter().enumerate() {
            for (bi, binding) in knob.bindings.iter().enumerate() {
                if let BindingTarget::ModifierField { mod_index: mi, field: f } = &binding.target {
                    if *mi == mod_index && f == field {
                        if knob.bindings.len() == 1 {
                            if let Some(norm) = Self::invert_binding(new_val, binding) {
                                let scalar = knob.soft_min + norm * (knob.soft_max - knob.soft_min);
                                updates.push((knob.id.clone(), scalar));
                                continue;
                            }
                        }
                        detach.push((ki, bi));
                    }
                }
            }
        }
        for (kid, scalar) in updates {
            self.set_scalar(&kid, scalar);
        }
        for (ki, bi) in detach.into_iter().rev() {
            if let Some(k) = self.package.knobs.get_mut(ki) {
                if bi < k.bindings.len() {
                    k.bindings.remove(bi);
                }
            }
        }
    }

    /// Evaluate `ModifierStack` / `Composite` payloads and append evaluated
    /// modifiers onto a clone of `base` without mutating the template.
    pub fn apply_fx_to_modifiers(&self, base: &[Modifier]) -> Vec<Modifier> {
        let mut out = base.to_vec();
        if !self.enabled {
            return out;
        }
        let mut fx_mods = Vec::new();
        collect_payload_modifiers(&self.package.payload, &mut fx_mods);
        if fx_mods.is_empty() {
            return out;
        }
        for knob in &self.package.knobs {
            for binding in &knob.bindings {
                if let BindingTarget::ModifierField { mod_index, field } = &binding.target {
                    if let Some(m) = fx_mods.get_mut(*mod_index) {
                        let val = self.eval_knob_binding(knob, binding);
                        apply_modifier_field(m, field, val);
                    }
                }
            }
        }
        out.extend(fx_mods);
        out
    }

    /// Evaluate any `GeometryGraph` payload with live knob `NodeInput` bindings.
    pub fn apply_fx_to_geometry_graph(&self) -> Option<NodeGraph> {
        if !self.enabled {
            return None;
        }
        let mut g = find_payload_graph(&self.package.payload, Domain::Geometry)?.clone();
        self.inject_node_bindings(&mut g);
        Some(g)
    }

    /// Evaluate any `MaterialGraph` payload, injecting live knob values into
    /// both `NodeInput` bindings and any `NodeKind::MacroInputs` node.
    pub fn apply_fx_to_material_graph(&self) -> Option<NodeGraph> {
        if !self.enabled {
            return None;
        }
        let mut g = find_payload_graph(&self.package.payload, Domain::Material)?.clone();
        self.inject_node_bindings(&mut g);
        Some(g)
    }

    /// Inject live knob bindings into a cloned [`NodeGraph`].
    fn inject_node_bindings(&self, g: &mut NodeGraph) {
        // Sync up to 4 featured knob values into any MacroInputs node.
        let featured: Vec<[f32; 4]> = self
            .package
            .knobs
            .iter()
            .filter(|k| k.featured)
            .take(4)
            .map(|k| {
                let v = self.get_value(&k.id);
                match k.kind {
                    KnobKind::ColorRgb => [v[0], v[1], v[2], 1.0],
                    _ => [v[0], v[0], v[0], 1.0],
                }
            })
            .collect();
        for node in &mut g.nodes {
            if node.kind == NodeKind::MacroInputs {
                if node.values.len() < 4 {
                    node.values.resize(4, [0.5, 0.5, 0.5, 1.0]);
                }
                for (slot, val) in featured.iter().enumerate() {
                    node.values[slot] = *val;
                }
            }
        }
        // Apply explicit NodeInput bindings.
        for knob in &self.package.knobs {
            for binding in &knob.bindings {
                if let BindingTarget::NodeInput { node_id, sock } = &binding.target {
                    if let Some(node) = g.node_mut(*node_id) {
                        let s = *sock as usize;
                        let defs = node.kind.input_defs();
                        if s < defs.len() {
                            if node.values.len() <= s {
                                node.values.resize(s + 1, defs[s].default);
                            }
                            match knob.kind {
                                KnobKind::ColorRgb => {
                                    node.values[s] = self.get_value(&knob.id);
                                }
                                _ => {
                                    let val = self.eval_knob_binding(knob, binding);
                                    node.values[s][0] = val;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Apply any `MaterialField` bindings from this instance onto `mat`.
    pub fn apply_fx_to_material(&self, mat: &mut Material) {
        if !self.enabled {
            return;
        }
        for knob in &self.package.knobs {
            for binding in &knob.bindings {
                if let BindingTarget::MaterialField { field } = &binding.target {
                    match field.as_str() {
                        "base_color" => {
                            let c = self.get_value(&knob.id);
                            mat.base_color[0] = c[0].clamp(0.0, 1.0);
                            mat.base_color[1] = c[1].clamp(0.0, 1.0);
                            mat.base_color[2] = c[2].clamp(0.0, 1.0);
                        }
                        "roughness" => {
                            mat.roughness = self.eval_knob_binding(knob, binding).clamp(0.0, 1.0);
                        }
                        "metallic" => {
                            mat.metallic = self.eval_knob_binding(knob, binding).clamp(0.0, 1.0);
                        }
                        "emission" => {
                            mat.emission = self.eval_knob_binding(knob, binding).max(0.0);
                        }
                        "alpha" => {
                            mat.base_color[3] = self.eval_knob_binding(knob, binding).clamp(0.0, 1.0);
                        }
                        "clearcoat" => {
                            mat.surface.clearcoat = self.eval_knob_binding(knob, binding).clamp(0.0, 1.0);
                        }
                        "transmission" => {
                            mat.surface.transmission = self.eval_knob_binding(knob, binding).clamp(0.0, 1.0);
                        }
                        "subsurface" => {
                            mat.surface.subsurface = self.eval_knob_binding(knob, binding).clamp(0.0, 1.0);
                        }
                        "ior" => {
                            mat.surface.ior = self.eval_knob_binding(knob, binding).clamp(1.0, 3.0);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// Apply `LookRecipe` patch and `LookField` bindings onto `look`.
    pub fn apply_fx_to_look(&self, look: &mut Look) {
        if !self.enabled {
            return;
        }
        apply_payload_look(&self.package.payload, look);
        for knob in &self.package.knobs {
            for binding in &knob.bindings {
                if let BindingTarget::LookField { field } = &binding.target {
                    let val = self.eval_knob_binding(knob, binding);
                    apply_look_field(look, field, val, self.get_value(&knob.id));
                }
            }
        }
    }

    /// Collect `RhaiVar` bindings for executing a `RhaiGenerator` payload.
    pub fn rhai_vars(&self) -> Vec<(String, f32)> {
        let mut out = Vec::new();
        for knob in &self.package.knobs {
            for binding in &knob.bindings {
                if let BindingTarget::RhaiVar { name } = &binding.target {
                    out.push((name.clone(), self.eval_knob_binding(knob, binding)));
                }
            }
        }
        out
    }

    /// Return the Rhai generator source code if this instance contains one.
    pub fn rhai_source(&self) -> Option<&str> {
        find_payload_rhai(&self.package.payload)
    }

    /// Deterministic hash of evaluation-relevant state (for `App::eval` and
    /// `Object::hash_object_eval_state`).
    pub fn hash_state<H: Hasher>(&self, h: &mut H) {
        self.enabled.hash(h);
        if !self.enabled {
            return;
        }
        self.package.id.hash(h);
        self.package.category.hash(h);
        self.values.len().hash(h);
        for (k, v) in &self.values {
            k.hash(h);
            for f in v {
                h.write_u32(f.to_bits());
            }
        }
        hash_payload(&self.package.payload, h);
    }
}

fn hash_payload<H: Hasher>(p: &FxPayload, h: &mut H) {
    match p {
        FxPayload::MaterialGraph(g) => {
            0u8.hash(h);
            g.nodes.len().hash(h);
            g.links.len().hash(h);
        }
        FxPayload::GeometryGraph(g) => {
            1u8.hash(h);
            format!("{g:?}").hash(h);
        }
        FxPayload::ModifierStack(mods) => {
            2u8.hash(h);
            mods.len().hash(h);
            for m in mods {
                m.hash_state(h);
            }
        }
        FxPayload::LookRecipe(_) => {
            3u8.hash(h);
        }
        FxPayload::RhaiGenerator { source } => {
            4u8.hash(h);
            source.hash(h);
        }
        FxPayload::Composite(items) => {
            5u8.hash(h);
            items.len().hash(h);
            for item in items {
                hash_payload(item, h);
            }
        }
    }
}

fn collect_payload_modifiers(payload: &FxPayload, out: &mut Vec<Modifier>) {
    match payload {
        FxPayload::ModifierStack(mods) => out.extend(mods.iter().cloned()),
        FxPayload::Composite(items) => {
            for item in items {
                collect_payload_modifiers(item, out);
            }
        }
        _ => {}
    }
}

fn find_payload_graph(payload: &FxPayload, domain: Domain) -> Option<&NodeGraph> {
    match payload {
        FxPayload::MaterialGraph(g) if domain == Domain::Material => Some(g),
        FxPayload::GeometryGraph(g) if domain == Domain::Geometry => Some(g),
        FxPayload::Composite(items) => items.iter().find_map(|p| find_payload_graph(p, domain)),
        _ => None,
    }
}

fn apply_payload_look(payload: &FxPayload, look: &mut Look) {
    match payload {
        FxPayload::LookRecipe(patch) => patch.apply_to(look),
        FxPayload::Composite(items) => {
            for item in items {
                apply_payload_look(item, look);
            }
        }
        _ => {}
    }
}

fn find_payload_rhai(payload: &FxPayload) -> Option<&str> {
    match payload {
        FxPayload::RhaiGenerator { source } => Some(source.as_str()),
        FxPayload::Composite(items) => items.iter().find_map(find_payload_rhai),
        _ => None,
    }
}

fn apply_modifier_field(m: &mut Modifier, field: &str, val: f32) {
    match &mut m.kind {
        ModKind::Bevel { width, segments, profile } => match field {
            "width" => *width = val.max(0.0),
            "segments" => *segments = val.round().clamp(1.0, 8.0) as u32,
            "profile" => *profile = val.clamp(0.0, 1.0),
            _ => {}
        },
        ModKind::Subdivision { levels, .. } if field == "levels" => {
            *levels = val.round().clamp(0.0, 4.0) as u32;
        }
        ModKind::Solidify { thickness } if field == "thickness" => {
            *thickness = val;
        }
        ModKind::Displace { strength, scale, seed } => match field {
            "strength" => *strength = val,
            "scale" => *scale = val.max(0.01),
            "seed" => *seed = val.round().max(0.0) as u32,
            _ => {}
        },
        ModKind::Smooth { factor, iterations } => match field {
            "factor" | "strength" => *factor = val.clamp(0.0, 1.0),
            "iterations" => *iterations = val.round().clamp(0.0, 32.0) as u32,
            _ => {}
        },
        ModKind::Wave { height, width, speed } => match field {
            "height" | "strength" => *height = val,
            "width" => *width = val.max(0.05),
            "speed" => *speed = val,
            _ => {}
        },
        ModKind::Wireframe { thickness, depth } => match field {
            "thickness" => *thickness = val.max(0.001),
            "depth" => *depth = val,
            _ => {}
        },
        ModKind::Decimate { ratio } if field == "ratio" => {
            *ratio = val.clamp(0.05, 1.0);
        }
        ModKind::Array { count, offset } => match field {
            "count" => *count = val.round().clamp(1.0, 64.0) as u32,
            "distance" | "offset_x" => offset.x = val,
            "offset_y" => offset.y = val,
            "offset_z" => offset.z = val,
            _ => {}
        },
        ModKind::Weld { distance } if field == "distance" => {
            *distance = val.max(0.0);
        }
        ModKind::Twist { angle_deg } if field == "angle" || field == "strength" => {
            *angle_deg = val;
        }
        ModKind::Bend { angle_deg, .. } if field == "angle" || field == "strength" => {
            *angle_deg = val;
        }
        ModKind::Taper { factor, .. } if field == "factor" || field == "strength" => {
            *factor = val;
        }
        ModKind::Cast { factor, radius, .. } => match field {
            "factor" | "strength" => *factor = val,
            "radius" => *radius = val.max(0.0),
            _ => {}
        },
        ModKind::Screw { angle_deg, offset, steps, iterations } => match field {
            "angle" => *angle_deg = val,
            "offset" => *offset = val,
            "steps" => *steps = val.round().clamp(3.0, 128.0) as u32,
            "iterations" => *iterations = val.round().clamp(1.0, 16.0) as u32,
            _ => {}
        },
        ModKind::Skin { radius } if field == "radius" => {
            *radius = val.max(0.002);
        }
        ModKind::Lattice { strength, .. } if field == "strength" => {
            *strength = val.clamp(0.0, 2.0);
        }
        ModKind::Shrinkwrap { offset, .. } if field == "offset" => {
            *offset = val;
        }
        ModKind::Hook { radius, strength, .. } => match field {
            "radius" => *radius = val.max(0.0),
            "strength" => *strength = val.clamp(0.0, 2.0),
            _ => {}
        },
        _ => {}
    }
}

/// Convert a human effect name into a filesystem- and id-safe lowercase ASCII slug.
pub fn slugify_fx_id(name: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in name.chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            out.push(c);
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "custom_fx".into()
    } else {
        out
    }
}

/// Snapshot a material (and optional existing material node graph) into a
/// portable `MaterialGraph` `.atlas-fx` package wired with `MacroInputs`.
pub fn package_from_material(name: &str, mat: &Material, graph: Option<&NodeGraph>) -> FxPackage {
    let clean_name = if name.trim().is_empty() { "Custom Material" } else { name.trim() };
    let slug = slugify_fx_id(clean_name);

    let g = if let Some(existing) = graph {
        let mut g = existing.clone();
        if !g.nodes.iter().any(|n| n.kind == NodeKind::MacroInputs) {
            let mi = g.add_node(NodeKind::MacroInputs, [-720.0, 180.0]).unwrap();
            if let Some(n) = g.node_mut(mi) {
                n.values[0] = [mat.base_color[0], mat.base_color[1], mat.base_color[2], 1.0];
                n.values[1] = [mat.roughness, mat.roughness, mat.roughness, 1.0];
                n.values[2] = [mat.metallic, mat.metallic, mat.metallic, 1.0];
                n.values[3] = [mat.emission, mat.emission, mat.emission, 1.0];
            }
        }
        g
    } else {
        let mut g = NodeGraph::default_material();
        let p = g.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
        let mi = g.add_node(NodeKind::MacroInputs, [-360.0, 40.0]).unwrap();
        if let Some(n) = g.node_mut(mi) {
            n.values[0] = [mat.base_color[0], mat.base_color[1], mat.base_color[2], 1.0];
            n.values[1] = [mat.roughness, mat.roughness, mat.roughness, 1.0];
            n.values[2] = [mat.metallic, mat.metallic, mat.metallic, 1.0];
            n.values[3] = [mat.emission, mat.emission, mat.emission, 1.0];
        }
        if let Some(pr) = g.node_mut(p) {
            pr.values[0] = mat.base_color;
            pr.values[1] = [mat.metallic, 0.0, 0.0, 1.0];
            pr.values[2] = [mat.roughness, 0.0, 0.0, 1.0];
            pr.values[4] = [mat.emission, 0.0, 0.0, 1.0];
            pr.values[5] = [mat.surface.transmission, 0.0, 0.0, 1.0];
            pr.values[6] = [mat.surface.ior, 0.0, 0.0, 1.0];
            pr.values[7] = [mat.surface.subsurface, 0.0, 0.0, 1.0];
            pr.values[8] = [mat.surface.clearcoat, 0.0, 0.0, 1.0];
        }
        let _ = g.connect(mi, 0, p, 0);
        let _ = g.connect(mi, 1, p, 2);
        let _ = g.connect(mi, 2, p, 1);
        let _ = g.connect(mi, 3, p, 4);
        g
    };

    let tint = [mat.base_color[0], mat.base_color[1], mat.base_color[2]];
    FxPackage {
        format_version: FX_FORMAT_VERSION,
        id: format!("user.surface.{slug}"),
        name: clean_name.into(),
        category: FxCategory::Surface,
        author: "User".into(),
        description: "Custom procedural surface captured from material.".into(),
        tags: vec!["custom".into(), "surface".into()],
        builtin: false,
        knobs: vec![
            ExposedKnob::color(
                "tint",
                "Base Color",
                tint,
                vec![KnobBinding::new(BindingTarget::MaterialField { field: "base_color".into() }, 0.0, 1.0)],
            ),
            ExposedKnob::float(
                "roughness",
                "Roughness",
                mat.roughness,
                0.0,
                1.0,
                vec![KnobBinding::new(BindingTarget::MaterialField { field: "roughness".into() }, 0.0, 1.0)],
            )
            .with_hard(0.0, 1.0),
            ExposedKnob::float(
                "metallic",
                "Metallic",
                mat.metallic,
                0.0,
                1.0,
                vec![KnobBinding::new(BindingTarget::MaterialField { field: "metallic".into() }, 0.0, 1.0)],
            )
            .with_hard(0.0, 1.0),
            ExposedKnob::float(
                "emission",
                "Emission",
                mat.emission,
                0.0,
                5.0,
                vec![KnobBinding::new(BindingTarget::MaterialField { field: "emission".into() }, 0.0, 5.0)],
            )
            .with_hard(0.0, 50.0),
        ],
        payload: FxPayload::MaterialGraph(g),
    }
}

/// Snapshot a modifier stack into a `ModifierStack` `.atlas-fx` package with up
/// to 4 automatically wired featured knobs.
pub fn package_from_modifiers(name: &str, mods: &[Modifier]) -> FxPackage {
    let clean_name = if name.trim().is_empty() { "Custom Modifier FX" } else { name.trim() };
    let slug = slugify_fx_id(clean_name);
    let stack = if mods.is_empty() {
        vec![Modifier {
            kind: ModKind::Bevel { width: 0.08, segments: 2, profile: 0.5 },
            enabled: true,
        }]
    } else {
        mods.to_vec()
    };

    let mut knobs = Vec::new();
    for (mi, m) in stack.iter().enumerate() {
        for (field, label, val, lo, hi, is_int) in modifier_bindable_fields(&m.kind) {
            if knobs.len() >= 4 {
                break;
            }
            let kid = format!("m{mi}_{field}");
            let binding = KnobBinding::new(
                BindingTarget::ModifierField { mod_index: mi, field: field.into() },
                lo,
                hi,
            );
            let knob = if is_int {
                ExposedKnob::int(&kid, label, val.round() as i32, lo as i32, hi as i32, lo as i32, (hi as i32).max(16), vec![binding])
            } else {
                ExposedKnob::float(&kid, label, val, lo, hi, vec![binding])
            };
            knobs.push(knob);
        }
        if knobs.len() >= 4 {
            break;
        }
    }

    FxPackage {
        format_version: FX_FORMAT_VERSION,
        id: format!("user.geo.{slug}"),
        name: clean_name.into(),
        category: FxCategory::Geometry,
        author: "User".into(),
        description: "Custom geometry effect captured from modifier stack.".into(),
        tags: vec!["custom".into(), "geometry".into()],
        builtin: false,
        knobs,
        payload: FxPayload::ModifierStack(stack),
    }
}

/// Snapshot the current scene [`Look`] into a `LookRecipe` `.atlas-fx` package.
pub fn package_from_look(name: &str, look: &Look) -> FxPackage {
    let clean_name = if name.trim().is_empty() { "Custom Look" } else { name.trim() };
    let slug = slugify_fx_id(clean_name);
    FxPackage {
        format_version: FX_FORMAT_VERSION,
        id: format!("user.look.{slug}"),
        name: clean_name.into(),
        category: FxCategory::PostFx,
        author: "User".into(),
        description: "Custom post-processing recipe captured from Scene Look.".into(),
        tags: vec!["custom".into(), "look".into()],
        builtin: false,
        knobs: vec![
            ExposedKnob::float(
                "exposure",
                "Exposure",
                look.exposure,
                -2.0,
                2.0,
                vec![KnobBinding::new(BindingTarget::LookField { field: "exposure".into() }, -2.0, 2.0)],
            )
            .with_hard(-4.0, 4.0),
            ExposedKnob::float(
                "contrast",
                "Contrast",
                look.contrast,
                0.6,
                1.6,
                vec![KnobBinding::new(BindingTarget::LookField { field: "contrast".into() }, 0.6, 1.6)],
            )
            .with_hard(0.2, 2.5),
            ExposedKnob::float(
                "saturation",
                "Saturation",
                look.saturation,
                0.0,
                2.0,
                vec![KnobBinding::new(BindingTarget::LookField { field: "saturation".into() }, 0.0, 2.0)],
            )
            .with_hard(0.0, 2.5),
            ExposedKnob::float(
                "bloom",
                "Bloom",
                if look.bloom { look.bloom_intensity } else { 0.0 },
                0.0,
                1.5,
                vec![KnobBinding::new(BindingTarget::LookField { field: "bloom".into() }, 0.0, 1.5)],
            )
            .with_hard(0.0, 3.0),
        ],
        payload: FxPayload::LookRecipe(LookPatch::from_look(look)),
    }
}

/// Starter `RhaiGenerator` `.atlas-fx` package with clean `count`, `radius`, `height` vars.
pub fn package_blank_rhai(name: &str) -> FxPackage {
    let clean_name = if name.trim().is_empty() { "Custom Generator" } else { name.trim() };
    let slug = slugify_fx_id(clean_name);
    let source = r#"let n = count.to_int();
for i in 0..n {
    let a = (i.to_float() / n.to_float()) * 6.2831853;
    let id = add_cube();
    rename(id, "Pillar");
    set_scale(id, 0.35, 0.35, height * 0.5);
    set_location(id, cos(a) * radius, sin(a) * radius, height * 0.5);
}"#;
    FxPackage {
        format_version: FX_FORMAT_VERSION,
        id: format!("user.gen.{slug}"),
        name: clean_name.into(),
        category: FxCategory::Generator,
        author: "User".into(),
        description: "Custom Rhai procedural generator.".into(),
        tags: vec!["custom".into(), "generator".into()],
        builtin: false,
        knobs: vec![
            ExposedKnob::int(
                "count",
                "Count",
                6,
                2,
                16,
                1,
                64,
                vec![KnobBinding::new(BindingTarget::RhaiVar { name: "count".into() }, 2.0, 16.0)],
            ),
            ExposedKnob::float(
                "radius",
                "Radius",
                2.5,
                0.5,
                8.0,
                vec![KnobBinding::new(BindingTarget::RhaiVar { name: "radius".into() }, 0.5, 8.0)],
            )
            .with_hard(0.1, 30.0),
            ExposedKnob::float(
                "height",
                "Height",
                1.5,
                0.2,
                5.0,
                vec![KnobBinding::new(BindingTarget::RhaiVar { name: "height".into() }, 0.2, 5.0)],
            )
            .with_hard(0.05, 20.0),
        ],
        payload: FxPayload::RhaiGenerator { source: source.into() },
    }
}

/// Bake a live [`FxInstance`] (including current knob values & cracked-open edits)
/// into a standalone user `.atlas-fx` package suitable for saving to `My Effects`.
pub fn fx_package_from_instance(inst: &FxInstance, new_name: &str) -> FxPackage {
    let mut live = inst.clone();
    live.sync_values_into_payload();
    let mut pkg = live.package;
    let clean = new_name.trim();
    if !clean.is_empty() {
        pkg.name = clean.to_string();
    }
    let slug = slugify_fx_id(&pkg.name);
    pkg.id = format!("user.{}.{slug}", pkg.category.name().to_ascii_lowercase());
    pkg.builtin = false;
    pkg.author = "User".into();
    for knob in &mut pkg.knobs {
        if let Some(val) = live.values.get(&knob.id) {
            knob.default = *val;
        }
    }
    pkg
}

fn modifier_bindable_fields(kind: &ModKind) -> Vec<(&'static str, &'static str, f32, f32, f32, bool)> {
    match kind {
        ModKind::Bevel { width, segments, profile } => vec![
            ("width", "Bevel Width", *width, 0.0, 0.4, false),
            ("segments", "Segments", *segments as f32, 1.0, 6.0, true),
            ("profile", "Profile", *profile, 0.0, 1.0, false),
        ],
        ModKind::Subdivision { levels, .. } => vec![("levels", "Subdiv Levels", *levels as f32, 0.0, 3.0, true)],
        ModKind::Solidify { thickness } => vec![("thickness", "Thickness", *thickness, 0.005, 0.6, false)],
        ModKind::Smooth { factor, iterations } => vec![
            ("factor", "Smooth Factor", *factor, 0.0, 1.0, false),
            ("iterations", "Iterations", *iterations as f32, 0.0, 12.0, true),
        ],
        ModKind::Displace { strength, scale, .. } => vec![
            ("strength", "Displace Strength", *strength, 0.0, 1.5, false),
            ("scale", "Noise Scale", *scale, 0.1, 8.0, false),
        ],
        ModKind::Wave { height, width, speed } => vec![
            ("height", "Wave Height", *height, 0.0, 1.5, false),
            ("width", "Wave Width", *width, 0.2, 6.0, false),
            ("speed", "Wave Speed", *speed, 0.0, 3.0, false),
        ],
        ModKind::Wireframe { thickness, depth } => vec![
            ("thickness", "Wire Thickness", *thickness, 0.005, 0.25, false),
            ("depth", "Wire Depth", *depth, 0.0, 0.25, false),
        ],
        ModKind::Decimate { ratio } => vec![("ratio", "Decimate Ratio", *ratio, 0.05, 1.0, false)],
        ModKind::Array { count, offset } => vec![
            ("count", "Array Count", *count as f32, 1.0, 16.0, true),
            ("offset_x", "Offset X", offset.x, -5.0, 5.0, false),
            ("offset_y", "Offset Y", offset.y, -5.0, 5.0, false),
            ("offset_z", "Offset Z", offset.z, -5.0, 5.0, false),
        ],
        ModKind::Weld { distance } => vec![("distance", "Weld Distance", *distance, 0.0, 0.2, false)],
        ModKind::Twist { angle_deg } => vec![("angle", "Twist Angle", *angle_deg, -360.0, 360.0, false)],
        ModKind::Bend { angle_deg, .. } => vec![("angle", "Bend Angle", *angle_deg, -180.0, 180.0, false)],
        ModKind::Taper { factor, .. } => vec![("factor", "Taper Factor", *factor, -2.0, 2.0, false)],
        ModKind::Cast { factor, radius, .. } => vec![
            ("factor", "Cast Factor", *factor, 0.0, 1.0, false),
            ("radius", "Cast Radius", *radius, 0.0, 5.0, false),
        ],
        ModKind::Screw { angle_deg, offset, steps, .. } => vec![
            ("angle", "Screw Angle", *angle_deg, 15.0, 720.0, false),
            ("offset", "Screw Offset", *offset, -3.0, 3.0, false),
            ("steps", "Screw Steps", *steps as f32, 4.0, 48.0, true),
        ],
        ModKind::Skin { radius } => vec![("radius", "Skin Radius", *radius, 0.01, 1.0, false)],
        ModKind::Lattice { strength, .. } => vec![("strength", "Lattice Strength", *strength, 0.0, 1.0, false)],
        ModKind::Shrinkwrap { offset, .. } => vec![("offset", "Shrinkwrap Offset", *offset, -0.5, 0.5, false)],
        ModKind::Hook { radius, strength, .. } => vec![
            ("strength", "Hook Strength", *strength, 0.0, 1.0, false),
            ("radius", "Hook Radius", *radius, 0.0, 5.0, false),
        ],
        _ => Vec::new(),
    }
}

/// Contextual target-binding choices matching a payload's engine type, used by
/// the In-App Effect Maker knob binding picker.
pub fn bindable_targets_for_payload(payload: &FxPayload) -> Vec<(String, BindingTarget, f32, f32)> {
    let mut out = Vec::new();
    match payload {
        FxPayload::MaterialGraph(g) => {
            for (field, label, lo, hi) in [
                ("base_color", "Material: Base Color", 0.0, 1.0),
                ("roughness", "Material: Roughness", 0.0, 1.0),
                ("metallic", "Material: Metallic", 0.0, 1.0),
                ("emission", "Material: Emission", 0.0, 10.0),
                ("alpha", "Material: Alpha", 0.0, 1.0),
                ("clearcoat", "Material: Clearcoat", 0.0, 1.0),
                ("transmission", "Material: Transmission", 0.0, 1.0),
                ("subsurface", "Material: Subsurface", 0.0, 1.0),
                ("ior", "Material: IOR", 1.0, 2.5),
            ] {
                out.push((label.into(), BindingTarget::MaterialField { field: field.into() }, lo, hi));
            }
            for node in &g.nodes {
                let defs = node.kind.input_defs();
                for (si, def) in defs.iter().enumerate() {
                    if !g.is_linked(node.id, si) {
                        out.push((
                            format!("Node #{} {}: {}", node.id, node.kind.name(), def.name),
                            BindingTarget::NodeInput { node_id: node.id, sock: si as u32 },
                            0.0,
                            1.0,
                        ));
                    }
                }
            }
        }
        FxPayload::GeometryGraph(g) => {
            for node in &g.nodes {
                let defs = node.kind.input_defs();
                for (si, def) in defs.iter().enumerate() {
                    if !g.is_linked(node.id, si) {
                        out.push((
                            format!("Node #{} {}: {}", node.id, node.kind.name(), def.name),
                            BindingTarget::NodeInput { node_id: node.id, sock: si as u32 },
                            0.0,
                            2.0,
                        ));
                    }
                }
            }
        }
        FxPayload::ModifierStack(mods) => {
            for (mi, m) in mods.iter().enumerate() {
                for (field, label, _, lo, hi, _) in modifier_bindable_fields(&m.kind) {
                    out.push((
                        format!("#{} {} - {}", mi + 1, m.kind.name(), label),
                        BindingTarget::ModifierField { mod_index: mi, field: field.into() },
                        lo,
                        hi,
                    ));
                }
            }
        }
        FxPayload::LookRecipe(_) => {
            for (field, label, lo, hi) in [
                ("exposure", "Look: Exposure", -2.0, 2.0),
                ("contrast", "Look: Contrast", 0.5, 1.8),
                ("saturation", "Look: Saturation", 0.0, 2.0),
                ("warmth", "Look: Warmth", -1.0, 1.0),
                ("bloom", "Look: Bloom", 0.0, 1.5),
                ("vignette", "Look: Vignette", 0.0, 1.0),
                ("grain", "Look: Film Grain", 0.0, 0.5),
                ("chroma", "Look: Chroma Fringe", 0.0, 1.0),
                ("fog_density", "Look: Fog Density", 0.0, 0.25),
                ("fog_start", "Look: Fog Start", 0.0, 30.0),
                ("fog_color", "Look: Fog Color", 0.0, 1.0),
                ("volumetric_density", "Look: Volumetric", 0.0, 0.1),
                ("screen_amount", "Look: Filter Mix", 0.0, 1.0),
                ("screen_size", "Look: Filter Size", 2.0, 300.0),
            ] {
                out.push((label.into(), BindingTarget::LookField { field: field.into() }, lo, hi));
            }
        }
        FxPayload::RhaiGenerator { .. } => {
            for (var, label, lo, hi) in [
                ("count", "Rhai: count", 1.0, 24.0),
                ("radius", "Rhai: radius", 0.5, 10.0),
                ("height", "Rhai: height", 0.2, 6.0),
                ("spacing", "Rhai: spacing", 0.2, 6.0),
                ("scale", "Rhai: scale", 0.1, 3.0),
                ("turns", "Rhai: turns", 0.25, 4.0),
            ] {
                out.push((label.into(), BindingTarget::RhaiVar { name: var.into() }, lo, hi));
            }
        }
        FxPayload::Composite(items) => {
            for item in items {
                out.extend(bindable_targets_for_payload(item));
            }
        }
    }
    out
}

fn apply_look_field(look: &mut Look, field: &str, val: f32, full: [f32; 4]) {
    match field {
        "exposure" => look.exposure = val.clamp(-4.0, 4.0),
        "contrast" => look.contrast = val.clamp(0.2, 2.5),
        "saturation" => look.saturation = val.clamp(0.0, 2.5),
        "warmth" => look.warmth = val.clamp(-1.0, 1.0),
        "temperature" => look.temperature = val.clamp(2000.0, 12000.0),
        "bloom" | "bloom_intensity" => {
            look.bloom_intensity = val.max(0.0);
            look.bloom = look.bloom_intensity > 0.001;
        }
        "bloom_threshold" => look.bloom_threshold = val.max(0.0),
        "bloom_radius" => look.bloom_radius = val.clamp(0.0, 1.0),
        "vignette" | "vignette_amount" => {
            look.vignette_amount = val.clamp(0.0, 1.0);
            look.vignette = look.vignette_amount > 0.001;
        }
        "vignette_size" => look.vignette_size = val.clamp(0.0, 1.0),
        "grain" | "grain_amount" => {
            look.grain_amount = val.clamp(0.0, 1.0);
            look.grain = look.grain_amount > 0.001;
        }
        "chroma" | "chroma_amount" => {
            look.chroma_amount = val.clamp(0.0, 1.0);
            look.chroma = look.chroma_amount > 0.001;
        }
        "fog_density" => {
            look.fog_density = val.max(0.0);
            look.fog = look.fog_density > 0.0005;
        }
        "fog_start" => look.fog_start = val.max(0.0),
        "fog_color" => {
            look.fog_color = [full[0], full[1], full[2]];
            look.fog_world_color = false;
        }
        "volumetric_density" => {
            look.volumetric_density = val.max(0.0);
            look.volumetric = look.volumetric_density > 0.0005;
        }
        "cel_bands" | "screen_size" => {
            look.screen.size = val.max(2.0);
        }
        "screen_amount" => {
            look.screen.amount = val.clamp(0.0, 1.0);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// 24 Dogfooded Built-in `.atlas-fx` Packages
// ---------------------------------------------------------------------------

/// Helper to build a clean procedural PBR surface graph with `MacroInputs`,
/// `Noise` / `Voronoi` / `Texture`, `ColorRamp` / `Mix`, `Remap`, and `Bump`.
#[allow(clippy::too_many_arguments)]
fn surface_graph_noise(
    col_a: [f32; 4],
    col_b: [f32; 4],
    scale: f32,
    detail: f32,
    metallic: f32,
    rough_lo: f32,
    rough_hi: f32,
    bump_strength: f32,
    clearcoat: f32,
    transmission: f32,
    subsurface: f32,
    ior: f32,
) -> (NodeGraph, u32, u32, u32, u32, u32, u32) {
    let mut g = NodeGraph::default_material();
    let p = g.nodes.iter().find(|n| n.kind == NodeKind::Principled).unwrap().id;
    let tc = g.add_node(NodeKind::TexCoord, [-720.0, 0.0]).unwrap();
    let mi = g.add_node(NodeKind::MacroInputs, [-720.0, 180.0]).unwrap();
    let noise = g.add_node(NodeKind::Noise, [-480.0, 0.0]).unwrap();
    let mix = g.add_node(NodeKind::Mix, [-240.0, -40.0]).unwrap();
    let remap = g.add_node(NodeKind::Remap, [-240.0, 140.0]).unwrap();
    let bump = g.add_node(NodeKind::Bump, [-240.0, 300.0]).unwrap();

    if let Some(n) = g.node_mut(noise) {
        n.values[1] = [scale, 0.0, 0.0, 1.0];
        n.values[2] = [detail, 0.0, 0.0, 1.0];
    }
    if let Some(m) = g.node_mut(mix) {
        m.values[1] = col_a;
        m.values[2] = col_b;
    }
    if let Some(r) = g.node_mut(remap) {
        r.values[1] = [0.0, 0.0, 0.0, 1.0];
        r.values[2] = [1.0, 0.0, 0.0, 1.0];
        r.values[3] = [rough_lo, 0.0, 0.0, 1.0];
        r.values[4] = [rough_hi, 0.0, 0.0, 1.0];
        r.values[5] = [1.0, 0.0, 0.0, 1.0];
    }
    if let Some(b) = g.node_mut(bump) {
        b.values[0] = [bump_strength, 0.0, 0.0, 1.0];
        b.values[1] = [0.2, 0.0, 0.0, 1.0];
    }
    if let Some(pr) = g.node_mut(p) {
        pr.values[1] = [metallic, 0.0, 0.0, 1.0];
        pr.values[2] = [(rough_lo + rough_hi) * 0.5, 0.0, 0.0, 1.0];
        pr.values[5] = [transmission, 0.0, 0.0, 1.0];
        pr.values[6] = [ior, 0.0, 0.0, 1.0];
        pr.values[7] = [subsurface, 0.0, 0.0, 1.0];
        pr.values[8] = [clearcoat, 0.0, 0.0, 1.0];
    }

    let _ = g.connect(tc, 0, noise, 0);
    let _ = g.connect(noise, 0, mix, 0);
    let _ = g.connect(mix, 0, p, 0);
    let _ = g.connect(noise, 0, remap, 0);
    let _ = g.connect(remap, 0, p, 2);
    let _ = g.connect(noise, 0, bump, 2);
    let _ = g.connect(bump, 0, p, 11);

    (g, p, mi, noise, mix, remap, bump)
}

/// Wire a `MacroInputs` slot through a `Remap` node into `(dst_node, dst_sock)`
/// so dragging the knob updates `u_fx_knobs[slot]` with zero shader recompile.
#[allow(clippy::too_many_arguments)]
fn wire_macro_remap(
    g: &mut NodeGraph,
    mi: u32,
    slot: usize,
    in_min: f32,
    in_max: f32,
    out_min: f32,
    out_max: f32,
    clamp: bool,
    pos: [f32; 2],
    dst_node: u32,
    dst_sock: usize,
) {
    let rm = g.add_node(NodeKind::Remap, pos).unwrap();
    if let Some(r) = g.node_mut(rm) {
        r.mode = if clamp { 0 } else { 1 };
        r.values[1] = [in_min, 0.0, 0.0, 1.0];
        r.values[2] = [in_max, 0.0, 0.0, 1.0];
        r.values[3] = [out_min, 0.0, 0.0, 1.0];
        r.values[4] = [out_max, 0.0, 0.0, 1.0];
        r.values[5] = [1.0, 0.0, 0.0, 1.0];
    }
    let _ = g.connect(mi, slot, rm, 0);
    let _ = g.connect(rm, 0, dst_node, dst_sock);
}

/// Wire a color `MacroInputs` slot into both inputs of `mix` (darker/lighter
/// shades of the chosen tint) via `VectorMath::Scale`, fixing half-baked tint
/// blending and keeping shader compilation constant on color drags.
fn wire_macro_tint_pair(
    g: &mut NodeGraph,
    mi: u32,
    slot: usize,
    dark_scale: f32,
    light_scale: f32,
    mix: u32,
) {
    let dark = g.add_node(NodeKind::VectorMath, [-480.0, -160.0]).unwrap();
    if let Some(d) = g.node_mut(dark) {
        d.mode = 3; // Scale
        d.values[2] = [dark_scale, 0.0, 0.0, 1.0];
    }
    let light = g.add_node(NodeKind::VectorMath, [-480.0, -280.0]).unwrap();
    if let Some(l) = g.node_mut(light) {
        l.mode = 3; // Scale
        l.values[2] = [light_scale, 0.0, 0.0, 1.0];
    }
    let _ = g.connect(mi, slot, dark, 0);
    let _ = g.connect(mi, slot, light, 0);
    let _ = g.connect(dark, 0, mix, 1);
    let _ = g.connect(light, 0, mix, 2);
}

fn surface_builtins() -> Vec<FxPackage> {
    let mut list = Vec::with_capacity(8);

    // 1. Anodized Slate
    {
        let (mut g, p, mi, noise, mix, remap, bump) = surface_graph_noise(
            [0.14, 0.16, 0.20, 1.0],
            [0.22, 0.25, 0.30, 1.0],
            14.0,
            3.0,
            0.82,
            0.22,
            0.38,
            0.12,
            0.15,
            0.0,
            0.0,
            1.5,
        );
        // Featured slots: 0=tint, 1=roughness, 2=grain, 3=metallic.
        wire_macro_tint_pair(&mut g, mi, 0, 0.74, 1.18, mix);
        wire_macro_remap(&mut g, mi, 1, 0.05, 0.85, 0.05, 0.70, true, [-480.0, 140.0], remap, 3);
        wire_macro_remap(&mut g, mi, 1, 0.05, 0.85, 0.15, 0.90, true, [-480.0, 240.0], remap, 4);
        let _ = g.connect(mi, 2, noise, 1);
        let _ = g.connect(mi, 3, p, 1);
        list.push(FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.surface.anodized_slate".into(),
            name: "Anodized Slate".into(),
            category: FxCategory::Surface,
            author: "ATLAS 3D".into(),
            description: "Bead-blasted dark anodized aluminum with crisp specular roll-off.".into(),
            tags: vec!["metal".into(), "anodized".into(), "studio".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::color("tint", "Tint", [0.16, 0.19, 0.24], vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "base_color".into() }, 0.0, 1.0),
                ]),
                ExposedKnob::float("roughness", "Roughness", 0.28, 0.05, 0.85, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "roughness".into() }, 0.05, 0.85),
                ]).with_hard(0.02, 1.0),
                ExposedKnob::float("grain", "Micro Grain", 14.0, 2.0, 40.0, vec![])
                    .with_hard(0.5, 120.0),
                ExposedKnob::float("metallic", "Metallic", 0.82, 0.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "metallic".into() }, 0.0, 1.0),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("bump", "Bump", 0.12, 0.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::NodeInput { node_id: bump, sock: 0 }, 0.0, 1.0),
                ]).with_hard(0.0, 2.0).advanced(),
            ],
            payload: FxPayload::MaterialGraph(g),
        });
    }

    // 2. Worn Titanium
    {
        let (mut g, p, mi, noise, mix, remap, bump) = surface_graph_noise(
            [0.44, 0.45, 0.48, 1.0],
            [0.68, 0.69, 0.72, 1.0],
            9.0,
            4.0,
            0.94,
            0.16,
            0.46,
            0.25,
            0.0,
            0.0,
            0.0,
            1.5,
        );
        // Featured slots: 0=wear, 1=roughness, 2=scale, 3=alloy.
        wire_macro_remap(&mut g, mi, 0, 0.0, 1.0, 0.20, 0.78, true, [-480.0, 140.0], remap, 4);
        wire_macro_remap(&mut g, mi, 0, 0.0, 1.0, 0.05, 0.55, true, [-480.0, 280.0], bump, 0);
        wire_macro_remap(&mut g, mi, 1, 0.06, 0.85, 0.06, 0.65, true, [-480.0, 210.0], remap, 3);
        let _ = g.connect(mi, 2, noise, 1);
        wire_macro_tint_pair(&mut g, mi, 3, 0.76, 1.18, mix);
        list.push(FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.surface.worn_titanium".into(),
            name: "Worn Titanium".into(),
            category: FxCategory::Surface,
            author: "ATLAS 3D".into(),
            description: "Brushed aerospace titanium with subtle edge scuffs and roughness variation.".into(),
            tags: vec!["metal".into(), "titanium".into(), "worn".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::float("wear", "Edge Wear", 0.35, 0.0, 1.0, vec![])
                    .with_hard(0.0, 1.5),
                ExposedKnob::float("roughness", "Roughness", 0.30, 0.06, 0.85, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "roughness".into() }, 0.06, 0.85),
                ]).with_hard(0.02, 1.0),
                ExposedKnob::float("scale", "Scuff Scale", 9.0, 2.0, 32.0, vec![])
                    .with_hard(0.5, 100.0),
                ExposedKnob::color("alloy", "Alloy Tint", [0.56, 0.57, 0.60], vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "base_color".into() }, 0.0, 1.0),
                ]),
                ExposedKnob::float("metallic", "Metallic", 0.94, 0.5, 1.0, vec![
                    KnobBinding::new(BindingTarget::NodeInput { node_id: p, sock: 1 }, 0.5, 1.0),
                    KnobBinding::new(BindingTarget::MaterialField { field: "metallic".into() }, 0.5, 1.0),
                ]).with_hard(0.0, 1.0).advanced(),
            ],
            payload: FxPayload::MaterialGraph(g),
        });
    }

    // 3. Brushed Brass
    {
        let (mut g, p, mi, noise, mix, remap, bump) = surface_graph_noise(
            [0.72, 0.53, 0.22, 1.0],
            [0.86, 0.70, 0.34, 1.0],
            18.0,
            2.0,
            0.96,
            0.14,
            0.34,
            0.16,
            0.0,
            0.0,
            0.0,
            1.5,
        );
        // Stretch UVs via Mapping for linear brushed grain.
        let map = g.add_node(NodeKind::Mapping, [-600.0, 0.0]).unwrap();
        if let Some(m) = g.node_mut(map) {
            m.values[3] = [1.0, 14.0, 1.0, 1.0];
        }
        if let Some(tc) = g.nodes.iter().find(|n| n.kind == NodeKind::TexCoord).map(|n| n.id) {
            let _ = g.connect(tc, 0, map, 0);
            let _ = g.connect(map, 0, noise, 0);
        }
        // Featured slots: 0=tone, 1=brush, 2=roughness, 3=patina.
        wire_macro_tint_pair(&mut g, mi, 0, 0.82, 1.12, mix);
        let _ = g.connect(mi, 1, noise, 1);
        wire_macro_remap(&mut g, mi, 2, 0.05, 0.65, 0.05, 0.55, true, [-480.0, 140.0], remap, 3);
        wire_macro_remap(&mut g, mi, 2, 0.05, 0.65, 0.14, 0.72, true, [-480.0, 220.0], remap, 4);
        wire_macro_remap(&mut g, mi, 3, 0.0, 1.0, 0.02, 0.50, true, [-480.0, 300.0], bump, 0);
        list.push(FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.surface.brushed_brass".into(),
            name: "Brushed Brass".into(),
            category: FxCategory::Surface,
            author: "ATLAS 3D".into(),
            description: "Warm directional brushed brass with machined micro-streaks.".into(),
            tags: vec!["metal".into(), "brass".into(), "gold".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::color("tone", "Brass Tone", [0.80, 0.62, 0.28], vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "base_color".into() }, 0.0, 1.0),
                ]),
                ExposedKnob::float("brush", "Brush Density", 18.0, 4.0, 48.0, vec![])
                    .with_hard(1.0, 120.0),
                ExposedKnob::float("roughness", "Roughness", 0.22, 0.05, 0.65, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "roughness".into() }, 0.05, 0.65),
                ]).with_hard(0.02, 1.0),
                ExposedKnob::float("patina", "Patina", 0.18, 0.0, 1.0, vec![])
                    .with_hard(0.0, 1.5),
                ExposedKnob::float("metallic", "Metallic", 0.96, 0.5, 1.0, vec![
                    KnobBinding::new(BindingTarget::NodeInput { node_id: p, sock: 1 }, 0.5, 1.0),
                    KnobBinding::new(BindingTarget::MaterialField { field: "metallic".into() }, 0.5, 1.0),
                ]).with_hard(0.0, 1.0).advanced(),
            ],
            payload: FxPayload::MaterialGraph(g),
        });
    }

    // 4. Frosted Glass
    {
        let (mut g, p, mi, noise, mix, remap, bump) = surface_graph_noise(
            [0.86, 0.94, 0.98, 1.0],
            [0.94, 0.98, 1.0, 1.0],
            24.0,
            2.0,
            0.0,
            0.18,
            0.34,
            0.08,
            0.25,
            0.92,
            0.0,
            1.48,
        );
        // Featured slots: 0=frost, 1=transmission, 2=ior, 3=tint.
        wire_macro_remap(&mut g, mi, 0, 0.02, 0.80, 0.02, 0.65, true, [-480.0, 140.0], remap, 3);
        wire_macro_remap(&mut g, mi, 0, 0.02, 0.80, 0.06, 0.85, true, [-480.0, 220.0], remap, 4);
        let _ = g.connect(mi, 1, p, 5);
        let _ = g.connect(mi, 2, p, 6);
        wire_macro_tint_pair(&mut g, mi, 3, 0.94, 1.04, mix);
        list.push(FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.surface.frosted_glass".into(),
            name: "Frosted Glass".into(),
            category: FxCategory::Surface,
            author: "ATLAS 3D".into(),
            description: "Acid-etched architectural glass with soft transmission and physical IOR.".into(),
            tags: vec!["glass".into(), "transmissive".into(), "frosted".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::float("frost", "Frost", 0.24, 0.02, 0.80, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "roughness".into() }, 0.02, 0.80),
                ]).with_hard(0.01, 1.0),
                ExposedKnob::float("transmission", "Transmission", 0.92, 0.2, 1.0, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "transmission".into() }, 0.2, 1.0),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("ior", "IOR", 1.48, 1.1, 2.2, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "ior".into() }, 1.1, 2.2),
                ]).with_hard(1.0, 2.8),
                ExposedKnob::color("tint", "Glass Tint", [0.88, 0.95, 0.99], vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "base_color".into() }, 0.0, 1.0),
                ]),
                ExposedKnob::float("grain", "Etch Grain", 24.0, 4.0, 60.0, vec![
                    KnobBinding::new(BindingTarget::NodeInput { node_id: noise, sock: 1 }, 4.0, 60.0),
                    KnobBinding::new(BindingTarget::NodeInput { node_id: bump, sock: 0 }, 0.02, 0.25),
                ]).with_hard(1.0, 120.0).advanced(),
            ],
            payload: FxPayload::MaterialGraph(g),
        });
    }

    // 5. Sculpt Clay
    {
        let (mut g, p, mi, noise, mix, remap, bump) = surface_graph_noise(
            [0.64, 0.34, 0.24, 1.0],
            [0.74, 0.43, 0.32, 1.0],
            12.0,
            3.0,
            0.0,
            0.55,
            0.78,
            0.22,
            0.0,
            0.0,
            0.22,
            1.45,
        );
        // Featured slots: 0=color, 1=roughness, 2=subsurface, 3=tooth.
        wire_macro_tint_pair(&mut g, mi, 0, 0.88, 1.12, mix);
        wire_macro_remap(&mut g, mi, 1, 0.25, 0.95, 0.25, 0.85, true, [-480.0, 140.0], remap, 3);
        wire_macro_remap(&mut g, mi, 1, 0.25, 0.95, 0.40, 0.98, true, [-480.0, 220.0], remap, 4);
        let _ = g.connect(mi, 2, p, 7);
        let _ = g.connect(mi, 3, bump, 0);
        wire_macro_remap(&mut g, mi, 3, 0.0, 0.8, 4.0, 26.0, false, [-480.0, 300.0], noise, 1);
        list.push(FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.surface.sculpt_clay".into(),
            name: "Sculpt Clay".into(),
            category: FxCategory::Surface,
            author: "ATLAS 3D".into(),
            description: "Matte terracotta studio clay with warm subsurface bounce for form reading.".into(),
            tags: vec!["clay".into(), "sculpt".into(), "matte".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::color("color", "Clay Color", [0.68, 0.38, 0.28], vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "base_color".into() }, 0.0, 1.0),
                ]),
                ExposedKnob::float("roughness", "Roughness", 0.65, 0.25, 0.95, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "roughness".into() }, 0.25, 0.95),
                ]).with_hard(0.05, 1.0),
                ExposedKnob::float("subsurface", "Subsurface", 0.22, 0.0, 0.8, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "subsurface".into() }, 0.0, 0.8),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("tooth", "Clay Grain", 0.22, 0.0, 0.8, vec![])
                    .with_hard(0.0, 1.5),
            ],
            payload: FxPayload::MaterialGraph(g),
        });
    }

    // 6. Car Paint Clearcoat
    {
        let (mut g, p, mi, noise, mix, remap, _bump) = surface_graph_noise(
            [0.62, 0.06, 0.08, 1.0],
            [0.86, 0.14, 0.16, 1.0],
            36.0,
            2.0,
            0.78,
            0.14,
            0.24,
            0.04,
            1.0,
            0.0,
            0.0,
            1.5,
        );
        // Featured slots: 0=paint, 1=clearcoat, 2=flake, 3=roughness.
        wire_macro_tint_pair(&mut g, mi, 0, 0.78, 1.18, mix);
        let _ = g.connect(mi, 1, p, 8);
        let _ = g.connect(mi, 2, p, 1);
        wire_macro_remap(&mut g, mi, 2, 0.0, 1.0, 12.0, 64.0, false, [-480.0, 300.0], noise, 1);
        wire_macro_remap(&mut g, mi, 3, 0.03, 0.55, 0.03, 0.45, true, [-480.0, 140.0], remap, 3);
        wire_macro_remap(&mut g, mi, 3, 0.03, 0.55, 0.08, 0.60, true, [-480.0, 220.0], remap, 4);
        list.push(FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.surface.car_paint_clearcoat".into(),
            name: "Car Paint Clearcoat".into(),
            category: FxCategory::Surface,
            author: "ATLAS 3D".into(),
            description: "Metallic flake automotive paint sealed under a mirror-gloss clearcoat.".into(),
            tags: vec!["automotive".into(), "clearcoat".into(), "gloss".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::color("paint", "Base Paint", [0.74, 0.08, 0.10], vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "base_color".into() }, 0.0, 1.0),
                ]),
                ExposedKnob::float("clearcoat", "Clearcoat", 1.0, 0.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "clearcoat".into() }, 0.0, 1.0),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("flake", "Metallic Flake", 0.78, 0.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "metallic".into() }, 0.0, 1.0),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("roughness", "Polish", 0.16, 0.03, 0.55, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "roughness".into() }, 0.03, 0.55),
                ]).with_hard(0.01, 1.0),
            ],
            payload: FxPayload::MaterialGraph(g),
        });
    }

    // 7. Procedural Wood
    {
        let (mut g, _p, mi, noise, mix, remap, bump) = surface_graph_noise(
            [0.34, 0.19, 0.10, 1.0],
            [0.58, 0.38, 0.21, 1.0],
            8.0,
            4.0,
            0.0,
            0.42,
            0.68,
            0.24,
            0.12,
            0.0,
            0.0,
            1.5,
        );
        let map = g.add_node(NodeKind::Mapping, [-600.0, 0.0]).unwrap();
        if let Some(m) = g.node_mut(map) {
            m.values[3] = [1.5, 9.0, 1.5, 1.0];
        }
        if let Some(tc) = g.nodes.iter().find(|n| n.kind == NodeKind::TexCoord).map(|n| n.id) {
            let _ = g.connect(tc, 0, map, 0);
            let _ = g.connect(map, 0, noise, 0);
        }
        // Featured slots: 0=heartwood, 1=grain, 2=lacquer, 3=relief.
        wire_macro_tint_pair(&mut g, mi, 0, 0.68, 1.24, mix);
        let _ = g.connect(mi, 1, noise, 1);
        wire_macro_remap(&mut g, mi, 2, 0.15, 0.90, 0.15, 0.78, true, [-480.0, 140.0], remap, 3);
        wire_macro_remap(&mut g, mi, 2, 0.15, 0.90, 0.30, 0.95, true, [-480.0, 220.0], remap, 4);
        let _ = g.connect(mi, 3, bump, 0);
        list.push(FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.surface.procedural_wood".into(),
            name: "Procedural Wood".into(),
            category: FxCategory::Surface,
            author: "ATLAS 3D".into(),
            description: "Natural hardwood planks with stretched procedural grain and satin lacquer.".into(),
            tags: vec!["wood".into(), "organic".into(), "architectural".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::color("heartwood", "Wood Tone", [0.46, 0.28, 0.14], vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "base_color".into() }, 0.0, 1.0),
                ]),
                ExposedKnob::float("grain", "Grain Scale", 8.0, 2.0, 24.0, vec![])
                    .with_hard(0.5, 80.0),
                ExposedKnob::float("lacquer", "Roughness", 0.50, 0.15, 0.90, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "roughness".into() }, 0.15, 0.90),
                ]).with_hard(0.05, 1.0),
                ExposedKnob::float("relief", "Grain Depth", 0.24, 0.0, 0.85, vec![])
                    .with_hard(0.0, 1.5),
            ],
            payload: FxPayload::MaterialGraph(g),
        });
    }

    // 8. Weathered Rust
    {
        let (mut g, p, mi, noise, mix, remap, bump) = surface_graph_noise(
            [0.24, 0.22, 0.21, 1.0],
            [0.54, 0.20, 0.08, 1.0],
            6.5,
            5.0,
            0.35,
            0.48,
            0.92,
            0.55,
            0.0,
            0.0,
            0.0,
            1.5,
        );
        // Featured slots: 0=rust, 1=scale, 2=pitting, 3=oxide.
        wire_macro_remap(&mut g, mi, 0, 0.0, 1.0, 0.85, 0.05, true, [-480.0, 140.0], p, 1);
        wire_macro_remap(&mut g, mi, 0, 0.0, 1.0, 0.40, 0.98, true, [-480.0, 220.0], remap, 4);
        let _ = g.connect(mi, 1, noise, 1);
        let _ = g.connect(mi, 2, bump, 0);
        let _ = g.connect(mi, 3, mix, 2);
        list.push(FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.surface.weathered_rust".into(),
            name: "Weathered Rust".into(),
            category: FxCategory::Surface,
            author: "ATLAS 3D".into(),
            description: "Oxidized steel pitting blending bare metal with rough iron-oxide crusts.".into(),
            tags: vec!["rust".into(), "weathered".into(), "industrial".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::float("rust", "Oxidation", 0.55, 0.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "metallic".into() }, 0.85, 0.05),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("scale", "Patch Scale", 6.5, 1.5, 22.0, vec![])
                    .with_hard(0.5, 80.0),
                ExposedKnob::float("pitting", "Pitting Depth", 0.55, 0.0, 1.0, vec![])
                    .with_hard(0.0, 2.0),
                ExposedKnob::color("oxide", "Oxide Hue", [0.54, 0.20, 0.08], vec![
                    KnobBinding::new(BindingTarget::MaterialField { field: "base_color".into() }, 0.0, 1.0),
                ]),
            ],
            payload: FxPayload::MaterialGraph(g),
        });
    }

    list
}

fn geometry_builtins() -> Vec<FxPackage> {
    let mut list = Vec::with_capacity(6);

    // 9. Stylized Bevel (wired directly to Wave 1's ModKind::Bevel { width, segments, profile })
    list.push(FxPackage {
        format_version: FX_FORMAT_VERSION,
        id: "atlas.geo.stylized_bevel".into(),
        name: "Stylized Bevel".into(),
        category: FxCategory::Geometry,
        author: "ATLAS 3D".into(),
        description: "Multi-segment edge bevel with live profile shaping (chamfer, round, or cove).".into(),
        tags: vec!["bevel".into(), "hard-surface".into(), "modeling".into()],
        builtin: true,
        knobs: vec![
            ExposedKnob::float("width", "Width", 0.08, 0.0, 0.40, vec![
                KnobBinding::curved(BindingTarget::ModifierField { mod_index: 0, field: "width".into() }, 0.0, 0.40, 1.3),
            ]).with_hard(0.0, 2.0),
            ExposedKnob::int("segments", "Segments", 3, 1, 6, 1, 8, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 0, field: "segments".into() }, 1.0, 6.0),
            ]),
            ExposedKnob::float("profile", "Profile", 0.5, 0.0, 1.0, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 0, field: "profile".into() }, 0.0, 1.0),
            ]).with_hard(0.0, 1.0),
        ],
        payload: FxPayload::ModifierStack(vec![Modifier {
            kind: ModKind::Bevel { width: 0.08, segments: 3, profile: 0.5 },
            enabled: true,
        }]),
    });

    // 10. Surface Scatter (GeometryGraph: GroupInput -> DistributePoints -> InstanceOnPoints + Join)
    {
        let mut g = NodeGraph::default_geometry();
        let inp = g.nodes.iter().find(|n| n.kind == NodeKind::GroupInput).unwrap().id;
        let out = g.nodes.iter().find(|n| n.kind == NodeKind::GroupOutput).unwrap().id;
        let dist = g.add_node(NodeKind::DistributePoints, [180.0, -80.0]).unwrap();
        let prim = g.add_node(NodeKind::PrimitiveNode, [180.0, 120.0]).unwrap();
        let inst = g.add_node(NodeKind::InstanceOnPoints, [400.0, 0.0]).unwrap();
        let join = g.add_node(NodeKind::Join, [620.0, 0.0]).unwrap();

        if let Some(d) = g.node_mut(dist) {
            d.values[1] = [6.0, 0.0, 0.0, 1.0];
            d.values[2] = [1.0, 0.0, 0.0, 1.0];
        }
        if let Some(p) = g.node_mut(prim) {
            p.mode = 1; // UV Sphere
            p.values[0] = [0.5, 0.0, 0.0, 1.0];
        }
        if let Some(i) = g.node_mut(inst) {
            i.values[2] = [0.14, 0.0, 0.0, 1.0];
        }
        let _ = g.connect(inp, 0, dist, 0);
        let _ = g.connect(dist, 0, inst, 0);
        let _ = g.connect(prim, 0, inst, 1);
        let _ = g.connect(inp, 0, join, 0);
        let _ = g.connect(inst, 0, join, 1);
        let _ = g.connect(join, 0, out, 0);

        list.push(FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.geo.surface_scatter".into(),
            name: "Surface Scatter".into(),
            category: FxCategory::Geometry,
            author: "ATLAS 3D".into(),
            description: "Non-destructive geometry-node scattering of procedural details over faces.".into(),
            tags: vec!["scatter".into(), "nodes".into(), "instancing".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::float("density", "Density", 6.0, 0.5, 30.0, vec![
                    KnobBinding::new(BindingTarget::NodeInput { node_id: dist, sock: 1 }, 0.5, 30.0),
                ]).with_hard(0.0, 120.0),
                ExposedKnob::float("scale", "Instance Scale", 0.14, 0.02, 0.50, vec![
                    KnobBinding::new(BindingTarget::NodeInput { node_id: inst, sock: 2 }, 0.02, 0.50),
                ]).with_hard(0.01, 2.0),
                ExposedKnob::int("seed", "Seed", 1, 0, 99, 0, 9999, vec![
                    KnobBinding::new(BindingTarget::NodeInput { node_id: dist, sock: 2 }, 0.0, 99.0),
                ]),
            ],
            payload: FxPayload::GeometryGraph(g),
        });
    }

    // 11. Wireframe Cage
    list.push(FxPackage {
        format_version: FX_FORMAT_VERSION,
        id: "atlas.geo.wireframe_cage".into(),
        name: "Wireframe Cage".into(),
        category: FxCategory::Geometry,
        author: "ATLAS 3D".into(),
        description: "Converts edges into a structural lattice frame with optional beveling.".into(),
        tags: vec!["wireframe".into(), "cage".into(), "lattice".into()],
        builtin: true,
        knobs: vec![
            ExposedKnob::float("thickness", "Strut Width", 0.04, 0.005, 0.20, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 0, field: "thickness".into() }, 0.005, 0.20),
            ]).with_hard(0.002, 1.0),
            ExposedKnob::float("depth", "Strut Depth", 0.02, 0.0, 0.20, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 0, field: "depth".into() }, 0.0, 0.20),
            ]).with_hard(0.0, 1.0),
            ExposedKnob::float("bevel", "Edge Chamfer", 0.0, 0.0, 0.05, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 1, field: "width".into() }, 0.0, 0.05),
            ]).with_hard(0.0, 0.25),
        ],
        payload: FxPayload::ModifierStack(vec![
            Modifier { kind: ModKind::Wireframe { thickness: 0.04, depth: 0.02 }, enabled: true },
            Modifier { kind: ModKind::Bevel { width: 0.0, segments: 1, profile: 0.5 }, enabled: true },
        ]),
    });

    // 12. Organic Wave
    list.push(FxPackage {
        format_version: FX_FORMAT_VERSION,
        id: "atlas.geo.organic_wave".into(),
        name: "Organic Wave".into(),
        category: FxCategory::Geometry,
        author: "ATLAS 3D".into(),
        description: "Animated ripple deformation paired with Laplacian relaxation for fluid silhouettes.".into(),
        tags: vec!["wave".into(), "organic".into(), "deform".into()],
        builtin: true,
        knobs: vec![
            ExposedKnob::float("height", "Amplitude", 0.22, 0.0, 1.0, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 0, field: "height".into() }, 0.0, 1.0),
            ]).with_hard(0.0, 5.0),
            ExposedKnob::float("width", "Wavelength", 1.5, 0.2, 5.0, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 0, field: "width".into() }, 0.2, 5.0),
            ]).with_hard(0.05, 20.0),
            ExposedKnob::float("speed", "Speed", 0.25, 0.0, 2.0, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 0, field: "speed".into() }, 0.0, 2.0),
            ]).with_hard(-10.0, 10.0),
            ExposedKnob::float("smooth", "Smooth", 0.35, 0.0, 1.0, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 1, field: "factor".into() }, 0.0, 1.0),
            ]).with_hard(0.0, 1.0),
        ],
        payload: FxPayload::ModifierStack(vec![
            Modifier { kind: ModKind::Wave { height: 0.22, width: 1.5, speed: 0.25 }, enabled: true },
            Modifier { kind: ModKind::Smooth { factor: 0.35, iterations: 2 }, enabled: true },
        ]),
    });

    // 13. Terrain Noise
    list.push(FxPackage {
        format_version: FX_FORMAT_VERSION,
        id: "atlas.geo.terrain_noise".into(),
        name: "Terrain Noise".into(),
        category: FxCategory::Geometry,
        author: "ATLAS 3D".into(),
        description: "Subdivision plus 3D fractal displacement for rocky ridges and organic terrain.".into(),
        tags: vec!["terrain".into(), "displace".into(), "noise".into()],
        builtin: true,
        knobs: vec![
            ExposedKnob::int("levels", "Subdiv Levels", 2, 0, 3, 0, 4, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 0, field: "levels".into() }, 0.0, 3.0),
            ]),
            ExposedKnob::float("strength", "Elevation", 0.28, 0.0, 1.2, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 1, field: "strength".into() }, 0.0, 1.2),
            ]).with_hard(0.0, 6.0),
            ExposedKnob::float("scale", "Frequency", 1.4, 0.2, 6.0, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 1, field: "scale".into() }, 0.2, 6.0),
            ]).with_hard(0.05, 30.0),
            ExposedKnob::int("seed", "Seed", 1, 0, 64, 0, 9999, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 1, field: "seed".into() }, 0.0, 64.0),
            ]),
        ],
        payload: FxPayload::ModifierStack(vec![
            Modifier { kind: ModKind::Subdivision { levels: 2, render_levels: None }, enabled: true },
            Modifier { kind: ModKind::Displace { strength: 0.28, scale: 1.4, seed: 1 }, enabled: true },
        ]),
    });

    // 14. Hard-Surface Panel Cuts
    list.push(FxPackage {
        format_version: FX_FORMAT_VERSION,
        id: "atlas.geo.panel_cuts".into(),
        name: "Hard-Surface Panel Cuts".into(),
        category: FxCategory::Geometry,
        author: "ATLAS 3D".into(),
        description: "Thickens shell plates and chamfers seam edges for sci-fi armor panels.".into(),
        tags: vec!["hard-surface".into(), "panels".into(), "armor".into()],
        builtin: true,
        knobs: vec![
            ExposedKnob::float("thickness", "Shell Depth", 0.08, 0.01, 0.40, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 0, field: "thickness".into() }, 0.01, 0.40),
            ]).with_hard(0.002, 2.0),
            ExposedKnob::float("bevel", "Seam Bevel", 0.025, 0.0, 0.12, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 1, field: "width".into() }, 0.0, 0.12),
            ]).with_hard(0.0, 0.5),
            ExposedKnob::int("segments", "Bevel Steps", 2, 1, 5, 1, 8, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 1, field: "segments".into() }, 1.0, 5.0),
            ]),
            ExposedKnob::float("profile", "Seam Profile", 0.65, 0.0, 1.0, vec![
                KnobBinding::new(BindingTarget::ModifierField { mod_index: 1, field: "profile".into() }, 0.0, 1.0),
            ]).with_hard(0.0, 1.0),
        ],
        payload: FxPayload::ModifierStack(vec![
            Modifier { kind: ModKind::Solidify { thickness: 0.08 }, enabled: true },
            Modifier { kind: ModKind::Bevel { width: 0.025, segments: 2, profile: 0.65 }, enabled: true },
        ]),
    });

    list
}

fn look_builtins() -> Vec<FxPackage> {
    vec![
        // 15. AgX Studio Neutral
        FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.look.agx_studio_neutral".into(),
            name: "AgX Studio Neutral".into(),
            category: FxCategory::PostFx,
            author: "ATLAS 3D".into(),
            description: "Balanced AgX studio color grade with natural highlight roll-off.".into(),
            tags: vec!["agx".into(), "studio".into(), "clean".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::float("exposure", "Exposure", 0.0, -2.0, 2.0, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "exposure".into() }, -2.0, 2.0),
                ]).with_hard(-4.0, 4.0),
                ExposedKnob::float("contrast", "Contrast", 1.05, 0.6, 1.6, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "contrast".into() }, 0.6, 1.6),
                ]).with_hard(0.2, 2.5),
                ExposedKnob::float("saturation", "Saturation", 1.0, 0.0, 1.8, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "saturation".into() }, 0.0, 1.8),
                ]).with_hard(0.0, 2.5),
                ExposedKnob::float("bloom", "Soft Bloom", 0.12, 0.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "bloom".into() }, 0.0, 1.0),
                ]).with_hard(0.0, 3.0),
            ],
            payload: FxPayload::LookRecipe(LookPatch {
                enabled: Some(true),
                tonemap: Some(Tonemap::AgX),
                exposure: Some(0.0),
                contrast: Some(1.05),
                saturation: Some(1.0),
                warmth: Some(0.0),
                bloom: Some(true),
                bloom_intensity: Some(0.12),
                bloom_threshold: Some(1.1),
                ..Default::default()
            }),
        },
        // 16. Cinema Teal & Amber
        FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.look.cinema_teal_amber".into(),
            name: "Cinema Teal & Amber".into(),
            category: FxCategory::PostFx,
            author: "ATLAS 3D".into(),
            description: "Filmic theatrical contrast with warm highlights, bloom, and subtle vignette.".into(),
            tags: vec!["cinema".into(), "filmic".into(), "grade".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::float("warmth", "Amber Warmth", 0.28, -1.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "warmth".into() }, -1.0, 1.0),
                ]).with_hard(-1.0, 1.0),
                ExposedKnob::float("contrast", "Contrast", 1.22, 0.7, 1.8, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "contrast".into() }, 0.7, 1.8),
                ]).with_hard(0.2, 2.5),
                ExposedKnob::float("bloom", "Halation", 0.32, 0.0, 1.2, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "bloom".into() }, 0.0, 1.2),
                ]).with_hard(0.0, 3.0),
                ExposedKnob::float("vignette", "Vignette", 0.38, 0.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "vignette".into() }, 0.0, 1.0),
                ]).with_hard(0.0, 1.0),
            ],
            payload: FxPayload::LookRecipe(LookPatch {
                enabled: Some(true),
                tonemap: Some(Tonemap::Filmic),
                exposure: Some(-0.08),
                contrast: Some(1.22),
                saturation: Some(1.14),
                warmth: Some(0.28),
                bloom: Some(true),
                bloom_intensity: Some(0.32),
                bloom_threshold: Some(0.85),
                vignette: Some(true),
                vignette_amount: Some(0.38),
                vignette_size: Some(0.55),
                ..Default::default()
            }),
        },
        // 17. Comic Cel Ink
        FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.look.comic_cel_ink".into(),
            name: "Comic Cel Ink".into(),
            category: FxCategory::PostFx,
            author: "ATLAS 3D".into(),
            description: "Posterized graphic-novel tone bands with punchy comic saturation.".into(),
            tags: vec!["comic".into(), "cel".into(), "stylized".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::int("cel_bands", "Cel Bands", 5, 2, 12, 2, 16, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "cel_bands".into() }, 2.0, 12.0),
                ]),
                ExposedKnob::float("amount", "Ink Blend", 0.85, 0.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "screen_amount".into() }, 0.0, 1.0),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("contrast", "Contrast", 1.28, 0.8, 1.8, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "contrast".into() }, 0.8, 1.8),
                ]).with_hard(0.2, 2.5),
                ExposedKnob::float("saturation", "Vibrance", 1.25, 0.5, 2.0, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "saturation".into() }, 0.5, 2.0),
                ]).with_hard(0.0, 2.5),
            ],
            payload: FxPayload::LookRecipe(LookPatch {
                enabled: Some(true),
                tonemap: Some(Tonemap::Standard),
                contrast: Some(1.28),
                saturation: Some(1.25),
                screen_filter: Some(FilterKind::Posterize),
                screen_amount: Some(0.85),
                screen_size: Some(5.0),
                ..Default::default()
            }),
        },
        // 18. Analog 35mm Grain
        FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.look.analog_35mm_grain".into(),
            name: "Analog 35mm Grain".into(),
            category: FxCategory::PostFx,
            author: "ATLAS 3D".into(),
            description: "Organic silver-halide film grain with warm stock tint and soft vignette.".into(),
            tags: vec!["film".into(), "35mm".into(), "grain".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::float("grain", "Film Grain", 0.24, 0.0, 0.8, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "grain".into() }, 0.0, 0.8),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("warmth", "Stock Warmth", 0.16, -0.6, 0.8, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "warmth".into() }, -0.6, 0.8),
                ]).with_hard(-1.0, 1.0),
                ExposedKnob::float("vignette", "Vignette", 0.30, 0.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "vignette".into() }, 0.0, 1.0),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("exposure", "Exposure", 0.05, -1.5, 1.5, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "exposure".into() }, -1.5, 1.5),
                ]).with_hard(-4.0, 4.0),
            ],
            payload: FxPayload::LookRecipe(LookPatch {
                enabled: Some(true),
                tonemap: Some(Tonemap::Filmic),
                exposure: Some(0.05),
                contrast: Some(1.12),
                saturation: Some(0.92),
                warmth: Some(0.16),
                grain: Some(true),
                grain_amount: Some(0.24),
                vignette: Some(true),
                vignette_amount: Some(0.30),
                ..Default::default()
            }),
        },
        // 19. Retro VHS Scan
        FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.look.retro_vhs_scan".into(),
            name: "Retro VHS Scan".into(),
            category: FxCategory::PostFx,
            author: "ATLAS 3D".into(),
            description: "CRT scanlines, chromatic aberration fringe, and analog tape noise.".into(),
            tags: vec!["vhs".into(), "retro".into(), "scanlines".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::float("lines", "Scanlines", 240.0, 80.0, 600.0, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "screen_size".into() }, 80.0, 600.0),
                ]).with_hard(60.0, 1080.0),
                ExposedKnob::float("chroma", "Chroma Fringe", 0.45, 0.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "chroma".into() }, 0.0, 1.0),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("grain", "Tape Noise", 0.22, 0.0, 0.8, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "grain".into() }, 0.0, 0.8),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("amount", "CRT Mix", 0.72, 0.0, 1.0, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "screen_amount".into() }, 0.0, 1.0),
                ]).with_hard(0.0, 1.0),
            ],
            payload: FxPayload::LookRecipe(LookPatch {
                enabled: Some(true),
                tonemap: Some(Tonemap::Soft),
                contrast: Some(1.15),
                saturation: Some(1.18),
                chroma: Some(true),
                chroma_amount: Some(0.45),
                grain: Some(true),
                grain_amount: Some(0.22),
                screen_filter: Some(FilterKind::Scanlines),
                screen_amount: Some(0.72),
                screen_size: Some(240.0),
                ..Default::default()
            }),
        },
        // 20. Dramatic Fog Rim
        FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.look.dramatic_fog_rim".into(),
            name: "Dramatic Fog Rim".into(),
            category: FxCategory::PostFx,
            author: "ATLAS 3D".into(),
            description: "Atmospheric distance haze with volumetric glow and cool shadow depth.".into(),
            tags: vec!["fog".into(), "atmosphere".into(), "dramatic".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::float("fog_density", "Fog Density", 0.045, 0.0, 0.20, vec![
                    KnobBinding::curved(BindingTarget::LookField { field: "fog_density".into() }, 0.0, 0.20, 1.5),
                ]).with_hard(0.0, 1.0),
                ExposedKnob::float("fog_start", "Fog Start", 2.0, 0.0, 20.0, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "fog_start".into() }, 0.0, 20.0),
                ]).with_hard(0.0, 100.0),
                ExposedKnob::float("bloom", "Rim Glow", 0.42, 0.0, 1.2, vec![
                    KnobBinding::new(BindingTarget::LookField { field: "bloom".into() }, 0.0, 1.2),
                ]).with_hard(0.0, 3.0),
                ExposedKnob::color("fog_color", "Mist Tint", [0.42, 0.52, 0.68], vec![
                    KnobBinding::new(BindingTarget::LookField { field: "fog_color".into() }, 0.0, 1.0),
                ]),
            ],
            payload: FxPayload::LookRecipe(LookPatch {
                enabled: Some(true),
                tonemap: Some(Tonemap::AgX),
                contrast: Some(1.16),
                warmth: Some(-0.18),
                fog: Some(true),
                fog_world_color: Some(false),
                fog_color: Some([0.42, 0.52, 0.68]),
                fog_density: Some(0.045),
                fog_start: Some(2.0),
                bloom: Some(true),
                bloom_intensity: Some(0.42),
                volumetric: Some(true),
                volumetric_density: Some(0.018),
                ..Default::default()
            }),
        },
    ]
}

fn generator_builtins() -> Vec<FxPackage> {
    vec![
        // 21. Parametric Grid
        FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.gen.parametric_grid".into(),
            name: "Parametric Grid".into(),
            category: FxCategory::Generator,
            author: "ATLAS 3D".into(),
            description: "Spawns a clean 2D array of architectural blocks with height wave modulation.".into(),
            tags: vec!["grid".into(), "array".into(), "procedural".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::int("cols", "Columns", 4, 1, 12, 1, 24, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "cols".into() }, 1.0, 12.0),
                ]),
                ExposedKnob::int("rows", "Rows", 4, 1, 12, 1, 24, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "rows".into() }, 1.0, 12.0),
                ]),
                ExposedKnob::float("spacing", "Spacing", 2.2, 0.5, 6.0, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "spacing".into() }, 0.5, 6.0),
                ]).with_hard(0.2, 20.0),
                ExposedKnob::float("scale", "Block Scale", 0.75, 0.1, 2.0, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "block_scale".into() }, 0.1, 2.0),
                ]).with_hard(0.05, 5.0),
            ],
            payload: FxPayload::RhaiGenerator {
                source: r#"let nx = cols.to_int();
let ny = rows.to_int();
let ox = (nx - 1) * spacing * 0.5;
let oy = (ny - 1) * spacing * 0.5;
for ix in 0..nx {
    for iy in 0..ny {
        let id = add_cube();
        rename(id, "GridTile");
        set_location(id, ix * spacing - ox, iy * spacing - oy, 0.0);
        set_scale(id, block_scale, block_scale, block_scale);
    }
}"#.into(),
            },
        },
        // 22. Spiral Staircase
        FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.gen.spiral_staircase".into(),
            name: "Spiral Staircase".into(),
            category: FxCategory::Generator,
            author: "ATLAS 3D".into(),
            description: "Generates a Z-up helical staircase around a central column.".into(),
            tags: vec!["architecture".into(), "stairs".into(), "spiral".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::int("steps", "Steps", 16, 4, 48, 2, 120, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "steps".into() }, 4.0, 48.0),
                ]),
                ExposedKnob::float("radius", "Radius", 1.8, 0.6, 5.0, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "radius".into() }, 0.6, 5.0),
                ]).with_hard(0.3, 15.0),
                ExposedKnob::float("rise", "Step Rise", 0.24, 0.08, 0.60, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "rise".into() }, 0.08, 0.60),
                ]).with_hard(0.04, 2.0),
                ExposedKnob::float("turns", "Turns", 1.0, 0.25, 3.0, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "turns".into() }, 0.25, 3.0),
                ]).with_hard(0.1, 8.0),
            ],
            payload: FxPayload::RhaiGenerator {
                source: r#"let n = steps.to_int();
let pole = add_primitive("cylinder");
rename(pole, "StairCore");
set_scale(pole, 0.22, 0.22, n * rise * 0.55);
set_location(pole, 0.0, 0.0, n * rise * 0.5);
for i in 0..n {
    let frac = i.to_float() / n.to_float();
    let a = frac * turns * 6.2831853;
    let deg = frac * turns * 360.0;
    let id = add_cube();
    rename(id, "StairStep");
    set_scale(id, radius * 0.55, 0.28, 0.06);
    set_location(id, cos(a) * radius * 0.55, sin(a) * radius * 0.55, i * rise);
    set_rotation(id, 0.0, 0.0, deg);
}"#.into(),
            },
        },
        // 23. Modular Building
        FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.gen.modular_building".into(),
            name: "Modular Building".into(),
            category: FxCategory::Generator,
            author: "ATLAS 3D".into(),
            description: "Stacks stepped architectural floors with a roof parapet for quick city blockouts.".into(),
            tags: vec!["building".into(), "architecture".into(), "city".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::int("floors", "Floors", 5, 1, 20, 1, 60, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "floors".into() }, 1.0, 20.0),
                ]),
                ExposedKnob::float("width", "Footprint", 3.0, 1.0, 10.0, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "width".into() }, 1.0, 10.0),
                ]).with_hard(0.5, 40.0),
                ExposedKnob::float("floor_h", "Floor Height", 1.1, 0.4, 3.0, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "floor_h".into() }, 0.4, 3.0),
                ]).with_hard(0.2, 8.0),
                ExposedKnob::float("taper", "Setback", 0.06, 0.0, 0.25, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "taper".into() }, 0.0, 0.25),
                ]).with_hard(0.0, 0.45),
            ],
            payload: FxPayload::RhaiGenerator {
                source: r#"let n = floors.to_int();
for f in 0..n {
    let shrink = 1.0 - (f * taper * 0.5);
    let w = if shrink > 0.25 { width * shrink } else { width * 0.25 };
    let id = add_cube();
    rename(id, "BuildingFloor");
    set_scale(id, w * 0.5, w * 0.5, floor_h * 0.46);
    set_location(id, 0.0, 0.0, (f + 0.5) * floor_h);
}"#.into(),
            },
        },
        // 24. Cable Bridge
        FxPackage {
            format_version: FX_FORMAT_VERSION,
            id: "atlas.gen.cable_bridge".into(),
            name: "Cable Bridge".into(),
            category: FxCategory::Generator,
            author: "ATLAS 3D".into(),
            description: "Spans a catenary suspension bridge segment between two support pylons.".into(),
            tags: vec!["bridge".into(), "cable".into(), "catenary".into()],
            builtin: true,
            knobs: vec![
                ExposedKnob::int("segments", "Deck Planks", 10, 4, 32, 2, 80, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "segments".into() }, 4.0, 32.0),
                ]),
                ExposedKnob::float("span", "Span Length", 10.0, 3.0, 30.0, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "span".into() }, 3.0, 30.0),
                ]).with_hard(1.0, 100.0),
                ExposedKnob::float("sag", "Cable Sag", 0.8, 0.0, 3.0, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "sag".into() }, 0.0, 3.0),
                ]).with_hard(0.0, 10.0),
                ExposedKnob::float("pylon_h", "Pylon Height", 3.5, 1.0, 10.0, vec![
                    KnobBinding::new(BindingTarget::RhaiVar { name: "pylon_h".into() }, 1.0, 10.0),
                ]).with_hard(0.5, 30.0),
            ],
            payload: FxPayload::RhaiGenerator {
                source: r#"let n = segments.to_int();
let half = span * 0.5;
for side in [-1.0, 1.0] {
    let p = add_cube();
    rename(p, "BridgePylon");
    set_scale(p, 0.25, 1.1, pylon_h * 0.5);
    set_location(p, side * half, 0.0, pylon_h * 0.5);
}
for i in 0..n {
    let t = (i + 0.5) / n;
    let u = t * 2.0 - 1.0;
    let x = u * half;
    let z = (u * u - 1.0) * sag;
    let plank = add_cube();
    rename(plank, "BridgeDeck");
    set_scale(plank, (span / n) * 0.44, 0.9, 0.08);
    set_location(plank, x, 0.0, z);
}"#.into(),
            },
        },
    ]
}

/// Return all 24 dogfooded built-in `.atlas-fx` packages shipped with ATLAS 3D.
/// Cached once via `OnceLock` so opening the `+ Add FX` browser performs zero
/// per-frame allocations.
pub fn builtin_catalog() -> &'static [FxPackage] {
    static CATALOG: std::sync::OnceLock<Vec<FxPackage>> = std::sync::OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut catalog = Vec::with_capacity(24);
        catalog.extend(surface_builtins());
        catalog.extend(geometry_builtins());
        catalog.extend(look_builtins());
        catalog.extend(generator_builtins());
        catalog
    })
}

/// Find a built-in `.atlas-fx` package by its stable id.
pub fn builtin_by_id(id: &str) -> Option<FxPackage> {
    builtin_catalog().iter().find(|p| p.id == id).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::MeshRef;
    use crate::primitives::Primitive;
    use crate::scene::{ObjKind, Object, Scene};
    use std::collections::HashSet;

    #[test]
    fn all_24_builtins_valid_round_trip_and_sesh_budget() {
        let cat = builtin_catalog();
        assert_eq!(cat.len(), 24, "expected 24 built-in .atlas-fx packages");

        let mut ids = HashSet::new();
        let mut counts = BTreeMap::new();
        for pkg in cat {
            assert!(pkg.builtin, "{} must be marked builtin", pkg.id);
            assert!(pkg.validate().is_ok(), "invalid package {}", pkg.id);
            assert!(ids.insert(pkg.id.clone()), "duplicate package id {}", pkg.id);
            let featured = pkg.knobs.iter().filter(|k| k.featured).count();
            assert!(
                (1..=4).contains(&featured),
                "{} has {featured} featured knobs (must be 1..=4)",
                pkg.id
            );
            *counts.entry(pkg.category).or_insert(0usize) += 1;

            // Round-trip portable .atlas-fx JSON cleanly.
            let json = pkg.to_json_pretty().unwrap_or_else(|e| panic!("{}: {e}", pkg.id));
            let back = FxPackage::from_json(&json).unwrap_or_else(|e| panic!("{}: {e}", pkg.id));
            assert_eq!(back, *pkg, "JSON round-trip mismatch for {}", pkg.id);
        }
        assert_eq!(counts[&FxCategory::Surface], 8);
        assert_eq!(counts[&FxCategory::Geometry], 6);
        assert_eq!(counts[&FxCategory::PostFx], 6);
        assert_eq!(counts[&FxCategory::Generator], 4);
    }

    #[test]
    fn knob_clamping_unlock_and_curve_remap() {
        let pkg = builtin_by_id("atlas.geo.stylized_bevel").unwrap();
        let mut fx = FxInstance::from_package(pkg);

        // Locked: clamped to soft_max (0.40).
        fx.set_scalar("width", 1.2);
        assert!((fx.get_scalar("width") - 0.40).abs() < 1e-6);

        // Unlock (allow_unclamped = true): exceeds soft_max up to hard_max (2.0).
        assert!(fx.toggle_unlock("width"));
        fx.set_scalar("width", 1.2);
        assert!((fx.get_scalar("width") - 1.2).abs() < 1e-6);
        fx.set_scalar("width", 5.0);
        assert!((fx.get_scalar("width") - 2.0).abs() < 1e-6, "hard_max safety cap must hold");

        // Re-locking re-clamps to soft range.
        assert!(!fx.toggle_unlock("width"));
        assert!((fx.get_scalar("width") - 0.40).abs() < 1e-6);

        // Power-curve remap math check.
        let b = KnobBinding::curved(BindingTarget::LookField { field: "bloom".into() }, 0.0, 2.0, 2.0);
        assert!((FxInstance::eval_binding(0.5, &b) - 0.5).abs() < 1e-6);
        assert!((FxInstance::eval_binding(1.0, &b) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn evaluation_engine_applies_modifiers_material_look_and_uniforms() {
        // ModifierStack: Stylized Bevel modifies base without mutating template.
        let mut bev = FxInstance::from_package(builtin_by_id("atlas.geo.stylized_bevel").unwrap());
        bev.set_scalar("width", 0.20);
        bev.set_scalar("segments", 4.0);
        bev.set_scalar("profile", 0.85);
        let mods = bev.apply_fx_to_modifiers(&[]);
        assert_eq!(mods.len(), 1);
        match mods[0].kind {
            ModKind::Bevel { width, segments, profile } => {
                assert!(width > 0.0 && width < 0.25);
                assert_eq!(segments, 4);
                assert!((profile - 0.85).abs() < 1e-5);
            }
            ref other => panic!("expected Bevel, got {other:?}"),
        }

        // Surface MaterialGraph + uniforms + GLSL compilation.
        let mut surf = FxInstance::from_package(builtin_by_id("atlas.surface.worn_titanium").unwrap());
        surf.set_scalar("roughness", 0.55);
        let g = surf.apply_fx_to_material_graph().expect("material graph");
        assert!(g.sample_material([0.3, 0.7]).is_some());
        assert!(g.to_glsl_pbr().is_some());
        let uniforms = surf.knob_uniform_array();
        assert_eq!(uniforms.len(), 4);
        assert!(uniforms.iter().any(|u| (u[0] - 0.55).abs() < 1e-5));

        // LookRecipe application.
        let mut look_fx = FxInstance::from_package(builtin_by_id("atlas.look.cinema_teal_amber").unwrap());
        look_fx.set_scalar("bloom", 0.75);
        let mut look = Look::default();
        look_fx.apply_fx_to_look(&mut look);
        assert!(look.bloom);
        assert!((look.bloom_intensity - 0.75).abs() < 1e-5);
        assert_eq!(look.tonemap, Tonemap::Filmic);

        // RhaiGenerator execution with injected vars.
        let gen_fx = FxInstance::from_package(builtin_by_id("atlas.gen.spiral_staircase").unwrap());
        let vars = gen_fx.rhai_vars();
        let src = gen_fx.rhai_source().unwrap();
        let out = crate::script::run_with_vars(
            src,
            &vars,
            &Scene::default(),
            &[],
            1.0,
            &crate::script::Options::default(),
        );
        assert_eq!(out.error, None, "generator failed: {:?}", out.error);
        assert!(out.scene.objects.len() >= 16);
    }

    #[test]
    fn fx_rack_survives_atlas_v2_binary_round_trip() {
        let mut scene = Scene::default();
        let mut obj = Object::new(0, "FxCube", ObjKind::Mesh(MeshRef::new(Primitive::Cube.build())));
        let mut bev = FxInstance::from_package(builtin_by_id("atlas.geo.stylized_bevel").unwrap());
        bev.set_scalar("width", 0.15);
        bev.cracked_open = true;
        obj.fx_rack.push(bev);
        obj.fx_rack.push(FxInstance::from_package(builtin_by_id("atlas.surface.anodized_slate").unwrap()));
        let id = scene.add(obj);

        let mut look_fx = FxInstance::from_package(builtin_by_id("atlas.look.dramatic_fog_rim").unwrap());
        look_fx.set_scalar("fog_density", 0.09);
        scene.fx_rack.push(look_fx);

        let bytes = crate::atlas_v2::encode_scene_v2(&scene).expect("encode_scene_v2");
        let back = Scene::from_bytes(&bytes).expect("Scene::from_bytes");

        assert_eq!(back.fx_rack.len(), 1);
        assert_eq!(back.fx_rack[0].package.id, "atlas.look.dramatic_fog_rim");
        assert!((back.fx_rack[0].get_scalar("fog_density") - 0.09).abs() < 1e-6);

        let obj_back = back.get(id).expect("object exists");
        assert_eq!(obj_back.fx_rack.len(), 2);
        assert_eq!(obj_back.fx_rack[0].package.id, "atlas.geo.stylized_bevel");
        assert!(obj_back.fx_rack[0].cracked_open);
        assert!((obj_back.fx_rack[0].get_scalar("width") - 0.15).abs() < 1e-6);
        assert_eq!(obj_back.fx_rack[1].package.id, "atlas.surface.anodized_slate");
    }

    #[test]
    fn spiral_staircase_steps_have_distinct_angles() {
        let gen_fx = FxInstance::from_package(builtin_by_id("atlas.gen.spiral_staircase").unwrap());
        let vars = gen_fx.rhai_vars();
        let src = gen_fx.rhai_source().unwrap();
        let out = crate::script::run_with_vars(
            src,
            &vars,
            &Scene::default(),
            &[],
            1.0,
            &crate::script::Options::default(),
        );
        assert_eq!(out.error, None, "Spiral Staircase failed: {:?}", out.error);
        let steps: Vec<&Object> = out
            .scene
            .objects
            .iter()
            .filter(|o| o.name.starts_with("StairStep"))
            .collect();
        assert_eq!(steps.len(), 16);
        let mut distinct_z_angles = HashSet::new();
        let mut distinct_xy = HashSet::new();
        for s in &steps {
            distinct_z_angles.insert((s.rotation.z * 100.0).round() as i32);
            distinct_xy.insert((
                (s.location.x * 100.0).round() as i32,
                (s.location.y * 100.0).round() as i32,
            ));
        }
        assert_eq!(
            distinct_z_angles.len(),
            16,
            "every step must rotate to a distinct angle along the helix"
        );
        assert!(
            distinct_xy.len() >= 12,
            "steps must spiral around XY instead of stacking vertically"
        );
    }

    #[test]
    fn crack_open_and_node_editor_sync_without_clobbering_edits() {
        // ModifierStack: manual edit in Crack Open updates bound knob and survives re-eval.
        let mut bev = FxInstance::from_package(builtin_by_id("atlas.geo.stylized_bevel").unwrap());
        bev.set_scalar("segments", 3.0);
        bev.sync_values_into_payload();
        if let FxPayload::ModifierStack(ref mut mods) = bev.package.payload {
            if let ModKind::Bevel { segments, .. } = &mut mods[0].kind {
                assert_eq!(*segments, 3);
                *segments = 5;
            }
        }
        bev.sync_from_cracked_modifier(0, "segments", 5.0);
        let evaluated = bev.apply_fx_to_modifiers(&[]);
        match evaluated[0].kind {
            ModKind::Bevel { segments, .. } => assert_eq!(segments, 5),
            ref other => panic!("expected Bevel, got {other:?}"),
        }

        // MaterialGraph: live knobs inject on open, and manual edits survive re-eval.
        let mut surf = FxInstance::from_package(builtin_by_id("atlas.surface.worn_titanium").unwrap());
        surf.set_scalar("roughness", 0.65);
        let mut opened = surf.graph_with_live_knobs(Domain::Material).unwrap();
        let macro_node = opened.nodes.iter_mut().find(|n| n.kind == NodeKind::MacroInputs);
        if let Some(mn) = macro_node {
            mn.values[0][0] = 0.77;
        }
        surf.sync_from_node_graph(&opened);
        let after = surf.knob_uniform_array();
        if opened.nodes.iter().any(|n| n.kind == NodeKind::MacroInputs) {
            assert!((after[0][0] - 0.77).abs() < 1e-4);
        }
    }

    #[test]
    fn all_8_surface_builtins_use_macro_inputs_with_zero_recompile_on_drag() {
        let surface_pkgs: Vec<&FxPackage> = builtin_catalog()
            .iter()
            .filter(|p| p.category == FxCategory::Surface)
            .collect();
        assert_eq!(surface_pkgs.len(), 8);

        for pkg in surface_pkgs {
            let mut fx = FxInstance::from_package(pkg.clone());
            let g0 = fx.apply_fx_to_material_graph().expect("material graph");
            let glsl0 = g0.to_glsl_pbr().expect("glsl pbr");
            assert!(
                glsl0.uses_fx_knobs,
                "{} must wire MacroInputs so u_fx_knobs drives live GPU uniforms",
                pkg.id
            );
            assert!(
                glsl0.source.contains("uniform vec4 u_fx_knobs[4];"),
                "{} must declare u_fx_knobs[4]",
                pkg.id
            );
            let u0 = fx.knob_uniform_array();

            // Drag every featured knob (both scalar and color) and verify GLSL hash stays constant!
            for knob in pkg.featured_knobs() {
                match knob.kind {
                    KnobKind::ColorRgb => {
                        fx.set_color(&knob.id, [0.92, 0.18, 0.34]);
                    }
                    _ => {
                        let mid = knob.soft_min + (knob.soft_max - knob.soft_min) * 0.73;
                        fx.set_scalar(&knob.id, mid);
                    }
                }
            }

            let g1 = fx.apply_fx_to_material_graph().expect("material graph after drag");
            let glsl1 = g1.to_glsl_pbr().expect("glsl pbr after drag");
            assert_eq!(
                glsl0.hash, glsl1.hash,
                "{} recompiled GLSL shader when dragging featured knobs!",
                pkg.id
            );
            let u1 = fx.knob_uniform_array();
            assert_ne!(u0, u1, "{} must update u_fx_knobs uniforms on drag", pkg.id);
        }
    }

    #[test]
    fn mobile_profile_preserves_grain_chroma_and_fog_look_recipes() {
        for (id, expect_grain, expect_chroma, expect_fog) in [
            ("atlas.look.analog_35mm_grain", true, false, false),
            ("atlas.look.retro_vhs_scan", true, true, false),
            ("atlas.look.dramatic_fog_rim", false, false, true),
        ] {
            let fx = FxInstance::from_package(builtin_by_id(id).unwrap());
            let mut look = Look::default();
            fx.apply_fx_to_look(&mut look);
            crate::perf::Profile::Light.settings().limit_look(&mut look);
            assert_eq!(look.grain, expect_grain, "{id} grain on mobile profile");
            assert_eq!(look.chroma, expect_chroma, "{id} chroma on mobile profile");
            assert_eq!(look.fog, expect_fog, "{id} fog on mobile profile");
        }
    }

    #[test]
    fn effect_maker_builds_valid_packages_from_all_four_sources() {
        // 1. From Material
        let mat = Material {
            base_color: [0.2, 0.6, 0.8, 1.0],
            roughness: 0.35,
            metallic: 0.75,
            ..Default::default()
        };
        let mat_pkg = package_from_material("Ocean Metal", &mat, None);
        mat_pkg.validate().expect("material fx valid");
        assert_eq!(mat_pkg.category, FxCategory::Surface);
        let mat_inst = FxInstance::from_package(mat_pkg.clone());
        let glsl = mat_inst
            .apply_fx_to_material_graph()
            .expect("material graph")
            .to_glsl_pbr()
            .expect("glsl compiles");
        assert!(glsl.uses_fx_knobs, "material maker graph wires MacroInputs");

        // 2. From Modifiers
        let mods = vec![
            Modifier { kind: ModKind::Bevel { width: 0.12, segments: 3, profile: 0.5 }, enabled: true },
            Modifier { kind: ModKind::Twist { angle_deg: 45.0 }, enabled: true },
        ];
        let mod_pkg = package_from_modifiers("Twisted Bevel", &mods);
        mod_pkg.validate().expect("modifier fx valid");
        assert_eq!(mod_pkg.category, FxCategory::Geometry);
        assert!(!mod_pkg.knobs.is_empty());
        let mut mod_inst = FxInstance::from_package(mod_pkg);
        let first_id = mod_inst.package.knobs[0].id.clone();
        mod_inst.set_scalar(&first_id, 0.25);
        let eval_mods = mod_inst.apply_fx_to_modifiers(&[]);
        assert_eq!(eval_mods.len(), 2);

        // 3. From Look
        let look = Look {
            exposure: 0.6,
            bloom: true,
            bloom_intensity: 0.8,
            ..Default::default()
        };
        let look_pkg = package_from_look("Bright Bloom", &look);
        look_pkg.validate().expect("look fx valid");
        assert_eq!(look_pkg.category, FxCategory::PostFx);
        let look_inst = FxInstance::from_package(look_pkg);
        let mut dst = Look::default();
        look_inst.apply_fx_to_look(&mut dst);
        assert!((dst.exposure - 0.6).abs() < 1e-4);
        assert!(dst.bloom);

        // 4. Blank Rhai Generator executes cleanly in Z-up
        let gen_pkg = package_blank_rhai("Ring Pillars");
        gen_pkg.validate().expect("rhai fx valid");
        assert_eq!(gen_pkg.category, FxCategory::Generator);
        let gen_inst = FxInstance::from_package(gen_pkg);
        let src = gen_inst.rhai_source().expect("rhai source");
        let vars = gen_inst.rhai_vars();
        let opts = crate::script::Options { project_dir: None, files_anywhere: false };
        let res = crate::script::run_with_vars(src, &vars, &crate::scene::Scene::default(), &[], 1.0, &opts);
        assert!(res.error.is_none(), "starter rhai script error: {:?}", res.error);
        assert_eq!(res.scene.objects.len(), 6, "default count=6 spawns 6 pillars");

        // 5. Save as Custom FX bakes live tweaked values into defaults
        let mut baked_inst = FxInstance::from_package(mat_pkg);
        baked_inst.set_scalar("roughness", 0.88);
        let custom = fx_package_from_instance(&baked_inst, "Matte Ocean");
        assert!(!custom.builtin);
        let rk = custom.knobs.iter().find(|k| k.id == "roughness").unwrap();
        assert!((rk.default[0] - 0.88).abs() < 1e-4);
    }
}
