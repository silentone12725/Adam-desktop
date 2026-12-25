//! The two RSA private-key operations the CDM needs, behind a trait so the backend can change (see `docs/widevine.md`
//! section 12): the pure-Rust `rsa` crate today.
//!
//! Everything else (SHA-1, CMAC, CBC, protobuf) is plain RustCrypto. The `rsa` crate is at 0.10, the release that
//! RUSTSEC-2023-0071 ("Marvin") lists as the fix: it moved to `crypto-bigint` with constant-time arithmetic and applies
//! the mitigations of `draft-irtf-cfrg-rsa-guidance`. Nothing here is ignored in `deny.toml`.

use anyhow::{Result, anyhow};
use getrandom::SysRng;
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::pss::SigningKey;
use rsa::signature::RandomizedSigner;
use rsa::signature::SignatureEncoding;
use rsa::{Oaep, PrivateKey};
use sha1::Sha1;

/// What the CDM asks of the device's RSA key.
pub trait DeviceKey: Send + Sync {
    /// `rsa.DecryptOAEP(sha1.New(), rand, key, ct, nil)`: OAEP with SHA-1, MGF1-SHA-1 and an empty label.
    fn unwrap_oaep_sha1(&self, ciphertext: &[u8]) -> Result<Vec<u8>>;
    /// `rsa.SignPSS(rand, key, SHA1, sha1(msg), {SaltLength: Equals})`: the PSS signature (salt 20 bytes) over the SHA-1
    /// of `msg`.
    fn sign_pss_sha1(&self, msg: &[u8]) -> Result<Vec<u8>>;
}

/// The `rsa` crate's key.
pub struct RsaCrateKey(pub PrivateKey);

impl RsaCrateKey {
    /// Parses a PKCS#1 private key, then PKCS#8 (which must hold an RSA key), the order and the only two encodings Go
    /// tries.
    pub fn from_der(der: &[u8]) -> Result<RsaCrateKey> {
        if let Ok(k) = PrivateKey::from_pkcs1_der(der) {
            return Ok(RsaCrateKey(k));
        }
        PrivateKey::from_pkcs8_der(der)
            .map(RsaCrateKey)
            .map_err(|_| anyhow!("failed to parse device private key"))
    }
}

impl DeviceKey for RsaCrateKey {
    fn unwrap_oaep_sha1(&self, ciphertext: &[u8]) -> Result<Vec<u8>> {
        // rsa 0.10 (the fix for RUSTSEC-2023-0071): constant-time arithmetic, and base blinding on by default with the
        // `getrandom` feature.
        self.0
            .decrypt(Oaep::<Sha1>::new(), ciphertext)
            .map_err(|e| anyhow!("crypto/rsa: decryption error: {e}"))
    }

    fn sign_pss_sha1(&self, msg: &[u8]) -> Result<Vec<u8>> {
        let key = SigningKey::<Sha1>::new_with_salt_len(self.0.clone(), 20);
        let sig = key
            .try_sign_with_rng(&mut SysRng, msg)
            .map_err(|e| anyhow!("crypto/rsa: signing error: {e}"))?;
        Ok(sig.to_vec())
    }
}

/// Decodes the first PEM block of any type, like Go's `pem.Decode` (the label is not checked; the DER decides).
pub fn pem_block(text: &str) -> Option<Vec<u8>> {
    let begin = text.find("-----BEGIN ")?;
    pem_rfc7468::decode_vec(&text.as_bytes()[begin..])
        .ok()
        .map(|(_, der)| der)
}
