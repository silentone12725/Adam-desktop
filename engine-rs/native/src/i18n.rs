//! The interface's own words in the system language. Apple's content (titles, shelves, categories) arrives already
//! translated through the `l=` request parameter; this covers the text the app draws itself.
//!
//! `i18n/keys.txt` lists the English strings, one per line; line `N` (counting from 0) is key `N`. Each language is
//! a file `i18n/<tag>.txt` of lines `N|translation`. A language or string with no entry is shown in English, and the
//! tests below fail when a language lacks a key, so every language stays complete.

use std::collections::HashMap;
use std::sync::OnceLock;

const KEYS: &str = include_str!("i18n/keys.txt");

macro_rules! langs {
    ($($tag:literal),* $(,)?) => {
        /// Every language with a file, by tag.
        pub const LANGS: &[&str] = &[$($tag),*];
        fn file(tag: &str) -> Option<&'static str> {
            match tag {
                $($tag => Some(include_str!(concat!("i18n/", $tag, ".txt"))),)*
                _ => None,
            }
        }
    };
}

langs![
    "es", "fr", "de", "it", "pt", "ja", "ko", "zh", "zh-TW", "hi", "ru", "ar", "he", "nl", "sv", "da", "nb", "fi",
    "pl", "tr", "th", "vi", "id", "ms", "cs", "hu", "ro", "uk", "el", "ca", "hr", "sk",
];

/// The language file for a system tag such as `de-DE`, `zh-Hant-TW`, `nn` or `iw`.
fn resolve(tag: &str) -> Option<&'static str> {
    let lower = tag.to_ascii_lowercase().replace('_', "-");
    let mut parts = lower.split('-');
    let base = match parts.next().unwrap_or("") {
        "iw" => "he",
        "in" => "id",
        "no" | "nn" => "nb",
        b => b,
    };
    if base == "zh" {
        let traditional = parts.any(|p| matches!(p, "tw" | "hk" | "mo" | "hant"));
        return Some(if traditional { "zh-TW" } else { "zh" });
    }
    LANGS.iter().copied().find(|l| *l == base)
}

fn index() -> &'static HashMap<&'static str, usize> {
    static I: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    I.get_or_init(|| KEYS.lines().enumerate().map(|(i, k)| (k, i)).collect())
}

/// The translations of a language file, by key number.
fn parse(text: &'static str) -> HashMap<usize, &'static str> {
    text.lines()
        .filter_map(|l| {
            let (n, t) = l.split_once('|')?;
            Some((n.trim().parse().ok()?, t))
        })
        .collect()
}

/// `en` in the language `tag`, or itself when the language or the string has no entry.
#[cfg(test)]
pub fn tr_in(tag: &str, en: &str) -> String {
    let Some(file) = resolve(tag).and_then(file) else {
        return en.to_owned();
    };
    match index().get(en) {
        Some(i) => parse(file).get(i).map_or(en, |t| t).to_owned(),
        None => en.to_owned(),
    }
}

/// `en` in the system language.
pub fn tr(en: &str) -> String {
    static T: OnceLock<Option<HashMap<usize, &'static str>>> = OnceLock::new();
    let table = T.get_or_init(|| resolve(crate::load::lang()).and_then(file).map(parse));
    match (table, index().get(en)) {
        (Some(t), Some(i)) => t.get(i).map_or(en, |s| s).to_owned(),
        _ => en.to_owned(),
    }
}

/// Whether the system language is written right to left.
#[allow(dead_code)]
pub fn is_rtl() -> bool {
    matches!(resolve(crate::load::lang()), Some("ar" | "he"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Vec<&'static str> {
        KEYS.lines().collect()
    }

    #[test]
    fn every_language_has_every_string() {
        let n = keys().len();
        for tag in LANGS {
            let t = parse(file(tag).unwrap());
            let lines = file(tag).unwrap().lines().filter(|l| !l.trim().is_empty()).count();
            assert_eq!(lines, t.len(), "{tag}: a line is malformed or repeated");
            for i in 0..n {
                let s = t
                    .get(&i)
                    .unwrap_or_else(|| panic!("{tag}: missing key {i} ({})", keys()[i]));
                assert!(!s.trim().is_empty(), "{tag}: empty {i}");
            }
            assert_eq!(t.len(), n, "{tag}: lines for keys that do not exist");
        }
    }

    #[test]
    fn placeholders_survive_translation() {
        for tag in LANGS {
            let t = parse(file(tag).unwrap());
            for (i, k) in keys().iter().enumerate() {
                assert_eq!(k.matches("{}").count(), t[&i].matches("{}").count(), "{tag}: {k}");
            }
        }
    }

    #[test]
    fn every_string_in_the_source_has_a_key() {
        let known: std::collections::HashSet<_> = keys().into_iter().collect();
        let mut missing = Vec::new();
        for src in [
            include_str!("view.rs"),
            include_str!("view/audio_settings.rs"),
            include_str!("view/figma.rs"),
            include_str!("view/gapless.rs"),
            include_str!("view/settings.rs"),
            include_str!("view/signin.rs"),
        ] {
            for piece in src.split("i18n::tr(\"").skip(1) {
                let Some(end) = piece.find("\")") else { continue };
                let lit = piece[..end]
                    .replace("\\u{2019}", "\u{2019}")
                    .replace("\\u{2026}", "\u{2026}");
                if !known.contains(lit.as_str()) {
                    missing.push(lit);
                }
            }
        }
        assert!(missing.is_empty(), "no key for {missing:?}");
    }

    #[test]
    fn falls_back_to_english() {
        assert_eq!(tr_in("de-DE", "Home"), "Start");
        assert_eq!(tr_in("en-US", "Home"), "Home");
        assert_eq!(tr_in("sw-KE", "Home"), "Home");
        assert_eq!(tr_in("fr", "No such string"), "No such string");
    }

    #[test]
    fn tags_find_their_language() {
        assert_eq!(resolve("zh-CN"), Some("zh"));
        assert_eq!(resolve("zh-TW"), Some("zh-TW"));
        assert_eq!(resolve("zh_Hant_HK"), Some("zh-TW"));
        assert_eq!(resolve("no"), Some("nb"));
        assert_eq!(resolve("iw-IL"), Some("he"));
        assert_eq!(resolve("pt-PT"), Some("pt"));
        assert_eq!(resolve("en-GB"), None);
    }

    #[test]
    fn locales_become_apple_tags() {
        use crate::load::parse_locale as p;
        assert_eq!(p("de_DE.UTF-8"), "de-DE");
        assert_eq!(p("pt_BR@euro"), "pt-BR");
        assert_eq!(p("ja"), "ja");
        assert_eq!(p("C"), "en-US");
        assert_eq!(p("POSIX"), "en-US");
        assert_eq!(p(""), "en-US");
        assert_eq!(p("zh_TW.UTF-8"), "zh-TW");
    }
}
