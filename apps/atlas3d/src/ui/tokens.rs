//! Single source of truth for ATLAS 3D design tokens:
//! Studio Graphite (Dark) and Drafting Stone (Light) neutral ramps,
//! Cool Slate-Lavender accent, strict 4px spacing scale, nested radii,
//! and 3-step type scale.

use eframe::egui::{self, Color32};

/// Primary accent in dark mode (Cool Slate-Lavender, #B8A9FA).
pub const ACCENT_DARK: Color32 = Color32::from_rgb(0xB8, 0xA9, 0xFA);

/// Primary accent in light mode (Deep Lavender-Indigo, #5B42D6).
pub const ACCENT_LIGHT: Color32 = Color32::from_rgb(0x5B, 0x42, 0xD6);

/// Strict 4px spacing and sizing scale.
#[allow(dead_code)]
pub mod space {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 24.0;

    pub const ROW_DESKTOP: f32 = 28.0;
    pub const ROW_TOUCH: f32 = 44.0;
    pub const HEADER_DESKTOP: f32 = 40.0;
    pub const HEADER_TOUCH: f32 = 48.0;
    pub const RAIL_DESKTOP: f32 = 48.0;
    pub const RAIL_LANDSCAPE: f32 = 56.0;
    pub const DECK_PORTRAIT: f32 = 56.0;
    pub const STATUS_H: f32 = 24.0;
}

/// Nested corner radii (inner = outer - padding, >= 4px).
#[allow(dead_code)]
pub mod radius {
    pub const KEYCAP: u8 = 4;
    pub const CTRL: u8 = 6;
    pub const CARD: u8 = 8;
    pub const PANEL: u8 = 12;
    /// Floating mobile capsule & Apple Control Center rail outer radius.
    pub const CAPSULE: u8 = 16;
    /// Exact concentric inner button radius inside 4px-padded `CAPSULE` (16 - 4 = 12).
    pub const CAPSULE_IN: u8 = 12;
    /// Compact landscape Apple liquid rail outer radius.
    pub const RAIL_COMPACT: u8 = 14;
    /// Portrait Deep Sheet rounded top-left & top-right corners.
    pub const SHEET_TOP: u8 = 18;
    /// Portrait Deep Sheet segmented tab bar outer / inner radii (12 - 3 = 9).
    pub const SHEET_TAB_OUT: u8 = 12;
    pub const SHEET_TAB_IN: u8 = 9;
}

/// Named font family for crisp Inter SemiBold (headings, wordmark, active tabs, primary CTA).
pub const FONT_SEMIBOLD: &str = "semibold";

/// Helper to construct an Inter SemiBold `FontId`.
pub fn font_semibold(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name(FONT_SEMIBOLD.into()))
}

/// Strict 3-step type scale (sentence case everywhere).
#[allow(dead_code)]
pub mod type_scale {
    pub const META: f32 = 12.0;
    pub const BODY: f32 = 13.0;
    pub const TITLE: f32 = 15.0;
}

/// Complete neutral ramp + machined depth tokens + restrained accent + semantic colors.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub dark: bool,
    pub bg_deep: Color32,
    pub bg_well: Color32,
    pub bg_panel: Color32,
    pub bg_elevated: Color32,
    pub bg_hover: Color32,
    pub bg_active: Color32,
    pub track: Color32,
    pub hairline: Color32,
    pub shine_top: Color32,
    pub chamfer_bottom: Color32,
    pub well_inset_top: Color32,
    pub well_rim_bottom: Color32,
    pub float_shadow_color: Color32,
    pub ink_primary: Color32,
    pub ink_secondary: Color32,
    pub ink_muted: Color32,
    pub accent: Color32,
    pub accent_subtle: Color32,
    pub accent_fill_2: Color32,
    pub accent_edge: Color32,
    pub cta_bg: Color32,
    pub cta_ink: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub danger: Color32,
    pub ax_x: Color32,
    pub ax_y: Color32,
    pub ax_z: Color32,
}

/// Active theme tokens for dark (`true` = Studio Graphite) or light (`false` = Drafting Stone).
pub const fn tokens(dark: bool) -> Tokens {
    if dark {
        Tokens {
            dark: true,
            bg_deep: Color32::from_rgb(0x10, 0x11, 0x14),
            bg_well: Color32::from_rgb(0x11, 0x12, 0x16),
            bg_panel: Color32::from_rgb(0x17, 0x18, 0x1C),
            bg_elevated: Color32::from_rgb(0x1F, 0x20, 0x26),
            bg_hover: Color32::from_rgb(0x28, 0x2A, 0x32),
            bg_active: Color32::from_rgb(0x2E, 0x30, 0x3B),
            track: Color32::from_rgb(0x2A, 0x2C, 0x36),
            // white @ 8% premultiplied
            hairline: Color32::from_rgba_premultiplied(20, 20, 20, 20),
            // Machined light physics (Studio Graphite): crisp luminous top specular + recessed inset
            // white @ 14% premultiplied
            shine_top: Color32::from_rgba_premultiplied(36, 36, 36, 36),
            // black @ 38% premultiplied
            chamfer_bottom: Color32::from_rgba_premultiplied(0, 0, 0, 96),
            // black @ 55% premultiplied
            well_inset_top: Color32::from_rgba_premultiplied(0, 0, 0, 140),
            // white @ 7% premultiplied
            well_rim_bottom: Color32::from_rgba_premultiplied(18, 18, 18, 18),
            // black @ 44% premultiplied
            float_shadow_color: Color32::from_rgba_premultiplied(0, 0, 0, 112),
            ink_primary: Color32::from_rgb(0xEC, 0xEE, 0xF2),
            ink_secondary: Color32::from_rgb(0xA4, 0xA7, 0xB3),
            // Graphite muted ink calibrated for >= 4.5:1 WCAG AA on bg_panel and bg_elevated.
            ink_muted: Color32::from_rgb(0x84, 0x88, 0x96),
            accent: ACCENT_DARK,
            // #B8A9FA @ 14% premultiplied
            accent_subtle: Color32::from_rgba_premultiplied(26, 24, 35, 36),
            // #B8A9FA @ 24% premultiplied
            accent_fill_2: Color32::from_rgba_premultiplied(44, 40, 60, 61),
            // #B8A9FA @ 45% premultiplied
            accent_edge: Color32::from_rgba_premultiplied(83, 76, 113, 115),
            cta_bg: Color32::from_rgb(0xEC, 0xEE, 0xF2),
            cta_ink: Color32::from_rgb(0x10, 0x11, 0x14),
            ok: Color32::from_rgb(0x52, 0xC9, 0x8A),
            warn: Color32::from_rgb(0xE5, 0xA9, 0x4C),
            danger: Color32::from_rgb(0xE5, 0x65, 0x6C),
            ax_x: Color32::from_rgb(0xE0, 0x6C, 0x75),
            ax_y: Color32::from_rgb(0x6E, 0xC9, 0x87),
            ax_z: Color32::from_rgb(0x6B, 0xA4, 0xF2),
        }
    } else {
        Tokens {
            dark: false,
            bg_deep: Color32::from_rgb(0xE6, 0xE8, 0xEE),
            bg_well: Color32::from_rgb(0xE4, 0xE7, 0xEF),
            bg_panel: Color32::from_rgb(0xF4, 0xF5, 0xF8),
            bg_elevated: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            bg_hover: Color32::from_rgb(0xEA, 0xEC, 0xEF),
            bg_active: Color32::from_rgb(0xE1, 0xE4, 0xED),
            track: Color32::from_rgb(0xD2, 0xD6, 0xE2),
            // #11131A @ 10% premultiplied
            hairline: Color32::from_rgba_premultiplied(2, 2, 3, 26),
            // Machined light physics (Drafting Stone): crisp porcelain top lip + warm-slate inset
            // white @ 92% premultiplied
            shine_top: Color32::from_rgba_premultiplied(235, 235, 235, 235),
            // #141828 @ 9% premultiplied
            chamfer_bottom: Color32::from_rgba_premultiplied(2, 2, 3, 22),
            // #141828 @ 14% premultiplied
            well_inset_top: Color32::from_rgba_premultiplied(3, 3, 6, 36),
            // white @ 75% premultiplied
            well_rim_bottom: Color32::from_rgba_premultiplied(190, 190, 190, 190),
            // #141828 @ 12% premultiplied
            float_shadow_color: Color32::from_rgba_premultiplied(2, 3, 5, 30),
            ink_primary: Color32::from_rgb(0x16, 0x18, 0x1F),
            ink_secondary: Color32::from_rgb(0x4C, 0x50, 0x61),
            ink_muted: Color32::from_rgb(0x66, 0x6B, 0x7D),
            accent: ACCENT_LIGHT,
            // #5B42D6 @ 10% premultiplied
            accent_subtle: Color32::from_rgba_premultiplied(9, 7, 21, 26),
            // #5B42D6 @ 18% premultiplied
            accent_fill_2: Color32::from_rgba_premultiplied(16, 12, 39, 46),
            // #5B42D6 @ 45% premultiplied
            accent_edge: Color32::from_rgba_premultiplied(41, 30, 96, 115),
            cta_bg: Color32::from_rgb(0x16, 0x18, 0x1F),
            cta_ink: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            ok: Color32::from_rgb(0x15, 0x80, 0x3D),
            warn: Color32::from_rgb(0xB4, 0x53, 0x09),
            danger: Color32::from_rgb(0xDC, 0x26, 0x26),
            ax_x: Color32::from_rgb(0xC8, 0x3E, 0x46),
            ax_y: Color32::from_rgb(0x1D, 0x8A, 0x4E),
            ax_z: Color32::from_rgb(0x2E, 0x6A, 0xD4),
        }
    }
}

/// Read current Dark/Light tokens directly from an `egui::Ui`.
pub fn of(ui: &egui::Ui) -> Tokens {
    tokens(ui.visuals().dark_mode)
}

/// Read current Dark/Light tokens from an `egui::Context`.
#[allow(dead_code)]
pub fn ctx(ctx: &egui::Context) -> Tokens {
    tokens(ctx.global_style().visuals.dark_mode)
}

/// True when the active UI density is touch-sized (`>= 40pt` interact rows).
pub fn is_touch(ui: &egui::Ui) -> bool {
    ui.spacing().interact_size.y >= 40.0
}

/// Standard interactive row height (`28px` desktop, `44pt` touch).
pub fn row_height(ui: &egui::Ui) -> f32 {
    if is_touch(ui) {
        space::ROW_TOUCH
    } else {
        space::ROW_DESKTOP
    }
}
