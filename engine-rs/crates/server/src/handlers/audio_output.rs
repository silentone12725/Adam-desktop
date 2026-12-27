//! `GET` and `PUT /api/v1/audio/output`: the status of the direct-output player and its switch (custom-player-spec.md section 8).
//! Rust engine only: the Go engine never gets this backend.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;

use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let g = e.clone();
    mux.handle(
        "GET /api/v1/audio/output",
        handler(move |_| answer(&g, g.direct.output_devices())),
    );
    let p = e.clone();
    mux.handle("PUT /api/v1/audio/output", handler(move |r| put_output(&p, &r)));
}

/// The player's status with the device chosen and the ones to choose from. The list is read here only: it can start a
/// process, and the status is also polled during playback.
fn answer(e: &Engine, devices: Vec<(String, String)>) -> Response {
    let mut v = e.direct.status();
    v["device_id"] = json!(e.direct.device());
    v["devices"] = devices
        .into_iter()
        .map(|(id, name)| json!({ "id": id, "name": name }))
        .collect();
    Response::json(200, &v)
}

fn put_output(e: &Arc<Engine>, r: &Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Req {
        enabled: Option<bool>,
        /// Allow the ALSA sink to ask PipeWire to free a busy card, for this session only.
        pipewire: Option<bool>,
        /// One of the listed `devices`; an empty string restores the automatic choice, omitted leaves it as it is.
        device_id: Option<String>,
    }
    if r.body.len() > 1 << 10 {
        return Response::error(400, "invalid JSON: http: request body too large");
    }
    let req: Req = match crate::jsonin::from_slice(&r.body) {
        Ok(v) => v,
        Err(err) => return Response::error(400, &format!("invalid JSON: {err}")),
    };
    if req.enabled == Some(true) && !e.direct.supported() {
        return Response::error(409, "no direct audio output on this platform");
    }
    // Listed once per request: listing can start a process.
    let mut listed = None;
    if let Some(id) = req.device_id {
        // Only a listed device: an ALSA name can be any plugin, one that writes files included.
        if !id.is_empty() {
            let devices = e.direct.output_devices();
            if !devices.iter().any(|(known, _)| *known == id) {
                return Response::error(400, "the audio device is not available");
            }
            listed = Some(devices);
        }
        e.direct.set_device((!id.is_empty()).then_some(id));
    }
    if let Some(p) = req.pipewire {
        e.direct.set_pipewire(p);
    }
    if let Some(on) = req.enabled {
        // Switched off mid-track: the track keeps playing where it is, as a device change does, so the page's player (time,
        // pause, seek) is not left talking to a track that vanished. The next `vlc/load` stops it.
        e.direct.set_enabled(on);
    }
    answer(e, listed.unwrap_or_else(|| e.direct.output_devices()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};
    use crate::direct::{Direct, SinkFactory};
    use bad_apple_sink::{AudioOutputSink, FakeSink};
    use serde_json::Value;

    struct Fake;

    impl SinkFactory for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn make(&self, _pipewire: bool) -> Result<Box<dyn AudioOutputSink>, String> {
            Ok(Box::new(FakeSink::new()))
        }

        fn devices(&self) -> Vec<(String, String)> {
            vec![("dac".into(), "USB DAC".into())]
        }
    }

    fn engine(supported: bool) -> Arc<Engine> {
        let mut e = Engine::bare(20025);
        if supported {
            e.direct = Arc::new(Direct::new(Some(Arc::new(Fake))));
        }
        Arc::new(e)
    }

    fn call(e: &Arc<Engine>, method: &str, body: &str) -> (u16, Value) {
        let mut a = App::new(e.port);
        register(e, &mut a.mux);
        let mut r = test_request(method, "/api/v1/audio/output", "127.0.0.1:20025");
        r.body = body.as_bytes().to_vec();
        let resp = a.handle(r);
        let v = serde_json::from_slice(resp.bytes()).unwrap_or(Value::Null);
        (resp.status, v)
    }

    #[test]
    fn an_engine_with_no_device_layer_reports_unsupported_and_refuses_to_be_switched_on() {
        let e = engine(false);
        let (s, v) = call(&e, "GET", "");
        assert_eq!(s, 200);
        assert_eq!(
            (v["supported"].clone(), v["enabled"].clone(), v["active"].clone()),
            (json!(false), json!(false), json!(false))
        );
        assert_eq!(v["backend"], Value::Null);
        assert_eq!(call(&e, "PUT", r#"{"enabled":true}"#).0, 409);
        // Switching off is always fine.
        assert_eq!(call(&e, "PUT", r#"{"enabled":false}"#).0, 200);
    }

    #[test]
    fn the_switch_is_off_until_the_app_turns_it_on_and_the_status_follows() {
        let e = engine(true);
        let (_, v) = call(&e, "GET", "");
        assert_eq!(
            (v["supported"].clone(), v["enabled"].clone(), v["backend"].clone()),
            (json!(true), json!(false), json!("fake"))
        );
        let (s, v) = call(&e, "PUT", r#"{"enabled":true}"#);
        assert_eq!((s, v["enabled"].clone()), (200, json!(true)));
        assert!(e.direct.enabled());
        assert_eq!(call(&e, "GET", "").1["enabled"], json!(true));
        let (_, v) = call(&e, "PUT", r#"{"enabled":false}"#);
        assert_eq!(v["enabled"], json!(false));
        assert!(!e.direct.enabled());
    }

    #[test]
    fn a_listed_device_is_chosen_independently_of_the_switch() {
        let e = engine(true);
        assert_eq!(
            call(&e, "GET", "").1["devices"],
            json!([{"id": "dac", "name": "USB DAC"}])
        );
        let (s, v) = call(&e, "PUT", r#"{"device_id":"dac"}"#);
        assert_eq!(
            (s, v["enabled"].clone(), v["device_id"].clone()),
            (200, json!(false), json!("dac"))
        );
        assert_eq!(call(&e, "PUT", r#"{"enabled":true}"#).1["device_id"], "dac");
        assert_eq!(call(&e, "PUT", r#"{"device_id":"file:/tmp/x"}"#).0, 400);
        assert_eq!(e.direct.device().as_deref(), Some("dac"));
        assert_eq!(call(&e, "PUT", r#"{"device_id":""}"#).1["device_id"], Value::Null);
    }

    #[test]
    fn a_put_that_says_nothing_changes_nothing_and_a_bad_body_is_a_400() {
        let e = engine(true);
        call(&e, "PUT", r#"{"enabled":true}"#);
        assert_eq!(call(&e, "PUT", "{}").1["enabled"], json!(true));
        assert_eq!(
            call(&e, "PUT", r#"{"enabled":null}"#).1["enabled"],
            json!(true),
            "null means not given"
        );
        assert_eq!(call(&e, "PUT", "{").0, 400);
        assert_eq!(call(&e, "PUT", &format!(r#"{{"x":"{}"}}"#, "a".repeat(2000))).0, 400);
    }
}
