package export

import (
	"context"
	"fmt"

	"engine/utils/ampapi"
)

// resolvedAttrs holds normalized track metadata populated from either the
// music-video or song catalog API response.
type resolvedAttrs struct {
	trackName, artistName, albumName string
	artworkURL, genreStr             string
	releaseDate, contentRating       string
	composerName, isrc               string
	audioTraits                      []string
	durationMs, trackNumber          int
	discNumber, trackTotal           int
	copyright, recordLabel, upc      string
	hasLyrics, isMastered            bool
}

// notFoundErr names what could not be loaded. The API answers an unknown id with an empty list and no error, and
// wrapping that nil with %w printed "%!w(<nil>)" in the message the user sees.
func notFoundErr(what string, err error) error {
	if err == nil {
		return fmt.Errorf("%s not found or has no tracks", what)
	}
	return fmt.Errorf("%s: %w", what, err)
}

// fetchVideoAttrs resolves track metadata from the music-video API.
func fetchVideoAttrs(ctx context.Context, sf, assetID, lang, token string, opts ExportOptions) (resolvedAttrs, error) {
	mv, err := ampapi.GetMusicVideoRespContext(ctx, sf, assetID, lang, token)
	if err != nil || len(mv.Data) == 0 {
		return resolvedAttrs{}, notFoundErr(fmt.Sprintf("music video %s in %s", assetID, sf), err)
	}
	a := mv.Data[0].Attributes
	ra := resolvedAttrs{
		trackName:     a.Name,
		artistName:    a.ArtistName,
		albumName:     a.AlbumName,
		artworkURL:    a.Artwork.URL,
		durationMs:    a.DurationInMillis,
		isrc:          a.Isrc,
		trackNumber:   a.TrackNumber,
		discNumber:    a.DiscNumber,
		releaseDate:   a.ReleaseDate,
		contentRating: a.ContentRating,
		hasLyrics:     opts.EmbedLyrics || opts.SaveLrcSidecar,
	}
	if len(a.GenreNames) > 0 {
		ra.genreStr = a.GenreNames[0]
	}
	if len(mv.Data[0].Relationships.Albums.Data) > 0 {
		al := mv.Data[0].Relationships.Albums.Data[0].Attributes
		ra.trackTotal = al.TrackCount
		ra.copyright = al.Copyright
		ra.recordLabel = al.RecordLabel
		ra.upc = al.Upc
	}
	return ra, nil
}

// fetchSongAttrsOrExpand resolves song metadata, or expands an album/single
// into per-track jobs. Returns (attrs, true, nil) when the asset was expanded
// (caller should return immediately), (attrs, false, nil) on success,
// or (zero, false, err) on failure.
func (m *Manager) fetchSongAttrsOrExpand(ctx context.Context, sf string, req ExportRequest, job *ExportJob, lang string) (resolvedAttrs, bool, error) {
	song, err := ampapi.GetSongRespContext(ctx, sf, req.AssetID, lang, req.Token)
	if err != nil || len(song.Data) == 0 {
		album, aerr := ampapi.GetAlbumRespContext(ctx, sf, req.AssetID, lang, req.Token)
		if aerr == nil && len(album.Data) > 0 && len(album.Data[0].Relationships.Tracks.Data) > 0 {
			for _, track := range album.Data[0].Relationships.Tracks.Data {
				if track.Type != "songs" && track.Type != "music-videos" {
					continue
				}
				trackReq := req
				trackReq.AssetID = track.ID
				if track.Type == "music-videos" {
					trackReq.Capabilities.Video = true
				}
				m.Enqueue(trackReq) //nolint:errcheck
			}
			m.mu.Lock()
			delete(m.jobs, job.ID)
			delete(m.requests, job.ID)
			m.mu.Unlock()
			return resolvedAttrs{}, true, nil
		}
		return resolvedAttrs{}, false, notFoundErr(fmt.Sprintf("song %s in %s", req.AssetID, sf), err)
	}
	a := song.Data[0].Attributes
	ra := resolvedAttrs{
		trackName:     a.Name,
		artistName:    a.ArtistName,
		albumName:     a.AlbumName,
		artworkURL:    a.Artwork.URL,
		durationMs:    a.DurationInMillis,
		isrc:          a.Isrc,
		trackNumber:   a.TrackNumber,
		discNumber:    a.DiscNumber,
		releaseDate:   a.ReleaseDate,
		contentRating: a.ContentRating,
		composerName:  a.ComposerName,
		hasLyrics:     a.HasLyrics,
		audioTraits:   a.AudioTraits,
		isMastered:    a.IsMasteredForItunes || a.IsAppleDigitalMaster,
	}
	if len(a.GenreNames) > 0 {
		ra.genreStr = a.GenreNames[0]
	}
	if len(song.Data[0].Relationships.Albums.Data) > 0 {
		al := song.Data[0].Relationships.Albums.Data[0].Attributes
		ra.trackTotal = al.TrackCount
		ra.copyright = al.Copyright
		ra.recordLabel = al.RecordLabel
		ra.upc = al.Upc
	}
	return ra, false, nil
}

// deriveCodecExt returns codec label and file extension for the export capabilities.
func deriveCodecExt(cap ExportCapabilities, opts ExportOptions) (codec, ext string) {
	codec, ext = "aac", "m4a"
	switch {
	case cap.Video:
		codec, ext = "mv", "mp4"
	case cap.Atmos:
		codec = "atmos"
	case cap.Lossless:
		codec = "alac"
	}
	if opts.ConvertToFLAC && cap.Lossless && !cap.Video {
		ext = "flac"
	}
	return codec, ext
}

// deriveQuality returns the quality label for template and display use.
func deriveQuality(cap ExportCapabilities, audioTraits []string) string {
	switch {
	case cap.Video:
		return "MV"
	case cap.Atmos:
		return "Atmos"
	case cap.Lossless:
		// Only the tier that was asked for: a hi-res track exported with the cap on is plain Lossless.
		if cap.HiRes {
			for _, t := range audioTraits {
				if t == "hi-res-lossless" {
					return "Hi-Res Lossless"
				}
			}
		}
		return "Lossless"
	default:
		return "AAC"
	}
}

// bitrateForCapabilities returns a conservative bytes-per-millisecond estimate.
func bitrateForCapabilities(cap ExportCapabilities) int64 {
	switch {
	case cap.Video:
		return 8_000_000 / 8_000 // ~1 MB/s
	case cap.Atmos:
		return 768_000 / 8_000 // ~96 B/ms
	case cap.Lossless:
		return 1_500_000 / 8_000 // ~188 B/ms
	default:
		return 256_000 / 8_000 // ~32 B/ms
	}
}
