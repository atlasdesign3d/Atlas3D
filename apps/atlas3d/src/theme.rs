//! Studio Graphite (Dark) and Drafting Stone (Light) theme backed by `crate::ui::tokens`,
//! with strict 4px spacing, 3-step typography, and >= 44pt touch density.

use crate::app::Prefs;
use crate::ui::tokens::{self, radius, space, type_scale};
use atlas_core::i18n::Lang;
use eframe::egui::{self, CornerRadius, FontId, Stroke, TextStyle};

pub fn apply(ctx: &egui::Context, prefs: &Prefs) {
    let zoom = prefs.ui_scale.clamp(0.5, 3.0);
    if (ctx.zoom_factor() - zoom).abs() > 1e-3 {
        ctx.set_zoom_factor(zoom);
    }
    let t = tokens::tokens(prefs.dark);
    let mut v = if prefs.dark { egui::Visuals::dark() } else { egui::Visuals::light() };

    v.panel_fill = t.bg_panel;
    v.window_fill = t.bg_elevated;
    v.extreme_bg_color = t.bg_deep;
    v.faint_bg_color = t.bg_hover;
    v.code_bg_color = t.bg_deep;
    v.override_text_color = Some(t.ink_primary);

    v.widgets.noninteractive.bg_fill = t.bg_panel;
    v.widgets.noninteractive.weak_bg_fill = t.bg_deep;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, t.hairline);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, t.ink_secondary);

    v.widgets.inactive.bg_fill = t.bg_elevated;
    v.widgets.inactive.weak_bg_fill = t.bg_elevated;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, t.hairline);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, t.ink_primary);

    v.widgets.hovered.bg_fill = t.bg_hover;
    v.widgets.hovered.weak_bg_fill = t.bg_hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, t.accent_edge);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, t.ink_primary);

    v.widgets.active.bg_fill = t.bg_active;
    v.widgets.active.weak_bg_fill = t.bg_active;
    v.widgets.active.bg_stroke = Stroke::new(1.0, t.accent);
    v.widgets.active.fg_stroke = Stroke::new(1.0, t.ink_primary);

    v.widgets.open.bg_fill = t.bg_active;
    v.widgets.open.weak_bg_fill = t.bg_active;
    v.widgets.open.bg_stroke = Stroke::new(1.0, t.accent_edge);
    v.widgets.open.fg_stroke = Stroke::new(1.0, t.ink_primary);

    v.selection.bg_fill = t.bg_active;
    v.selection.stroke = Stroke::new(1.0, t.accent);

    v.window_stroke = Stroke::new(1.0, t.hairline);
    v.window_corner_radius = CornerRadius::same(radius::CARD);
    v.menu_corner_radius = CornerRadius::same(radius::CARD);

    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
        &mut v.widgets.noninteractive,
    ] {
        w.corner_radius = CornerRadius::same(radius::CTRL);
    }

    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        let touch = prefs.touch;
        s.spacing.item_spacing = if touch {
            egui::vec2(space::SM, space::SM)
        } else {
            egui::vec2(space::SM, space::XS)
        };
        s.spacing.button_padding = if touch {
            egui::vec2(space::MD, space::SM)
        } else {
            egui::vec2(space::SM, space::XS)
        };
        s.spacing.interact_size.y = if touch {
            space::ROW_TOUCH
        } else {
            space::ROW_DESKTOP
        };
        s.spacing.slider_width = 140.0;
        s.interaction.tooltip_delay = 0.35;
        // Strict 3-step type scale: META 12 / BODY 13 / TITLE 15 (Inter + JetBrains Mono).
        s.text_styles.insert(TextStyle::Small, FontId::proportional(type_scale::META));
        s.text_styles.insert(TextStyle::Body, FontId::proportional(type_scale::BODY));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(type_scale::BODY));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(type_scale::META));
        s.text_styles.insert(TextStyle::Heading, tokens::font_semibold(type_scale::TITLE));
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

/// Install bundled SIL OFL Inter (Regular & SemiBold) and JetBrains Mono as primary UI fonts,
/// followed by egui's built-in fallbacks, optional system CJK font, and bundled icon subsets.
pub fn install_fonts(ctx: &egui::Context, lang: Lang) {
    let mut fonts = egui::FontDefinitions::default();

    fonts.font_data.insert(
        "inter-regular".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/Inter-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "inter-semibold".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/Inter-SemiBold.ttf"
        ))),
    );
    fonts.font_data.insert(
        "jetbrains-mono".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/JetBrainsMono-Regular.ttf"
        ))),
    );

    let semibold_family = egui::FontFamily::Name(tokens::FONT_SEMIBOLD.into());
    let prop_fallbacks = fonts
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "inter-regular".into());
    fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .insert(0, "jetbrains-mono".into());

    let mut sb_chain = vec!["inter-semibold".to_string(), "inter-regular".to_string()];
    sb_chain.extend(prop_fallbacks);
    fonts.families.insert(semibold_family.clone(), sb_chain);

    let all_families = [
        egui::FontFamily::Proportional,
        egui::FontFamily::Monospace,
        semibold_family,
    ];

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
                for fam in &all_families {
                    fonts.families.entry(fam.clone()).or_default().push("atlas-cjk".into());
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
        for fam in &all_families {
            fonts.families.entry(fam.clone()).or_default().push(name.into());
        }
    }
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod font_tests {
    use super::*;
    use eframe::egui::Color32;

    fn rel_lum(c: Color32) -> f64 {
        let ch = |u: u8| {
            let v = f64::from(u) / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f64 {
        let (l1, l2) = (rel_lum(a), rel_lum(b));
        (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
    }

    #[test]
    fn dark_and_light_palettes_pass_wcag_contrast() {
        for dark in [true, false] {
            let t = tokens::tokens(dark);
            assert!(contrast(t.ink_primary, t.bg_panel) >= 12.0, "dark={dark} ink_primary/bg_panel");
            assert!(contrast(t.ink_primary, t.bg_active) >= 9.0, "dark={dark} ink_primary/bg_active");
            assert!(contrast(t.ink_secondary, t.bg_panel) >= 7.0, "dark={dark} ink_secondary/bg_panel");
            assert!(contrast(t.ink_secondary, t.bg_active) >= 5.0, "dark={dark} ink_secondary/bg_active");
            assert!(contrast(t.ink_muted, t.bg_panel) >= 4.5, "dark={dark} ink_muted/bg_panel");
            assert!(contrast(t.ink_muted, t.bg_elevated) >= 4.5, "dark={dark} ink_muted/bg_elevated");
            assert!(contrast(t.accent, t.bg_panel) >= 5.5, "dark={dark} accent/bg_panel");
            assert!(contrast(t.accent, t.bg_active) >= 4.7, "dark={dark} accent/bg_active");
            assert!(contrast(t.warn, t.bg_panel) >= 4.5, "dark={dark} warn/bg_panel");
            assert!(contrast(t.warn, t.bg_elevated) >= 5.0, "dark={dark} warn/bg_elevated");
            assert!(contrast(t.cta_ink, t.cta_bg) >= 15.0, "dark={dark} cta");
        }
    }

    fn collect_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect_rs_files(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
    }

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
        let mut files = Vec::new();
        collect_rs_files(&dir, &mut files);
        let mut missing: std::collections::BTreeMap<char, String> = Default::default();
        for path in files {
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

    #[test]
    fn bundled_inter_and_jetbrains_render_spanish_diacritics() {
        let ctx = egui::Context::default();
        install_fonts(&ctx, Lang::Es);
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        // ASCII escapes for Spanish diacritics and degree sign to keep source 100% pure ASCII.
        let sample = [
            '\u{00E1}', '\u{00E9}', '\u{00ED}', '\u{00F3}', '\u{00FA}', '\u{00F1}',
            '\u{00BF}', '\u{00A1}', '\u{00C1}', '\u{00C9}', '\u{00CD}', '\u{00D3}',
            '\u{00DA}', '\u{00D1}', '\u{00FC}', '\u{00B0}',
        ];
        let fams = [
            FontId::proportional(type_scale::BODY),
            FontId::monospace(type_scale::META),
            tokens::font_semibold(type_scale::TITLE),
        ];
        for fid in fams {
            for ch in sample {
                let ok = ctx.fonts_mut(|f| f.has_glyph(&fid, ch));
                assert!(ok, "missing glyph U+{:04X} in {:?}", ch as u32, fid.family);
            }
        }
    }
}
