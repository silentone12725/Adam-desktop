//! The files the system may hand to Bad Apple: each extension of `local::AUDIO` and `local::VIDEO` with its MIME types
//! (shared-mime-info's name first, then the older one some desktops still use). The desktop entries, the Windows
//! installer and the MSIX manifest carry copies of this; the tests below hold them to it.

pub const TYPES: [(&str, &[&str]); 29] = [
    ("flac", &["audio/flac"]),
    ("mp3", &["audio/mpeg"]),
    ("m4a", &["audio/mp4"]),
    ("m4b", &["audio/x-m4b"]),
    ("aac", &["audio/aac"]),
    ("ogg", &["audio/ogg", "audio/x-vorbis+ogg"]),
    ("oga", &["audio/ogg", "audio/x-vorbis+ogg"]),
    ("opus", &["audio/ogg", "audio/x-opus+ogg"]),
    ("wav", &["audio/vnd.wave", "audio/x-wav"]),
    ("aif", &["audio/x-aiff"]),
    ("aiff", &["audio/x-aiff"]),
    ("caf", &["audio/x-caf"]),
    ("wma", &["audio/x-ms-wma"]),
    ("wv", &["audio/x-wavpack"]),
    ("ape", &["audio/x-ape"]),
    ("tta", &["audio/x-tta"]),
    ("ac3", &["audio/ac3"]),
    ("mp4", &["video/mp4"]),
    ("m4v", &["video/mp4"]),
    ("mkv", &["video/matroska", "video/x-matroska"]),
    ("webm", &["video/webm"]),
    ("mov", &["video/quicktime"]),
    ("avi", &["video/vnd.avi", "video/x-msvideo"]),
    ("wmv", &["video/x-ms-wmv"]),
    ("mpg", &["video/mpeg"]),
    ("mpeg", &["video/mpeg"]),
    ("ts", &["video/mp2t"]),
    ("m2ts", &["video/mp2t"]),
    ("ogv", &["video/ogg"]),
];

/// Every MIME type once, in table order.
#[cfg_attr(windows, allow(dead_code))]
pub fn mime_types() -> Vec<&'static str> {
    let mut all: Vec<&str> = Vec::new();
    for m in TYPES.iter().flat_map(|t| t.1) {
        if !all.contains(m) {
            all.push(m);
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const NATIVE_DESKTOP: &str = include_str!("../../../flatpak/io.github.silentone12725.Adam.native.desktop");
    const MANIFEST: &str = include_str!("../../../flatpak/io.github.silentone12725.Adam.native.yml");
    const INSTALLER_SH: &str = include_str!("../../../scripts/installer-header.sh");
    const PACKAGE_SH: &str = include_str!("../../../scripts/package-native-linux.sh");
    const NSI: &str = include_str!("../../../scripts/native-installer.nsi");
    const MSIX: &str = include_str!("../../../scripts/msix-native-appxmanifest.xml");

    fn extensions() -> BTreeSet<&'static str> {
        TYPES.iter().map(|t| t.0).collect()
    }

    /// The media types of the `;`-ended list on the line starting with `key`.
    fn media<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
        let line = text.lines().find_map(|l| l.trim().strip_prefix(key)).expect(key);
        line.trim_matches('"')
            .split(';')
            .filter(|m| !m.is_empty() && !m.starts_with("x-scheme-handler/"))
            .collect()
    }

    #[test]
    fn the_table_covers_exactly_what_adam_opens() {
        let opens: BTreeSet<&str> = crate::local::AUDIO
            .iter()
            .chain(&crate::local::VIDEO)
            .copied()
            .collect();
        assert_eq!(extensions(), opens);
        assert_eq!(TYPES.len(), opens.len(), "an extension is listed twice");
    }

    #[test]
    fn the_linux_packages_declare_every_type_and_keep_the_links() {
        assert_eq!(media(NATIVE_DESKTOP, "MimeType="), mime_types());
        assert_eq!(media(INSTALLER_SH, "MEDIA_MIME="), mime_types());
        for s in crate::links::APPLE_SCHEMES.iter().chain(&["adam"]) {
            assert!(NATIVE_DESKTOP.contains(&format!("x-scheme-handler/{s};")), "{s}");
        }
        assert!(NATIVE_DESKTOP.contains("\nExec=adam %U\n"));
        let runtime = crate::links::desktop_file(std::path::Path::new("/opt/adam"), &[]);
        assert_eq!(media(&runtime, "MimeType="), mime_types());
        assert!(runtime.contains(" %U\n"));
        assert!(MANIFEST.contains("--filesystem=xdg-videos:ro"));
        assert!(MANIFEST.contains("path: io.github.silentone12725.Adam.native.desktop"));
        assert!(PACKAGE_SH.contains("$ID.native.desktop"));
    }

    #[test]
    fn the_windows_packages_offer_every_extension() {
        let nsi: BTreeSet<&str> = NSI
            .lines()
            .filter_map(|l| l.trim().strip_prefix("!insertmacro ${DO} \""))
            .map(|e| e.trim_end_matches('"'))
            .collect();
        assert_eq!(nsi, extensions());
        let msix: BTreeSet<&str> = MSIX
            .split("<uap:FileType>.")
            .skip(1)
            .filter_map(|s| s.split_once('<').map(|p| p.0))
            .collect();
        assert_eq!(msix, extensions());
    }

    /// What a desktop passes for `%U`: `file:` addresses (percent-encoded) or plain paths, several at once.
    #[test]
    fn file_addresses_and_paths_are_understood() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "a song.mp3",
            "Sigur R\u{f3}s - \u{65e5}\u{672c} #1 100%?.flac",
            "clip.MKV",
        ] {
            let file = dir.path().join(name);
            std::fs::write(&file, b"x").unwrap();
            let address = url::Url::from_file_path(&file).unwrap().to_string();
            assert!(!address.contains(' '), "{address}");
            for arg in [address.as_str(), file.to_str().unwrap()] {
                assert!(!crate::links::is_link(arg), "{arg}");
                assert_eq!(crate::local::file_argument(arg).as_ref(), Some(&file), "{arg}");
            }
        }
        assert_eq!(crate::local::file_argument("file:///no/such/file.mp3"), None);
        assert_eq!(crate::local::file_argument("https://example.com/a.mp3"), None);
    }
}
