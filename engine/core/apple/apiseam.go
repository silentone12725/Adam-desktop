package apple

import "engine/utils/ampapi"

// The Apple catalog calls the provider makes. They are variables only so a test can answer them without a
// network; nothing outside _test.go files assigns them.
var (
	getToken          = ampapi.GetToken
	getSongResp       = ampapi.GetSongRespContext
	getMusicVideoResp = ampapi.GetMusicVideoRespContext
)
