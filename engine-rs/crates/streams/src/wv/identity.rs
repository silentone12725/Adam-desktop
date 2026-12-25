//! `identity.go`: which device identity the CDM presents. In order of preference: the identity in the identity directory,
//! one an earlier version left (copied in so it is kept), a freshly generated one only when `ADAM_GENERATE_IDENTITY=1`,
//! and the built-in default.
//!
//! Generation is opt-in because a self-made identity has no certificate chain and Apple's licence server rejects it
//! (code -42585); a real device identity is accepted.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use anyhow::{Result, anyhow};
use base64_like::decode_standard;
use getrandom::SysRng;
use prost::Message;
use rsa::PrivateKey;
use rsa::pkcs1::{EncodeRsaPrivateKey, EncodeRsaPublicKey};
use rsa::pss::SigningKey;
use rsa::signature::{RandomizedSigner, SignatureEncoding};
use sha2::Sha256;

use super::embedded::{DEFAULT_CLIENT_ID_BASE64, DEFAULT_PRIVATE_KEY};
use super::pb;
use super::rsa_ops::{RsaCrateKey, pem_block};

/// `DefaultPrivateKey` and `DefaultClientID`: what a CDM made with `new_default_cdm` presents.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identity {
    pub private_key: String,
    pub client_id: Vec<u8>,
}

static DEFAULT: LazyLock<Mutex<Identity>> = LazyLock::new(|| Mutex::new(Identity::default()));
/// `initMu`: concurrent callers must not each generate or migrate an identity.
static INIT: Mutex<()> = Mutex::new(());

/// Tests that read or write the process-wide default identity take this.
#[cfg(test)]
pub(crate) static TEST_SERIAL: Mutex<()> = Mutex::new(());

/// The current default identity (empty until [`init_constants`] runs).
pub fn default_identity() -> Identity {
    DEFAULT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn set_default_identity(i: Identity) {
    *DEFAULT.lock().unwrap_or_else(|e| e.into_inner()) = i;
}

/// `NewDefaultCDM`.
pub fn new_default_cdm(init_data: &[u8]) -> Result<super::Cdm> {
    let id = default_identity();
    super::Cdm::new(&id.private_key, &id.client_id, init_data)
}

/// Where identities live, and the switches that choose among them. The real process reads them from the environment
/// ([`Locations::from_env`]); tests build their own.
#[derive(Debug, Clone)]
pub struct Locations {
    /// `ADAM_ADAMPLAY_DIR`, when set and not empty.
    pub adamplay_dir: Option<PathBuf>,
    /// The app's config directory.
    pub config_dir: PathBuf,
    /// `ADAM_GENERATE_IDENTITY=1`.
    pub generate: bool,
}

impl Locations {
    pub fn from_env() -> Locations {
        Locations {
            adamplay_dir: std::env::var_os("ADAM_ADAMPLAY_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            config_dir: bad_apple_appdir::config(),
            generate: std::env::var("ADAM_GENERATE_IDENTITY").is_ok_and(|v| v == "1"),
        }
    }

    /// `IdentityDir`: `$ADAM_ADAMPLAY_DIR`, else `<config>/adamplay`.
    pub fn identity_dir(&self) -> PathBuf {
        self.adamplay_dir
            .clone()
            .unwrap_or_else(|| self.config_dir.join("adamplay"))
    }

    /// `legacyIdentityDirs`: where earlier versions kept a working identity.
    fn legacy_dirs(&self) -> Vec<PathBuf> {
        vec![
            self.config_dir.join("widevine"),
            self.config_dir
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default()
                .join("musickit-sdk-linux")
                .join("widevine"),
        ]
    }
}

/// `validKey`: whether `pem_key` is a parseable RSA private key (PKCS#1 or PKCS#8).
pub fn valid_key(pem_key: &str) -> bool {
    pem_block(pem_key).is_some_and(|der| RsaCrateKey::from_der(&der).is_ok())
}

/// `readIdentity`: the key and client-ID blob stored in `dir`. Both files must exist and the key must parse: a truncated
/// or corrupt file would otherwise be used as it is and fail every licence request, with the working fallbacks never
/// consulted.
pub fn read_identity(dir: &Path) -> Option<Identity> {
    let k = fs::read(dir.join("device_private_key"));
    let c = fs::read(dir.join("device_client_id_blob"));
    match (&k, &c) {
        (Ok(k), Ok(c)) if !c.is_empty() && valid_key(&String::from_utf8_lossy(k)) => Some(Identity {
            private_key: String::from_utf8_lossy(k).into_owned(),
            client_id: c.clone(),
        }),
        (Ok(_), Ok(_)) => {
            eprintln!("adamplay: ignoring unreadable device identity dir={}", dir.display());
            None
        }
        _ => None,
    }
}

/// `persistIdentity`: stores an identity atomically. The client ID goes first and the key last, so the pair only counts
/// as present once the key exists.
pub fn persist_identity(dir: &Path, key: &str, cid: &[u8]) -> std::io::Result<()> {
    create_private_dir(dir)?;
    write_file_atomic(&dir.join("device_client_id_blob"), cid)?;
    write_file_atomic(&dir.join("device_private_key"), key.as_bytes())
}

/// `InitConstants`: selects the identity and makes it the default.
pub fn init_constants() -> Identity {
    #[cfg(test)]
    if let Some(l) = LOCATIONS_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return init_constants_in(&l);
    }
    init_constants_in(&Locations::from_env())
}

/// Tests point the environment-driven selection at a directory of their own (the environment is process-wide).
#[cfg(test)]
pub(crate) static LOCATIONS_OVERRIDE: Mutex<Option<Locations>> = Mutex::new(None);

pub fn init_constants_in(loc: &Locations) -> Identity {
    let _g = INIT.lock().unwrap_or_else(|e| e.into_inner());
    let id = select(loc);
    set_default_identity(id.clone());
    id
}

fn select(loc: &Locations) -> Identity {
    let dir = loc.identity_dir();
    if let Some(id) = read_identity(&dir) {
        return id;
    }
    if loc.adamplay_dir.is_none() {
        // An explicit directory is never second-guessed.
        for old in loc.legacy_dirs() {
            let Some(id) = read_identity(&old) else { continue };
            match persist_identity(&dir, &id.private_key, &id.client_id) {
                Err(e) => eprintln!(
                    "adamplay: cannot copy legacy identity, using it in place from={} err={e}",
                    old.display()
                ),
                Ok(()) => eprintln!(
                    "adamplay: migrated device identity from={} to={}",
                    old.display(),
                    dir.display()
                ),
            }
            return id;
        }
    }
    if loc.generate {
        match generate_identity().and_then(|id| {
            persist_identity(&dir, &id.private_key, &id.client_id)
                .map(|()| id)
                .map_err(Into::into)
        }) {
            Ok(id) => {
                eprintln!("adamplay: generated new per-device identity dir={}", dir.display());
                return id;
            }
            Err(e) => eprintln!("adamplay: identity generation failed, using built-in default err={e}"),
        }
    }
    load_embedded()
}

/// `loadEmbedded`: the built-in default identity (fallback only).
pub fn load_embedded() -> Identity {
    Identity {
        private_key: DEFAULT_PRIVATE_KEY.to_owned(),
        client_id: decode_standard(DEFAULT_CLIENT_ID_BASE64).expect("the embedded client id is valid base64"),
    }
}

/// `generateIdentity`: a fresh RSA-2048 key pair and a Widevine L3 `ClientIdentification` blob with OS-derived device
/// information. No provisioning server is involved.
pub fn generate_identity() -> Result<Identity> {
    let key = PrivateKey::new(&mut SysRng, 2048).map_err(|e| anyhow!("keygen: {e}"))?;
    let private_key = key
        .to_pkcs1_pem(rsa::pkcs8::LineEnding::LF)
        .map_err(|e| anyhow!("{e}"))?
        .to_string();
    let public_der = key.to_public_key().to_pkcs1_der().map_err(|e| anyhow!("{e}"))?;

    let mut serial = [0u8; 16];
    getrandom::fill(&mut serial).map_err(|e| anyhow!("serial: {e}"))?;
    let cert = pb::DeviceCertificate {
        r#type: Some(pb::device_certificate::CertificateType::UserDevice as i32),
        serial_number: Some(serial.to_vec()),
        creation_time_seconds: Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as u32),
        ),
        public_key: Some(public_der.as_bytes().to_vec()),
        system_id: Some(0x1000),
        ..Default::default()
    };
    let cert_bytes = cert.encode_to_vec();
    // Self-signed (PSS-SHA256): Apple's licence server does not verify the chain, so this suffices for L3 software DRM.
    let signature = SigningKey::<Sha256>::new_with_salt_len(key, 32)
        .try_sign_with_rng(&mut SysRng, &cert_bytes)
        .map_err(|e| anyhow!("sign cert: {e}"))?
        .to_vec();
    let cid = pb::ClientIdentification {
        r#type: Some(pb::client_identification::TokenType::DeviceCertificate as i32),
        token: Some(pb::SignedDeviceCertificate {
            device_certificate: Some(cert),
            signature: Some(signature),
            signer: None,
        }),
        client_info: build_client_info(),
        ..Default::default()
    };
    Ok(Identity {
        private_key,
        client_id: cid.encode_to_vec(),
    })
}

/// `buildClientInfo`: OS-derived name/value pairs for the `ClientIdentification`.
fn build_client_info() -> Vec<pb::client_identification::NameValue> {
    let host = hostname::get()
        .ok()
        .and_then(|h| h.into_string().ok())
        .unwrap_or_default();
    let host = if host.is_empty() { "device".to_owned() } else { host };
    // Only letters, digits and hyphens survive.
    let mut device_name: String = host
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    if device_name.is_empty() {
        device_name = "device".into();
    }
    // Widevine's names for the architectures Go's GOARCH spells "amd64" and "386" are what Rust already calls them.
    let arch = std::env::consts::ARCH;
    let platform = std::env::consts::OS;
    let product_name = format!("adam-{platform}");
    let build_info = format!("adam/{platform}/{arch}/{device_name}:1/ADAM.1/1:release/release-keys");
    let kv = |k: &str, v: &str| pb::client_identification::NameValue {
        name: Some(k.into()),
        value: Some(v.into()),
    };
    vec![
        kv("company_name", "Adam"),
        kv("model_name", &format!("{platform} {arch}")),
        kv("architecture_name", arch),
        kv("device_name", &device_name),
        kv("product_name", &product_name),
        kv("build_info", &build_info),
        kv("widevine_cdm_version", "14.0.0"),
        kv("oem_crypto_security_patch_level", "0"),
    ]
}

fn create_private_dir(p: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().recursive(true).mode(0o700).create(p)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(p)
    }
}

/// `writeFileAtomic`: a temp file in the same directory, synced, then renamed over `path`, so a reader sees the old file
/// or the new one, never half.
pub fn write_file_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut tmp = tempfile::Builder::new()
        .prefix(&format!("{base}.tmp-"))
        .tempfile_in(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file().set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// A tiny standard-base64 decoder, so this module needs no extra crate for one constant.
mod base64_like {
    pub fn decode_standard(s: &str) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(s.len() * 3 / 4);
        let (mut acc, mut bits) = (0u32, 0);
        for c in s.bytes() {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => break,
                _ => return None,
            } as u32;
            acc = (acc << 6) | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        Some(out)
    }
}
