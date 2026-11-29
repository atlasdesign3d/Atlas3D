//! Screen filters and background blur (#113).
//!
//! * [`ScreenFilter`]: a whole-image look applied after the grade (mono,
//!   sepia, duotone, posterize, pixelate, scanlines…). The CPU functions
//!   here are the reference the shader is checked against.
//! * [`BackgroundBlur`]: "portrait" blur of everything behind the subject,
//!   without needing the physical camera depth of field.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterKind {
    #[default]
    None,
    /// Black and white.
    Mono,
    Sepia,
    Invert,
    /// Few tones per channel (poster / comic).
    Posterize,
    /// Shadows and highlights in two chosen colours.
    Duotone,
    /// Big square pixels.
    Pixelate,
    /// Old monitor: dark lines between the rows.
    Scanlines,
}

impl FilterKind {
    pub const ALL: [FilterKind; 8] = [
        FilterKind::None,
        FilterKind::Mono,
        FilterKind::Sepia,
        FilterKind::Invert,
        FilterKind::Posterize,
        FilterKind::Duotone,
        FilterKind::Pixelate,
        FilterKind::Scanlines,
    ];

    pub fn name(self) -> &'static str {
        match self {
            FilterKind::None => "No filter",
            FilterKind::Mono => "Black and white",
            FilterKind::Sepia => "Sepia",
            FilterKind::Invert => "Invert colors",
            FilterKind::Posterize => "Posterize",
            FilterKind::Duotone => "Duotone",
            FilterKind::Pixelate => "Pixelate",
            FilterKind::Scanlines => "Scanlines",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            FilterKind::None => "The image as it is.",
            FilterKind::Mono => "Removes all color.",
            FilterKind::Sepia => "Warm brown tones, like an old photo.",
            FilterKind::Invert => "Swaps light and dark, and every color for its opposite.",
            FilterKind::Posterize => "Only a few tones per color: poster or comic style.",
            FilterKind::Duotone => "Dark parts in one color, bright parts in another.",
            FilterKind::Pixelate => "Large square pixels, like an old game.",
            FilterKind::Scanlines => "Thin dark lines, like an old TV.",
        }
    }

    /// Number sent to the shader.
    pub fn id(self) -> i32 {
        self as i32
    }
}

/// The screen filter of a scene (part of the Look).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenFilter {
    pub kind: FilterKind,
    /// 0 = no effect … 1 = full filter.
    pub amount: f32,
    /// Posterize: tones per channel (2–16). Pixelate: cells across the
    /// image (16–512). Scanlines: lines across the image height (60–1080).
    pub size: f32,
    /// Duotone color of the shadows (display colors, 0–1).
    pub shadow: [f32; 3],
    /// Duotone color of the highlights.
    pub highlight: [f32; 3],
}

impl Default for ScreenFilter {
    fn default() -> Self {
        Self { kind: FilterKind::None, amount: 1.0, size: 6.0, shadow: [0.05, 0.08, 0.3], highlight: [1.0, 0.8, 0.45] }
    }
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

impl ScreenFilter {
    pub fn is_on(&self) -> bool {
        self.kind != FilterKind::None && self.amount > 0.0
    }

    /// What `size` means for the current kind: (min, max, default).
    pub fn size_range(kind: FilterKind) -> Option<(f32, f32, f32)> {
        match kind {
            FilterKind::Posterize => Some((2.0, 16.0, 5.0)),
            FilterKind::Pixelate => Some((16.0, 512.0, 96.0)),
            FilterKind::Scanlines => Some((60.0, 1080.0, 270.0)),
            _ => None,
        }
    }

    /// Size clamped to the range of the current kind.
    pub fn size_value(&self) -> f32 {
        match Self::size_range(self.kind) {
            Some((lo, hi, _)) => self.size.clamp(lo, hi),
            None => self.size,
        }
    }

    /// Filter one display color (0–1, sRGB-encoded) at the end of the
    /// pipeline. Pixelate only moves the sampling position (see
    /// [`ScreenFilter::cell_center`]), so it leaves the color alone here.
    /// `y` is the vertical position in the frame, 0 (top) … 1 (bottom).
    pub fn apply(&self, c: [f32; 3], y: f32) -> [f32; 3] {
        if !self.is_on() {
            return c;
        }
        let f = match self.kind {
            FilterKind::None | FilterKind::Pixelate => c,
            FilterKind::Mono => {
                let l = luma(c);
                [l, l, l]
            }
            FilterKind::Sepia => {
                let l = luma(c);
                // A brown tone ramp scaled by the brightness.
                [(l * 1.07).min(1.0), (l * 0.74).min(1.0), (l * 0.43).min(1.0)]
            }
            FilterKind::Invert => [1.0 - c[0], 1.0 - c[1], 1.0 - c[2]],
            FilterKind::Posterize => {
                let n = self.size_value().round().max(2.0) - 1.0;
                c.map(|v| (v * n).round() / n)
            }
            FilterKind::Duotone => {
                let l = luma(c);
                std::array::from_fn(|i| self.shadow[i] + (self.highlight[i] - self.shadow[i]) * l)
            }
            FilterKind::Scanlines => {
                let lines = self.size_value();
                let k = 0.5 + 0.5 * (y * lines * std::f32::consts::TAU).cos();
                // Rows alternate between full brightness and 45 % of it.
                let g = 0.45 + 0.55 * k;
                c.map(|v| v * g)
            }
        };
        let a = self.amount.clamp(0.0, 1.0);
        std::array::from_fn(|i| c[i] + (f[i] - c[i]) * a)
    }

    /// Pixelate: the position (0–1) the image is sampled at for `uv`, with
    /// `aspect` = width/height so the cells are square.
    pub fn cell_center(&self, uv: [f32; 2], aspect: f32) -> [f32; 2] {
        if self.kind != FilterKind::Pixelate || self.amount <= 0.0 {
            return uv;
        }
        let nx = self.size_value().round().max(1.0);
        let ny = (nx / aspect.max(1e-3)).round().max(1.0);
        let snap = |v: f32, n: f32| ((v * n).floor().min(n - 1.0) + 0.5) / n;
        let q = [snap(uv[0], nx), snap(uv[1], ny)];
        // `amount` blends between the sharp and the pixelated position.
        let a = self.amount.clamp(0.0, 1.0);
        [uv[0] + (q[0] - uv[0]) * a, uv[1] + (q[1] - uv[1]) * a]
    }
}

/// Blur of everything farther than the subject, like a portrait photo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackgroundBlur {
    pub enabled: bool,
    /// 0 = none … 1 = very blurry.
    pub amount: f32,
}

impl Default for BackgroundBlur {
    fn default() -> Self {
        Self { enabled: false, amount: 0.4 }
    }
}

impl BackgroundBlur {
    /// Widest blur circle (fraction of the image width) at infinity.
    pub const MAX_COC: f32 = 0.03;

    pub fn is_on(&self) -> bool {
        self.enabled && self.amount > 0.0
    }

    /// Blur circle of the farthest things, as a fraction of the image width.
    pub fn coc(&self) -> f32 {
        self.amount.clamp(0.0, 1.0) * Self::MAX_COC
    }

    /// Blur circle (image widths) of a point at distance `z` when the
    /// sharp plane is at `focus`: nothing in front of it blurs.
    pub fn coc_at(&self, focus: f32, z: f32) -> f32 {
        if z <= focus {
            0.0
        } else {
            self.coc() * (z - focus) / z.max(1e-4)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(kind: FilterKind) -> ScreenFilter {
        ScreenFilter { kind, ..Default::default() }
    }

    #[test]
    fn off_or_zero_amount_changes_nothing() {
        let c = [0.2, 0.5, 0.9];
        assert_eq!(f(FilterKind::None).apply(c, 0.3), c);
        let mut s = f(FilterKind::Invert);
        s.amount = 0.0;
        assert!(!s.is_on());
        assert_eq!(s.apply(c, 0.3), c);
    }

    #[test]
    fn mono_is_grey_with_the_same_brightness() {
        let c = [0.8, 0.2, 0.1];
        let m = f(FilterKind::Mono).apply(c, 0.0);
        assert!((m[0] - m[1]).abs() < 1e-6 && (m[1] - m[2]).abs() < 1e-6);
        assert!((m[0] - luma(c)).abs() < 1e-6);
    }

    #[test]
    fn sepia_is_warm_and_keeps_black_and_white_ordered() {
        let s = f(FilterKind::Sepia);
        assert_eq!(s.apply([0.0; 3], 0.0), [0.0; 3]);
        let w = s.apply([1.0; 3], 0.0);
        assert!(w[0] >= w[1] && w[1] >= w[2], "{w:?}");
        assert!(w.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn invert_twice_is_identity() {
        let s = f(FilterKind::Invert);
        let c = [0.1, 0.6, 0.95];
        let r = s.apply(s.apply(c, 0.0), 0.0);
        for i in 0..3 {
            assert!((r[i] - c[i]).abs() < 1e-6);
        }
    }

    #[test]
    fn posterize_snaps_to_the_requested_number_of_tones() {
        let mut s = f(FilterKind::Posterize);
        s.size = 4.0;
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..=100 {
            let v = s.apply([i as f32 / 100.0; 3], 0.0)[0];
            seen.insert((v * 1000.0).round() as i32);
        }
        assert_eq!(seen.len(), 4, "{seen:?}");
        assert!(seen.contains(&0) && seen.contains(&1000));
    }

    #[test]
    fn duotone_maps_black_and_white_to_the_two_colors() {
        let s = f(FilterKind::Duotone);
        assert_eq!(s.apply([0.0; 3], 0.0), s.shadow);
        let h = s.apply([1.0; 3], 0.0);
        for (a, b) in h.iter().zip(s.highlight) {
            assert!((a - b).abs() < 1e-5);
        }
    }

    #[test]
    fn amount_blends_with_the_original() {
        let mut s = f(FilterKind::Invert);
        s.amount = 0.5;
        let r = s.apply([0.0, 0.0, 1.0], 0.0);
        for v in r {
            assert!((v - 0.5).abs() < 1e-6);
        }
    }

    #[test]
    fn pixelate_cells_are_square_and_constant() {
        let mut s = f(FilterKind::Pixelate);
        s.size = 32.0;
        let aspect = 2.0;
        // Every point of one cell samples the same place.
        let a = s.cell_center([0.51, 0.51], aspect);
        let b = s.cell_center([0.52, 0.515], aspect);
        assert_eq!(a, b);
        // 32 columns, 16 rows (square cells at 2:1).
        let x0 = s.cell_center([0.0, 0.0], aspect);
        assert!((x0[0] - 0.5 / 32.0).abs() < 1e-6 && (x0[1] - 0.5 / 16.0).abs() < 1e-6, "{x0:?}");
        // The last pixel stays inside the image.
        let e = s.cell_center([1.0, 1.0], aspect);
        assert!(e[0] < 1.0 && e[1] < 1.0);
        // Other filters do not move the sampling.
        assert_eq!(f(FilterKind::Sepia).cell_center([0.3, 0.4], aspect), [0.3, 0.4]);
    }

    #[test]
    fn scanlines_alternate_dark_and_light_rows() {
        let mut s = f(FilterKind::Scanlines);
        s.size = 100.0;
        // Peak of a line at y = 0, valley half a period later.
        let bright = s.apply([1.0; 3], 0.0)[0];
        let dark = s.apply([1.0; 3], 0.005)[0];
        assert!((bright - 1.0).abs() < 1e-5, "{bright}");
        assert!((dark - 0.45).abs() < 1e-3, "{dark}");
    }

    #[test]
    fn size_is_clamped_per_kind() {
        let mut s = f(FilterKind::Posterize);
        s.size = 1000.0;
        assert_eq!(s.size_value(), 16.0);
        s.kind = FilterKind::Pixelate;
        s.size = 1.0;
        assert_eq!(s.size_value(), 16.0);
        assert!(ScreenFilter::size_range(FilterKind::Sepia).is_none());
    }

    #[test]
    fn every_kind_has_a_name_and_a_distinct_id() {
        let ids: std::collections::BTreeSet<_> = FilterKind::ALL.iter().map(|k| k.id()).collect();
        assert_eq!(ids.len(), FilterKind::ALL.len());
        assert!(FilterKind::ALL.iter().all(|k| !k.name().is_empty() && !k.tip().is_empty()));
    }

    #[test]
    fn background_blur_only_blurs_what_is_behind() {
        let b = BackgroundBlur { enabled: true, amount: 1.0 };
        assert_eq!(b.coc_at(5.0, 2.0), 0.0);
        assert_eq!(b.coc_at(5.0, 5.0), 0.0);
        let near = b.coc_at(5.0, 6.0);
        let far = b.coc_at(5.0, 500.0);
        assert!(near > 0.0 && far > near);
        assert!((far - BackgroundBlur::MAX_COC).abs() < 0.001);
        assert!(!BackgroundBlur { enabled: false, amount: 1.0 }.is_on());
        assert!(!BackgroundBlur { enabled: true, amount: 0.0 }.is_on());
    }

    #[test]
    fn old_files_without_the_fields_still_load() {
        let s: ScreenFilter = serde_json::from_str("{}").unwrap();
        assert_eq!(s, ScreenFilter::default());
        let l: crate::look::Look = serde_json::from_str("{}").unwrap();
        assert!(!l.screen.is_on() && !l.bg_blur.is_on());
    }
}
