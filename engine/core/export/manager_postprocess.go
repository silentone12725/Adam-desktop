package export

import (
	"context"
	"fmt"
	"log"
	"os"
	"path/filepath"
	"strings"

	"engine/utils/lyrics"
)

// fetchMVLyrics fetches TTML lyrics for a music video, embeds a subtitle track
// into tmpPath if possible, and returns the sidecar string in the requested format.
func fetchMVLyrics(ctx context.Context, sf, assetID, lang, token, mut, tmpPath string, opts ExportOptions) string {
	ttml, lerr := getLyrics(ctx, sf, assetID, opts.LrcType, lang, "ttml", token, mut)
	if lerr != nil || ttml == "" {
		return ""
	}
	srtStr, _ := lyrics.TtmlToSrt(ttml)
	if srtStr != "" {
		srtTmp := tmpPath + ".srt"
		if werr := os.WriteFile(srtTmp, []byte(srtStr), 0o644); werr == nil {
			ffPath := opts.FFmpegPath
			if ffPath == "" {
				ffPath = "ffmpeg"
			}
			if serr := addSubtitleTrack(ctx, ffPath, tmpPath, srtTmp); serr != nil {
				log.Printf("export %s: subtitle embed warning: %v", assetID, serr)
			}
			os.Remove(srtTmp)
		}
	}
	switch opts.LrcFormat {
	case "ttml":
		return ttml
	case "srt":
		return srtStr
	case "vtt":
		vtt, _ := lyrics.TtmlToVtt(ttml)
		return vtt
	default:
		lrc, _ := lyrics.TtmlToLrc(ttml)
		return lrc
	}
}

func (m *Manager) runPostProcess(ctx context.Context, req ExportRequest, job *ExportJob, meta TrackMeta, tmpPath, finalPath string) {
	defer func() {
		if r := recover(); r != nil {
			m.fail(job, fmt.Errorf("post-process panic: %v", r))
		}
	}()
	sf := req.Storefront
	if sf == "" {
		sf = "us"
	}
	lang := req.Language
	if lang == "" {
		lang = "en-US"
	}
	m.advance(job, PhaseTagging, 80)

	// ── Phase 5: Fetch lyrics if requested ───────────────────────────
	var lrcStr string
	if (req.Options.EmbedLyrics || req.Options.SaveLrcSidecar) && meta.HasLyrics {
		if req.Capabilities.Video {
			lrcStr = fetchMVLyrics(ctx, sf, req.AssetID, lang, req.Token, req.MUT, tmpPath, req.Options)
		} else {
			lrcStr, _ = getLyrics(ctx,
				sf, req.AssetID,
				req.Options.LrcType, lang, req.Options.LrcFormat,
				req.Token, req.MUT,
			)
		}
	}

	// ── Phase 6: Tag (metadata, artwork, lyrics) ──────────────────────
	if !req.Capabilities.Video {
		if err := TagFile(tmpPath, meta, TagOptions{
			Ctx:          ctx,
			EmbedArtwork: req.Options.EmbedArtwork,
			ArtworkSize:  req.Options.ArtworkSize,
			Lyrics:       lrcStr,
		}); err != nil {
			log.Printf("export %s: tag warning: %v", req.AssetID, err)
		}
	}

	// ── Phase 8: Format conversion (optional) ────────────────────────
	original := "" // the ALAC file kept beside the FLAC (keepOriginal)
	if req.Options.ConvertToFLAC && req.Capabilities.Lossless && !req.Capabilities.Video {
		source := tmpPath
		tmpPath, finalPath = convertFLAC(ctx, req, meta, tmpPath, finalPath)
		if req.Options.KeepOriginal && tmpPath != source {
			original = source
		}
	}
	if original != "" {
		defer os.Remove(original) //nolint:errcheck // gone already once it has been moved
	}

	// ── Phase 9: Move temp → final ────────────────────────────────────
	if ctx.Err() != nil { // cancelled during post-processing: leave nothing behind
		os.Remove(tmpPath) //nolint:errcheck
		m.fail(job, ctx.Err())
		return
	}
	m.advance(job, PhaseMoving, 96)
	// The folder was checked when the job was accepted, which may be long ago: a symlink put in
	// its place since must not carry the file outside the allowed folders.
	if err := m.checkOutputDir(filepath.Dir(finalPath)); err != nil {
		os.Remove(tmpPath) //nolint:errcheck
		m.fail(job, err)
		return
	}
	// The existence check in Phase 2 ran long ago and another job may have
	// produced the same file since, so the policy is enforced atomically here.
	dest, err := moveNoClobber(tmpPath, finalPath, req.Options.OverwritePolicy)
	if err != nil {
		os.Remove(tmpPath) //nolint:errcheck
		m.fail(job, fmt.Errorf("move to %s: %w", finalPath, err))
		return
	}
	finalPath = dest
	if original != "" {
		m4a := strings.TrimSuffix(finalPath, filepath.Ext(finalPath)) + ".m4a"
		if _, err := moveNoClobber(original, m4a, req.Options.OverwritePolicy); err != nil {
			log.Printf("export %s: could not keep the original: %v", req.AssetID, err)
		}
	}
	// The sidecar is written once the track has its final name, so it is named after it.
	if req.Options.SaveLrcSidecar && lrcStr != "" {
		writeLyricsSidecar(finalPath, req.Options.LrcFormat, lrcStr, req.Options.OverwritePolicy == "overwrite")
	}
	m.setOutput(job, finalPath)
	m.advance(job, PhaseDone, 100)
}

// writeLyricsSidecar puts the lyrics beside the track. Only lyric extensions are accepted, and an existing file is
// kept unless the job overwrites.
func writeLyricsSidecar(track, format, text string, overwrite bool) {
	switch format {
	case "lrc", "ttml", "srt", "vtt":
	default:
		format = "lrc"
	}
	flags := os.O_WRONLY | os.O_CREATE | os.O_EXCL
	if overwrite {
		flags = os.O_WRONLY | os.O_CREATE | os.O_TRUNC
	}
	f, err := os.OpenFile(strings.TrimSuffix(track, filepath.Ext(track))+"."+format, flags, 0o644)
	if err != nil {
		return
	}
	defer f.Close()
	_, _ = f.WriteString(text)
}

// expandCollection handles playlist and library-playlist expansion. Returns true
// when the job was a collection router (caller should return immediately).
func (m *Manager) expandCollection(ctx context.Context, req ExportRequest, job *ExportJob, sf, lang string) bool {
	if !req.Capabilities.Playlist {
		return false
	}
	if req.Capabilities.LibraryPlaylist {
		tracks, err := getLibraryPlaylistTracks(ctx, req.AssetID, lang, req.Token, req.MUT)
		if err != nil || len(tracks.Data) == 0 {
			m.fail(job, notFoundErr(fmt.Sprintf("library playlist %s", req.AssetID), err))
			return true
		}
		for _, track := range tracks.Data {
			catalogID := track.Attributes.PlayParams.CatalogId
			if catalogID == "" {
				continue
			}
			trackReq := req
			trackReq.AssetID = catalogID
			trackReq.Capabilities.Playlist = false
			trackReq.Capabilities.LibraryPlaylist = false
			if track.Type == "library-music-videos" {
				trackReq.Capabilities.Video = true
			}
			m.Enqueue(trackReq) //nolint:errcheck
		}
	} else {
		pl, err := getPlaylistResp(ctx, sf, req.AssetID, lang, req.Token, req.MUT)
		if err != nil || len(pl.Data) == 0 || len(pl.Data[0].Relationships.Tracks.Data) == 0 {
			m.fail(job, notFoundErr(fmt.Sprintf("playlist %s", req.AssetID), err))
			return true
		}
		for _, track := range pl.Data[0].Relationships.Tracks.Data {
			if track.Type != "songs" && track.Type != "music-videos" {
				continue
			}
			trackReq := req
			trackReq.AssetID = track.ID
			trackReq.Capabilities.Playlist = false
			if track.Type == "music-videos" {
				trackReq.Capabilities.Video = true
			}
			m.Enqueue(trackReq) //nolint:errcheck
		}
	}
	m.mu.Lock()
	delete(m.jobs, job.ID)
	delete(m.requests, job.ID)
	m.mu.Unlock()
	return true
}

// convertFLAC converts tmpPath (ALAC fMP4) to FLAC, returning the updated
// tmpPath and finalPath. Prefers VLC decode → ffmpeg tag; falls back to
// ffmpeg all-in-one.
func convertFLAC(ctx context.Context, req ExportRequest, meta TrackMeta, tmpPath, finalPath string) (string, string) {
	flacTmp := tmpPath + ".flac"
	ffpathFlac := req.Options.FFmpegPath
	if ffpathFlac == "" {
		ffpathFlac = "ffmpeg"
	}
	vlcBin, hasVLC := findVLC(req.Options.VLCPath)
	converted := false
	if hasVLC {
		rawFlac := flacTmp + ".raw.flac"
		if err := runVLCToFLAC(ctx, vlcBin, tmpPath, rawFlac); err != nil {
			log.Printf("export %s: vlc transcode failed: %v — trying ffmpeg", req.AssetID, err)
			os.Remove(rawFlac) //nolint:errcheck
		} else {
			artArg := downloadArtworkToTemp(ctx, req, meta, rawFlac)
			if tagErr := tagFLAC(ctx, ffpathFlac, rawFlac, artArg, flacTmp, meta); tagErr != nil {
				log.Printf("export %s: flac tag failed: %v — retrying without art", req.AssetID, tagErr)
				os.Remove(flacTmp) //nolint:errcheck
				if tagErr2 := tagFLAC(ctx, ffpathFlac, rawFlac, "", flacTmp, meta); tagErr2 != nil {
					log.Printf("export %s: flac tag failed (no art): %v — keeping raw", req.AssetID, tagErr2)
					if renErr := os.Rename(rawFlac, flacTmp); renErr != nil {
						os.Remove(rawFlac) //nolint:errcheck
					}
				} else {
					os.Remove(rawFlac) //nolint:errcheck
				}
			} else {
				os.Remove(rawFlac) //nolint:errcheck
			}
			if artArg != "" {
				os.Remove(artArg) //nolint:errcheck
			}
			if !req.Options.KeepOriginal {
				os.Remove(tmpPath) //nolint:errcheck
			}
			tmpPath = flacTmp
			converted = true
		}
	}
	if !converted {
		if err := runFFmpeg(ctx, ffpathFlac, tmpPath, "", flacTmp, meta); err != nil {
			log.Printf("export %s: flac conversion failed: %v — keeping .m4a", req.AssetID, err)
			os.Remove(flacTmp) //nolint:errcheck // ffmpeg -y may have left a partial file
			finalPath = strings.TrimSuffix(finalPath, ".flac") + ".m4a"
		} else {
			if !req.Options.KeepOriginal {
				os.Remove(tmpPath) //nolint:errcheck
			}
			tmpPath = flacTmp
		}
	}
	return tmpPath, finalPath
}

// downloadArtworkToTemp downloads artwork to a temp file alongside rawFlac and
// returns its path (empty string if skipped or failed).
func downloadArtworkToTemp(ctx context.Context, req ExportRequest, meta TrackMeta, rawFlac string) string {
	if !req.Options.EmbedArtwork || meta.ArtworkURL == "" {
		return ""
	}
	artTmp := rawFlac + ".art.jpg"
	artBytes, _, err := downloadArtworkBytes(ctx, meta.ArtworkURL, req.Options.ArtworkSize)
	if err != nil {
		return ""
	}
	if err := os.WriteFile(artTmp, artBytes, 0o644); err != nil {
		return ""
	}
	return artTmp
}
