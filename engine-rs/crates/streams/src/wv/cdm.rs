//! `cdm.go`: a Widevine content decryption module for one PSSH, enough to build a licence request and read the keys out
//! of the response.
//!
//! The request is assembled so that the bytes that are signed are exactly the bytes sent, and the client identification
//! goes in as the original blob after it has been checked: a blob from a real device can carry fields this schema does
//! not know, and Go kept them when it decoded and encoded it again. For the same reason the key derivation for the
//! response uses the request's own `msg` bytes, not a re-encoding of them.

use std::time::{SystemTime, UNIX_EPOCH};

use aes::cipher::{
    BlockDecryptMut, BlockEncryptMut, KeyInit, KeyIvInit,
    block_padding::{NoPadding, Pkcs7},
};
use anyhow::{Result, anyhow};
use cmac::{Cmac, Mac};
use getrandom::SysRng;
use prost::Message;
use rsa::{Oaep, PublicKey, pkcs1::DecodeRsaPublicKey};
use sha1::Sha1;

use super::pb;
use super::rsa_ops::{DeviceKey, RsaCrateKey, pem_block};

/// `License_KeyContainer_CONTENT` and its siblings, as the `i32` the messages carry.
pub const KEY_TYPE_CONTENT: i32 = pb::license::key_container::KeyType::Content as i32;
pub const KEY_TYPE_SIGNING: i32 = pb::license::key_container::KeyType::Signing as i32;

/// A decrypted key from a licence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub id: Vec<u8>,
    pub key_type: i32,
    pub value: Vec<u8>,
}

pub struct Cdm {
    key: Box<dyn DeviceKey>,
    client_id: Vec<u8>,
    pub(crate) session_id: [u8; 32],
    header: pb::WidevineCencHeader,
    /// The service certificate privacy mode encrypts the client identification for. Privacy mode is never on in the
    /// engine; it is kept because Go has it and its tests drive it.
    pub(crate) signed_device_certificate: Option<pb::SignedDeviceCertificate>,
    pub(crate) privacy_mode: bool,
}

/// What `proto.Unmarshal` refuses in Go that prost accepts: a message without a proto2 `required` field. Only the
/// messages the CDM reads have any.
pub(crate) mod required {
    use super::pb;
    use anyhow::{Result, bail};

    pub fn client_identification(c: &pb::ClientIdentification) -> Result<()> {
        if c.r#type.is_none() {
            bail!("proto: required field not set: ClientIdentification.Type");
        }
        for nv in &c.client_info {
            if nv.name.is_none() || nv.value.is_none() {
                bail!("proto: required field not set: ClientIdentification.NameValue");
            }
        }
        if let Some(t) = &c.token {
            signed_certificate(t)?;
        }
        Ok(())
    }

    pub fn signed_certificate(s: &pb::SignedDeviceCertificate) -> Result<()> {
        if let Some(d) = &s.device_certificate
            && d.r#type.is_none()
        {
            bail!("proto: required field not set: DeviceCertificate.Type");
        }
        if let Some(signer) = &s.signer {
            signed_certificate(signer)?;
        }
        Ok(())
    }

    pub fn license(l: &pb::SignedLicense) -> Result<()> {
        for k in l.msg.iter().flat_map(|m| &m.key) {
            if let Some(kc) = &k.key_control
                && (kc.key_control_block.is_none() || kc.iv.is_none())
            {
                bail!("proto: required field not set: License.KeyContainer.KeyControl");
            }
        }
        Ok(())
    }
}

impl Cdm {
    /// `NewCDM`.
    pub fn new(private_key_pem: &str, client_id: &[u8], init_data: &[u8]) -> Result<Cdm> {
        let der = pem_block(private_key_pem).ok_or_else(|| anyhow!("failed to decode device private key"))?;
        let key = RsaCrateKey::from_der(&der)?;
        Cdm::with_key(Box::new(key), client_id, init_data)
    }

    /// `NewCDM` with the device key supplied (another RSA backend, or a test key).
    pub fn with_key(key: Box<dyn DeviceKey>, client_id: &[u8], init_data: &[u8]) -> Result<Cdm> {
        if init_data.len() < 32 {
            return Err(anyhow!("initData not long enough"));
        }
        let header = pb::WidevineCencHeader::decode(&init_data[32..]).map_err(|e| anyhow!("proto: {e}"))?;
        let mut session_id = [0u8; 32];
        let hex = b"ABCDEF0123456789";
        let mut rnd = [0u8; 16];
        getrandom::fill(&mut rnd).map_err(|e| anyhow!("{e}"))?;
        for (i, r) in rnd.iter().enumerate() {
            session_id[i] = hex[(*r as usize) % hex.len()]; // 256 is a multiple of 16: no bias
        }
        session_id[16] = b'0';
        session_id[17] = b'1';
        session_id[18..].fill(b'0');
        Ok(Cdm {
            key,
            client_id: client_id.to_vec(),
            session_id,
            header,
            signed_device_certificate: None,
            privacy_mode: false,
        })
    }

    /// `GetLicenseRequest`: the bytes to POST to the licence server.
    pub fn get_license_request(&self) -> Result<Vec<u8>> {
        let mut msg = pb::LicenseRequest {
            content_id: Some(pb::license_request::ContentIdentification {
                cenc_id: Some(pb::license_request::content_identification::Cenc {
                    pssh: Some(self.header.clone()),
                    license_type: Some(pb::LicenseType::Default as i32),
                    request_id: Some(self.session_id.to_vec()),
                }),
                ..Default::default()
            }),
            r#type: Some(pb::license_request::RequestType::New as i32),
            request_time: Some(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as u32),
            ),
            protocol_version: Some(pb::ProtocolVersion::Current as i32),
            key_control_nonce: Some(random_nonce()),
            ..Default::default()
        };
        let mut client_id_field = Vec::new();
        if self.privacy_mode {
            msg.encrypted_client_id = Some(self.encrypt_client_id()?);
        } else {
            let parsed =
                pb::ClientIdentification::decode(self.client_id.as_slice()).map_err(|e| anyhow!("proto: {e}"))?;
            required::client_identification(&parsed)?;
            // Field 1 of the message, the client identification as the device gave it.
            client_id_field.push(0x0a);
            put_varint(&mut client_id_field, self.client_id.len() as u64);
            client_id_field.extend_from_slice(&self.client_id);
        }
        let mut msg_bytes = client_id_field;
        msg.encode(&mut msg_bytes).map_err(|e| anyhow!("{e}"))?;

        let signature = self.key.sign_pss_sha1(&msg_bytes)?;

        // SignedLicenseRequest: type (1), msg (2), signature (3), in field order like Go's encoder.
        let mut out = vec![0x08, pb::signed_license_request::MessageType::LicenseRequest as u8];
        out.push(0x12);
        put_varint(&mut out, msg_bytes.len() as u64);
        out.extend_from_slice(&msg_bytes);
        out.push(0x1a);
        put_varint(&mut out, signature.len() as u64);
        out.extend_from_slice(&signature);
        Ok(out)
    }

    /// Privacy mode: the client identification encrypted under a fresh AES key, which is wrapped for the service
    /// certificate's public key.
    fn encrypt_client_id(&self) -> Result<pb::EncryptedClientIdentification> {
        let (mut cid_key, mut cid_iv) = ([0u8; 16], [0u8; 16]);
        getrandom::fill(&mut cid_key).map_err(|e| anyhow!("{e}"))?;
        getrandom::fill(&mut cid_iv).map_err(|e| anyhow!("{e}"))?;
        let enc = cbc::Encryptor::<aes::Aes128>::new(&cid_key.into(), &cid_iv.into())
            .encrypt_padded_vec_mut::<Pkcs7>(&self.client_id);
        let cert = self
            .signed_device_certificate
            .as_ref()
            .and_then(|s| s.device_certificate.as_ref())
            .ok_or_else(|| anyhow!("privacy mode needs a service certificate"))?;
        let public =
            PublicKey::from_pkcs1_der(cert.public_key.as_deref().unwrap_or_default()).map_err(|e| anyhow!("{e}"))?;
        let wrapped = public
            .encrypt(&mut SysRng, Oaep::<Sha1>::new(), &cid_key)
            .map_err(|e| anyhow!("crypto/rsa: encryption error: {e}"))?;
        Ok(pb::EncryptedClientIdentification {
            service_id: Some(String::from_utf8_lossy(cert.service_id.as_deref().unwrap_or_default()).into_owned()),
            service_certificate_serial_number: cert.serial_number.clone(),
            encrypted_client_id: Some(enc),
            encrypted_client_id_iv: Some(cid_iv.to_vec()),
            encrypted_privacy_key: Some(wrapped),
        })
    }

    /// `GetLicenseKeys`: the keys in a licence response, decrypted with the key derived from the request.
    pub fn get_license_keys(&self, license_request: &[u8], license_response: &[u8]) -> Result<Vec<Key>> {
        let license = pb::SignedLicense::decode(license_response).map_err(|e| anyhow!("proto: {e}"))?;
        required::license(&license)?;
        pb::SignedLicenseRequest::decode(license_request).map_err(|e| anyhow!("proto: {e}"))?;
        let request_msg = raw_field(license_request, 2);

        let session_key = self
            .key
            .unwrap_oaep_sha1(license.session_key.as_deref().unwrap_or_default())?;

        // 1 "ENCRYPTION" 0 <request msg> 0 0 0 0x80, CMAC'd with the session key: the key that encrypts the content keys.
        let mut context = vec![1, b'E', b'N', b'C', b'R', b'Y', b'P', b'T', b'I', b'O', b'N', 0];
        context.extend_from_slice(request_msg);
        context.extend_from_slice(&[0, 0, 0, 0x80]);
        let enc_key = cmac_aes(&session_key, &context)?;

        let Some(msg) = &license.msg else {
            return Err(anyhow!("licence response has no message"));
        };
        let mut keys = Vec::new();
        for key in &msg.key {
            // All of this comes from the server: a short IV, a key that is not whole blocks or a padding byte larger than
            // the key must not panic in the cipher or the slice.
            let (Some(kt), Some(iv), Some(data)) = (key.r#type, key.iv.as_deref(), key.key.as_deref()) else {
                return Err(anyhow!("licence response carries a malformed key"));
            };
            if iv.len() != 16 || data.is_empty() || data.len() % 16 != 0 {
                return Err(anyhow!("licence response carries a malformed key"));
            }
            let mut buf = data.to_vec();
            cbc::Decryptor::<aes::Aes128>::new(enc_key.as_slice().into(), iv.into())
                .decrypt_padded_mut::<NoPadding>(&mut buf)
                .map_err(|_| anyhow!("licence response carries a malformed key"))?;
            // PKCS#7 padding is the pad length repeated, so the last byte says how much to cut. Not validated further:
            // real licences never hit that, and Apple could change what it sends.
            let count = *buf.last().expect("not empty") as usize;
            if count > buf.len() {
                return Err(anyhow!("licence response carries a key with bad padding"));
            }
            buf.truncate(buf.len() - count);
            keys.push(Key {
                id: key.id.clone().unwrap_or_default(),
                key_type: kt,
                value: buf,
            });
        }
        Ok(keys)
    }
}

/// AES-CMAC with a 128-, 192- or 256-bit key (Go's `aes.NewCipher` takes all three), the 16-byte tag.
fn cmac_aes(key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    fn run<M: Mac + KeyInit>(key: &[u8], data: &[u8]) -> Vec<u8> {
        let mut m = <M as Mac>::new_from_slice(key).expect("length checked");
        m.update(data);
        m.finalize().into_bytes().to_vec()
    }
    match key.len() {
        16 => Ok(run::<Cmac<aes::Aes128>>(key, data)),
        24 => Ok(run::<Cmac<aes::Aes192>>(key, data)),
        32 => Ok(run::<Cmac<aes::Aes256>>(key, data)),
        n => Err(anyhow!("crypto/aes: invalid key size {n}")),
    }
}

fn random_nonce() -> u32 {
    loop {
        let mut b = [0u8; 4];
        getrandom::fill(&mut b).expect("the OS random source");
        let v = u32::from_le_bytes(b);
        if v != u32::MAX {
            return v; // frand.Uint64n(MaxUint32): 0 to MaxUint32-1
        }
    }
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// The bytes of the last length-delimited field `number` at the top level of a protobuf message that has already
/// parsed; empty when there is none (Go marshals an absent message as nothing).
fn raw_field(buf: &[u8], number: u64) -> &[u8] {
    let (mut i, mut found) = (0usize, &buf[..0]);
    let varint = |i: &mut usize| -> Option<u64> {
        let (mut v, mut shift) = (0u64, 0);
        loop {
            let b = *buf.get(*i)?;
            *i += 1;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Some(v);
            }
            shift += 7;
            if shift > 63 {
                return None;
            }
        }
    };
    while i < buf.len() {
        let Some(tag) = varint(&mut i) else { break };
        match tag & 7 {
            0 => {
                if varint(&mut i).is_none() {
                    break;
                }
            }
            1 => i += 8,
            2 => {
                let Some(len) = varint(&mut i) else { break };
                let end = i.saturating_add(len as usize);
                if end > buf.len() {
                    break;
                }
                if tag >> 3 == number {
                    found = &buf[i..end];
                }
                i = end;
            }
            5 => i += 4,
            _ => break,
        }
    }
    found
}

#[cfg(test)]
pub(crate) fn raw_field_for_test(buf: &[u8], number: u64) -> &[u8] {
    raw_field(buf, number)
}
