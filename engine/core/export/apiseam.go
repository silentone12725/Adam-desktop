package export

import (
	"engine/utils/ampapi"
	"engine/utils/lyrics"
)

// The Apple API calls the export manager makes. They are variables only so a test can answer them without a
// network; nothing outside _test.go files assigns them.
var (
	getMusicVideoResp        = ampapi.GetMusicVideoRespContext
	getSongResp              = ampapi.GetSongRespContext
	getAlbumResp             = ampapi.GetAlbumRespContext
	getLibraryPlaylistTracks = ampapi.GetLibraryPlaylistTracksContext
	getPlaylistResp          = ampapi.GetPlaylistRespContext
	getLyrics                = lyrics.GetContext
)
