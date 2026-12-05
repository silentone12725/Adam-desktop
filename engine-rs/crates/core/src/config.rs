//! `config.yaml` (port of `utils/config` and `loadConfig` in `cmd/main.go`).
//!
//! The file is read from the working directory and decoded with yaml.v2's rules (see [`crate::yaml_v2`]).
//! A missing or unparseable file means the built-in defaults, a parseable one is used as written with
//! only `storefront` checked, and, as in Go, a file with type errors keeps every field that did decode
//! and has the defaults laid over it.

use std::path::Path;

use crate::yaml_v2::{self, Node, set_bool, set_int, set_string};

/// Every key the Go `ConfigSet` knows. Unknown keys are ignored and absent ones are zero values.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigSet {
    pub storefront: String,
    pub media_user_token: String,
    pub authorization_token: String,
    pub language: String,
    pub save_lrc_file: bool,
    pub lrc_type: String,
    pub lrc_format: String,
    pub save_animated_artwork: bool,
    pub emby_animated_artwork: bool,
    pub embed_lrc: bool,
    pub embed_cover: bool,
    pub save_artist_cover: bool,
    pub cover_size: String,
    pub cover_format: String,
    pub tag_sort_order: bool,
    pub tag_itunes_id: bool,
    pub alac_save_folder: String,
    pub atmos_save_folder: String,
    pub aac_save_folder: String,
    pub mv_save_folder: String,
    pub alac_stream_folder: String,
    pub atmos_stream_folder: String,
    pub aac_stream_folder: String,
    pub album_folder_format: String,
    pub playlist_folder_format: String,
    pub artist_folder_format: String,
    pub song_file_format: String,
    pub explicit_choice: String,
    pub clean_choice: String,
    pub apple_master_choice: String,
    pub max_memory_limit: i64,
    pub drm_binary_path: String,
    pub drm_base_dir: String,
    pub get_m3u8_mode: String,
    pub get_m3u8_from_device: bool,
    pub aac_type: String,
    pub alac_max: i64,
    pub atmos_max: i64,
    pub limit_max: i64,
    pub use_song_info_for_playlist: bool,
    pub dl_albumcover_for_playlist: bool,
    pub mv_audio_type: String,
    pub mv_max: i64,
    pub convert_after_download: bool,
    pub convert_format: String,
    pub convert_keep_original: bool,
    pub convert_skip_if_source_match: bool,
    pub ffmpeg_path: String,
    pub convert_extra_args: String,
    pub convert_with_metadata: bool,
    pub convert_warn_lossy_to_lossless: bool,
    pub convert_skip_lossy_to_lossless: bool,
    pub convert_check_bad_alac: bool,
    pub convert_delete_bad_alac: bool,
    pub alac_fix: bool,
    pub exit_on_error: bool,
    pub export_throttle_floor_kbps: i64,
    pub stream_cache_size: i64,
}

impl ConfigSet {
    /// Decodes one top-level entry; unknown keys are ignored.
    fn set_field(&mut self, key: &str, v: &Node) -> Result<(), String> {
        match key {
            "storefront" => set_string(&mut self.storefront, v),
            "media-user-token" => set_string(&mut self.media_user_token, v),
            "authorization-token" => set_string(&mut self.authorization_token, v),
            "language" => set_string(&mut self.language, v),
            "save-lrc-file" => set_bool(&mut self.save_lrc_file, v),
            "lrc-type" => set_string(&mut self.lrc_type, v),
            "lrc-format" => set_string(&mut self.lrc_format, v),
            "save-animated-artwork" => set_bool(&mut self.save_animated_artwork, v),
            "emby-animated-artwork" => set_bool(&mut self.emby_animated_artwork, v),
            "embed-lrc" => set_bool(&mut self.embed_lrc, v),
            "embed-cover" => set_bool(&mut self.embed_cover, v),
            "save-artist-cover" => set_bool(&mut self.save_artist_cover, v),
            "cover-size" => set_string(&mut self.cover_size, v),
            "cover-format" => set_string(&mut self.cover_format, v),
            "tag-sort-order" => set_bool(&mut self.tag_sort_order, v),
            "tag-itunes-id" => set_bool(&mut self.tag_itunes_id, v),
            "alac-save-folder" => set_string(&mut self.alac_save_folder, v),
            "atmos-save-folder" => set_string(&mut self.atmos_save_folder, v),
            "aac-save-folder" => set_string(&mut self.aac_save_folder, v),
            "mv-save-folder" => set_string(&mut self.mv_save_folder, v),
            "alac-stream-folder" => set_string(&mut self.alac_stream_folder, v),
            "atmos-stream-folder" => set_string(&mut self.atmos_stream_folder, v),
            "aac-stream-folder" => set_string(&mut self.aac_stream_folder, v),
            "album-folder-format" => set_string(&mut self.album_folder_format, v),
            "playlist-folder-format" => set_string(&mut self.playlist_folder_format, v),
            "artist-folder-format" => set_string(&mut self.artist_folder_format, v),
            "song-file-format" => set_string(&mut self.song_file_format, v),
            "explicit-choice" => set_string(&mut self.explicit_choice, v),
            "clean-choice" => set_string(&mut self.clean_choice, v),
            "apple-master-choice" => set_string(&mut self.apple_master_choice, v),
            "max-memory-limit" => set_int(&mut self.max_memory_limit, v),
            "drm-binary-path" => set_string(&mut self.drm_binary_path, v),
            "drm-base-dir" => set_string(&mut self.drm_base_dir, v),
            "get-m3u8-mode" => set_string(&mut self.get_m3u8_mode, v),
            "get-m3u8-from-device" => set_bool(&mut self.get_m3u8_from_device, v),
            "aac-type" => set_string(&mut self.aac_type, v),
            "alac-max" => set_int(&mut self.alac_max, v),
            "atmos-max" => set_int(&mut self.atmos_max, v),
            "limit-max" => set_int(&mut self.limit_max, v),
            "use-songinfo-for-playlist" => set_bool(&mut self.use_song_info_for_playlist, v),
            "dl-albumcover-for-playlist" => set_bool(&mut self.dl_albumcover_for_playlist, v),
            "mv-audio-type" => set_string(&mut self.mv_audio_type, v),
            "mv-max" => set_int(&mut self.mv_max, v),
            "convert-after-download" => set_bool(&mut self.convert_after_download, v),
            "convert-format" => set_string(&mut self.convert_format, v),
            "convert-keep-original" => set_bool(&mut self.convert_keep_original, v),
            "convert-skip-if-source-matches" => set_bool(&mut self.convert_skip_if_source_match, v),
            "ffmpeg-path" => set_string(&mut self.ffmpeg_path, v),
            "convert-extra-args" => set_string(&mut self.convert_extra_args, v),
            "convert-with-metadata" => set_bool(&mut self.convert_with_metadata, v),
            "convert-warn-lossy-to-lossless" => set_bool(&mut self.convert_warn_lossy_to_lossless, v),
            "convert-skip-lossy-to-lossless" => set_bool(&mut self.convert_skip_lossy_to_lossless, v),
            "convert-check-bad-alac" => set_bool(&mut self.convert_check_bad_alac, v),
            "convert-delete-bad-alac" => set_bool(&mut self.convert_delete_bad_alac, v),
            "alac-fix" => set_bool(&mut self.alac_fix, v),
            "exit-on-error" => set_bool(&mut self.exit_on_error, v),
            "export-throttle-floor-kbps" => set_int(&mut self.export_throttle_floor_kbps, v),
            "stream-cache-size" => set_int(&mut self.stream_cache_size, v),
            _ => Ok(()),
        }
    }

    /// Lays the defaults used when `config.yaml` cannot be read or parsed (the block in Go's `main`)
    /// over `self`. Fields the block does not name keep their value.
    fn apply_defaults(&mut self) {
        let s = |v: &str| v.to_owned();
        self.storefront = s("us");
        self.language = s("en-US");
        self.alac_save_folder = s("AM-DL downloads");
        self.aac_save_folder = s("AM-DL-AAC downloads");
        self.atmos_save_folder = s("AM-DL-Atmos downloads");
        self.mv_save_folder = s("AM-DL-MV downloads");
        self.alac_stream_folder = s("AM-Stream-ALAC");
        self.aac_stream_folder = s("AM-Stream-AAC");
        self.atmos_stream_folder = s("AM-Stream-Atmos");
        self.aac_type = s("aac-lc");
        self.alac_max = 192000;
        self.atmos_max = 2768;
        self.limit_max = 2000;
        self.max_memory_limit = 4096;
        self.cover_size = s("5000x5000");
        self.cover_format = s("original");
        self.lrc_type = s("lyrics");
        self.lrc_format = s("lrc");
        self.embed_cover = true;
        self.embed_lrc = true;
        self.get_m3u8_mode = s("hires");
        self.get_m3u8_from_device = true;
        self.mv_audio_type = s("atmos");
        self.mv_max = 2160;
        self.album_folder_format = s("{AlbumName}");
        // "SongNumer" is Go's spelling and part of the template language; do not correct it.
        self.song_file_format = s("{SongNumer}. {SongName}");
        self.playlist_folder_format = s("{PlaylistName}");
        self.artist_folder_format = s("{UrlArtistName}");
        self.explicit_choice = s("[E]");
        self.clean_choice = s("[C]");
        self.apple_master_choice = s("[M]");
        self.ffmpeg_path = s("ffmpeg");
        self.stream_cache_size = 500;
    }

    /// The settings used when `config.yaml` is missing.
    pub fn defaults() -> ConfigSet {
        let mut c = ConfigSet::default();
        c.apply_defaults();
        c
    }

    /// `yaml.Unmarshal` into a zero `ConfigSet`: the decoded config and the error, if any. A syntax
    /// error decodes nothing; type errors leave the fields that decoded.
    fn decode(text: &str) -> (ConfigSet, Option<String>) {
        let mut c = ConfigSet::default();
        let root = match yaml_v2::parse(text) {
            Ok(None) => return (c, None),
            Ok(Some(n)) => n,
            Err(e) => return (c, Some(e)),
        };
        let entries = match root {
            Node::Map(m) => m,
            Node::Scalar { value, plain: true }
                if matches!(yaml_v2::resolve_plain(&value), yaml_v2::Resolved::Null) =>
            {
                return (c, None);
            }
            _ => return (c, Some("cannot unmarshal the document into ConfigSet".into())),
        };
        let mut errors = Vec::new();
        for (k, v) in &entries {
            let mut key = String::new();
            if let Err(e) = set_string(&mut key, k) {
                errors.push(e);
                continue;
            }
            if let Err(e) = c.set_field(&key, v) {
                errors.push(format!("{key}: {e}"));
            }
        }
        let err = (!errors.is_empty()).then(|| errors.join("; "));
        (c, err)
    }

    /// Parses YAML text; a storefront that is not exactly two bytes becomes "us". Any decode error is an error.
    pub fn parse(text: &str) -> Result<ConfigSet, String> {
        let (mut c, err) = ConfigSet::decode(text);
        if let Some(e) = err {
            return Err(e);
        }
        if c.storefront.len() != 2 {
            c.storefront = "us".to_owned();
        }
        Ok(c)
    }

    /// Go's startup behaviour: the file if it loads, else the defaults laid over whatever decoded
    /// (the error is returned for logging).
    pub fn load_or_defaults(path: &Path) -> (ConfigSet, Option<String>) {
        let data = match std::fs::read(path) {
            Ok(d) => d,
            Err(e) => return (ConfigSet::defaults(), Some(e.to_string())),
        };
        let text = String::from_utf8_lossy(&data);
        let (mut c, err) = ConfigSet::decode(&text);
        match err {
            None => {
                if c.storefront.len() != 2 {
                    c.storefront = "us".to_owned();
                }
                (c, None)
            }
            Some(e) => {
                c.apply_defaults();
                (c, Some(e))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys_and_ignores_unknown_ones() {
        let c = ConfigSet::parse(
            "storefront: de\nmedia-user-token: abc\ndrm-base-dir: /x/drm\nalac-max: 96000\nexport-throttle-floor-kbps: 64\nsave-lrc-file: true\nnot-a-key: 1\n",
        )
        .unwrap();
        assert_eq!(c.storefront, "de");
        assert_eq!(c.media_user_token, "abc");
        assert_eq!(c.drm_base_dir, "/x/drm");
        assert_eq!(c.alac_max, 96000);
        assert_eq!(c.export_throttle_floor_kbps, 64);
        assert!(c.save_lrc_file);
        assert_eq!(c.language, "", "an absent key is a zero value, not a default");
    }

    #[test]
    fn storefront_must_be_two_bytes() {
        for sf in ["", "u", "usa"] {
            let c = ConfigSet::parse(&format!("storefront: \"{sf}\"\n")).unwrap();
            assert_eq!(c.storefront, "us", "{sf:?}");
        }
        assert_eq!(ConfigSet::parse("alac-max: 1\n").unwrap().storefront, "us");
    }

    #[test]
    fn empty_file_parses_with_the_us_storefront_only() {
        let c = ConfigSet::parse("").unwrap();
        assert_eq!(
            c,
            ConfigSet {
                storefront: "us".into(),
                ..ConfigSet::default()
            }
        );
    }

    #[test]
    fn a_type_error_is_an_error_but_keeps_what_decoded() {
        assert!(ConfigSet::parse("alac-max: loud\n").is_err());
        assert!(ConfigSet::parse("storefront: [a, b\n").is_err());
        let dir = std::env::temp_dir().join(format!("adam-config-partial-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.yaml");
        std::fs::write(
            &p,
            "drm-base-dir: /keep/me\nstorefront: de\nalac-max: loud\nexport-throttle-floor-kbps: 9\n",
        )
        .unwrap();
        let (c, err) = ConfigSet::load_or_defaults(&p);
        assert!(err.is_some());
        // Go: the type error leaves the fields that did decode, and the defaults block overwrites only its own.
        assert_eq!((c.drm_base_dir.as_str(), c.export_throttle_floor_kbps), ("/keep/me", 9));
        assert_eq!((c.storefront.as_str(), c.alac_max), ("us", 192000));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_file_falls_back_to_the_go_defaults() {
        let dir = std::env::temp_dir().join(format!("adam-config-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (c, err) = ConfigSet::load_or_defaults(&dir.join("config.yaml"));
        assert!(err.is_some());
        assert_eq!(c, ConfigSet::defaults());
        assert_eq!(c.song_file_format, "{SongNumer}. {SongName}");
        assert_eq!(
            (c.alac_max, c.atmos_max, c.mv_max, c.stream_cache_size),
            (192000, 2768, 2160, 500)
        );
        assert!(c.get_m3u8_from_device && c.embed_cover && c.embed_lrc);
        std::fs::write(dir.join("config.yaml"), "storefront: gb\n").unwrap();
        let (c, err) = ConfigSet::load_or_defaults(&dir.join("config.yaml"));
        assert_eq!((err, c.storefront.as_str(), c.alac_max), (None, "gb", 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Every case in the fixture the Go engine wrote with yaml.v2 (`engine/cmd/config_compat_test.go`).
    #[test]
    fn matches_yaml_v2_on_every_go_fixture_case() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/compat/config/cases.json");
        let cases: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let cases = cases.as_array().unwrap();
        assert!(cases.len() >= 20);
        for c in cases {
            let name = c["name"].as_str().unwrap();
            let got = ConfigSet::parse(c["input"].as_str().unwrap());
            if c["error"].as_bool().unwrap() {
                assert!(got.is_err(), "{name}: Go errors, Rust accepted {got:?}");
                continue;
            }
            let got = got.unwrap_or_else(|e| panic!("{name}: Go accepts, Rust errors: {e}"));
            assert_eq!(got.storefront, c["storefront"].as_str().unwrap(), "{name}: storefront");
            assert_eq!(got.alac_max, c["alac_max"].as_i64().unwrap(), "{name}: alac-max");
            assert_eq!(
                got.media_user_token,
                c["media_user_token"].as_str().unwrap(),
                "{name}: media-user-token"
            );
            assert_eq!(
                got.save_lrc_file,
                c["save_lrc_file"].as_bool().unwrap(),
                "{name}: save-lrc-file"
            );
            assert_eq!(
                got.drm_base_dir,
                c["drm_base_dir"].as_str().unwrap(),
                "{name}: drm-base-dir"
            );
            assert_eq!(
                got.export_throttle_floor_kbps,
                c["export_throttle_floor_kbps"].as_i64().unwrap(),
                "{name}: floor"
            );
        }
    }
}
