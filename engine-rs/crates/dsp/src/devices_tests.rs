use crate::autoeq::{Band, Settings};
use crate::devices::*;

fn eq(gain: f64, on: bool) -> Settings {
    Settings {
        preamp: -2.0,
        bands: vec![Band {
            kind: "PK".into(),
            freq: 1000.0,
            gain,
            q: 1.0,
            enabled: on,
        }],
    }
}

fn ctl() -> (Controller, tempfile::TempDir) {
    let d = tempfile::tempdir().unwrap();
    (Controller::new(d.path().to_path_buf()), d)
}

#[test]
fn off_bypasses_the_preamp() {
    assert_eq!(eq(3.0, false).effective(), Settings::default());
    assert_eq!(eq(3.0, true).effective(), eq(3.0, true));
}

#[test]
fn the_manual_eq_plays_until_the_master_switch_is_on() {
    let (c, _d) = ctl();
    let manual = eq(1.0, true);
    c.put_preset("bt:AA", eq(5.0, true), None).unwrap();
    c.report_output("bt:AA", "Buds").unwrap();
    let a = c.active(&manual);
    assert_eq!(
        (a.mode, a.settings),
        (MODE_MANUAL, manual.clone()),
        "disabled by default"
    );
    c.set_output_settings(Some(true), None).unwrap();
    let a = c.active(&manual);
    assert_eq!(
        (a.mode, a.device.as_str(), a.settings),
        (MODE_DEVICE, "bt:AA", eq(5.0, true))
    );
}

#[test]
fn an_output_without_a_preset_follows_the_fallback() {
    let (c, _d) = ctl();
    let manual = eq(1.0, true);
    c.set_output_settings(Some(true), None).unwrap();
    c.report_output("dev:speakers", "Speakers").unwrap();
    assert_eq!(
        c.active(&manual).mode,
        MODE_BYPASS,
        "off by default: headphone corrections never reach speakers"
    );
    c.set_output_settings(None, Some(FALLBACK_MANUAL)).unwrap();
    assert_eq!(c.active(&manual).mode, MODE_MANUAL);
    assert!(c.set_output_settings(None, Some("loud")).is_err());
}

#[test]
fn quick_control_bypasses_until_the_output_changes() {
    let (c, _d) = ctl();
    let manual = eq(1.0, true);
    c.report_output("a", "A").unwrap();
    c.set_bypass(true);
    assert_eq!(c.active(&manual).mode, MODE_BYPASS);
    c.report_output("a", "A").unwrap();
    assert_eq!(c.active(&manual).mode, MODE_BYPASS, "the same output keeps it");
    c.report_output("b", "B").unwrap();
    assert_eq!(c.active(&manual).mode, MODE_MANUAL, "a new output clears it");
    c.set_bypass(true);
    c.set_bypass(false);
    assert_eq!(c.active(&manual).mode, MODE_MANUAL);
}

#[test]
fn removing_a_preset_keeps_the_alias_and_an_empty_entry_goes() {
    let (c, _d) = ctl();
    c.put_preset(
        "k",
        eq(2.0, true),
        Some(PresetInfo {
            model: "HD 650".into(),
            ..Default::default()
        }),
    )
    .unwrap();
    c.set_alias("k", "  Desk  ").unwrap();
    c.remove_preset("k").unwrap();
    let d = c.device("k").unwrap().unwrap();
    assert_eq!(
        (d.alias.as_str(), d.settings.is_none(), d.preset.is_none()),
        ("Desk", true, true)
    );
    c.set_alias("k", "").unwrap();
    assert!(c.device("k").unwrap().is_none());
    assert!(c.set_alias("", "x").is_err());
    assert!(c.put_preset(&"k".repeat(201), Settings::default(), None).is_err());
}

#[test]
fn the_store_survives_a_restart_and_a_backup_round_trips() {
    let (c, d) = ctl();
    c.put_preset("k", eq(2.0, true), None).unwrap();
    c.set_output_settings(Some(true), Some(FALLBACK_MANUAL)).unwrap();
    let again = Controller::new(d.path().to_path_buf());
    let v = again.view().unwrap();
    assert!(v.enabled && v.fallback == FALLBACK_MANUAL && v.devices.contains_key("k"));
    let snap = again.snapshot().unwrap();
    let (other, _d2) = ctl();
    other.restore(snap).unwrap();
    assert!(other.view().unwrap().devices.contains_key("k"));
}

#[test]
fn a_damaged_store_is_an_error_not_a_silent_reset() {
    let (c, d) = ctl();
    std::fs::write(d.path().join("eq-devices.json"), "nope").unwrap();
    assert!(c.view().is_err());
}

#[test]
fn a_bad_restore_is_refused_whole_and_changes_nothing() {
    let (c, _d) = ctl();
    c.put_preset("keep", eq(1.0, true), None).unwrap();
    let mut bad = DeviceStore::default();
    bad.devices.insert("ok".into(), Device::default());
    bad.devices.insert("a\0b".into(), Device::default());
    assert!(check_store(&bad).is_err() && c.restore(bad).is_err());
    let mut long = DeviceStore::default();
    long.devices.insert(
        "k".into(),
        Device {
            alias: "a".repeat(121),
            ..Default::default()
        },
    );
    assert!(c.restore(long).is_err());
    assert!(
        c.view().unwrap().devices.contains_key("keep"),
        "the old store is still there"
    );
}

#[test]
fn the_timestamp_is_never_empty_because_the_go_engine_reads_the_file_too() {
    let (c, _d) = ctl();
    c.put_preset("k", eq(1.0, true), None).unwrap();
    assert!(c.device("k").unwrap().unwrap().updated.contains('T'));
}
