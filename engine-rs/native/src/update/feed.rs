//! Where updates come from: the project's GitHub releases. A release counts only when it carries `adam-update.json` and
//! its Ed25519 signature, made with the key this build holds; the packages are then checked against the sizes and
//! SHA-256 sums in it. Releases of the earlier app carry no manifest and are passed over.

use std::collections::BTreeMap;

use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

use super::plan::{Channel, Stamp};

pub const FEED: &str = "https://api.github.com/repos/silentone12725/Adam-desktop/releases?per_page=100";
const MANIFEST: &str = "adam-update.json";
const SIGNATURE: &str = "adam-update.json.sig";
/// How many signed releases are read: the newest ones hold the highest build.
const READ: usize = 5;
/// The largest manifest, signature or release list accepted.
pub const TEXT_LIMIT: usize = 4 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// Where the release keeps it (not part of the signed manifest: the sum is what is trusted).
    #[serde(default)]
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub channel: Channel,
    pub version: String,
    pub build: u64,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub commit: String,
    pub files: BTreeMap<String, Package>,
    /// The release's page.
    #[serde(default)]
    pub notes: String,
}

impl Release {
    pub fn stamp(&self) -> Option<Stamp> {
        Stamp::new(&self.version, self.channel, self.build)
    }
}

/// A GET whose answer is read whole.
pub trait Fetch {
    fn get(&self, url: &str) -> Result<Vec<u8>, String>;
}

fn hex(s: &str) -> Option<Vec<u8>> {
    (s.len().is_multiple_of(2) && s.is_ascii()).then(|| {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
            .collect()
    })?
}

/// The manifest, if the signature is the key's.
pub fn verify(manifest: &[u8], signature: &[u8], key_hex: &str) -> Result<Release, String> {
    let key = hex(key_hex)
        .filter(|k| k.len() == 32)
        .ok_or("this build has no update key")?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(manifest, signature)
        .map_err(|_| "the update's signature is not valid")?;
    let mut release: Release =
        serde_json::from_slice(manifest).map_err(|e| format!("unreadable update manifest: {e}"))?;
    release.stamp().ok_or("unreadable version in the update manifest")?;
    // A name is a file in the release, never a path; a sum is a SHA-256.
    for p in release.files.values_mut() {
        let plain = !p.name.is_empty() && !p.name.starts_with('.') && !p.name.contains(['/', '\\', ':']);
        if !plain || hex(&p.sha256).is_none_or(|h| h.len() != 32) {
            return Err("unreadable file entry in the update manifest".into());
        }
        p.url.clear();
    }
    Ok(release)
}

#[derive(Deserialize)]
struct Listed {
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// Downloads must come from GitHub, unless a test feed on this computer stands in for it.
fn allowed(url: &str, feed: &str) -> bool {
    url.starts_with("https://github.com/")
        || (feed.starts_with("http://127.0.0.1:") && url.starts_with("http://127.0.0.1:"))
}

/// The highest signed release of `channel`: full releases for Stable, everything for Nightly. `Ok(None)` when there is
/// none. An unreadable or wrongly signed release is passed over; when every one is, that is the error.
pub fn check(fetch: &dyn Fetch, feed: &str, channel: Channel, key_hex: &str) -> Result<Option<Release>, String> {
    let listed: Vec<Listed> =
        serde_json::from_slice(&fetch.get(feed)?).map_err(|_| "GitHub's answer could not be read".to_owned())?;
    let mut best: Option<(Stamp, Release)> = None;
    let mut error = None;
    let mut read = 0;
    for entry in listed {
        if entry.draft || (channel == Channel::Stable && entry.prerelease) {
            continue;
        }
        let asset = |name: &str| {
            let a = entry.assets.iter().find(|a| a.name == name)?;
            allowed(&a.browser_download_url, feed).then_some(a.browser_download_url.as_str())
        };
        let (Some(manifest), Some(signature)) = (asset(MANIFEST), asset(SIGNATURE)) else {
            continue;
        };
        let found = fetch
            .get(manifest)
            .and_then(|m| verify(&m, &fetch.get(signature)?, key_hex))
            // A nightly's manifest attached to a full release, or the reverse, is a publishing mistake.
            .and_then(|r| match (r.channel == Channel::Stable) != entry.prerelease {
                true => Ok(r),
                false => Err("the update manifest is for another channel".to_owned()),
            });
        match found {
            Ok(mut release) => {
                release.notes = entry.html_url.clone();
                release.files.retain(|_, p| match asset(&p.name) {
                    Some(url) => {
                        p.url = url.to_owned();
                        true
                    }
                    None => false,
                });
                if let Some(stamp) = release.stamp()
                    && best.as_ref().is_none_or(|(b, _)| stamp > *b)
                {
                    best = Some((stamp, release));
                }
                read += 1;
                if read >= READ {
                    break;
                }
            }
            Err(e) => error = Some(e),
        }
    }
    match (best, error) {
        (Some((_, r)), _) => Ok(Some(r)),
        (None, Some(e)) => Err(e),
        (None, None) => Ok(None),
    }
}

#[cfg(test)]
pub mod tests {
    use std::collections::HashMap;

    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

    use super::*;

    pub struct Signer(Ed25519KeyPair);

    impl Signer {
        pub fn new() -> Signer {
            Signer(Ed25519KeyPair::generate().unwrap())
        }
        pub fn key(&self) -> String {
            self.0
                .public_key()
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        }
        pub fn sign(&self, m: &[u8]) -> Vec<u8> {
            self.0.sign(m).as_ref().to_vec()
        }
    }

    struct Web(HashMap<String, Vec<u8>>);

    impl Fetch for Web {
        fn get(&self, url: &str) -> Result<Vec<u8>, String> {
            self.0.get(url).cloned().ok_or_else(|| "no such page".into())
        }
    }

    fn manifest(channel: &str, version: &str, build: u64) -> String {
        format!(
            r#"{{"format":1,"channel":"{channel}","version":"{version}","build":{build},"files":{{"run":{{"name":"adam.run","size":3,"sha256":"{}"}}}}}}"#,
            "ab".repeat(32)
        )
    }

    /// A feed of releases: (tag, prerelease, draft, manifest or none, who signs it).
    fn web(list: &[(&str, bool, bool, Option<String>, &Signer)]) -> Web {
        let mut pages = HashMap::new();
        let mut releases = Vec::new();
        for (tag, pre, draft, m, signer) in list {
            let mut assets = vec!["adam.run"];
            if let Some(m) = m {
                assets.extend([MANIFEST, SIGNATURE]);
                pages.insert(format!("https://github.com/{tag}/{MANIFEST}"), m.clone().into_bytes());
                pages.insert(
                    format!("https://github.com/{tag}/{SIGNATURE}"),
                    signer.sign(m.as_bytes()),
                );
            }
            let assets: Vec<_> = assets
                .iter()
                .map(
                    |a| serde_json::json!({"name": a, "browser_download_url": format!("https://github.com/{tag}/{a}")}),
                )
                .collect();
            releases.push(serde_json::json!({"tag_name": tag, "prerelease": pre, "draft": draft, "html_url": tag, "assets": assets}));
        }
        pages.insert(FEED.to_owned(), serde_json::to_vec(&releases).unwrap());
        Web(pages)
    }

    #[test]
    fn the_highest_signed_release_of_the_channel_is_offered() {
        let k = Signer::new();
        let w = web(&[
            ("v1.6.0", false, false, None, &k),
            ("draft", true, true, Some(manifest("nightly", "9.0.0", 99)), &k),
            ("n2", true, false, Some(manifest("nightly", "0.2.2", 3)), &k),
            ("n1", true, false, Some(manifest("nightly", "0.2.1", 2)), &k),
            ("s", false, false, Some(manifest("stable", "0.2.1", 1)), &k),
        ]);
        let nightly = check(&w, FEED, Channel::Nightly, &k.key()).unwrap().unwrap();
        assert_eq!((nightly.version.as_str(), nightly.build), ("0.2.2", 3));
        assert_eq!(nightly.files["run"].url, "https://github.com/n2/adam.run");
        assert_eq!(nightly.notes, "n2");
        let stable = check(&w, FEED, Channel::Stable, &k.key()).unwrap().unwrap();
        assert_eq!((stable.version.as_str(), stable.channel), ("0.2.1", Channel::Stable));
    }

    #[test]
    fn a_release_without_a_manifest_is_not_one() {
        let k = Signer::new();
        let w = web(&[("v1.6.0", false, false, None, &k)]);
        assert_eq!(check(&w, FEED, Channel::Stable, &k.key()), Ok(None));
    }

    #[test]
    fn a_wrong_key_an_altered_manifest_or_the_wrong_channel_is_refused() {
        let (k, other) = (Signer::new(), Signer::new());
        let forged = web(&[("n", true, false, Some(manifest("nightly", "9.0.0", 9)), &other)]);
        assert!(check(&forged, FEED, Channel::Nightly, &k.key()).is_err());
        let m = manifest("nightly", "0.2.1", 2);
        let sig = k.sign(m.as_bytes());
        assert!(verify(m.as_bytes(), &sig, &k.key()).is_ok());
        assert!(verify(m.replace("0.2.1", "9.2.1").as_bytes(), &sig, &k.key()).is_err());
        assert!(verify(m.as_bytes(), &sig, "").is_err());
        let wrong = web(&[("s", false, false, Some(manifest("nightly", "0.3.0", 4)), &k)]);
        assert!(check(&wrong, FEED, Channel::Stable, &k.key()).is_err());
        // A good release still wins over a broken one.
        let mixed = web(&[
            ("n2", true, false, Some(manifest("nightly", "9.0.0", 9)), &other),
            ("n1", true, false, Some(manifest("nightly", "0.2.1", 2)), &k),
        ]);
        assert_eq!(
            check(&mixed, FEED, Channel::Nightly, &k.key())
                .unwrap()
                .unwrap()
                .version,
            "0.2.1"
        );
    }

    #[test]
    fn file_names_cannot_be_paths() {
        let k = Signer::new();
        for bad in ["../adam.run", "a/b", ".hidden", "c:x", ""] {
            let m = manifest("nightly", "0.2.1", 2).replace("adam.run", bad);
            assert!(verify(m.as_bytes(), &k.sign(m.as_bytes()), &k.key()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_manifest_signed_by_the_release_script_is_read() {
        // The script signs with OpenSSL: the same Ed25519 signature this verifies.
        let dir = tempfile::tempdir().unwrap();
        let path = |n: &str| dir.path().join(n);
        let run = |args: &[&str]| {
            std::process::Command::new("openssl")
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
        };
        if run(&[
            "genpkey",
            "-algorithm",
            "ed25519",
            "-out",
            path("k.pem").to_str().unwrap(),
        ])
        .is_none()
        {
            return; // no OpenSSL with Ed25519 here
        }
        let m = manifest("nightly", "0.2.1", 2);
        std::fs::write(path("m"), &m).unwrap();
        let der = run(&[
            "pkey",
            "-in",
            path("k.pem").to_str().unwrap(),
            "-pubout",
            "-outform",
            "DER",
        ])
        .unwrap()
        .stdout;
        let key: String = der[der.len() - 32..].iter().map(|b| format!("{b:02x}")).collect();
        let sig = run(&[
            "pkeyutl",
            "-sign",
            "-rawin",
            "-inkey",
            path("k.pem").to_str().unwrap(),
            "-in",
            path("m").to_str().unwrap(),
        ])
        .unwrap()
        .stdout;
        assert!(verify(m.as_bytes(), &sig, &key).is_ok());
    }
}
