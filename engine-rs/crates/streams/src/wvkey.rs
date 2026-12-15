//! `utils/aacstream/wvkey`: one call that turns a PSSH and a licence server URL into the content key, through the CDM.
//! The licence request and the response handling can be replaced by hooks (Apple's server wraps both).

use std::io::Read;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_http::HttpClient;

use crate::wv::KEY_TYPE_CONTENT;
use crate::wv::identity::{init_constants, new_default_cdm};

/// What a licence server answered: the status and the body.
#[derive(Debug, Clone, Default)]
pub struct LicenseResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// `BeforeRequest`: sends the licence request itself (headers, auth, retries).
pub type BeforeRequest = Arc<dyn Fn(&Context, &str, &[u8]) -> Result<LicenseResponse> + Send + Sync>;
/// `AfterRequest`: reads the licence and the IV out of the response.
pub type AfterRequest = Arc<dyn Fn(&LicenseResponse) -> Result<(Vec<u8>, Vec<u8>)> + Send + Sync>;

/// The result of [`WvKey::get_key`]: the hex of the content keys, the (last) content key and the IV.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyResult {
    pub command: String,
    pub key: Vec<u8>,
    pub iv: Vec<u8>,
}

#[derive(Default)]
pub struct WvKey {
    /// The client the default request goes through.
    pub http: Option<Arc<dyn HttpClient>>,
    pub before_request: Option<BeforeRequest>,
    pub after_request: Option<AfterRequest>,
}

impl WvKey {
    /// `CdmInit`: selects the device identity.
    pub fn cdm_init(&self) {
        init_constants();
    }

    /// `GetKey`. The `headers` are not used on the default path, as in Go (the hooks own the request).
    pub fn get_key(
        &self,
        ctx: &Context,
        license_server_url: &str,
        pssh_base64: &str,
        _headers: &[(&str, &str)],
    ) -> Result<KeyResult> {
        let init_data = base64_decode(pssh_base64).ok_or_else(|| {
            eprintln!("pssh decode error");
            anyhow!("illegal base64 data in the PSSH")
        })?;
        let cdm = new_default_cdm(&init_data).inspect_err(|e| eprintln!("cdm init error: {e}"))?;
        let request = cdm
            .get_license_request()
            .inspect_err(|e| eprintln!("license request error: {e}"))?;

        let response = match &self.before_request {
            Some(f) => f(ctx, license_server_url, &request),
            None => self.post(ctx, license_server_url, &request),
        }
        .inspect_err(|e| eprintln!("license request error: {e}"))?;

        let (license, iv) = match &self.after_request {
            Some(f) => f(&response)?,
            None => (response.body.clone(), vec![0u8; 16]),
        };

        let keys = cdm
            .get_license_keys(&request, &license)
            .map_err(|e| bad_apple_core::wrap("parse license keys", e))?;
        let mut out = KeyResult {
            iv,
            ..Default::default()
        };
        for key in keys.iter().filter(|k| k.key_type == KEY_TYPE_CONTENT) {
            out.command.extend(key.value.iter().map(|b| format!("{b:02x}")));
            out.key = key.value.clone();
        }
        if out.key.is_empty() {
            // A licence without a content key is a failure now, not an empty key that only breaks at the first fragment.
            return Err(anyhow!("licence response has no content key"));
        }
        Ok(out)
    }

    fn post(&self, ctx: &Context, url: &str, body: &[u8]) -> Result<LicenseResponse> {
        let http = self.http.as_ref().ok_or_else(|| anyhow!("no HTTP client"))?;
        let mut resp = http.post(ctx, url, &[], body)?;
        let mut buf = Vec::new();
        resp.body.read_to_end(&mut buf)?;
        Ok(LicenseResponse {
            status: resp.status,
            body: buf,
        })
    }
}

/// Go's `base64.StdEncoding.DecodeString`: padded, no whitespace but CR and LF (which it skips).
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = s.bytes().filter(|b| *b != b'\r' && *b != b'\n').collect();
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for (ci, chunk) in clean.chunks(4).enumerate() {
        let last = (ci + 1) * 4 == clean.len();
        let mut acc = 0u32;
        let mut pad = 0;
        for (i, &c) in chunk.iter().enumerate() {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' if last && i >= 2 => {
                    pad += 1;
                    0
                }
                _ => return None,
            } as u32;
            if pad > 0 && c != b'=' {
                return None;
            }
            acc = (acc << 6) | v;
        }
        let bytes = acc.to_be_bytes();
        out.extend_from_slice(&bytes[1..4 - pad]);
    }
    Some(out)
}
