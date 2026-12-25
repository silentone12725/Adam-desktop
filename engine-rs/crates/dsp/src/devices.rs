//! Port of `engine/core/autoeq/devices.go`: per-output EQ presets (`eq-devices.json`), the master switch and fallback, and the
//! derivation of the EQ that plays now (a user bypass, the current output's preset, or the manual EQ).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::autoeq::Settings;

pub const FALLBACK_OFF: &str = "off";
pub const FALLBACK_MANUAL: &str = "manual";

pub const MODE_MANUAL: &str = "manual";
pub const MODE_DEVICE: &str = "device";
pub const MODE_BYPASS: &str = "bypass";

/// Where a device preset came from; `None` on a device means "Custom".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PresetInfo {
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rig: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
}

/// One output's entry. `settings: None` means "no preset" (an alias-only entry).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Device {
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub alias: String,
    #[serde(default)]
    pub preset: Option<PresetInfo>,
    #[serde(default)]
    pub settings: Option<Settings>,
    #[serde(default)]
    pub updated: String,
}

/// `eq-devices.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceStore {
    #[serde(default)]
    pub version: i64,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub fallback: String,
    #[serde(default)]
    pub devices: BTreeMap<String, Device>,
}

impl Default for DeviceStore {
    fn default() -> DeviceStore {
        DeviceStore {
            version: 1,
            enabled: false,
            fallback: FALLBACK_OFF.into(),
            devices: BTreeMap::new(),
        }
    }
}

/// The store as the routes show it, plus the current output.
#[derive(Debug, Clone, Serialize)]
pub struct View {
    pub enabled: bool,
    pub fallback: String,
    pub devices: BTreeMap<String, Device>,
    #[serde(rename = "output")]
    pub key: String,
}

/// What `active` derived.
#[derive(Debug, Clone)]
pub struct Active {
    pub settings: Settings,
    pub mode: &'static str,
    pub device: String,
}

#[derive(Default)]
struct Inner {
    store: DeviceStore,
    loaded: bool,
    key: String,
    bypass: bool,
}

/// Keeps the device store and the in-memory output and bypass state, and derives the active EQ.
pub struct Controller {
    dir: PathBuf,
    inner: Mutex<Inner>,
}

fn now() -> String {
    // Never empty: the Go engine reads this file too, and its time parser refuses "".
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned())
}

/// Validates a store a backup brings in, before anything is written: keys, label lengths.
pub fn check_store(st: &DeviceStore) -> Result<()> {
    for (k, d) in &st.devices {
        check_key(k).map_err(|e| anyhow!("device {k:?}: {e}"))?;
        if d.alias.len() > 120 || d.name.len() > 200 {
            bail!("device {k:?}: alias or name is too long");
        }
        if let Some(p) = &d.preset
            && [&p.model, &p.source, &p.rig, &p.target].iter().any(|v| v.len() > 200)
        {
            bail!("device {k:?}: preset label is too long");
        }
    }
    Ok(())
}

fn check_key(key: &str) -> Result<()> {
    if key.is_empty() || key.len() > 200 || key.contains(['\0', '\n', '\r']) {
        bail!("device key must be 1-200 characters");
    }
    Ok(())
}

fn flat() -> Settings {
    Settings::default()
}

impl Controller {
    pub fn new(dir: PathBuf) -> Controller {
        Controller {
            dir,
            inner: Mutex::new(Inner::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn path(&self) -> PathBuf {
        self.dir.join("eq-devices.json")
    }

    fn load(&self, g: &mut Inner) -> Result<()> {
        if g.loaded {
            return Ok(());
        }
        let mut store = DeviceStore::default();
        match fs::read(self.path()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => bail!("autoeq: eq-devices.json: {e}"),
            Ok(raw) => {
                store = serde_json::from_slice(&raw).map_err(|e| anyhow!("autoeq: eq-devices.json: {e}"))?;
                if store.fallback != FALLBACK_MANUAL {
                    store.fallback = FALLBACK_OFF.into();
                }
            }
        }
        g.store = store;
        g.loaded = true;
        Ok(())
    }

    fn save(&self, g: &mut Inner) -> Result<()> {
        g.store.version = 1;
        let raw = serde_json::to_vec_pretty(&g.store)?;
        fs::create_dir_all(&self.dir)?;
        let p = self.path();
        let tmp = p.with_extension("json.tmp");
        write_private(&tmp, &raw)?;
        fs::rename(&tmp, &p)?;
        Ok(())
    }

    /// Forgets the cached store and the in-memory state (tests, or after a restore).
    pub fn reset(&self) {
        let mut g = self.lock();
        g.loaded = false;
        g.key.clear();
        g.bypass = false;
    }

    /// What plays: the settings, the mode and the device key when the mode is `device`.
    pub fn active(&self, manual: &Settings) -> Active {
        let mut g = self.lock();
        let _ = self.load(&mut g);
        derive(&g, manual)
    }

    pub fn view(&self) -> Result<View> {
        let mut g = self.lock();
        self.load(&mut g)?;
        Ok(View {
            enabled: g.store.enabled,
            fallback: g.store.fallback.clone(),
            devices: g.store.devices.clone(),
            key: g.key.clone(),
        })
    }

    pub fn device(&self, key: &str) -> Result<Option<Device>> {
        let mut g = self.lock();
        self.load(&mut g)?;
        Ok(g.store.devices.get(key).cloned())
    }

    /// Creates or replaces a device's preset, keeping its alias and friendly name.
    pub fn put_preset(&self, key: &str, set: Settings, info: Option<PresetInfo>) -> Result<()> {
        check_key(key)?;
        let mut g = self.lock();
        self.load(&mut g)?;
        let mut d = g.store.devices.get(key).cloned().unwrap_or_default();
        d.settings = Some(set);
        d.preset = info;
        d.updated = now();
        g.store.devices.insert(key.to_owned(), d);
        self.save(&mut g)
    }

    /// Clears the preset and keeps the alias; an entry left with neither is deleted.
    pub fn remove_preset(&self, key: &str) -> Result<()> {
        let mut g = self.lock();
        self.load(&mut g)?;
        let Some(mut d) = g.store.devices.get(key).cloned() else {
            return Ok(());
        };
        d.settings = None;
        d.preset = None;
        if d.alias.is_empty() {
            g.store.devices.remove(key);
        } else {
            g.store.devices.insert(key.to_owned(), d);
        }
        self.save(&mut g)
    }

    /// Saves or clears the user's own label; an entry with neither preset nor alias is deleted.
    pub fn set_alias(&self, key: &str, alias: &str) -> Result<()> {
        check_key(key)?;
        let alias = alias.trim();
        if alias.len() > 120 {
            bail!("alias is too long");
        }
        let mut g = self.lock();
        self.load(&mut g)?;
        let mut d = g.store.devices.get(key).cloned().unwrap_or_default();
        d.alias = alias.to_owned();
        d.updated = now();
        if d.alias.is_empty() && d.settings.is_none() {
            g.store.devices.remove(key);
        } else {
            g.store.devices.insert(key.to_owned(), d);
        }
        self.save(&mut g)
    }

    /// Changes the master switch and the fallback; `None` leaves a field as it is. Changing the switch clears a user bypass.
    pub fn set_output_settings(&self, enabled: Option<bool>, fallback: Option<&str>) -> Result<()> {
        let mut g = self.lock();
        self.load(&mut g)?;
        if let Some(f) = fallback {
            if f != FALLBACK_OFF && f != FALLBACK_MANUAL {
                bail!("fallback must be \"off\" or \"manual\"");
            }
            g.store.fallback = f.to_owned();
        }
        if let Some(on) = enabled {
            g.store.enabled = on;
            g.bypass = false;
        }
        self.save(&mut g)
    }

    /// Records the current output (and refreshes its friendly name). A different key clears a user bypass.
    pub fn report_output(&self, key: &str, name: &str) -> Result<()> {
        check_key(key)?;
        let mut g = self.lock();
        self.load(&mut g)?;
        if key != g.key {
            g.bypass = false;
        }
        g.key = key.to_owned();
        if !name.is_empty()
            && let Some(d) = g.store.devices.get_mut(key)
            && d.name != name
        {
            d.name = name.to_owned();
            return self.save(&mut g);
        }
        Ok(())
    }

    /// Quick control: true is flat until the next output change, false re-derives.
    pub fn set_bypass(&self, on: bool) {
        self.lock().bypass = on;
    }

    /// The device store as a backup keeps it.
    pub fn snapshot(&self) -> Result<DeviceStore> {
        let mut g = self.lock();
        self.load(&mut g)?;
        Ok(g.store.clone())
    }

    /// Replaces the whole store (the caller validated every preset). The output and bypass state is kept.
    pub fn restore(&self, mut st: DeviceStore) -> Result<()> {
        let mut g = self.lock();
        self.load(&mut g)?;
        if st.fallback != FALLBACK_MANUAL {
            st.fallback = FALLBACK_OFF.into();
        }
        check_store(&st)?;
        g.store = st;
        self.save(&mut g)
    }
}

fn derive(g: &Inner, manual: &Settings) -> Active {
    let active = |settings: Settings, mode, device: &str| Active {
        settings,
        mode,
        device: device.to_owned(),
    };
    if g.bypass {
        return active(flat(), MODE_BYPASS, "");
    }
    if g.store.enabled && !g.key.is_empty() {
        if let Some(set) = g.store.devices.get(&g.key).and_then(|d| d.settings.as_ref()) {
            return active(set.effective(), MODE_DEVICE, &g.key);
        }
        if g.store.fallback == FALLBACK_OFF {
            return active(flat(), MODE_BYPASS, "");
        }
    }
    active(manual.effective(), MODE_MANUAL, "")
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(data)
    }
    #[cfg(not(unix))]
    {
        fs::write(path, data)
    }
}
