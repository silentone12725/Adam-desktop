//! `handlers_catalog.go` and `handlers_recommendations.go`: the Apple catalog proxy and the personalised feeds.

use std::sync::{Arc, LazyLock};

use bad_apple_ampapi::{RecommendationKind, RecommendationsOptions, StatusError, USER_AGENT};
use bad_apple_core::gourl::Values;
use regex::Regex;

use super::{catalog_params, lang};
use crate::app::{Body, Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

/// `registerCatalogRoutes` and `registerRecommendationsRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let (a, b, c) = (e.clone(), e.clone(), e.clone());
    mux.handle("GET /api/v1/catalog/albums/{id}", handler(move |r| album(&a, &r)));
    mux.handle("GET /api/v1/catalog/playlists/{id}", handler(move |r| playlist(&b, &r)));
    mux.handle("GET /api/v1/catalog/artists/{id}", handler(move |r| artist(&c, &r)));
    for (path, kind) in [
        ("/api/v1/recommendations", RecommendationKind::Recommendations),
        (
            "/api/v1/recommendations/heavy-rotation",
            RecommendationKind::HeavyRotation,
        ),
        (
            "/api/v1/recommendations/recently-played",
            RecommendationKind::RecentlyPlayed,
        ),
    ] {
        let e = e.clone();
        mux.handle(&format!("GET {path}"), handler(move |r| recommendations(&e, &r, kind)));
    }
}

fn no_client() -> Response {
    Response::error(503, "apple client unavailable")
}

fn album(e: &Engine, r: &Request) -> Response {
    let (sf, id) = match catalog_params(e, r) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let Some(amp) = &e.amp else { return no_client() };
    match amp.get_album(&sf, &id, &lang(r), &e.token()) {
        Ok(a) => Response::json(200, &a),
        Err(err) => Response::error(502, &format!("album fetch failed: {err}")),
    }
}

fn playlist(e: &Engine, r: &Request) -> Response {
    let (sf, id) = match catalog_params(e, r) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let Some(amp) = &e.amp else { return no_client() };
    match amp.get_playlist(&sf, &id, &lang(r), &e.token()) {
        Ok(p) => Response::json(200, &p),
        Err(err) => Response::error(502, &format!("playlist fetch failed: {err}")),
    }
}

/// The artist is proxied as Apple sent it, with Apple's status.
fn artist(e: &Engine, r: &Request) -> Response {
    let (sf, id) = match catalog_params(e, r) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let Some(http) = &e.artwork_http else {
        return no_client();
    };
    let mut q = Values::new();
    q.set("include", "albums,songs");
    q.set("limit[albums]", "20");
    q.set("limit[songs]", "10");
    q.set("l", &lang(r));
    let url = format!(
        "https://amp-api.music.apple.com/v1/catalog/{sf}/artists/{id}?{}",
        q.encode()
    );
    let auth = format!("Bearer {}", e.token());
    let headers = [
        ("Authorization", auth.as_str()),
        ("User-Agent", USER_AGENT),
        ("Origin", "https://music.apple.com"),
    ];
    match http.get(&r.ctx, &url, &headers) {
        Ok(resp) => Response::new(resp.status)
            .header("Content-Type", "application/json")
            .body(Body::Stream(resp.body)),
        Err(err) => Response::error(502, &format!("artist fetch failed: {err}")),
    }
}

pub(super) static TYPES_FILTER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z-]{1,32}(,[a-z-]{1,32}){0,9}$").expect("static regex"));

/// `strconv.Atoi`: an optional sign and digits only.
pub(super) fn atoi(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn recommendations(e: &Engine, r: &Request, kind: RecommendationKind) -> Response {
    let mut opt = RecommendationsOptions {
        language: lang(r),
        ..Default::default()
    };
    let limit = r.query("limit");
    if !limit.is_empty() {
        match atoi(&limit) {
            Some(n) if (1..=50).contains(&n) => opt.limit = n,
            _ => return Response::error(400, "limit must be 1-50"),
        }
    }
    let offset = r.query("offset");
    if !offset.is_empty() {
        match atoi(&offset) {
            Some(n) if (0..=10000).contains(&n) => opt.offset = n,
            _ => return Response::error(400, "invalid offset"),
        }
    }
    let types = r.query("types");
    if !types.is_empty() {
        if !TYPES_FILTER_RE.is_match(&types) {
            return Response::error(400, "invalid types filter");
        }
        opt.types = types;
    }
    let mut_ = e.music_user_token();
    if mut_.is_empty() {
        return Response::error(401, "no Music-User-Token available; sign in first");
    }
    let Some(amp) = &e.amp else { return no_client() };
    match amp.get_recommendations(&r.ctx, kind, &e.token(), &mut_, &opt) {
        Ok(body) => Response::new(200)
            .header("Content-Type", "application/json")
            .body(Body::Bytes(body)),
        Err(err) => match err.downcast_ref::<StatusError>() {
            Some(se) if se.status == 401 || se.status == 403 => {
                Response::error(se.status, "apple music rejected the user token")
            }
            _ => Response::error(502, &format!("recommendations fetch failed: {err}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};
    use bad_apple_ampapi::Api;
    use bad_apple_core::context::Context;
    use bad_apple_http::{HttpGet, HttpResponse};
    use std::io::Cursor;
    use std::sync::Mutex;

    /// A request as recorded: its URL and headers.
    type Seen = (String, Vec<(String, String)>);

    /// Answers every request with `status` and `body`, and remembers the last request.
    struct FakeApple {
        status: u16,
        body: &'static str,
        seen: Mutex<Option<Seen>>,
    }

    /// Shares the recorder with the client the engine owns.
    struct Shared(Arc<FakeApple>);

    impl HttpGet for Shared {
        fn get(&self, _: &Context, url: &str, headers: &[(&str, &str)]) -> anyhow::Result<HttpResponse> {
            *self.0.seen.lock().expect("lock") = Some((
                url.to_owned(),
                headers
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
            ));
            Ok(HttpResponse {
                status: self.0.status,
                body: Box::new(Cursor::new(self.0.body.as_bytes().to_vec())),
            })
        }
    }

    fn fake(status: u16, body: &'static str) -> Arc<FakeApple> {
        Arc::new(FakeApple {
            status,
            body,
            seen: Mutex::new(None),
        })
    }

    fn app(f: &Arc<FakeApple>, user_token: bool) -> App {
        let mut e = Engine::bare(20025);
        let mut api = Api::new(Arc::new(Shared(f.clone())));
        api.amp_base_url = "http://apple.test".into();
        e.amp = Some(Arc::new(api));
        let e = Arc::new(e);
        e.set_token("dev-token");
        if user_token {
            e.set_music_user_token("user-token");
        }
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        a
    }

    fn get(a: &App, target: &str) -> Response {
        let (p, q) = target.split_once('?').unwrap_or((target, ""));
        let mut r = test_request("GET", p, "127.0.0.1:20025");
        r.raw_query = q.to_owned();
        a.handle(r)
    }

    #[test]
    fn recommendations_proxy_the_feed_and_send_both_tokens() {
        let f = fake(200, r#"{"data":[{"id":"x"}]}"#);
        let r = get(
            &app(&f, true),
            "/api/v1/recommendations?limit=5&offset=2&types=playlists,albums",
        );
        assert_eq!((r.status, r.bytes()), (200, &br#"{"data":[{"id":"x"}]}"#[..]));
        let (url, headers) = f.seen.lock().expect("lock").clone().expect("a request");
        let h = |k: &str| headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(
            (h("Authorization"), h("Music-User-Token")),
            (Some("Bearer dev-token"), Some("user-token"))
        );
        assert_eq!(
            url,
            "http://apple.test/v1/me/recommendations?l=en-US&limit=5&offset=2&types=playlists%2Calbums"
        );
    }

    #[test]
    fn recommendation_kinds_route_to_their_own_paths() {
        for (route, want) in [
            (
                "/api/v1/recommendations/heavy-rotation",
                "http://apple.test/v1/me/history/heavy-rotation?l=en-US",
            ),
            (
                "/api/v1/recommendations/recently-played",
                "http://apple.test/v1/me/recent/played?l=en-US",
            ),
        ] {
            let f = fake(200, "{}");
            assert_eq!(get(&app(&f, true), route).status, 200, "{route}");
            assert_eq!(f.seen.lock().expect("lock").clone().expect("request").0, want);
        }
    }

    #[test]
    fn recommendations_validate_their_query_and_need_a_user_token() {
        for q in [
            "limit=0",
            "limit=51",
            "limit=abc",
            "offset=-1",
            "types=../x",
            "types=a,b,c,d,e,f,g,h,i,j,k",
        ] {
            let f = fake(200, "{}");
            assert_eq!(
                get(&app(&f, true), &format!("/api/v1/recommendations?{q}")).status,
                400,
                "{q}"
            );
            assert!(f.seen.lock().expect("lock").is_none(), "{q}: nothing may reach Apple");
        }
        let f = fake(200, "{}");
        assert_eq!(
            get(&app(&f, false), "/api/v1/recommendations").status,
            401,
            "no user token"
        );
    }

    #[test]
    fn upstream_errors_map_to_their_own_status_or_a_bad_gateway() {
        for (upstream, want) in [(401, 401), (403, 403), (500, 502), (429, 502)] {
            let f = fake(upstream, r#"{"errors":[]}"#);
            let r = get(&app(&f, true), "/api/v1/recommendations");
            assert_eq!(r.status, want, "upstream {upstream}");
        }
    }
}
