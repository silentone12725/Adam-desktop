//! Whether the video chip can decode and scale for us (VA-API, Intel and AMD on Linux), asked once. Large pictures use
//! it: scaling a 1080p or wider video in software takes about a whole processor core.
use std::sync::OnceLock;

/// The render device to hand FFmpeg, if it can be used. `ADAM_VAAPI=0` turns it off.
pub fn device() -> Option<&'static str> {
    static DEVICE: OnceLock<Option<String>> = OnceLock::new();
    DEVICE
        .get_or_init(|| {
            // Tests decode in software, as a machine without the chip does.
            if cfg!(test) || !cfg!(target_os = "linux") || std::env::var("ADAM_VAAPI").as_deref() == Ok("0") {
                return None;
            }
            let found = (128..136).map(|n| format!("/dev/dri/renderD{n}")).find(|d| works(d));
            if let Some(d) = &found {
                eprintln!("[video] VA-API decoding on {d}");
            }
            found
        })
        .as_deref()
}

/// Intel or AMD, and FFmpeg can put a picture on it, scale it there and read it back.
fn works(device: &str) -> bool {
    let Some(node) = device.rsplit('/').next() else {
        return false;
    };
    let vendor = std::fs::read_to_string(format!("/sys/class/drm/{node}/device/vendor")).unwrap_or_default();
    if !matches!(vendor.trim(), "0x8086" | "0x1002") {
        return false;
    }
    std::process::Command::new(crate::mvplay::ffmpeg())
        .args(["-nostdin", "-loglevel", "quiet", "-init_hw_device"])
        .arg(format!("vaapi=va:{device}"))
        .args(["-filter_hw_device", "va", "-f", "lavfi", "-i", "color=s=128x128"])
        .args(["-vf", "format=nv12,hwupload,scale_vaapi=64:64,hwdownload,format=nv12"])
        .args(["-frames:v", "1", "-f", "null", "-"])
        .status()
        .is_ok_and(|s| s.success())
}

/// The options that go before `-i` to decode on `device` and keep the pictures there.
pub fn input_args(device: &str) -> [String; 10] {
    let init = format!("vaapi=va:{device}");
    [
        "-init_hw_device",
        &init,
        "-filter_hw_device",
        "va",
        "-hwaccel",
        "vaapi",
        "-hwaccel_device",
        "va",
        "-hwaccel_output_format",
        "vaapi",
    ]
    .map(str::to_owned)
}

/// Goes first in the filters: a codec the chip cannot decode arrives in ordinary memory and is put on it here.
pub const TO_CHIP: &str = "format=nv12|vaapi,hwupload";
