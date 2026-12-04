//! `config.yaml` (port of `utils/config` and `loadConfig` in `cmd/main.go`).
//!
//! The file is read from the working directory. A missing or unparseable file means the built-in
//! defaults; a parseable one is used as written, with only `storefront` checked.

use std::path::Path;

use serde::Deserialize;

/// Every key the Go `ConfigSet` knows. Unknown keys are ignored and absent ones are zero values,
/// as with `yaml.Unmarshal`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ConfigSet {
    #[serde(rename = "storefront")]
    pub storefront: String,
    #[serde(rename = "media-user-token")]
    pub media_user_token: String,
    #[serde(rename = "authorization-token")]
    pub authorization_token: String,
    #[serde(rename = "language")]
    pub language: String,
    #[serde(rename = "save-lrc-file")]
    pub save_lrc_file: bool,
    #[serde(rename = "lrc-type")]
    pub lrc_type: String,
    #[serde(rename = "lrc-format")]
    pub lrc_format: String,
    #[serde(rename = "save-animated-artwork")]
    pub save_animated_artwork: bool,
    #[serde(rename = "emby-animated-artwork")]
    pub emby_animated_artwork: bool,
    #[serde(rename = "embed-lrc")]
    pub embed_lrc: bool,
    #[serde(rename = "embed-cover")]
    pub embed_cover: bool,
    #[serde(rename = "save-artist-cover")]
    pub save_artist_cover: bool,
    #[serde(rename = "cover-size")]
    pub cover_size: String,
    #[serde(rename = "cover-format")]
    pub cover_format: String,
    #[serde(rename = "tag-sort-order")]
    pub tag_sort_order: bool,
    #[serde(rename = "tag-itunes-id")]
    pub tag_itunes_id: bool,
    #[serde(rename = "alac-save-folder")]
    pub alac_save_folder: String,
    #[serde(rename = "atmos-save-folder")]
    pub atmos_save_folder: String,
    #[serde(rename = "aac-save-folder")]
    pub aac_save_folder: String,
    #[serde(rename = "mv-save-folder")]
    pub mv_save_folder: String,
    #[serde(rename = "alac-stream-folder")]
    pub alac_stream_folder: String,
    #[serde(rename = "atmos-stream-folder")]
    pub atmos_stream_folder: String,
    #[serde(rename = "aac-stream-folder")]
    pub aac_stream_folder: String,
    #[serde(rename = "album-folder-format")]
    pub album_folder_format: String,
    #[serde(rename = "playlist-folder-format")]
    pub playlist_folder_format: String,
    #[serde(rename = "artist-folder-format")]
    pub artist_folder_format: String,
    #[serde(rename = "song-file-format")]
    pub song_file_format: String,
    #[serde(rename = "explicit-choice")]
    pub explicit_choice: String,
    #[serde(rename = "clean-choice")]
    pub clean_choice: String,
    #[serde(rename = "apple-master-choice")]
    pub apple_master_choice: String,
    #[serde(rename = "max-memory-limit")]
    pub max_memory_limit: i64,
    #[serde(rename = "drm-binary-path")]
    pub drm_binary_path: String,
    #[serde(rename = "drm-base-dir")]
    pub drm_base_dir: String,
    #[serde(rename = "get-m3u8-mode")]
    pub get_m3u8_mode: String,
    #[serde(rename = "get-m3u8-from-device")]
    pub get_m3u8_from_device: bool,
    #[serde(rename = "aac-type")]
    pub aac_type: String,
    #[serde(rename = "alac-max")]
    pub alac_max: i64,
    #[serde(rename = "atmos-max")]
    pub atmos_max: i64,
    #[serde(rename = "limit-max")]
    pub limit_max: i64,
    #[serde(rename = "use-songinfo-for-playlist")]
    pub use_song_info_for_playlist: bool,
    #[serde(rename = "dl-albumcover-for-playlist")]
    pub dl_albumcover_for_playlist: bool,
    #[serde(rename = "mv-audio-type")]
    pub mv_audio_type: String,
    #[serde(rename = "mv-max")]
    pub mv_max: i64,
    #[serde(rename = "convert-after-download")]
    pub convert_after_download: bool,
    #[serde(rename = "convert-format")]
    pub convert_format: String,
    #[serde(rename = "convert-keep-original")]
    pub convert_keep_original: bool,
    #[serde(rename = "convert-skip-if-source-matches")]
    pub convert_skip_if_source_match: bool,
    #[serde(rename = "ffmpeg-path")]
    pub ffmpeg_path: String,
    #[serde(rename = "convert-extra-args")]
    pub convert_extra_args: String,
    #[serde(rename = "convert-with-metadata")]
    pub convert_with_metadata: bool,
    #[serde(rename = "convert-warn-lossy-to-lossless")]
    pub convert_warn_lossy_to_lossless: bool,
    #[serde(rename = "convert-skip-lossy-to-lossless")]
    pub convert_skip_lossy_to_lossless: bool,
    #[serde(rename = "convert-check-bad-alac")]
    pub convert_check_bad_alac: bool,
    #[serde(rename = "convert-delete-bad-alac")]
    pub convert_delete_bad_alac: bool,
    #[serde(rename = "alac-fix")]
    pub alac_fix: bool,
    #[serde(rename = "exit-on-error")]
    pub exit_on_error: bool,
    #[serde(rename = "export-throttle-floor-kbps")]
    pub export_throttle_floor_kbps: i64,
    #[serde(rename = "stream-cache-size")]
    pub stream_cache_size: i64,
}

impl ConfigSet {
    /// The settings used when `config.yaml` cannot be read or parsed (the block in Go's `main`).
    pub fn defaults() -> ConfigSet {
        let s = |v: &str| v.to_owned();
        ConfigSet {
            storefront: s("us"),
            language: s("en-US"),
            alac_save_folder: s("AM-DL downloads"),
            aac_save_folder: s("AM-DL-AAC downloads"),
            atmos_save_folder: s("AM-DL-Atmos downloads"),
            mv_save_folder: s("AM-DL-MV downloads"),
            alac_stream_folder: s("AM-Stream-ALAC"),
            aac_stream_folder: s("AM-Stream-AAC"),
            atmos_stream_folder: s("AM-Stream-Atmos"),
            aac_type: s("aac-lc"),
            alac_max: 192000,
            atmos_max: 2768,
            limit_max: 2000,
            max_memory_limit: 4096,
            cover_size: s("5000x5000"),
            cover_format: s("original"),
            lrc_type: s("lyrics"),
            lrc_format: s("lrc"),
            embed_cover: true,
            embed_lrc: true,
            get_m3u8_mode: s("hires"),
            get_m3u8_from_device: true,
            mv_audio_type: s("atmos"),
            mv_max: 2160,
            album_folder_format: s("{AlbumName}"),
            // "SongNumer" is Go's spelling and part of the template language; do not correct it.
            song_file_format: s("{SongNumer}. {SongName}"),
            playlist_folder_format: s("{PlaylistName}"),
            artist_folder_format: s("{UrlArtistName}"),
            explicit_choice: s("[E]"),
            clean_choice: s("[C]"),
            apple_master_choice: s("[M]"),
            ffmpeg_path: s("ffmpeg"),
            stream_cache_size: 500,
            ..ConfigSet::default()
        }
    }

    /// Parses YAML text; a storefront that is not exactly two characters becomes "us".
    pub fn parse(text: &str) -> Result<ConfigSet, serde_yaml_ng::Error> {
        let mut c: ConfigSet = if text.trim().is_empty() {
            ConfigSet::default()
        } else {
            serde_yaml_ng::from_str(text)?
        };
        if c.storefront.len() != 2 {
            c.storefront = "us".to_owned();
        }
        Ok(c)
    }

    /// Reads `path`. On any failure the error is returned so the caller can log it and fall back to
    /// [`ConfigSet::defaults`], as Go's `main` does.
    pub fn load(path: &Path) -> Result<ConfigSet, String> {
        let data = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        ConfigSet::parse(&data).map_err(|e| e.to_string())
    }

    /// Go's startup behaviour: the file if it loads, else the defaults (the error is returned for logging).
    pub fn load_or_defaults(path: &Path) -> (ConfigSet, Option<String>) {
        match ConfigSet::load(path) {
            Ok(c) => (c, None),
            Err(e) => (ConfigSet::defaults(), Some(e)),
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
    fn storefront_must_be_two_characters() {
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
    fn a_type_error_is_an_error() {
        assert!(ConfigSet::parse("alac-max: loud\n").is_err());
        assert!(ConfigSet::parse("storefront: [a, b\n").is_err());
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
}
