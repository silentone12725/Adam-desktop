//! The `net/http/pprof` routes of the Go engine, registered only with `ADAM_DEBUG=1` (a heap dump there exposes key
//! material, so they stay off by default). Rust has no runtime profile endpoints of its own: the CPU profile is a sampled
//! flamegraph (SVG), the symbol and trace endpoints answer as far as there is something to say, and the heap and goroutine
//! profiles Go lists have no counterpart.

use std::sync::Arc;
use std::time::Duration;

use crate::app::{Handler, Request, Response};
use crate::router::Mux;

/// Longest CPU profile a request may ask for.
const MAX_SECONDS: u64 = 300;
/// Samples per second, as `runtime/pprof` takes 100; 99 avoids lock-step with a 100 Hz timer.
const FREQUENCY: i32 = 99;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

/// Whether the debug routes are on (`ADAM_DEBUG=1`).
pub fn enabled() -> bool {
    std::env::var("ADAM_DEBUG").as_deref() == Ok("1")
}

/// `registerSystemRoutes`'s debug block: the five `/debug/pprof/*` routes, only when `ADAM_DEBUG=1`.
pub fn register(mux: &mut Mux<Handler>) {
    if !enabled() {
        return;
    }
    mux.handle("GET /debug/pprof/", handler(|_| index()));
    mux.handle("GET /debug/pprof/cmdline", handler(|_| cmdline()));
    mux.handle("GET /debug/pprof/profile", handler(|r| profile(&r)));
    mux.handle("GET /debug/pprof/symbol", handler(|_| symbol()));
    mux.handle("GET /debug/pprof/trace", handler(|_| trace()));
}

fn index() -> Response {
    let page = "<html>\n<head>\n<title>/debug/pprof/</title>\n</head>\n<body>\n/debug/pprof/<br>\n<br>\n\
        Types of profiles available:\n<ul>\n\
        <li><a href=\"profile?seconds=10\">profile</a> (CPU, as a flamegraph SVG; <code>seconds</code> 1 to 300, default 30)</li>\n\
        <li><a href=\"cmdline\">cmdline</a></li>\n\
        <li><a href=\"symbol\">symbol</a></li>\n\
        <li><a href=\"trace\">trace</a> (not available)</li>\n</ul>\n</body>\n</html>\n";
    Response::text(200, "text/html; charset=utf-8", page)
}

/// The command line, arguments separated by NUL bytes, as Go writes it.
fn cmdline() -> Response {
    let args: Vec<String> = std::env::args().collect();
    Response::text(200, "text/plain; charset=utf-8", args.join("\0"))
}

/// Go's symbol endpoint answers a GET with the symbol count; there is no symbol table to look addresses up in here.
fn symbol() -> Response {
    Response::text(200, "text/plain; charset=utf-8", "num_symbols: 1\n")
}

/// Go's execution trace has no counterpart.
fn trace() -> Response {
    Response::error(501, "execution traces are not available in the Rust engine")
}

/// `seconds` from the query: Go's default is 30, and a value that is not a positive integer is a 400.
fn seconds(r: &Request) -> Result<u64, Response> {
    let raw = r.query("seconds");
    if raw.is_empty() {
        return Ok(30);
    }
    match raw.parse::<u64>() {
        Ok(n) if n > 0 => Ok(n.min(MAX_SECONDS)),
        _ => Err(Response::error(400, "invalid seconds")),
    }
}

#[cfg(unix)]
fn profile(r: &Request) -> Response {
    let secs = match seconds(r) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let guard = match pprof::ProfilerGuardBuilder::default()
        .frequency(FREQUENCY)
        .blocklist(&["libc", "libgcc", "pthread", "vdso"])
        .build()
    {
        Ok(g) => g,
        Err(e) => return Response::error(500, &format!("Could not enable CPU profiling: {e}")),
    };
    std::thread::sleep(Duration::from_secs(secs));
    let report = match guard.report().build() {
        Ok(r) => r,
        Err(e) => return Response::error(500, &format!("Could not build the profile: {e}")),
    };
    let mut svg = Vec::new();
    if let Err(e) = report.flamegraph(&mut svg) {
        return Response::error(500, &format!("Could not render the profile: {e}"));
    }
    if svg.is_empty() {
        // An idle engine takes no samples, and the renderer writes nothing for an empty profile.
        svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"400\" height=\"40\"><text x=\"8\" y=\"24\">no CPU samples: the engine was idle</text></svg>".to_vec();
    }
    Response::text(200, "image/svg+xml", svg).header("X-Content-Type-Options", "nosniff")
}

#[cfg(not(unix))]
fn profile(r: &Request) -> Response {
    let _ = (seconds(r), Duration::ZERO, FREQUENCY);
    Response::error(501, "CPU profiles are not available on this platform")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_lists_the_profiles_and_cmdline_is_nul_separated() {
        let i = index();
        assert_eq!(i.status, 200);
        assert!(String::from_utf8_lossy(i.bytes()).contains("profile?seconds"));
        assert_eq!(cmdline().status, 200);
        assert_eq!(symbol().bytes(), b"num_symbols: 1\n");
        assert_eq!(trace().status, 501);
    }

    fn req(q: &str) -> Request {
        Request {
            method: "GET".into(),
            path: "/debug/pprof/profile".into(),
            raw_query: q.into(),
            host: "127.0.0.1".into(),
            headers: vec![],
            body: vec![],
            params: vec![],
            ctx: bad_apple_core::context::Context::background(),
        }
    }

    #[test]
    fn seconds_defaults_to_30_is_capped_and_rejects_junk() {
        assert_eq!(seconds(&req("")).ok().unwrap(), 30);
        assert_eq!(seconds(&req("seconds=7")).ok().unwrap(), 7);
        assert_eq!(seconds(&req("seconds=99999")).ok().unwrap(), MAX_SECONDS);
        for bad in ["seconds=0", "seconds=-1", "seconds=abc"] {
            assert_eq!(seconds(&req(bad)).err().unwrap().status, 400, "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_profile_is_a_flamegraph_and_only_one_runs_at_a_time() {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let spin = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut x = 0u64;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(7));
                }
            })
        };
        // While a profile is being sampled another is refused, as Go refuses a second CPU profile. The sampler is held here
        // itself: a second request timed against a first one could get in ahead of it on a busy machine.
        let held = pprof::ProfilerGuardBuilder::default().build().expect("the sampler");
        assert_eq!(profile(&req("seconds=1")).status, 500);
        drop(held);
        let r = profile(&req("seconds=1"));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        spin.join().unwrap();
        assert_eq!(r.status, 200);
        assert!(
            String::from_utf8_lossy(r.bytes()).contains("<svg"),
            "{}",
            String::from_utf8_lossy(&r.bytes()[..r.bytes().len().min(300)])
        );
    }

    #[test]
    fn the_routes_exist_only_with_adam_debug() {
        // Without the variable nothing is registered; the other test binary's environment is not touched.
        if enabled() {
            return;
        }
        let mut m = Mux::new();
        register(&mut m);
        assert_eq!(m.patterns().count(), 0);
    }
}
