//! `http.ServeMux` (Go 1.22 patterns), for the subset the engine uses: `METHOD /path/{id}` and subtree `/prefix/` patterns,
//! with Go's answers for the cases no pattern serves:
//!
//! - a path no pattern matches is `404`;
//! - a path some pattern matches, but not for this method, is `405` with an `Allow` header (a `GET` pattern also serves `HEAD`);
//! - a path that is not clean (`//`, `.`, `..`) is redirected, with `301`, to its cleaned form;
//! - a subtree pattern `/x/` redirects `/x` to `/x/`.

use bad_apple_core::gourl;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Seg {
    Lit(String),
    /// `{name}`: any one non-empty segment.
    Var(String),
}

#[derive(Debug, Clone)]
struct Pattern<H> {
    text: String,
    /// `None`: any method.
    method: Option<String>,
    segs: Vec<Seg>,
    /// A trailing-slash pattern: also matches everything below.
    subtree: bool,
    handler: H,
}

/// What a lookup found.
#[derive(Debug, PartialEq)]
pub enum Match<'a, H> {
    Found {
        handler: &'a H,
        /// The registered pattern.
        pattern: &'a str,
        /// `{name}` values, unescaped, in pattern order.
        params: Vec<(String, String)>,
    },
    NotFound,
    /// The methods the path does serve, sorted.
    MethodNotAllowed(Vec<String>),
    /// 301 to this path.
    Redirect(String),
}

/// The best match so far: its pattern, `{name}` values and rank.
type Best<'a, H> = (&'a Pattern<H>, Vec<(String, String)>, (usize, usize));

#[derive(Debug, Default)]
pub struct Mux<H> {
    patterns: Vec<Pattern<H>>,
}

/// `path.Clean` as `ServeMux` applies it to the request path: a trailing slash survives.
pub fn clean_path(p: &str) -> String {
    if p.is_empty() {
        return "/".into();
    }
    let rooted = if p.starts_with('/') {
        p.to_owned()
    } else {
        format!("/{p}")
    };
    let mut out: Vec<&str> = Vec::new();
    for s in rooted.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    let mut cleaned = format!("/{}", out.join("/"));
    if p.ends_with('/') && cleaned != "/" {
        cleaned.push('/');
    }
    cleaned
}

fn parse(pattern: &str) -> (Option<String>, Vec<Seg>, bool) {
    let (method, path) = match pattern.split_once(' ') {
        Some((m, p)) => (Some(m.to_owned()), p),
        None => (None, pattern),
    };
    let subtree = path.ends_with('/');
    let segs = path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| match s.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            Some(name) => Seg::Var(name.to_owned()),
            None => Seg::Lit(s.to_owned()),
        })
        .collect();
    (method, segs, subtree)
}

impl<H> Mux<H> {
    pub fn new() -> Mux<H> {
        Mux { patterns: Vec::new() }
    }

    /// `Handle`.
    pub fn handle(&mut self, pattern: &str, handler: H) {
        let (method, segs, subtree) = parse(pattern);
        self.patterns.push(Pattern {
            text: pattern.to_owned(),
            method,
            segs,
            subtree,
            handler,
        });
    }

    pub fn patterns(&self) -> impl Iterator<Item = &str> {
        self.patterns.iter().map(|p| p.text.as_str())
    }

    fn path_matches(p: &Pattern<H>, segs: &[&str], trailing_slash: bool) -> Option<Vec<(String, String)>> {
        if p.subtree {
            // `/x/` serves `/x/` and everything below it, not `/x`.
            if segs.len() < p.segs.len() || (segs.len() == p.segs.len() && !trailing_slash && !p.segs.is_empty()) {
                return None;
            }
        } else if segs.len() != p.segs.len() {
            return None;
        }
        let mut params = Vec::new();
        for (ps, s) in p.segs.iter().zip(segs) {
            match ps {
                Seg::Lit(l) if l == s => {}
                Seg::Lit(_) => return None,
                Seg::Var(name) => {
                    if s.is_empty() {
                        return None;
                    }
                    params.push((name.clone(), gourl::path_unescape(s).ok()?));
                }
            }
        }
        Some(params)
    }

    /// `ServeMux.Handler`: the handler for a request, or what to answer instead. `escaped_path` is the request path as sent.
    pub fn lookup(&self, method: &str, escaped_path: &str) -> Match<'_, H> {
        let path = if escaped_path.is_empty() { "/" } else { escaped_path };
        let cleaned = clean_path(path);
        if cleaned != path {
            return Match::Redirect(cleaned);
        }
        let segs: Vec<&str> = path.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
        let mut best: Option<Best<'_, H>> = None;
        let mut allow: Vec<String> = Vec::new();
        let mut path_hit = false;
        for p in &self.patterns {
            let Some(params) = Self::path_matches(p, &segs, path.ends_with('/')) else {
                continue;
            };
            path_hit = true;
            let serves = match &p.method {
                None => true,
                Some(m) => m == method || (m == "GET" && method == "HEAD"),
            };
            if !serves {
                if let Some(m) = &p.method {
                    allow.push(m.clone());
                    if m == "GET" {
                        allow.push("HEAD".into());
                    }
                }
                continue;
            }
            // More specific wins: more literal segments first, then an exact path over a subtree.
            let lits = p.segs.iter().filter(|s| matches!(s, Seg::Lit(_))).count();
            let rank = (lits, usize::from(!p.subtree));
            if best.as_ref().is_none_or(|(_, _, r)| rank > *r) {
                best = Some((p, params, rank));
            }
        }
        if let Some((p, params, _)) = best {
            return Match::Found {
                handler: &p.handler,
                pattern: &p.text,
                params: params
                    .into_iter()
                    .zip(p.segs.iter().filter(|s| matches!(s, Seg::Var(_))))
                    .map(|((_, v), s)| match s {
                        Seg::Var(n) => (n.clone(), v),
                        Seg::Lit(_) => unreachable!(),
                    })
                    .collect(),
            };
        }
        if path_hit && !allow.is_empty() {
            allow.sort();
            allow.dedup();
            return Match::MethodNotAllowed(allow);
        }
        // `/x` for a subtree pattern `/x/`.
        if !path.ends_with('/') {
            let with_slash = format!("{path}/");
            let segs2: Vec<&str> = with_slash
                .trim_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            if self
                .patterns
                .iter()
                .any(|p| p.subtree && Self::path_matches(p, &segs2, true).is_some())
            {
                return Match::Redirect(with_slash);
            }
        }
        Match::NotFound
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mux() -> Mux<&'static str> {
        let mut m = Mux::new();
        m.handle("GET /api/v1/status", "status");
        m.handle("POST /api/v1/playback", "create");
        m.handle("DELETE /api/v1/playback/{id}", "delete");
        m.handle("GET /api/v1/playback/{id}/vseg/seg/{n}", "seg");
        m.handle("GET /api/v1/export/{id}", "get-export");
        m.handle("/fonts/", "fonts");
        m
    }

    fn found(m: Match<'_, &'static str>) -> (&'static str, Vec<(String, String)>) {
        match m {
            Match::Found { handler, params, .. } => (*handler, params),
            other => panic!("not found: {other:?}"),
        }
    }

    #[test]
    fn a_method_pattern_serves_its_method_and_head() {
        let m = mux();
        assert_eq!(found(m.lookup("GET", "/api/v1/status")).0, "status");
        assert_eq!(found(m.lookup("HEAD", "/api/v1/status")).0, "status");
        assert_eq!(found(m.lookup("POST", "/api/v1/playback")).0, "create");
    }

    #[test]
    fn a_wrong_method_is_405_with_the_allowed_ones() {
        let m = mux();
        assert_eq!(
            m.lookup("POST", "/api/v1/status"),
            Match::MethodNotAllowed(vec!["GET".into(), "HEAD".into()])
        );
        assert_eq!(
            m.lookup("GET", "/api/v1/playback"),
            Match::MethodNotAllowed(vec!["POST".into()])
        );
    }

    #[test]
    fn an_unknown_path_is_404() {
        let m = mux();
        assert_eq!(m.lookup("GET", "/nope"), Match::NotFound);
        assert_eq!(m.lookup("GET", "/api/v1/playback/a/b"), Match::NotFound);
    }

    #[test]
    fn wildcards_match_one_segment_and_unescape() {
        let m = mux();
        let (h, p) = found(m.lookup("GET", "/api/v1/playback/s1/vseg/seg/3"));
        assert_eq!(
            (h, p),
            ("seg", vec![("id".into(), "s1".into()), ("n".into(), "3".into())])
        );
        let (_, p) = found(m.lookup("GET", "/api/v1/export/a%2Fb"));
        assert_eq!(
            p,
            vec![("id".to_owned(), "a/b".to_owned())],
            "an escaped slash stays inside one segment"
        );
        assert_eq!(
            m.lookup("GET", "/api/v1/export/"),
            Match::NotFound,
            "an empty segment is not a value"
        );
    }

    #[test]
    fn an_unclean_path_is_redirected() {
        let m = mux();
        assert_eq!(
            m.lookup("GET", "//api/v1/status"),
            Match::Redirect("/api/v1/status".into())
        );
        assert_eq!(
            m.lookup("GET", "/api/v1/../v1/status"),
            Match::Redirect("/api/v1/status".into())
        );
        assert_eq!(
            m.lookup("GET", "/api/./v1/status"),
            Match::Redirect("/api/v1/status".into())
        );
    }

    #[test]
    fn a_subtree_pattern_serves_everything_below_and_redirects_its_root() {
        let m = mux();
        assert_eq!(found(m.lookup("GET", "/fonts/sf/x.woff2")).0, "fonts");
        assert_eq!(found(m.lookup("GET", "/fonts/")).0, "fonts");
        assert_eq!(m.lookup("GET", "/fonts"), Match::Redirect("/fonts/".into()));
    }

    #[test]
    fn the_more_specific_pattern_wins() {
        let mut m = Mux::new();
        m.handle("GET /a/{x}", "wild");
        m.handle("GET /a/b", "lit");
        m.handle("GET /a/", "tree");
        assert_eq!(found(m.lookup("GET", "/a/b")).0, "lit");
        assert_eq!(found(m.lookup("GET", "/a/c")).0, "wild");
        assert_eq!(found(m.lookup("GET", "/a/c/d")).0, "tree");
    }

    #[test]
    fn cleaning_keeps_a_trailing_slash() {
        for (i, w) in [
            ("/a/b/", "/a/b/"),
            ("/a//b", "/a/b"),
            ("", "/"),
            ("/", "/"),
            ("/a/..", "/"),
            ("/../a", "/a"),
        ] {
            assert_eq!(clean_path(i), w, "{i:?}");
        }
    }
}
