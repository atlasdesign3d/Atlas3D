//! Logo-inspired violet on charcoal, with larger targets in touch mode.

use atlas_core::i18n::Lang;
use crate::app::Prefs;
use eframe::egui::{self, Color32, CornerRadius, Stroke};

pub const ACCENT: Color32 = Color32::from_rgb(169, 91, 232);

pub fn apply(ctx: &egui::Context, prefs: &Prefs) {
    let zoom = prefs.ui_scale.clamp(0.5, 3.0);
    if (ctx.zoom_factor() - zoom).abs() > 1e-3 {
        ctx.set_zoom_factor(zoom);
    }
    let mut v = if prefs.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    let accent = if prefs.dark { ACCENT } else { Color32::from_rgb(112, 43, 171) };
    if prefs.dark {
        v.panel_fill = Color32::from_rgb(29, 25, 34);
        v.window_fill = Color32::from_rgb(24, 21, 29);
        v.extreme_bg_color = Color32::from_rgb(16, 14, 20);
        // Violet-tinted greys: ATLAS's own look, not the neutral grey of other 3D tools.
        v.faint_bg_color = Color32::from_rgb(46, 40, 56);
        v.widgets.noninteractive.bg_fill = Color32::from_rgb(40, 35, 49);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(58, 51, 70));
        v.widgets.inactive.bg_fill = Color32::from_rgb(62, 54, 76);
        v.widgets.inactive.weak_bg_fill = Color32::from_rgb(54, 47, 66);
        v.widgets.hovered.bg_fill = Color32::from_rgb(84, 70, 106);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(74, 62, 94);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, Color32::from_gray(228));
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, Color32::from_gray(215));
        v.window_stroke = Stroke::new(1.0, Color32::from_rgb(78, 62, 104));
    }
    v.selection.bg_fill = accent;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.widgets.active.bg_fill = accent;
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.noninteractive] {
        w.corner_radius = CornerRadius::same(6);
    }
    v.window_corner_radius = CornerRadius::same(10);
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        let touch = prefs.touch;
        s.spacing.item_spacing = if touch { egui::vec2(10.0, 8.0) } else { egui::vec2(6.0, 4.0) };
        s.spacing.button_padding = if touch { egui::vec2(10.0, 7.0) } else { egui::vec2(6.0, 3.0) };
        s.spacing.interact_size.y = if touch { 48.0 } else { 22.0 };
        s.spacing.slider_width = 130.0;
        s.interaction.tooltip_delay = 0.35;
    });
}

/// Candidate system fonts with CJK glyphs: (path, collection index).
/// Noto CJK `.ttc` order is JP, KR, SC, TC. Nothing is bundled: these fonts
/// are read from the system only when Chinese or Japanese is selected.
fn cjk_candidates(lang: Lang) -> Vec<(&'static str, u32)> {
    let ja = lang == Lang::Ja;
    let idx = if ja { 0 } else { 2 };
    vec![
        ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", idx),
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", idx),
        ("/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc", idx),
        ("/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc", idx),
        ("/system/fonts/NotoSansCJK-Regular.ttc", idx),
        ("/system/fonts/NotoSansCJKjp-Regular.otf", 0),
        ("/system/fonts/NotoSansCJKsc-Regular.otf", 0),
        ("/system/fonts/DroidSansFallback.ttf", 0),
        ("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc", 0),
        ("/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc", 0),
        ("C:\\Windows\\Fonts\\YuGothR.ttc", 0),
        ("C:\\Windows\\Fonts\\msyh.ttc", 0),
        ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
        ("/System/Library/Fonts/PingFang.ttc", 0),
    ]
}

static FONTS_FOR: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

/// Reinstall the fonts when the language changes between "needs a CJK font"
/// and "does not" (or between Chinese and Japanese). Cheap when nothing changed.
pub fn sync_fonts(ctx: &egui::Context, lang: Lang) {
    use std::sync::atomic::Ordering;
    let want = if lang.needs_cjk_font() { lang as u8 } else { 0 };
    if FONTS_FOR.swap(want, Ordering::Relaxed) != want {
        install_fonts(ctx, lang);
    }
}

/// Add the bundled icon fonts after egui's own fonts (as fallbacks), plus a
/// system CJK font for Chinese / Japanese when one is found.
pub fn install_fonts(ctx: &egui::Context, lang: Lang) {
    let mut fonts = egui::FontDefinitions::default();
    if lang.needs_cjk_font() {
        let found = cjk_candidates(lang).into_iter().find_map(|(p, i)| {
            let bytes = std::fs::read(p).ok()?;
            let mut data = egui::FontData::from_owned(bytes);
            data.index = i;
            Some(data)
        });
        match found {
            Some(data) => {
                fonts.font_data.insert("atlas-cjk".into(), std::sync::Arc::new(data));
                for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                    fonts.families.entry(fam).or_default().push("atlas-cjk".into());
                }
            }
            None => eprintln!("atlas3d: no system CJK font found; {} text may show as boxes", lang.code()),
        }
    }
    for (name, data) in [
        ("atlas-dejavu", &include_bytes!("../assets/symbols-dejavu.ttf")[..]),
        ("atlas-noto", &include_bytes!("../assets/symbols-noto.ttf")[..]),
    ] {
        fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_static(data)));
        for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(fam).or_default().push(name.into());
        }
    }
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod font_tests {
    use super::*;

    /// Every symbol used in the interface must exist in the fonts the app
    /// ships (egui's own plus the two bundled subsets); otherwise it is drawn
    /// as an empty square. Fix: pick another symbol or run `scripts/fonts.sh`.
    #[test]
    fn no_interface_symbol_is_drawn_as_a_square() {
        let ctx = egui::Context::default();
        install_fonts(&ctx, Lang::default());
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut missing: std::collections::BTreeMap<char, String> = Default::default();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            for line in std::fs::read_to_string(&path).unwrap().lines() {
                for c in line.chars().filter(|c| *c as u32 > 0x7f) {
                    let ok = ctx.fonts_mut(|f| f.has_glyph(&egui::FontId::proportional(14.0), c));
                    if !ok {
                        missing.entry(c).or_insert_with(|| format!("{}", path.file_name().unwrap().to_string_lossy()));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "symbols without a glyph (drawn as squares): {:?}", missing.iter().map(|(c, f)| format!("{c} U+{:04X} in {f}", *c as u32)).collect::<Vec<_>>());
    }
}
