//! Face coordinates shared between installs (`faces-worker/`): asked for before the detector runs, sent after it did.
//! Only with telemetry turned on, and only to the service `ADAM_FACES_URL` names (none is built in).

use serde_json::{Value, json};

use super::framing::{Face, Faces};

/// The service, when this install may use it.
pub fn endpoint() -> Option<String> {
    let url = std::env::var("ADAM_FACES_URL").ok()?;
    let url = url.trim_end_matches('/');
    // Plain HTTP only for a service on this machine.
    let safe = url.starts_with("https://") || url.starts_with("http://127.0.0.1:");
    (safe && crate::telemetry::enabled()).then(|| url.to_owned())
}

/// The service's name for a picture.
fn key(picture: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(picture.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn curl(args: &[&str], body: Option<&str>) -> Option<String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut cmd = bad_apple_appdir::command("curl");
    cmd.args(["-sSf", "-H", "x-adam-telemetry: 1", "-A", "Adam"]).args(args);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(body.unwrap_or_default().as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// An answer about a picture of `size` pixels; none when it is about another size or a number is out of range.
fn read(text: &str, size: (u32, u32)) -> Option<Faces> {
    let v: Value = serde_json::from_str(text).ok()?;
    let (width, height) = (size.0 as f32, size.1 as f32);
    if v["width"].as_u64() != Some(size.0.into()) || v["height"].as_u64() != Some(size.1.into()) {
        return None;
    }
    let faces = v["faces"].as_array().filter(|f| f.len() <= 64)?;
    let face = |f: &Value| -> Option<Face> {
        let n = |i: usize| f.get(i).and_then(Value::as_f64).map(|n| n as f32);
        let (x, y, w, h) = (n(0)?, n(1)?, n(2)?, n(3)?);
        let inside = (-width / 2. ..=width).contains(&x) && (-height / 2. ..=height).contains(&y);
        (inside && (1. ..=width * 1.5).contains(&w) && (1. ..=height * 1.5).contains(&h)).then_some(Face { x, y, w, h })
    };
    Some(Faces { width, height, faces: faces.iter().map(face).collect::<Option<_>>()? })
}

/// What others found in this picture. Gives up quickly: looking here ourselves takes under a second.
pub fn lookup(base: &str, picture: &str, size: (u32, u32)) -> Option<Faces> {
    let url = format!("{base}/v1/faces/{}", key(picture));
    read(&curl(&["--max-time", "1", &url], None)?, size)
}

pub fn publish(base: &str, picture: &str, faces: &Faces) {
    let body = json!({
        "url": picture,
        "width": faces.width as u32,
        "height": faces.height as u32,
        "faces": faces.faces.iter().map(|f| [f.x, f.y, f.w, f.h]).collect::<Vec<_>>(),
    });
    let url = format!("{base}/v1/faces");
    let args = ["--max-time", "5", "-X", "POST", "-H", "content-type: application/json", "--data-binary", "@-", &url];
    let _ = curl(&args, Some(&body.to_string()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_taken_only_for_this_picture_size_and_with_sane_numbers() {
        let good = r#"{"width":100,"height":50,"faces":[[1,-2,30,40]]}"#;
        assert_eq!(read(good, (100, 50)).map(|f| f.faces.len()), Some(1));
        assert_eq!(read(r#"{"width":100,"height":50,"faces":[]}"#, (100, 50)).map(|f| f.faces.len()), Some(0));
        assert_eq!(read(good, (100, 100)), None);
        assert_eq!(read(r#"{"width":100,"height":50,"faces":[[900,0,30,40]]}"#, (100, 50)), None);
        assert_eq!(read("not json", (100, 50)), None);
    }

    #[test]
    fn a_picture_is_named_by_the_hash_of_its_address() {
        assert_eq!(key("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
