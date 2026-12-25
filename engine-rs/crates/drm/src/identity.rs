//! `identity.go`: device identities, what Apple recognises this computer by. An identity is the device profile (the
//! model and Android release shown to Apple), the random Android ID and Apple's three device record files. The active
//! identity lives in the DRM data folder; saved identities are copies in a sibling `identities` folder, each in a
//! folder named by a random id (never by the user's label). File names are fixed in code.

use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bad_apple_core::gounicode::{is_digit, is_letter};
use bad_apple_core::jsontree::{self, Json};
use serde::Serialize;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::deviceid::{
    DEFAULT_ANDROID_RELEASE, DEVICE_ID_FILE, DEVICE_PROFILE_ENV, DEVICE_PROFILE_FILE, PRESETS, android_id,
    android_id_ok, device_profile_value, model_ok, trim_space,
};

pub const IDENTITIES_DIR_NAME: &str = "identities";
pub const IDENTITY_META_FILE: &str = "meta.json";
/// Matches the number of devices Apple lets one account list.
pub const MAX_SAVED_IDENTITIES: usize = 10;
const MAX_IDENTITY_LABEL: usize = 40;
/// Bounds one identity file. Apple's files are a few hundred bytes; the bound only exists so a bad file cannot make a
/// copy or a bundle huge.
pub const MAX_IDENTITY_FILE: u64 = 64 << 10;
const MAX_META_BYTES: u64 = 4 << 10;
/// How often a copy of live files is retried when they change while being read.
const COPY_ATTEMPTS: usize = 5;

/// The identity store's errors; the messages are Go's.
#[derive(Debug)]
pub enum IdentityError {
    Locked,
    Limit,
    NotFound,
    Invalid,
    Changed,
    Env,
    Label,
    LabelUsed,
    Duplicate,
    Throttled,
    /// A bad bundle, whatever the reason.
    Bundle,
    /// A passphrase that is too short or too long.
    Passphrase,
    /// Any other failure, with its text.
    Other(String),
    Io(io::Error),
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IdentityError::Locked => "the device identity can only be changed while signed out",
            IdentityError::Limit => "too many saved identities",
            IdentityError::NotFound => "no such saved identity",
            IdentityError::Invalid => "invalid device identity",
            IdentityError::Changed => "the identity files changed while they were copied; try again",
            IdentityError::Env => "the device profile is set by the ADAM_DEVICE_PROFILE environment variable",
            IdentityError::Label => {
                "invalid label: 1 to 40 letters, digits, spaces and . _ - ( ) ' & + # @ : characters only"
            }
            IdentityError::LabelUsed => "a saved identity already has that label",
            IdentityError::Duplicate => "this identity is already saved",
            IdentityError::Throttled => "too many failed attempts; wait a minute and try again",
            IdentityError::Bundle => "this file is not a valid identity export, or the passphrase is wrong",
            IdentityError::Passphrase => "the passphrase must have at least 10 characters",
            IdentityError::Other(s) => s,
            IdentityError::Io(e) => return write!(f, "{e}"),
        })
    }
}

impl std::error::Error for IdentityError {}

impl From<io::Error> for IdentityError {
    fn from(e: io::Error) -> Self {
        IdentityError::Io(e)
    }
}

/// The files of one identity, in a fixed order. Only the Android ID is required: Apple's three records exist once this
/// computer has signed in.
pub const IDENTITY_FILE_NAMES: [&str; 4] = [DEVICE_ID_FILE, "adi.pb", "IC-Info.sids", "fsi.pdat"];
const APPLE_RECORD_NAMES: [&str; 3] = ["adi.pb", "IC-Info.sids", "fsi.pdat"];

pub fn is_identity_file_name(n: &str) -> bool {
    IDENTITY_FILE_NAMES.contains(&n)
}

/// `^[0-9a-f]{16}$`.
pub fn is_saved_id(s: &str) -> bool {
    android_id_ok(s)
}

/// `ValidateIdentityLabel`: trims and checks a label. A label is shown in the page, so it is limited to a plain set:
/// letters, digits and a few ASCII marks, single spaces inside. Control, direction, zero-width, private-use and other
/// format characters are refused, so a label cannot spoof or break the UI.
pub fn validate_identity_label(s: &str) -> Result<String, IdentityError> {
    let s = trim_space(s);
    if s.is_empty() || s.chars().count() > MAX_IDENTITY_LABEL {
        return Err(IdentityError::Label);
    }
    let mut prev_space = false;
    for r in s.chars() {
        if r == ' ' {
            if prev_space {
                return Err(IdentityError::Label);
            }
            prev_space = true;
            continue;
        }
        if !(is_letter(r) || is_digit(r) || (r.is_ascii() && "._-()'&+#@:".contains(r))) {
            return Err(IdentityError::Label);
        }
        prev_space = false;
    }
    Ok(s.to_string())
}

/// Describes an identity without revealing the Android ID or any Apple record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct IdentityInfo {
    /// Saved identities only.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// A preset name, or a model text set by hand.
    pub profile: String,
    pub model: String,
    pub release: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub created: String,
    /// Set on the active identity once this computer has signed in with it (any of Apple's records exists), which is
    /// when changing it costs something.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub registered: bool,
    /// The id of the saved identity that is a copy of the active one, if any.
    #[serde(rename = "savedAs", skip_serializing_if = "String::is_empty")]
    pub saved_as: String,
    /// Set when `ADAM_DEVICE_PROFILE` overrides the profile, so the file has no effect.
    #[serde(rename = "fromEnv", skip_serializing_if = "std::ops::Not::not")]
    pub from_env: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct SavedMeta {
    pub format: i64,
    pub label: String,
    pub profile: String,
    pub created: String,
}

type EnvFn = Arc<dyn Fn() -> String + Send + Sync>;

/// Reads and changes identities under one DRM data folder.
pub struct IdentityStore {
    base: PathBuf,
    dir: PathBuf,
    env: EnvFn,
    /// Serialises changes to the saved folder.
    mu: Mutex<Vec<Instant>>,
}

/// `profileInfo`: resolves a profile value into display fields (profile, model, release); `None` when the value is
/// neither a preset nor a well-formed model text.
pub(crate) fn profile_info(value: &str) -> Option<(String, String, String)> {
    let lower = value.to_lowercase();
    if let Some((name, release, model)) = PRESETS.iter().find(|(n, ..)| *n == lower) {
        return Some((name.to_string(), model.to_string(), release.to_string()));
    }
    model_ok(value).then(|| {
        (
            value.to_string(),
            value.to_string(),
            DEFAULT_ANDROID_RELEASE.to_string(),
        )
    })
}

/// `PresetNames`: the built-in profiles, the default first, the rest in name order.
pub fn preset_names() -> Vec<String> {
    let mut names: Vec<String> = PRESETS.iter().map(|(n, ..)| n.to_string()).collect();
    names.sort();
    if let Some(i) = names.iter().position(|n| n == "samsung-s9") {
        names.swap(0, i);
    }
    names
}

/// `PresetInfo`: a preset for the Settings dropdown.
pub fn preset_info(name: &str) -> Option<IdentityInfo> {
    PRESETS
        .iter()
        .find(|(n, ..)| *n == name)
        .map(|(n, release, model)| IdentityInfo {
            profile: n.to_string(),
            model: model.to_string(),
            release: release.to_string(),
            ..Default::default()
        })
}

/// A regular file of at most `max` bytes.
fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>, IdentityError> {
    let f = fs::File::open(path)?;
    let md = f.metadata()?;
    if !md.is_file() || md.len() > max {
        return Err(IdentityError::Invalid);
    }
    let mut b = Vec::new();
    f.take(max + 1).read_to_end(&mut b)?;
    if b.len() as u64 > max {
        return Err(IdentityError::Invalid);
    }
    Ok(b)
}

/// The content of an identity's files by name; an absent file has no entry.
pub type IdentityFiles = std::collections::BTreeMap<String, Vec<u8>>;

fn read_identity_files(dir: &Path) -> Result<IdentityFiles, IdentityError> {
    let mut files = IdentityFiles::new();
    for n in IDENTITY_FILE_NAMES {
        match read_limited(&dir.join(n), MAX_IDENTITY_FILE) {
            Ok(b) => {
                files.insert(n.to_string(), b);
            }
            Err(IdentityError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(IdentityError::Other(format!("{n}: {e}"))),
        }
    }
    Ok(files)
}

fn digest(f: &IdentityFiles) -> [u8; 32] {
    let mut h = Sha256::new();
    for n in IDENTITY_FILE_NAMES {
        let b = f.get(n);
        h.update(format!("{n}:{}:{}:", b.is_some(), b.map_or(0, Vec::len)));
        h.update(b.map(Vec::as_slice).unwrap_or_default());
    }
    h.finalize().into()
}

/// Writes a file 0600 and syncs it, replacing any existing file atomically.
pub(crate) fn write_private(path: &Path, b: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut tmp = tempfile::Builder::new().prefix(".w-").tempfile_in(dir)?;
    tmp.write_all(b)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Removes the `.tmp-*` folders a save left behind when the process died part-way. Only old ones: the lock is held by the
/// caller, but a save from another process could be under way.
fn sweep_stale_tmp(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > Duration::from_secs(3600));
        if name.starts_with(".tmp-") && old {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

pub(crate) fn rfc3339_now() -> String {
    OffsetDateTime::now_utc()
        .replace_nanosecond(0)
        .unwrap_or_else(|_| OffsetDateTime::now_utc())
        .format(&Rfc3339)
        .unwrap_or_default()
}

fn random_hex(n: usize) -> io::Result<String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// What `json.Unmarshal` into the saved-identity metadata makes of a file: a syntax error or a field of the wrong type
/// is an error; a missing or `null` field is empty.
fn parse_saved_meta(b: &[u8]) -> Result<SavedMeta, IdentityError> {
    let doc = jsontree::parse(b).map_err(|e| IdentityError::Other(e.to_string()))?;
    let mut m = SavedMeta {
        format: 0,
        label: String::new(),
        profile: String::new(),
        created: String::new(),
    };
    let Json::Obj(members) = &doc else {
        return if doc == Json::Null {
            Ok(m)
        } else {
            Err(IdentityError::Other("json: cannot unmarshal into Go value".into()))
        };
    };
    let mut bad = false;
    for (k, v) in members {
        let field = ["format", "label", "profile", "created"]
            .into_iter()
            .find(|f| jsontree::key_is(k, f));
        match (field, v) {
            (None, _) | (_, Json::Null) => {}
            (Some("format"), Json::Number(n)) => match n.parse::<i64>() {
                Ok(i) => m.format = i,
                Err(_) => bad = true,
            },
            (Some("label"), Json::Str(s)) => m.label = s.clone(),
            (Some("profile"), Json::Str(s)) => m.profile = s.clone(),
            (Some("created"), Json::Str(s)) => m.created = s.clone(),
            _ => bad = true,
        }
    }
    if bad {
        Err(IdentityError::Other("json: cannot unmarshal".into()))
    } else {
        Ok(m)
    }
}

pub(crate) fn read_saved_meta(dir: &Path) -> Result<SavedMeta, IdentityError> {
    let b = read_limited(&dir.join(IDENTITY_META_FILE), MAX_META_BYTES)?;
    let meta = parse_saved_meta(&b)?;
    match validate_identity_label(&meta.label) {
        Ok(l) if l == meta.label && meta.format == 1 => {}
        _ => return Err(IdentityError::Invalid),
    }
    if profile_info(&meta.profile).is_none() {
        return Err(IdentityError::Invalid);
    }
    Ok(meta)
}

impl IdentityStore {
    /// Roots a store at the DRM data folder; saved identities go beside it, in `identities`. The profile environment
    /// variable is read from the process.
    pub fn new(base_dir: &Path) -> IdentityStore {
        IdentityStore::with_env(base_dir, || std::env::var(DEVICE_PROFILE_ENV).unwrap_or_default())
    }

    /// As [`new`](Self::new), reading `ADAM_DEVICE_PROFILE` through `env` (tests).
    pub fn with_env(base_dir: &Path, env: impl Fn() -> String + Send + Sync + 'static) -> IdentityStore {
        IdentityStore {
            base: base_dir.to_path_buf(),
            dir: base_dir.parent().unwrap_or(Path::new("")).join(IDENTITIES_DIR_NAME),
            env: Arc::new(env),
            mu: Mutex::new(Vec::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Instant>> {
        self.mu.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn profile_value(&self) -> (String, bool) {
        device_profile_value(&self.base, &(self.env)())
    }

    /// `Active`: describes the active identity.
    pub fn active(&self) -> IdentityInfo {
        let (v, from_env) = self.profile_value();
        let (profile, model, release) = profile_info(&v)
            .or_else(|| profile_info("samsung-s9"))
            .unwrap_or_default();
        let mut info = IdentityInfo {
            profile,
            model,
            release,
            from_env,
            ..Default::default()
        };
        info.registered = APPLE_RECORD_NAMES
            .iter()
            .any(|n| fs::metadata(self.base.join(n)).is_ok());
        if let Some(id) = self.active_android_id() {
            let _g = self.lock();
            for sv in self.list_locked() {
                if let Ok(b) = fs::read(self.dir.join(&sv.id).join(DEVICE_ID_FILE))
                    && trim_space(&String::from_utf8_lossy(&b)) == id
                {
                    info.saved_as = sv.id;
                    break;
                }
            }
        }
        info
    }

    fn active_android_id(&self) -> Option<String> {
        let b = fs::read(self.base.join(DEVICE_ID_FILE)).ok()?;
        let id = trim_space(&String::from_utf8_lossy(&b)).to_string();
        android_id_ok(&id).then_some(id)
    }

    /// `List`: the saved identities, newest first.
    pub fn list(&self) -> Vec<IdentityInfo> {
        let _g = self.lock();
        self.list_locked()
    }

    fn list_locked(&self) -> Vec<IdentityInfo> {
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        sweep_stale_tmp(&self.dir);
        let mut out = Vec::new();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) || !is_saved_id(&name) {
                continue;
            }
            let Ok(meta) = read_saved_meta(&self.dir.join(&name)) else {
                continue;
            }; // a damaged folder is ignored
            let (profile, model, release) = profile_info(&meta.profile).unwrap_or_default();
            out.push(IdentityInfo {
                id: name,
                label: meta.label,
                profile,
                model,
                release,
                created: meta.created,
                ..Default::default()
            });
        }
        out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// `Get`: one saved identity's description.
    pub fn get(&self, id: &str) -> Option<IdentityInfo> {
        self.list().into_iter().find(|e| e.id == id)
    }

    /// Copies the active files so that they are consistent: Apple's library may be writing them, so the files are read
    /// twice and a copy is only accepted when both reads agree.
    pub(crate) fn snapshot_active(&self) -> Result<IdentityFiles, IdentityError> {
        android_id(&self.base)?; // makes sure an identity exists; a new install has none until it starts
        for _ in 0..COPY_ATTEMPTS {
            let a = read_identity_files(&self.base)?;
            let b = read_identity_files(&self.base)?;
            if digest(&a) == digest(&b) {
                if !a.contains_key(DEVICE_ID_FILE) {
                    return Err(IdentityError::Invalid);
                }
                return Ok(a);
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        Err(IdentityError::Changed)
    }

    /// The profile text to store with an identity: the preset name, or the model text.
    pub(crate) fn active_profile_value(&self) -> String {
        let (v, _) = self.profile_value();
        profile_info(&v).map_or_else(|| "samsung-s9".to_string(), |p| p.0)
    }

    /// `Save`: stores a copy of the active identity under a label. It works while signed in: the copy is checked for
    /// consistency instead of pausing Apple's library.
    pub fn save(&self, label: &str) -> Result<IdentityInfo, IdentityError> {
        let label = validate_identity_label(label)?;
        let files = self.snapshot_active()?;
        self.add(&label, &self.active_profile_value(), &files)
    }

    /// Writes a new saved identity: into a temporary folder first, then renamed into place, so a crash never leaves a
    /// half-written identity under a real id.
    pub(crate) fn add(&self, label: &str, profile: &str, files: &IdentityFiles) -> Result<IdentityInfo, IdentityError> {
        let new_id = trim_space(&String::from_utf8_lossy(
            files.get(DEVICE_ID_FILE).map(Vec::as_slice).unwrap_or_default(),
        ))
        .to_string();
        if !android_id_ok(&new_id) {
            return Err(IdentityError::Invalid);
        }
        let Some((p, m, r)) = profile_info(profile) else {
            return Err(IdentityError::Invalid);
        };
        let _g = self.lock();
        let existing = self.list_locked();
        if existing.len() >= MAX_SAVED_IDENTITIES {
            return Err(IdentityError::Limit);
        }
        for e in &existing {
            if e.label.to_lowercase() == label.to_lowercase() {
                return Err(IdentityError::LabelUsed);
            }
            if let Ok(b) = fs::read(self.dir.join(&e.id).join(DEVICE_ID_FILE))
                && trim_space(&String::from_utf8_lossy(&b)) == new_id
            {
                return Err(IdentityError::Duplicate);
            }
        }
        create_private_dirs(&self.dir)?;
        let id = random_hex(8)?;
        let tmp = tempfile::Builder::new().prefix(".tmp-").tempdir_in(&self.dir)?;
        let created = rfc3339_now();
        for (n, b) in files {
            if !is_identity_file_name(n) {
                return Err(IdentityError::Invalid);
            }
            write_private(&tmp.path().join(n), b)?;
        }
        let meta = serde_json::json!({"format": 1, "label": label, "profile": profile, "created": created});
        write_private(&tmp.path().join(IDENTITY_META_FILE), meta.to_string().as_bytes())?;
        let tmp_path = tmp.keep();
        #[cfg(unix)]
        {
            // Go's MkdirTemp makes the folder 0700; keep that whatever the temp-file library does
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o700))?;
        }
        if let Err(e) = fs::rename(&tmp_path, self.dir.join(&id)) {
            let _ = fs::remove_dir_all(&tmp_path);
            return Err(e.into());
        }
        Ok(IdentityInfo {
            id,
            label: label.to_string(),
            profile: p,
            model: m,
            release: r,
            created,
            ..Default::default()
        })
    }

    /// `Delete`: removes a saved identity. It cannot be undone.
    pub fn delete(&self, id: &str) -> Result<(), IdentityError> {
        if !is_saved_id(id) {
            return Err(IdentityError::NotFound);
        }
        let _g = self.lock();
        let dir = self.dir.join(id);
        if fs::metadata(&dir).is_err() {
            return Err(IdentityError::NotFound);
        }
        fs::remove_dir_all(&dir).map_err(Into::into)
    }

    /// Reads one saved identity.
    pub(crate) fn load_saved(&self, id: &str) -> Result<(SavedMeta, IdentityFiles), IdentityError> {
        if !is_saved_id(id) {
            return Err(IdentityError::NotFound);
        }
        let dir = self.dir.join(id);
        let meta = match read_saved_meta(&dir) {
            Ok(m) => m,
            Err(IdentityError::Io(e)) if e.kind() == io::ErrorKind::NotFound => return Err(IdentityError::NotFound),
            Err(_) => return Err(IdentityError::Invalid),
        };
        let files = read_identity_files(&dir).map_err(|_| IdentityError::Invalid)?;
        let ok = files
            .get(DEVICE_ID_FILE)
            .is_some_and(|b| android_id_ok(trim_space(&String::from_utf8_lossy(b))));
        if !ok {
            return Err(IdentityError::Invalid);
        }
        Ok((meta, files))
    }

    /// `SetPreset`: writes the profile of the active identity. Only the built-in presets are accepted.
    pub fn set_preset(&self, name: &str) -> Result<(), IdentityError> {
        if !PRESETS.iter().any(|(n, ..)| *n == name) {
            return Err(IdentityError::Invalid);
        }
        if self.profile_value().1 {
            return Err(IdentityError::Env);
        }
        write_private(&self.base.join(DEVICE_PROFILE_FILE), format!("{name}\n").as_bytes()).map_err(Into::into)
    }

    /// `Restore`: replaces the active identity with a saved one. The caller has already wiped the device files and holds
    /// the manager's gate, so nothing starts meanwhile.
    pub fn restore(&self, id: &str) -> Result<(), IdentityError> {
        let (meta, files) = self.load_saved(id)?;
        create_private_dirs(&self.base)?;
        for n in IDENTITY_FILE_NAMES {
            let path = self.base.join(n);
            match files.get(n) {
                Some(b) => write_private(&path, b)?,
                None => match fs::remove_file(&path) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                },
            }
        }
        if self.profile_value().1 {
            return Ok(()); // the environment decides the profile; the files still restore the Android ID
        }
        write_private(
            &self.base.join(DEVICE_PROFILE_FILE),
            format!("{}\n", meta.profile).as_bytes(),
        )
        .map_err(Into::into)
    }

    /// Whether failed passphrase attempts are being slowed down: five within a minute.
    pub(crate) fn throttled(&self) -> bool {
        let mut f = self.lock();
        f.retain(|t| t.elapsed() < Duration::from_secs(60));
        f.len() >= 5
    }

    pub(crate) fn note_failure(&self) {
        self.lock().push(Instant::now());
    }

    pub(crate) fn label_free(&self, label: &str) -> bool {
        self.list()
            .iter()
            .all(|e| e.label.to_lowercase() != label.to_lowercase())
    }
}

fn create_private_dirs(dir: &Path) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}
