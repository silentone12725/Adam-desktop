//! `utils/aacstream/cdm`: the Widevine content decryption module, device identity and licence requests.

pub mod cdm;
pub mod embedded;
pub mod identity;
pub mod pb;
pub mod rsa_ops;

pub use cdm::{Cdm, KEY_TYPE_CONTENT, KEY_TYPE_SIGNING, Key};

#[cfg(test)]
pub(crate) mod cdm_tests;
#[cfg(test)]
mod identity_tests;
