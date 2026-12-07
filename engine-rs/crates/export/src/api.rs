//! `apiseam.go`: the Apple API calls the export manager makes. A trait here, where Go has package variables, so a test
//! can answer them without a network.

use std::sync::Arc;

use anyhow::Result;
use bad_apple_ampapi::{AlbumResp, Api, LibraryPlaylistTrackResp, MusicVideoResp, PlaylistResp, SongResp};
use bad_apple_core::context::Context;
use bad_apple_lyrics::Lyrics;

pub trait ExportApi: Send + Sync {
    fn music_video(&self, ctx: &Context, sf: &str, id: &str, lang: &str, token: &str) -> Result<MusicVideoResp>;
    fn song(&self, ctx: &Context, sf: &str, id: &str, lang: &str, token: &str) -> Result<SongResp>;
    fn album(&self, ctx: &Context, sf: &str, id: &str, lang: &str, token: &str) -> Result<AlbumResp>;
    fn library_playlist_tracks(
        &self,
        ctx: &Context,
        id: &str,
        lang: &str,
        token: &str,
        mut_token: &str,
    ) -> Result<LibraryPlaylistTrackResp>;
    fn playlist(
        &self,
        ctx: &Context,
        sf: &str,
        id: &str,
        lang: &str,
        token: &str,
        mut_token: &str,
    ) -> Result<PlaylistResp>;
    #[allow(clippy::too_many_arguments)]
    fn lyrics(
        &self,
        ctx: &Context,
        sf: &str,
        id: &str,
        lrc_type: &str,
        lang: &str,
        lrc_format: &str,
        token: &str,
        mut_token: &str,
    ) -> Result<String>;
}

/// The real calls.
#[derive(Default)]
pub struct AppleApi {
    api: Api,
    lyrics: Lyrics,
}

impl AppleApi {
    pub fn shared() -> Arc<dyn ExportApi> {
        Arc::new(AppleApi::default())
    }
}

impl ExportApi for AppleApi {
    fn music_video(&self, ctx: &Context, sf: &str, id: &str, lang: &str, token: &str) -> Result<MusicVideoResp> {
        self.api.get_music_video_ctx(ctx, sf, id, lang, token)
    }

    fn song(&self, ctx: &Context, sf: &str, id: &str, lang: &str, token: &str) -> Result<SongResp> {
        self.api.get_song_ctx(ctx, sf, id, lang, token)
    }

    fn album(&self, ctx: &Context, sf: &str, id: &str, lang: &str, token: &str) -> Result<AlbumResp> {
        self.api.get_album_ctx(ctx, sf, id, lang, token)
    }

    fn library_playlist_tracks(
        &self,
        ctx: &Context,
        id: &str,
        lang: &str,
        token: &str,
        mut_token: &str,
    ) -> Result<LibraryPlaylistTrackResp> {
        self.api.get_library_playlist_tracks(ctx, id, lang, token, mut_token)
    }

    fn playlist(
        &self,
        ctx: &Context,
        sf: &str,
        id: &str,
        lang: &str,
        token: &str,
        mut_token: &str,
    ) -> Result<PlaylistResp> {
        self.api.get_playlist_ctx(ctx, sf, id, lang, token, mut_token)
    }

    fn lyrics(
        &self,
        ctx: &Context,
        sf: &str,
        id: &str,
        lrc_type: &str,
        lang: &str,
        lrc_format: &str,
        token: &str,
        mut_token: &str,
    ) -> Result<String> {
        self.lyrics
            .get_context(ctx, sf, id, lrc_type, lang, lrc_format, token, mut_token)
    }
}
