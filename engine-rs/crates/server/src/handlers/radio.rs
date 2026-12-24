//! `POST /api/v1/radio/play` (`handlers_radio.go`): a live station (Widevine CMAF AAC) in the player. It leaves the lossless
//! path alone: the stream is its own source, and a stop goes through `/vlc/stop` like any other track.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use bad_apple_streams::aacstream::radio::{RadioStream, fetch_radio_assets};
use serde::Deserialize;

use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::netstream::NetStream;
use crate::router::Mux;

pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let e = e.clone();
    mux.handle("POST /api/v1/radio/play", Arc::new(move |r| play(&e, &r)));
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
    if !direct {
        return Response::error(503, "no audio player");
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
    // The player reads the first segment's init (a few seconds' wait) before it takes the track.
    let abort: bad_apple_player::AbortFn = {
        let s = stream.clone();
        Arc::new(move || s.abort())
    };
    let mut track = match e.direct.prepare("aac", Box::new(stream.reader()), abort) {
        Ok(t) => Some(t),
        Err(reason) => {
            stream.abort();
            return Response::error(502, &format!("radio: {reason}"));
        }
    };
    let session = format!("radio:{}", req.station_id);
    let applied = e.vlc_loads.run_if_current(load_seq, || {
        if r.ctx.err().is_some() {
            return Err("request abandoned".to_owned());
        }
        let t = track.take().expect("applied once");
        e.direct.begin_shared(&session, t, 0, 0)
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

/// An outside broadcaster: Apple only says where the stream is; FFmpeg reads it for the player.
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
    // Only a web address: never a local file or device.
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
    let Some(ffmpeg) = bad_apple_dsp::ffmpeg::Env::system().ffmpeg_path() else {
        return Response::error(500, "install FFmpeg to play this station");
    };
    let stream = match NetStream::open(&ffmpeg, urls) {
        Ok(s) => s,
        Err(msg) => return Response::error(502, &msg),
    };
    let stop = stream.stopper();
    let abort: bad_apple_player::AbortFn = {
        let stop = stop.clone();
        Arc::new(move || stop())
    };
    let mut track = match e.direct.prepare_spatial("broadcast", Box::new(stream), abort) {
        Ok(t) => Some(t),
        Err(reason) => {
            stop();
            return Response::error(502, &format!("radio: {reason}"));
        }
    };
    let session = format!("radio:{station_id}");
    let applied = e.vlc_loads.run_if_current(load_seq, || {
        let t = track.take().expect("applied once");
        e.direct.begin_shared(&session, t, 0, 0)
    });
    match applied {
        Some(Ok(())) => Response::new(200),
        Some(Err(msg)) => {
            stop();
            Response::error(500, &msg)
        }
        None => {
            stop();
            Response::error(409, "superseded by a newer load")
        }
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

    /// The station's address and its `.pls` come from a fake; the broadcast itself from a server on loopback.
    struct Station {
        url: String,
        pls: (u16, String),
    }

    impl bad_apple_http::HttpGet for Station {
        fn get(
            &self,
            _: &bad_apple_core::context::Context,
            url: &str,
            _: &[(&str, &str)],
        ) -> anyhow::Result<bad_apple_http::HttpResponse> {
            let (status, body) = if url.contains("play/assets") {
                (200, format!(r#"{{"results":{{"assets":[{{"url":"{}"}}]}}}}"#, self.url))
            } else {
                self.pls.clone()
            };
            Ok(bad_apple_http::HttpResponse {
                status,
                body: Box::new(std::io::Cursor::new(body.into_bytes())),
            })
        }
    }

    impl bad_apple_http::HttpClient for Station {
        fn post(
            &self,
            c: &bad_apple_core::context::Context,
            url: &str,
            h: &[(&str, &str)],
            _: &[u8],
        ) -> anyhow::Result<bad_apple_http::HttpResponse> {
            bad_apple_http::HttpGet::get(self, c, url, h)
        }
    }

    /// Serves a tenth of a second of silence as a WAV to every request, for as long as the test runs.
    fn wav_server() -> String {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut ask = [0u8; 2048];
                let _ = c.read(&mut ask);
                let mut wav =
                    b"RIFF\x24\x4b\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data\0\x4b\0\0"
                        .to_vec();
                wav.resize(44 + 19_200, 0);
                let _ = write!(
                    c,
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav.len()
                );
                let _ = c.write_all(&wav);
            }
        });
        format!("http://{addr}")
    }

    fn clear(station: &Station) -> u16 {
        let mut e = Engine::bare(20025);
        e.direct = Arc::new(Direct::new(Some(Arc::new(Fake))));
        e.direct.set_enabled(true);
        let e = Arc::new(e);
        let r = test_request("POST", "/api/v1/radio/play", "127.0.0.1:20025");
        let seq = e.vlc_loads.begin();
        let status = play_clear(&e, &r, station, "ra.1", "", "dev", "user", seq).status;
        e.direct.stop();
        status
    }

    #[test]
    fn a_broadcast_without_drm_is_read_from_its_address_or_its_playlist() {
        if bad_apple_dsp::ffmpeg::Env::system().ffmpeg_path().is_none() {
            eprintln!("skipped: no ffmpeg");
            return;
        }
        let server = wav_server();
        let station = |url: String, pls: (u16, &str)| Station {
            url,
            pls: (pls.0, pls.1.to_owned()),
        };
        assert_eq!(clear(&station(format!("{server}/live.wav"), (200, ""))), 200);
        let pls = format!("[playlist]\nFile1={server}/live.wav\n");
        assert_eq!(clear(&station(format!("{server}/list.pls?x"), (200, &pls))), 200);
        for bad in [
            station(String::new(), (200, "")),
            station("ftp://x".into(), (200, "")),
            station(format!("{server}/list.pls"), (404, "")),
            station(format!("{server}/list.pls"), (200, "[playlist]\n")),
            station("http://127.0.0.1:9/nothing".into(), (200, "")),
        ] {
            assert_eq!(clear(&bad), 502, "{}", bad.url);
        }
    }
}
