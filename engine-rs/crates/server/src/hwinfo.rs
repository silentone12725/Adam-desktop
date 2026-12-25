//! `engine/core/hwinfo`: the display adapters the OS reports, as vendor and kind only. Electron sees just the one GPU
//! Chromium picked (none with its GPU process off), so the telemetry reads this from the engine instead.
//! Linux reads sysfs; other systems report nothing here (the Go engine reads the Windows registry).

use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Integrated,
    Discrete,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gpu {
    pub vendor: String,
    pub kind: Kind,
}

pub fn vendor_name(id: u16) -> &'static str {
    match id {
        0x10de => "NVIDIA",
        0x1002 | 0x1022 => "AMD",
        0x8086 => "Intel",
        0x106b => "Apple",
        0x1414 => "Microsoft",
        _ => "Other",
    }
}

/// The largest dedicated memory an AMD adapter can report and still be called integrated (an APU carves its "VRAM"
/// out of system memory, typically 512 MiB to 2 GiB).
const AMD_INTEGRATED_MAX_VRAM: i64 = 2 << 30;

/// Integrated or discrete from the PCI ids and the dedicated memory in bytes (`vram < 0`: not known).
pub fn classify(vendor: u16, device: u16, vram: i64) -> Kind {
    match vendor {
        0x10de => Kind::Discrete,
        0x106b => Kind::Integrated,
        0x8086 => {
            // Intel Arc (Alchemist 0x5690-0x56cf, Battlemage 0xe200-0xe2ff) is discrete; the rest is on the CPU.
            if (0x5690..=0x56cf).contains(&device) || (0xe200..=0xe2ff).contains(&device) {
                Kind::Discrete
            } else {
                Kind::Integrated
            }
        }
        0x1002 | 0x1022 => {
            if vram < 0 {
                Kind::Unknown
            } else if vram <= AMD_INTEGRATED_MAX_VRAM {
                Kind::Integrated
            } else {
                Kind::Discrete
            }
        }
        _ => Kind::Unknown,
    }
}

fn hex16(s: &str) -> Option<u16> {
    u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
}

/// `/sys/class/drm/card<N>/device/{class,vendor,device,mem_info_vram_total}`. Connector entries ("card0-eDP-1") and
/// render nodes are skipped, bridges (class other than 0x03xxxx) too, and one adapter reached twice is counted once.
pub fn detect_in(sys: &Path) -> Vec<Gpu> {
    let Ok(rd) = std::fs::read_dir(sys.join("class/drm")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.starts_with("card") && !n.contains('-'))
        .collect();
    names.sort();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for n in names {
        let dev = sys.join("class/drm").join(&n).join("device");
        let read = |f: &str| std::fs::read_to_string(dev.join(f)).ok().map(|s| s.trim().to_string());
        let Some(class) = read("class") else { continue };
        if !class.trim_start_matches("0x").starts_with("03") {
            continue;
        }
        let (Some(vendor), Some(device)) = (
            read("vendor").and_then(|s| hex16(&s)),
            read("device").and_then(|s| hex16(&s)),
        ) else {
            continue;
        };
        let key = (vendor, device, std::fs::canonicalize(&dev).ok());
        if !seen.insert(key) {
            continue;
        }
        let vram = read("mem_info_vram_total")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(-1);
        out.push(Gpu {
            vendor: vendor_name(vendor).to_string(),
            kind: classify(vendor, device, vram),
        });
    }
    out
}

#[cfg(target_os = "linux")]
pub fn detect() -> Vec<Gpu> {
    detect_in(Path::new("/sys"))
}

#[cfg(not(target_os = "linux"))]
pub fn detect() -> Vec<Gpu> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_like_the_go_engine() {
        assert_eq!(classify(0x10de, 0x2504, -1), Kind::Discrete);
        assert_eq!(classify(0x8086, 0x9a49, -1), Kind::Integrated);
        assert_eq!(classify(0x8086, 0x56a0, -1), Kind::Discrete);
        assert_eq!(classify(0x8086, 0xe20b, -1), Kind::Discrete);
        assert_eq!(classify(0x1002, 0x1681, 512 << 20), Kind::Integrated);
        assert_eq!(classify(0x1002, 0x73bf, 16 << 30), Kind::Discrete);
        assert_eq!(classify(0x1002, 0x73bf, -1), Kind::Unknown);
        assert_eq!(classify(0x106b, 1, -1), Kind::Integrated);
        assert_eq!(classify(0x1a03, 0x2000, -1), Kind::Unknown);
    }

    fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    #[test]
    fn finds_both_adapters_and_skips_connectors_render_nodes_and_bridges() {
        let dir = std::env::temp_dir().join(format!("adam-hwinfo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (card, class, vendor, device) in [
            ("card0", "0x030000", "0x8086", "0x9a49"),
            ("card1", "0x030200", "0x10de", "0x2504"),
            ("card2", "0x060400", "0x8086", "0x0001"),
        ] {
            write(&dir, &format!("class/drm/{card}/device/class"), class);
            write(&dir, &format!("class/drm/{card}/device/vendor"), vendor);
            write(&dir, &format!("class/drm/{card}/device/device"), device);
        }
        write(&dir, "class/drm/card0-eDP-1/status", "connected");
        write(&dir, "class/drm/renderD128/x", "x");
        let got = detect_in(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            got,
            vec![
                Gpu {
                    vendor: "Intel".into(),
                    kind: Kind::Integrated
                },
                Gpu {
                    vendor: "NVIDIA".into(),
                    kind: Kind::Discrete
                }
            ]
        );
        assert!(detect_in(Path::new("/nonexistent-adam-sys")).is_empty());
    }
}
