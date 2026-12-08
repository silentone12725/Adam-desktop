//! The request pipeline: the guard, the optional token check, the router and the handler, as plain functions of a [`Request`].
//! `corsPreflightHandler(requireToken(token, mux))` in Go.

use std::io::Read;
use std::sync::Arc;

use bad_apple_core::context::Context;

use crate::guard::{self, GuardEnv, Verdict};
use crate::router::{Match, Mux};

/// One request, as handlers see it.
pub struct Request {
    pub method: String,
    /// The path as sent (still escaped).
    pub path: String,
    pub raw_query: String,
    /// The `Host` header (or HTTP/2 authority).
    pub host: String,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// `{name}` values of the matched pattern.
    pub params: Vec<(String, String)>,
    /// Cancelled when the client goes away.
    pub ctx: Context,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        let n = name.to_ascii_lowercase();
        self.headers.iter().find(|(k, _)| *k == n).map(|(_, v)| v.as_str())
    }

    /// `PathValue`.
    pub fn param(&self, name: &str) -> &str {
        self.params
            .iter()
            .find(|(k, _)| k == name)
            .map_or("", |(_, v)| v.as_str())
    }

    /// `URL.Query().Get`.
    pub fn query(&self, name: &str) -> String {
        bad_apple_core::gourl::parse_query(&self.raw_query).get(name)
    }
}

/// A response body.
pub enum Body {
    Empty,
    Bytes(Vec<u8>),
    /// Sent as it is read, each read as one chunk (so a read that returns per event is a live stream).
    Stream(Box<dyn Read + Send>),
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

impl Response {
    pub fn new(status: u16) -> Response {
        Response {
            status,
            headers: Vec::new(),
            body: Body::Empty,
        }
    }

    pub fn header(mut self, k: &str, v: &str) -> Response {
        self.set(k, v);
        self
    }

    /// `Header().Set`: replaces any value of the header.
    pub fn set(&mut self, k: &str, v: &str) {
        self.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
        self.headers.push((k.to_owned(), v.to_owned()));
    }

    pub fn get(&self, k: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    }

    pub fn body(mut self, b: Body) -> Response {
        self.body = b;
        self
    }

    /// `http.Error`: a plain-text message and its newline.
    pub fn error(status: u16, msg: &str) -> Response {
        Response::new(status)
            .header("Content-Type", "text/plain; charset=utf-8")
            .header("X-Content-Type-Options", "nosniff")
            .body(Body::Bytes(format!("{msg}\n").into_bytes()))
    }

    /// `writeJSON`: the value and a newline, as `json.Encoder` writes it.
    pub fn json<T: serde::Serialize>(status: u16, v: &T) -> Response {
        match bad_apple_core::gojson::marshal(v) {
            Ok(mut b) => {
                b.push(b'\n');
                Response::new(status)
                    .header("Content-Type", "application/json")
                    .body(Body::Bytes(b))
            }
            Err(e) => Response::error(500, &e.to_string()),
        }
    }

    pub fn text(status: u16, ctype: &str, b: impl Into<Vec<u8>>) -> Response {
        Response::new(status)
            .header("Content-Type", ctype)
            .body(Body::Bytes(b.into()))
    }

    pub fn bytes(&self) -> &[u8] {
        match &self.body {
            Body::Bytes(b) => b,
            _ => &[],
        }
    }
}

pub type Handler = Arc<dyn Fn(Request) -> Response + Send + Sync>;

/// The routes and what guards them.
pub struct App {
    pub mux: Mux<Handler>,
    /// `ADAM_API_TOKEN`; empty disables the check.
    pub api_token: String,
    /// The port the engine serves on, for the loopback-origin rule.
    pub port: u16,
    pub allow_local_origins: bool,
}

impl App {
    pub fn new(port: u16) -> App {
        App {
            mux: Mux::new(),
            api_token: String::new(),
            port,
            allow_local_origins: false,
        }
    }

    /// What the guard and the token say about a request, judged from its head alone: the answer when it is refused (or
    /// is a preflight), `None` when it may go on. The server asks before it reads the body, so a refused caller cannot make
    /// the engine take in 64 MiB first.
    pub fn screen(&self, req: &Request) -> Option<Response> {
        let port = self.port.to_string();
        let env = GuardEnv {
            engine_port: &port,
            allow_local_origins: self.allow_local_origins,
        };
        match guard::check(
            &req.method,
            &req.host,
            req.header("origin"),
            req.header("access-control-request-private-network"),
            env,
        ) {
            Verdict::Reject(_) | Verdict::Preflight(_) => {}
            Verdict::Pass(_) => {
                let query_token = req.query("access_token");
                if guard::token_ok(
                    &self.api_token,
                    &req.method,
                    req.header("x-api-token"),
                    req.header("authorization"),
                    Some(&query_token),
                ) {
                    // A request no route answers (a 404, a 405, a redirect) never reads its body: Go does not take it in
                    // either, nor answer `Expect: 100-continue` for it with a `100 Continue`.
                    if matches!(self.mux.lookup(&req.method, &req.path), Match::Found { .. }) {
                        return None;
                    }
                }
            }
        }
        // Refused, a preflight, or no route: `handle` builds the answer, and it never looks at a body in these cases.
        let head = Request {
            method: req.method.clone(),
            path: req.path.clone(),
            raw_query: req.raw_query.clone(),
            host: req.host.clone(),
            headers: req.headers.clone(),
            body: Vec::new(),
            params: Vec::new(),
            ctx: req.ctx.clone(),
        };
        Some(self.handle(head))
    }

    /// Answers a request: guard, then token, then the route.
    pub fn handle(&self, mut req: Request) -> Response {
        let port = self.port.to_string();
        let env = GuardEnv {
            engine_port: &port,
            allow_local_origins: self.allow_local_origins,
        };
        let verdict = guard::check(
            &req.method,
            &req.host,
            req.header("origin"),
            req.header("access-control-request-private-network"),
            env,
        );
        let headers = match verdict {
            Verdict::Reject(msg) => return Response::error(403, msg.trim_end_matches('\n')),
            Verdict::Preflight(h) => {
                let mut r = Response::new(204);
                r.headers.extend(h.into_iter().map(|(k, v)| (k.to_owned(), v)));
                return r;
            }
            Verdict::Pass(h) => h,
        };
        let mut resp = self.route(&mut req);
        for (k, v) in headers {
            if k == "Vary"
                && let Some(old) = resp.get("Vary").map(str::to_owned)
            {
                // A handler's own Vary (Accept-Encoding, say) stays; Origin joins it.
                if !old.split(',').any(|p| p.trim().eq_ignore_ascii_case("origin")) {
                    resp.set("Vary", &format!("{old}, {v}"));
                }
                continue;
            }
            resp.set(k, &v);
        }
        resp
    }

    fn route(&self, req: &mut Request) -> Response {
        let query_token = req.query("access_token");
        if !guard::token_ok(
            &self.api_token,
            &req.method,
            req.header("x-api-token"),
            req.header("authorization"),
            Some(&query_token),
        ) {
            return Response::error(401, "unauthorized").header("WWW-Authenticate", "Bearer realm=\"musickit-engine\"");
        }
        match self.mux.lookup(&req.method, &req.path) {
            Match::Found { handler, params, .. } => {
                req.params = params;
                let r = Request {
                    method: std::mem::take(&mut req.method),
                    path: std::mem::take(&mut req.path),
                    raw_query: std::mem::take(&mut req.raw_query),
                    host: std::mem::take(&mut req.host),
                    headers: std::mem::take(&mut req.headers),
                    body: std::mem::take(&mut req.body),
                    params: std::mem::take(&mut req.params),
                    ctx: req.ctx.clone(),
                };
                handler(r)
            }
            Match::NotFound => Response::error(404, "404 page not found"),
            Match::MethodNotAllowed(allow) => {
                Response::error(405, "Method Not Allowed").header("Allow", &allow.join(", "))
            }
            Match::Redirect(to) => {
                let to = if req.raw_query.is_empty() {
                    to
                } else {
                    format!("{to}?{}", req.raw_query)
                };
                let mut r = Response::new(307).header("Location", &to);
                if req.method == "GET" || req.method == "HEAD" {
                    r = r.header("Content-Type", "text/html; charset=utf-8").body(Body::Bytes(
                        format!("<a href=\"{}\">Temporary Redirect</a>.\n\n", html_escape(&to)).into_bytes(),
                    ));
                }
                r
            }
        }
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&#34;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
pub(crate) fn test_request(method: &str, path: &str, host: &str) -> Request {
    Request {
        method: method.into(),
        path: path.into(),
        raw_query: String::new(),
        host: host.into(),
        headers: Vec::new(),
        body: Vec::new(),
        params: Vec::new(),
        ctx: Context::background(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut a = App::new(20025);
        a.mux.handle(
            "GET /api/v1/status",
            Arc::new(|_| Response::json(200, &serde_json::json!({"status": "ok"}))),
        );
        a.mux
            .handle("POST /api/v1/drm/logout", Arc::new(|_| Response::new(204)));
        a.mux.handle(
            "GET /api/v1/export/{id}",
            Arc::new(|r| Response::text(200, "text/plain", r.param("id").to_owned())),
        );
        a
    }

    #[test]
    fn a_route_answers_with_the_guard_headers() {
        let r = app().handle(test_request("GET", "/api/v1/status", "127.0.0.1:20025"));
        assert_eq!(r.status, 200);
        assert_eq!(r.bytes(), b"{\"status\":\"ok\"}\n");
        assert_eq!(r.get("X-Content-Type-Options"), Some("nosniff"));
        assert_eq!(r.get("Access-Control-Allow-Origin"), Some("https://music.apple.com"));
    }

    #[test]
    fn the_guard_runs_before_routing_so_it_also_covers_unknown_paths() {
        let a = app();
        let r = a.handle(test_request("OPTIONS", "/no/such/path", "127.0.0.1:20025"));
        assert_eq!(
            (r.status, r.bytes().len()),
            (204, 0),
            "a preflight is answered before routing"
        );
        let r = a.handle(test_request("GET", "/api/v1/status", "evil.test"));
        assert_eq!((r.status, r.bytes()), (403, &b"forbidden host\n"[..]));
        assert_eq!(r.get("Content-Type"), Some("text/plain; charset=utf-8"));
    }

    #[test]
    fn the_standard_error_answers() {
        let a = app();
        let r = a.handle(test_request("GET", "/nope", "127.0.0.1"));
        assert_eq!((r.status, r.bytes()), (404, &b"404 page not found\n"[..]));
        let r = a.handle(test_request("GET", "/api/v1/drm/logout", "127.0.0.1"));
        assert_eq!((r.status, r.get("Allow")), (405, Some("POST")));
        let r = a.handle(test_request("GET", "//api/v1/status", "127.0.0.1"));
        assert_eq!((r.status, r.get("Location")), (307, Some("/api/v1/status")));
    }

    #[test]
    fn path_values_reach_the_handler() {
        let r = app().handle(test_request("GET", "/api/v1/export/job-7", "127.0.0.1"));
        assert_eq!(r.bytes(), b"job-7");
    }

    #[test]
    fn the_token_gate_sits_between_the_guard_and_the_routes() {
        let mut a = app();
        a.api_token = "s3cret".into();
        let r = a.handle(test_request("GET", "/api/v1/status", "127.0.0.1"));
        assert_eq!(r.status, 401);
        assert_eq!(r.get("WWW-Authenticate"), Some("Bearer realm=\"musickit-engine\""));
        let mut q = test_request("GET", "/api/v1/status", "127.0.0.1");
        q.headers.push(("authorization".into(), "Bearer s3cret".into()));
        assert_eq!(a.handle(q).status, 200);
        // The guard answers first: a bad host is refused whatever the token.
        let mut q = test_request("GET", "/api/v1/status", "evil.test");
        q.headers.push(("authorization".into(), "Bearer s3cret".into()));
        assert_eq!(a.handle(q).status, 403);
        assert_eq!(
            a.handle(test_request("OPTIONS", "/api/v1/status", "127.0.0.1")).status,
            204,
            "a preflight needs no token"
        );
    }
}
