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

/// [`tr`] for a message from the engine, which may carry a number: the sign-in pause says how many minutes are left.
pub fn tr_message(en: &str) -> String {
    const PAUSE: &str = "Sign-in is paused for {} more minutes to protect your Apple Account from being locked. Reset your password at iforgot.apple.com if you are unsure of it.";
    let (before, after) = PAUSE.split_once("{}").unwrap_or((PAUSE, ""));
    match en.strip_prefix(before).and_then(|r| r.strip_suffix(after)) {
        Some(n) => tr(PAUSE).replacen("{}", n, 1),
        None => tr(en),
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
        let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if !name.ends_with(".rs") || name.ends_with("tests.rs") || name == "i18n.rs" {
                    continue;
                }
                let src = std::fs::read_to_string(&path).unwrap();
                // inline test modules sit at the end of their file
                let src = src.split("#[cfg(test)]\nmod tests {").next().unwrap();
                missing.extend(translated(src).into_iter().filter(|l| !known.contains(l.as_str())));
            }
        }
        assert!(missing.is_empty(), "no key for {missing:?}");
    }

    /// The string literals `src` hands to `tr` or `tr_message`, unescaped.
    fn translated(src: &str) -> Vec<String> {
        let mut found = Vec::new();
        for call in ["tr(", "tr_message("] {
            for (at, _) in src.match_indices(call) {
                if src[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let Some(lit) = src[at + call.len()..].trim_start().strip_prefix('"') else {
                    continue;
                };
                let mut out = String::new();
                let mut chars = lit.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('u') => {
                                let hex: String = chars.by_ref().skip(1).take_while(|&c| c != '}').collect();
                                out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
                            }
                            // a line continuation also eats the next line's indent
                            Some('\n') => {
                                let rest = chars.as_str().trim_start();
                                chars = rest.chars();
                            }
                            other => out.extend(other),
                        },
                        c => out.push(c),
                    }
                }
                found.push(out);
            }
        }
        found
    }

    #[test]
    fn keys_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for k in keys() {
            assert!(seen.insert(k), "{k} is listed twice; the second copy wins");
        }
    }

    #[test]
    fn sentences_are_not_left_in_english() {
        for tag in LANGS {
            let t = parse(file(tag).unwrap());
            for (i, k) in keys().iter().enumerate() {
                if k.split_whitespace().count() >= 4 {
                    assert_ne!(t[&i], *k, "{tag}: key {i}");
                }
            }
        }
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
