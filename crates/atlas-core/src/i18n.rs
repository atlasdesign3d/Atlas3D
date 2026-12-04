//! UI languages. The English text is the key. `lang.txt` holds
//! `English§Español` per line (the master list the tests check against); every
//! other language lives in `lang/<code>.txt` with `English§Translation` lines.
//! Missing entries fall back to English, so a language can be added with a
//! partial table and completed later.
//!
//! To add a language: add a `Lang` variant, one row in `LANGS`, and a
//! `lang/<code>.txt` file. Nothing else needs to change (the selector, the
//! system-locale detection and the tests all read `LANGS`).

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum Lang {
    #[default]
    En,
    Es,
    Fr,
    De,
    Pt,
    It,
    Ru,
    Tr,
    Pl,
    Zh,
    Ja,
}

/// Which script a language needs (egui's bundled fonts only cover Latin and
/// Cyrillic; CJK is loaded from the system fonts, see `Lang::needs_cjk_font`).
pub struct LangInfo {
    pub lang: Lang,
    /// ISO 639-1 code, used for `ATLAS_LANG` and locale detection.
    pub code: &'static str,
    pub native: &'static str,
    /// Embedded translation table (`English§Translation`); `None` for English.
    table: Option<&'static str>,
}

const ES: &str = include_str!("lang.txt");

pub const LANGS: [LangInfo; 11] = [
    LangInfo { lang: Lang::En, code: "en", native: "English", table: None },
    LangInfo { lang: Lang::Es, code: "es", native: "Español", table: Some(ES) },
    LangInfo { lang: Lang::Fr, code: "fr", native: "Français", table: Some(include_str!("lang/fr.txt")) },
    LangInfo { lang: Lang::De, code: "de", native: "Deutsch", table: Some(include_str!("lang/de.txt")) },
    LangInfo { lang: Lang::Pt, code: "pt", native: "Português", table: Some(include_str!("lang/pt.txt")) },
    LangInfo { lang: Lang::It, code: "it", native: "Italiano", table: Some(include_str!("lang/it.txt")) },
    LangInfo { lang: Lang::Ru, code: "ru", native: "Русский", table: Some(include_str!("lang/ru.txt")) },
    LangInfo { lang: Lang::Tr, code: "tr", native: "Türkçe", table: Some(include_str!("lang/tr.txt")) },
    LangInfo { lang: Lang::Pl, code: "pl", native: "Polski", table: Some(include_str!("lang/pl.txt")) },
    LangInfo { lang: Lang::Zh, code: "zh", native: "中文", table: Some(include_str!("lang/zh.txt")) },
    LangInfo { lang: Lang::Ja, code: "ja", native: "日本語", table: Some(include_str!("lang/ja.txt")) },
];

impl Lang {
    pub const ALL: [Lang; 11] = [
        Lang::En, Lang::Es, Lang::Fr, Lang::De, Lang::Pt, Lang::It,
        Lang::Ru, Lang::Tr, Lang::Pl, Lang::Zh, Lang::Ja,
    ];
    pub fn info(self) -> &'static LangInfo {
        &LANGS[self as usize]
    }
    pub fn native_name(self) -> &'static str {
        self.info().native
    }
    pub fn code(self) -> &'static str {
        self.info().code
    }
    /// Parse `es`, `es_ES.UTF-8`, `pt-BR`, `zh_CN`… (case-insensitive).
    pub fn from_code(s: &str) -> Option<Lang> {
        let p = s.trim().split(['_', '-', '.', '@']).next()?;
        LANGS.iter().find(|i| i.code.eq_ignore_ascii_case(p)).map(|i| i.lang)
    }
    /// Guess from the system locale (LC_ALL / LC_MESSAGES / LANG).
    pub fn from_system() -> Lang {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Some(l) = std::env::var(var).ok().and_then(|v| Lang::from_code(&v)) {
                return l;
            }
        }
        Lang::En
    }
    /// The next language in the list (wraps around).
    pub fn next(self) -> Lang {
        Lang::ALL[(self as usize + 1) % Lang::ALL.len()]
    }
    /// Chinese and Japanese glyphs are not in egui's bundled fonts.
    pub fn needs_cjk_font(self) -> bool {
        matches!(self, Lang::Zh | Lang::Ja)
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Fast non-cryptographic hasher for read-only compile-time UI translation keys.
/// Replaces SipHash-1-3 while keeping `HashMap`'s SIMD SwissTable probing and
/// direct `&'static str` storage (no UTF-8 re-slicing on lookup).
#[derive(Default)]
struct I18nHasher(u64);

impl Hasher for I18nHasher {
    #[inline(always)]
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }

    #[inline(always)]
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x517c_c1b7_2722_0a95;
        let mut h = (self.0 ^ bytes.len() as u64).wrapping_mul(K);
        let (chunks, mut rest) = bytes.as_chunks::<8>();
        for c in chunks {
            h = (h.rotate_left(5) ^ u64::from_ne_bytes(*c)).wrapping_mul(K);
        }
        if rest.len() >= 4 {
            let w = u32::from_ne_bytes([rest[0], rest[1], rest[2], rest[3]]) as u64;
            h = (h.rotate_left(5) ^ w).wrapping_mul(K);
            rest = &rest[4..];
        }
        if rest.len() >= 2 {
            let w = u16::from_ne_bytes([rest[0], rest[1]]) as u64;
            h = (h.rotate_left(5) ^ w).wrapping_mul(K);
            rest = &rest[2..];
        }
        if !rest.is_empty() {
            h = (h.rotate_left(5) ^ (rest[0] as u64)).wrapping_mul(K);
        }
        self.0 = h;
    }

    #[inline(always)]
    fn write_u8(&mut self, i: u8) {
        self.0 ^= (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

type Table = HashMap<&'static str, &'static str, BuildHasherDefault<I18nHasher>>;

#[cold]
fn parse(text: &'static str) -> Table {
    let mut map = Table::with_capacity_and_hasher(text.len() / 48 + 16, Default::default());
    for l in text.lines() {
        if l.starts_with('#') || l.trim().is_empty() {
            continue;
        }
        if let Some((k, v)) = l.split_once('§') {
            map.insert(k, v);
        }
    }
    map
}

#[cold]
fn init_table(cell: &'static OnceLock<Table>, idx: usize) -> Option<&'static Table> {
    let text = LANGS.get(idx)?.table?;
    Some(cell.get_or_init(|| parse(text)))
}

#[inline]
fn table_by_idx(idx: usize) -> Option<&'static Table> {
    static T: [OnceLock<Table>; 11] = [const { OnceLock::new() }; 11];
    if idx == 0 || idx >= LANGS.len() {
        return None;
    }
    if let Some(t) = T[idx].get() {
        return Some(t);
    }
    init_table(&T[idx], idx)
}

fn table_of(l: Lang) -> Option<&'static Table> {
    table_by_idx(l as usize)
}

pub fn set_lang(l: Lang) {
    CURRENT.store(l as u8, Ordering::Relaxed);
}

#[inline]
pub fn lang() -> Lang {
    Lang::ALL.get(CURRENT.load(Ordering::Relaxed) as usize).copied().unwrap_or_default()
}

fn tr_lookup(idx: usize, s: &str) -> &str {
    match table_by_idx(idx) {
        None => s,
        Some(t) => t.get(s).copied().unwrap_or(s),
    }
}

/// Translate an English UI text into the current language.
#[inline]
pub fn tr(s: &str) -> &str {
    let idx = CURRENT.load(Ordering::Relaxed) as usize;
    if idx == 0 {
        return s;
    }
    tr_lookup(idx, s)
}

/// Texts used by the app that have no Spanish entry (for tests/tools).
/// Spanish is the master list: every UI text must be in `lang.txt`.
pub fn missing<'a>(keys: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let es = table_of(Lang::Es).expect("Spanish table");
    keys.into_iter().filter(|k| !es.contains_key(k)).collect()
}

/// (translated, total) texts for a language, against the master list.
pub fn coverage(l: Lang) -> (usize, usize) {
    let total = table_of(Lang::Es).map_or(0, |t| t.len());
    (table_of(l).map_or(total, |t| t.len()), total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(s: &str) -> usize {
        s.matches("{}").count()
    }

    #[test]
    fn table_well_formed() {
        for (n, l) in ES.lines().enumerate() {
            if l.starts_with('#') || l.trim().is_empty() {
                continue;
            }
            let parts: Vec<_> = l.split('§').collect();
            assert_eq!(parts.len(), 2, "line {} is not `English§Español`: {l}", n + 1);
            assert!(!parts[1].trim().is_empty(), "line {} has no Spanish text", n + 1);
        }
    }

    #[test]
    fn langs_table_matches_enum_order() {
        for (i, info) in LANGS.iter().enumerate() {
            assert_eq!(info.lang as usize, i, "LANGS row {i} out of order");
            assert_eq!(Lang::ALL[i], info.lang);
        }
        assert_eq!(LANGS.len(), 11);
    }

    #[test]
    fn every_language_file_is_well_formed() {
        let es = table_of(Lang::Es).unwrap();
        for info in LANGS.iter().filter(|i| i.lang != Lang::En && i.lang != Lang::Es) {
            let text = info.table.unwrap();
            let mut seen = std::collections::HashSet::new();
            for (n, l) in text.lines().enumerate() {
                if l.starts_with('#') || l.trim().is_empty() {
                    continue;
                }
                let (k, v) = l.split_once('§').unwrap_or_else(|| panic!("{} line {}: no §", info.code, n + 1));
                assert!(!v.contains('§') && !v.trim().is_empty(), "{} line {}: bad translation", info.code, n + 1);
                assert!(es.contains_key(k), "{} line {}: `{k}` is not a UI text in lang.txt", info.code, n + 1);
                assert!(seen.insert(k), "{} line {}: duplicate `{k}`", info.code, n + 1);
                assert_eq!(placeholders(k), placeholders(v), "{} `{k}`: placeholder count differs", info.code);
            }
        }
    }

    #[test]
    fn language_codes_parse() {
        assert_eq!(Lang::from_code("es_ES.UTF-8"), Some(Lang::Es));
        assert_eq!(Lang::from_code("pt-BR"), Some(Lang::Pt));
        assert_eq!(Lang::from_code("ZH_CN"), Some(Lang::Zh));
        assert_eq!(Lang::from_code("C"), None);
        for l in Lang::ALL {
            assert_eq!(Lang::from_code(l.code()), Some(l));
        }
    }

    #[test]
    fn next_visits_all_languages_once() {
        let mut l = Lang::En;
        let mut seen = vec![l];
        for _ in 0..10 {
            l = l.next();
            assert!(!seen.contains(&l));
            seen.push(l);
        }
        assert_eq!(l.next(), Lang::En);
    }

    #[test]
    fn old_preferences_still_load() {
        // Preferences saved before the extra languages existed.
        assert_eq!(serde_json::from_str::<Lang>("\"Es\"").unwrap(), Lang::Es);
        assert_eq!(serde_json::from_str::<Lang>("\"En\"").unwrap(), Lang::En);
    }

    #[test]
    fn translation_switches_and_falls_back() {
        // One test mutates the global language; keep all checks together.
        set_lang(Lang::Fr);
        assert_eq!(tr("Delete"), "Supprimer");
        assert_eq!(tr("some text nobody translated"), "some text nobody translated");
        set_lang(Lang::Ja);
        assert_eq!(tr("Delete"), "削除");
        set_lang(Lang::Es);
        assert_eq!(tr("Close"), "Cerrar");
        set_lang(Lang::En);
        assert_eq!(tr("Delete"), "Delete");
    }

    #[test]
    fn table_matches_every_entry_in_all_languages() {
        for info in &LANGS {
            let Some(text) = info.table else { continue };
            let table = table_of(info.lang).expect("table present");
            let mut expected = std::collections::HashMap::new();
            for line in text.lines() {
                if line.starts_with('#') || line.trim().is_empty() {
                    continue;
                }
                if let Some((k, v)) = line.split_once('§') {
                    expected.insert(k, v);
                }
            }
            assert_eq!(table.len(), expected.len(), "lang {}", info.code);
            for (k, v) in expected {
                assert_eq!(table.get(k).copied(), Some(v), "lang {} key `{k}`", info.code);
            }
            assert_eq!(table.get(""), None);
            assert_eq!(table.get("__never_a_real_ui_key_12345__"), None);
        }
    }
}
