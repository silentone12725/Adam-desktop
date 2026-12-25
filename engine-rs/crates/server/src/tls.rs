//! `tlslocal.go`: the loopback TLS certificate.
//!
//! A self-signed certificate valid for the loopback addresses, generated on every start, so the engine can serve over HTTPS on
//! 127.0.0.1: Chrome's `<video src>` refuses plain http on an https page (mixed content), and a real HTTPS origin lets it use
//! its native byte-range seeking. The process that started the engine pins this very certificate (Electron trusts it for
//! 127.0.0.1 only) from the files [`publish_loopback_cert`] writes.

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use rcgen::{
    BasicConstraints, CertificateParams, CidrSubnet, DnType, ExtendedKeyUsagePurpose, GeneralSubtree, IsCa, KeyPair,
    KeyUsagePurpose, NameConstraints, PKCS_ECDSA_P256_SHA256, SanType, SerialNumber,
};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};

/// The environment variable naming the directory the pin files go to.
pub const LOOPBACK_CERT_DIR_ENV: &str = "ADAM_LOOPBACK_CERT_DIR";
pub const LOOPBACK_FINGERPRINT_FILE: &str = "loopback-cert.sha256";
pub const LOOPBACK_CERT_PEM_FILE: &str = "loopback-cert.pem";

/// The loopback certificate and its key.
pub struct LoopbackCert {
    pub cert: rcgen::Certificate,
    pub key: KeyPair,
    /// What the certificate was made from (an issuer for signing a leaf in tests).
    pub params: CertificateParams,
}

impl LoopbackCert {
    pub fn cert_der(&self) -> &[u8] {
        self.cert.der().as_ref()
    }

    /// The private key as PKCS#8 DER.
    pub fn key_der(&self) -> Vec<u8> {
        self.key.serialize_der()
    }

    /// Lower-case hex SHA-256 of the certificate's DER: what the pinning side compares.
    pub fn fingerprint(&self) -> String {
        Sha256::digest(self.cert_der())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// `loopbackTLSConfig`'s certificate: ECDSA P-256, valid from an hour ago for a year, a CA with path length 0 (only because
/// Electron's main-process TLS stack accepts a self-signed certificate as a trust anchor only when it is one; it can issue
/// nothing below itself and the key never leaves this process), restricted by critical name constraints to `localhost`,
/// `127.0.0.0/8` and `::1`, so a certificate it signed for any other host fails verification.
pub fn loopback_cert() -> Result<LoopbackCert, rcgen::Error> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let mut p = CertificateParams::default();
    p.distinguished_name.push(DnType::CommonName, "adam engine (loopback)");
    let mut serial = [0u8; 16];
    let _ = getrandom::fill(&mut serial);
    serial[0] &= 0x7f; // a positive integer
    p.serial_number = Some(SerialNumber::from_slice(&serial));
    let now = OffsetDateTime::now_utc();
    p.not_before = now - Duration::hours(1);
    p.not_after = now + Duration::days(365); // regenerated on every start; no reason for it to outlive a year
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature, KeyUsagePurpose::KeyCertSign];
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.name_constraints = Some(NameConstraints {
        permitted_subtrees: vec![
            GeneralSubtree::DnsName("localhost".into()),
            GeneralSubtree::IpAddress(CidrSubnet::V4([127, 0, 0, 0], [255, 0, 0, 0])),
            GeneralSubtree::IpAddress(CidrSubnet::V6(Ipv6Addr::LOCALHOST.octets(), [0xff; 16])),
        ],
        excluded_subtrees: vec![],
    });
    p.subject_alt_names = vec![
        SanType::DnsName("localhost".try_into()?),
        SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        SanType::IpAddress(IpAddr::V6(Ipv6Addr::LOCALHOST)),
    ];
    let cert = p.self_signed(&key)?;
    Ok(LoopbackCert { cert, key, params: p })
}

/// `publishLoopbackCert`: writes the certificate's SHA-256 fingerprint (lower-case hex of the DER, one line) and the
/// certificate itself (PEM) into `dir`, so the process that started the engine can accept exactly this certificate and nothing
/// else on the loopback interface. Each file goes to a temporary file and is renamed, the PEM first, so a reader that sees the
/// new fingerprint also sees the matching PEM. Both are public data, written 0600 anyway.
pub fn publish_loopback_cert(dir: &Path, c: &LoopbackCert) -> std::io::Result<()> {
    write_file_atomic(&dir.join(LOOPBACK_CERT_PEM_FILE), c.cert.pem().as_bytes())?;
    write_file_atomic(
        &dir.join(LOOPBACK_FINGERPRINT_FILE),
        format!("{}\n", c.fingerprint()).as_bytes(),
    )
}

/// `writeFileAtomic`: a 0600 temp file in the same directory, synced, then renamed over the target.
pub fn write_file_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut tmp = tempfile::Builder::new()
        .prefix(&format!(
            "{}.tmp",
            path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
        ))
        .tempfile_in(dir)?; // created 0600
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
    use webpki::{EndEntityCert, KeyUsage};
    use x509_parser::prelude::*;

    use super::*;

    fn parse(der: &[u8]) -> X509Certificate<'_> {
        X509Certificate::from_der(der).expect("parses").1
    }

    #[test]
    fn the_published_files_match_the_served_certificate() {
        let c = loopback_cert().unwrap();
        let d = tempfile::tempdir().unwrap();
        publish_loopback_cert(d.path(), &c).unwrap();
        let fp = std::fs::read_to_string(d.path().join(LOOPBACK_FINGERPRINT_FILE)).unwrap();
        assert_eq!(fp.trim(), c.fingerprint());
        assert_eq!(fp.trim().len(), 64);
        let pem = std::fs::read_to_string(d.path().join(LOOPBACK_CERT_PEM_FILE)).unwrap();
        assert!(
            pem.starts_with("-----BEGIN CERTIFICATE-----"),
            "not a certificate PEM: {pem}"
        );
        let (_, p) = x509_parser::pem::parse_x509_pem(pem.as_bytes()).unwrap();
        assert_eq!(p.contents, c.cert_der(), "the PEM is not the served certificate");
        parse(&p.contents);
        #[cfg(unix)]
        for n in [LOOPBACK_FINGERPRINT_FILE, LOOPBACK_CERT_PEM_FILE] {
            let m =
                std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(d.path().join(n)).unwrap().permissions());
            assert_eq!(m & 0o777, 0o600, "{n} mode");
        }
    }

    #[test]
    fn a_new_start_replaces_the_previous_run_and_leaves_no_temp_files() {
        let d = tempfile::tempdir().unwrap();
        let mut prints = Vec::new();
        for _ in 0..2 {
            let c = loopback_cert().unwrap();
            publish_loopback_cert(d.path(), &c).unwrap();
            prints.push(std::fs::read_to_string(d.path().join(LOOPBACK_FINGERPRINT_FILE)).unwrap());
        }
        assert_ne!(prints[0], prints[1], "a new start must publish a new fingerprint");
        assert_eq!(
            std::fs::read_dir(d.path()).unwrap().count(),
            2,
            "want exactly the two published files"
        );
    }

    #[test]
    fn a_missing_directory_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        assert!(publish_loopback_cert(&d.path().join("nope"), &loopback_cert().unwrap()).is_err());
    }

    /// Electron's main-process TLS stack accepts a self-signed certificate as a trust anchor only when it is a CA, so the
    /// loopback certificate is one, limited to path length 0 so it can issue nothing below itself.
    #[test]
    fn the_certificate_is_a_self_signed_ca_with_path_length_zero() {
        let c = loopback_cert().unwrap();
        let x = parse(c.cert_der());
        let bc = x.basic_constraints().unwrap().expect("basic constraints").value;
        assert!(
            bc.ca && bc.path_len_constraint == Some(0),
            "ca={} path_len={:?}",
            bc.ca,
            bc.path_len_constraint
        );
        let ku = x.key_usage().unwrap().expect("key usage").value;
        assert!(ku.key_cert_sign(), "the certificate lacks KeyCertSign");
        assert!(
            !ku.key_encipherment(),
            "key encipherment is meaningless for an ECDSA key and must not be set"
        );
        assert_eq!(x.subject(), x.issuer(), "self-signed");
        // Its own signature verifies (webpki refuses a CA as an end entity, so what the CA vouches for is checked below).
        x.verify_signature(None)
            .expect("the certificate's signature does not verify");
    }

    /// A leaf signed by the loopback CA for the given names, to see what the CA is allowed to vouch for.
    fn verifies(c: &LoopbackCert, dns: &[&str], ips: &[IpAddr], name: &str) -> bool {
        let mut p = CertificateParams::default();
        p.distinguished_name.push(DnType::CommonName, "leaf");
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        p.subject_alt_names = dns
            .iter()
            .map(|d| SanType::DnsName((*d).try_into().unwrap()))
            .chain(ips.iter().map(|i| SanType::IpAddress(*i)))
            .collect();
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let issuer = rcgen::Issuer::new(c.params.clone(), &c.key);
        let leaf = p.signed_by(&key, &issuer).unwrap();
        let ca_der = CertificateDer::from(c.cert_der().to_vec());
        let anchor = webpki::anchor_from_trusted_cert(&ca_der).unwrap();
        let leaf_der = CertificateDer::from(leaf.der().to_vec());
        let ee = EndEntityCert::try_from(&leaf_der).unwrap();
        ee.verify_for_usage(
            webpki::ALL_VERIFICATION_ALGS,
            &[anchor],
            &[],
            UnixTime::now(),
            KeyUsage::server_auth(),
            None,
            None,
        )
        .is_ok()
            && ee
                .verify_is_valid_for_subject_name(&ServerName::try_from(name.to_owned()).unwrap())
                .is_ok()
    }

    #[test]
    fn the_ca_only_vouches_for_loopback_names() {
        let c = loopback_cert().unwrap();
        let x = parse(c.cert_der());
        let nc = x
            .extensions()
            .iter()
            .find(|e| e.oid == x509_parser::oid_registry::OID_X509_EXT_NAME_CONSTRAINTS)
            .expect("name constraints");
        assert!(nc.critical, "the name constraint must be critical");
        let ParsedExtension::NameConstraints(n) = nc.parsed_extension() else {
            panic!("not parsed")
        };
        let permitted = n.permitted_subtrees.as_ref().expect("permitted subtrees");
        let dns: Vec<_> = permitted
            .iter()
            .filter_map(|s| {
                if let GeneralName::DNSName(d) = &s.base {
                    Some(*d)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(dns, ["localhost"], "DNS constraint");

        assert!(
            verifies(&c, &["localhost"], &[IpAddr::V4(Ipv4Addr::LOCALHOST)], "localhost"),
            "a loopback leaf must verify"
        );
        assert!(
            !verifies(&c, &["music.apple.com"], &[], "music.apple.com"),
            "a leaf for music.apple.com must NOT verify against the loopback CA"
        );
        assert!(
            !verifies(&c, &[], &[IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9))], "203.0.113.9"),
            "a leaf for a non-loopback IP must NOT verify"
        );
    }
}
