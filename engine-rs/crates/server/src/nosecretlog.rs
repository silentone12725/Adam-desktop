//! The rule that no secret is ever interpolated into a log line, enforced by scanning the workspace's own sources
//! (`nosecretlog_test.go`). A secret-named value may appear in a log call only as a length.

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    /// A name that suggests a secret.
    fn secret_name(s: &str) -> bool {
        let l = s.to_ascii_lowercase();
        [
            "token",
            "password",
            "passwd",
            "cookie",
            "authorization",
            "secret",
            "apikey",
            "api_key",
            "bearer",
            "credential",
        ]
        .iter()
        .any(|k| l.contains(k))
    }

    const LOG_MACROS: [&str; 5] = ["eprintln!", "println!", "eprint!", "vlog!", "log::"];

    /// The secret-named values the log calls in `src` interpolate, in the macro arguments or inline in the format string.
    /// `.len()` of one is fine: the rule is that only lengths are logged.
    fn scan_for_secret_logs(src: &str) -> Vec<String> {
        let b = src.as_bytes();
        let mut found = Vec::new();
        for mac in LOG_MACROS {
            let mut from = 0;
            while let Some(i) = src[from..].find(mac) {
                let at = from + i;
                let start = at + mac.len();
                from = start;
                // A longer macro name that ends in this one (eprintln! contains println!) is not this macro.
                if at > 0 && (b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_') {
                    continue;
                }
                // The call's own text: from the opening bracket to its match.
                let Some(open) = src[start..].find(['(', '[', '{']).map(|o| start + o) else {
                    break;
                };
                if !src[start..open].trim().is_empty() && mac != "log::" {
                    continue;
                }
                let mut depth = 0i32;
                let mut end = open;
                let mut in_str = false;
                let mut k = open;
                while k < b.len() {
                    let c = b[k];
                    if in_str {
                        if c == b'\\' {
                            k += 1;
                        } else if c == b'"' {
                            in_str = false;
                        }
                    } else if c == b'"' {
                        in_str = true;
                    } else if matches!(c, b'(' | b'[' | b'{') {
                        depth += 1;
                    } else if matches!(c, b')' | b']' | b'}') {
                        depth -= 1;
                        if depth == 0 {
                            end = k;
                            break;
                        }
                    }
                    k += 1;
                }
                found.extend(secret_idents(&src[open + 1..end]));
            }
        }
        found
    }

    /// Identifiers in a macro's arguments (outside string literals) and inline `{name}` placeholders inside them.
    fn secret_idents(args: &str) -> Vec<String> {
        let mut out = Vec::new();
        let chars: Vec<char> = args.chars().collect();
        let mut i = 0;
        let mut in_str = false;
        while i < chars.len() {
            let c = chars[i];
            if in_str {
                if c == '\\' {
                    i += 2;
                    continue;
                }
                if c == '"' {
                    in_str = false;
                } else if c == '{' && chars.get(i + 1) != Some(&'{') {
                    // An inline placeholder: {name} or {name:?}, never {} or {0}.
                    let name: String = chars[i + 1..]
                        .iter()
                        .take_while(|c| c.is_alphanumeric() || **c == '_')
                        .collect();
                    if !name.is_empty() && secret_name(&name) {
                        out.push(name);
                    }
                }
                i += 1;
                continue;
            }
            if c == '"' {
                in_str = true;
                i += 1;
                continue;
            }
            if c.is_alphabetic() || c == '_' {
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let name: String = chars[start..i].iter().collect();
                // `x.len()` and `x.is_empty()` reveal nothing.
                let rest: String = chars[i..].iter().take(12).collect();
                let len_only = rest.starts_with(".len()") || rest.starts_with(".is_empty()");
                if secret_name(&name) && !len_only {
                    out.push(name);
                }
                continue;
            }
            i += 1;
        }
        out
    }

    #[test]
    fn the_scanner_flags_secret_interpolation() {
        let bad = r#"
            fn f(token: &str, s: &S) {
                eprintln!("t={}", token);
                eprintln!("c={}", s.cookie);
                eprintln!("inline {mk_music_token}");
            }"#;
        assert_eq!(scan_for_secret_logs(bad).len(), 3, "{:?}", scan_for_secret_logs(bad));
        let good = r#"
            fn f(token: &str) {
                eprintln!("token len={}", token.len());
                eprintln!("the word token in a message");
            }"#;
        assert!(
            scan_for_secret_logs(good).is_empty(),
            "{:?}",
            scan_for_secret_logs(good)
        );
    }

    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).expect("dir").flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    #[test]
    fn no_secret_is_interpolated_into_the_logs() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        walk(&root, &mut files);
        let mut bad = Vec::new();
        for f in files {
            let name = f
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let rel = f.to_string_lossy().replace('\\', "/");
            if name.ends_with("_tests.rs") || name == "tests.rs" || rel.contains("/tests/") || rel.contains("/target/")
            {
                continue;
            }
            let text = std::fs::read_to_string(&f).expect("read");
            // Production code only: everything before the first test module.
            let production = text.split("#[cfg(test)]").next().unwrap_or("");
            for name in scan_for_secret_logs(production) {
                bad.push(format!(
                    "{rel}: a log call interpolates {name:?}; log its length instead"
                ));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
