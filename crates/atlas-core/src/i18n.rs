//! English / Spanish texts. The English text is the key; `lang.txt` holds
//! `English§Español` per line. Missing entries fall back to English.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum Lang {
    #[default]
    En,
    Es,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Es];
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Es => "Español",
        }
    }
    /// Guess from the system locale (LANG / LC_ALL).
    pub fn from_system() -> Lang {
        let v = std::env::var("LC_ALL").or_else(|_| std::env::var("LANG")).unwrap_or_default();
        if v.to_lowercase().starts_with("es") {
            Lang::Es
        } else {
            Lang::En
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);
const TABLE: &str = include_str!("lang.txt");

fn table() -> &'static HashMap<&'static str, &'static str> {
    static T: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    T.get_or_init(|| {
        TABLE
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .filter_map(|l| l.split_once('§'))
            .collect()
    })
}

pub fn set_lang(l: Lang) {
    CURRENT.store(l as u8, Ordering::Relaxed);
}

pub fn lang() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == 1 {
        Lang::Es
    } else {
        Lang::En
    }
}

/// Translate an English UI text into the current language.
pub fn tr(s: &str) -> &str {
    match lang() {
        Lang::En => s,
        Lang::Es => table().get(s).copied().unwrap_or(s),
    }
}

/// Texts used by the app that have no Spanish entry (for tests/tools).
pub fn missing<'a>(keys: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    keys.into_iter().filter(|k| !table().contains_key(k)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_well_formed() {
        for (n, l) in TABLE.lines().enumerate() {
            if l.starts_with('#') || l.trim().is_empty() {
                continue;
            }
            let parts: Vec<_> = l.split('§').collect();
            assert_eq!(parts.len(), 2, "line {} is not `English§Español`: {l}", n + 1);
            assert!(!parts[1].trim().is_empty(), "line {} has no Spanish text", n + 1);
        }
    }
}
