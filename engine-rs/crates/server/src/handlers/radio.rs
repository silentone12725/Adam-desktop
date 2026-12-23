//! `POST /api/v1/radio/play` (`handlers_radio.go`): a live station (Widevine CMAF AAC) in the player. It leaves the lossless
//! path alone: the stream is its own source, and a stop goes through `/vlc/stop` like any other track.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bad_apple_streams::aacstream::radio::{LiveReader, RadioStream, fetch_radio_assets};
use bad_apple_vlc::Source;
use serde::Deserialize;

use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;

pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let e = e.clone();
    mux.handle("POST /api/v1/radio/play", Arc::new(move |r| play(&e, &r)));
}

/// The live stream as a libvlc source (used when the direct player is off or fails).
struct LiveSource {
    reader: Mutex<LiveReader>,
    stream: Arc<RadioStream>,
}

impl Source for LiveSource {
    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.lock().unwrap_or_else(|e| e.into_inner()).read(buf)
    }

    fn seek(&self, offset: u64) -> io::Result<()> {
        // A live stream cannot move: libvlc asks for the position it is at.
        self.reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .seek(SeekFrom::Start(offset))
            .map(|_| ())
    }

    fn size(&self) -> i64 {
        -1
    }

    fn abort(&self) {
        self.stream.abort();
    }

    fn close(&self) {
        self.stream.abort();
    }
}

fn play(e: &Arc<Engine>, r: &Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Req {
        #[serde(rename = "stationId")]
        station_id: String,
        #[serde(rename = "stationHash")]
        station_hash: String,
        token: String,
        #[serde(rename = "mediaUserToken")]
        media_user_token: String,
        /// False for an outside broadcaster's station: its stream is in the clear, at its own address.
        drm: Option<bool>,
    }
    let direct = e.direct.supported() && e.direct.enabled();
    if e.vlc.is_none() && !direct {
        return Response::error(503, "libvlc not available");
    }
    let bad = || Response::error(400, "stationId required");
    if r.body.len() > 8 << 10 {
        return bad();
    }
    let req: Req = match crate::jsonin::from_slice::<Req>(&r.body) {
        Ok(v) if !v.station_id.is_empty() => v,
        _ => return bad(),
    };
    let token = if req.token.is_empty() {
        match super::library::resolve_token(e, r) {
            Ok(t) => t,
            Err(err) => return Response::error(401, &format!("no developer token: {err}")),
        }
    } else {
        req.token
    };
    let mut_ = if req.media_user_token.is_empty() {
        e.music_user_token()
    } else {
        req.media_user_token
    };
    let load_seq = e.vlc_loads.begin();
    let http: Arc<dyn bad_apple_http::HttpClient> = Arc::new(bad_apple_http::Client::new(Duration::from_secs(30)));
    if req.drm == Some(false) {
        return play_clear(
            e,
            r,
            &*http,
            &req.station_id,
            &req.station_hash,
            &token,
            &mut_,
            load_seq,
        );
    }
    // The stream outlives this request, so it hangs on the engine's own context, not the request's.
    let stream = match RadioStream::start(&e.shutdown_ctx, http, &req.station_id, &req.station_hash, &token, &mut_) {
        Ok(s) => s,
        Err(err) => return Response::error(502, &err.to_string()),
    };
    // The direct player reads the first segment's init (a few seconds' wait) before it takes the track.
    let mut track = None;
    if direct {
        let abort: bad_apple_player::AbortFn = {
            let s = stream.clone();
            Arc::new(move || s.abort())
        };
        match e.direct.prepare("aac", Box::new(stream.reader()), abort) {
            Ok(t) => track = Some(t),
            Err(reason) => e.direct.note_fallback(&format!("radio: {reason}")),
        }
    }
    let session = format!("radio:{}", req.station_id);
    let applied = e.vlc_loads.run_if_current(load_seq, || {
        if r.ctx.err().is_some() {
            return Err("request abandoned".to_owned());
        }
        if let Some(t) = track.take() {
            if let Some(v) = &e.vlc {
                e.vlc_gate.clear();
                v.stop();
            }
            match e.direct.begin_shared(&session, t, 0, 0) {
                Ok(()) => return Ok(()),
                Err(reason) => eprintln!("[radio] the direct player could not take it ({reason})"),
            }
        }
        let Some(p) = &e.vlc else {
            return Err("no player could take the station".to_owned());
        };
        e.direct.stop_for_vlc();
        p.set_equalizer(None);
        let src = LiveSource {
            reader: Mutex::new(stream.reader()),
            stream: stream.clone(),
        };
        p.load_source(Box::new(src))?;
        e.vlc_gate.clear();
        Ok(())
    });
    match applied {
        Some(Ok(())) => {
            eprintln!("[radio] play {}", req.station_id);
            Response::new(200)
        }
        None => {
            stream.abort();
            Response::error(409, "superseded by a newer load")
        }
        Some(Err(msg)) => {
            stream.abort();
            if r.ctx.err().is_some() {
                Response::new(200)
            } else {
                Response::error(500, &msg)
            }
        }
    }
}

/// The web addresses of a `.pls` playlist, in its order.
fn pls_entries(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("File")?.split_once('='))
        .map(|(_, u)| u.trim().to_owned())
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .collect()
}

/// An outside broadcaster: Apple only says where the stream is, and libvlc plays it from there.
#[allow(clippy::too_many_arguments)]
fn play_clear(
    e: &Arc<Engine>,
    r: &Request,
    http: &dyn bad_apple_http::HttpClient,
    station_id: &str,
    station_hash: &str,
    token: &str,
    mut_: &str,
    load_seq: u64,
) -> Response {
    let url = match fetch_radio_assets(http, &r.ctx, station_id, station_hash, token, mut_, false) {
        Ok(a) => a.playlist_url,
        Err(err) => return Response::error(502, &err.to_string()),
    };
    // Only a web address: libvlc would open local files and devices too.
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Response::error(502, "the station has no stream");
    }
    // Some broadcasters hand out a playlist file, which the player does not follow.
    let mut urls = vec![url.clone()];
    if url.split('?').next().is_some_and(|path| path.ends_with(".pls")) {
        let mut text = String::new();
        match http.get(&r.ctx, &url, &[]) {
            Ok(a) if a.status == 200 => {
                let _ = a.body.take(64 << 10).read_to_string(&mut text);
            }
            _ => return Response::error(502, "the station's playlist could not be read"),
        }
        urls = pls_entries(&text);
        if urls.is_empty() {
            return Response::error(502, "the station's playlist is empty");
        }
    }
    let applied = e.vlc_loads.run_if_current(load_seq, || {
        let Some(p) = &e.vlc else {
            return Err("libvlc not available".to_owned());
        };
        e.direct.stop_for_vlc();
        p.set_equalizer(None);
        p.load_list(urls)?;
        e.vlc_gate.clear();
        Ok(())
    });
    match applied {
        Some(Ok(())) => Response::new(200),
        Some(Err(msg)) => Response::error(500, &msg),
        None => Response::error(409, "superseded by a newer load"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};
    use crate::direct::{Direct, SinkFactory};
    use bad_apple_sink::{AudioOutputSink, FakeSink};

    struct Fake;

    impl SinkFactory for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn make(&self, _pipewire: bool) -> Result<Box<dyn AudioOutputSink>, String> {
            Ok(Box::new(FakeSink::new()))
        }
    }

    #[test]
    fn a_playlist_gives_its_web_addresses_in_order() {
        let pls = "[playlist]\r\nFile1=https://a/logo.aac\r\nTitle1=Logo\r\nFile2 = x\r\nFile2=http://b/live\r\nFile3=file:///etc/passwd\r\n";
        assert_eq!(pls_entries(pls), ["https://a/logo.aac", "http://b/live"]);
    }

    fn call(e: Engine, body: &str) -> u16 {
        let e = Arc::new(e);
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        let mut r = test_request("POST", "/api/v1/radio/play", "127.0.0.1:20025");
        r.body = body.as_bytes().to_vec();
        a.handle(r).status
    }

    #[test]
    fn without_a_player_the_route_is_unavailable() {
        assert_eq!(call(Engine::bare(20025), r#"{"stationId":"ra.978194965"}"#), 503);
    }

    #[test]
    fn a_station_id_is_required() {
        let mut e = Engine::bare(20025);
        e.direct = Arc::new(Direct::new(Some(Arc::new(Fake))));
        e.direct.set_enabled(true);
        assert_eq!(call(e, "{}"), 400);
    }
}
