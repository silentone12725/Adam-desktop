package library

import (
	"context"
	"fmt"
	"net/http"
	"strings"

	"engine/internal/safehttp"

	"github.com/go-resty/resty/v2"
)

const pageLimit = 100

// apiBase is a variable only so a test can point the client at a local server; nothing else assigns it.
var apiBase = "https://amp-api.music.apple.com"

// userTokenHeader carries the Media User Token. safehttp strips Authorization, Cookie and the other Apple
// token headers on a cross-host redirect, but this client's header name is not in its list.
const userTokenHeader = "Music-User-Token"

// followRedirect applies the engine-wide redirect policy and also keeps this client's own token header on the
// host it was meant for.
func followRedirect(req *http.Request, via []*http.Request) error {
	if err := safehttp.CheckRedirect(req, via); err != nil {
		return err
	}
	if req.URL.Host != via[0].URL.Host {
		req.Header.Del(userTokenHeader)
	}
	return nil
}

// FetchPlaylistTracksOnce fetches one playlist's track list directly from the
// Apple Music API without a full sync. Used as a live fallback when a
// cross-playlist click arrives before the cache is populated.
func FetchPlaylistTracksOnce(ctx context.Context, token, mut, playlistID string) ([]PlaylistTrack, error) {
	c := resty.New().
		SetBaseURL(apiBase).
		SetHeader("Authorization", "Bearer "+token).
		SetHeader(userTokenHeader, mut).
		SetRedirectPolicy(resty.RedirectPolicyFunc(followRedirect))
	return fetchPlaylistTracks(ctx, c, playlistID)
}

// ── Apple Music API types (used by IngestPayload and FetchPlaylistTracksOnce) ─

type amResponse struct {
	Data []amItem `json:"data"`
	Next string   `json:"next"`
}

type amRelationships struct {
	Albums struct {
		Data []struct {
			ID string `json:"id"`
		} `json:"data"`
	} `json:"albums"`
	Catalog struct {
		Data []struct {
			ID string `json:"id"`
		} `json:"data"`
	} `json:"catalog"`
}

type amItem struct {
	ID            string          `json:"id"`
	Type          string          `json:"type"`
	Attributes    amAttributes    `json:"attributes"`
	Relationships amRelationships `json:"relationships"`
}

type amAttributes struct {
	Name             string       `json:"name"`
	ArtistName       string       `json:"artistName"`
	AlbumName        string       `json:"albumName"`
	DurationInMillis int          `json:"durationInMillis"`
	TrackCount       int          `json:"trackCount"`
	TrackNumber      int          `json:"trackNumber"`
	DiscNumber       int          `json:"discNumber"`
	PlayParams       amPlayParams `json:"playParams"`
}

type amPlayParams struct {
	ID        string `json:"id"`
	Kind      string `json:"kind"`
	IsLibrary bool   `json:"isLibrary"`
	CatalogID string `json:"catalogId"`
}

// maxPlaylistPages bounds pagination: 100 tracks/page covers far more than any real playlist.
const maxPlaylistPages = 1000

func fetchPlaylistTracks(ctx context.Context, c *resty.Client, playlistID string) ([]PlaylistTrack, error) {
	var all []PlaylistTrack
	path := fmt.Sprintf("/v1/me/library/playlists/%s/tracks", playlistID)
	params := map[string]string{"limit": fmt.Sprintf("%d", pageLimit)}
	seen := map[string]struct{}{}
	for pages := 0; path != ""; pages++ {
		// A server that repeats a cursor, or never ends, must not spin forever.
		if _, dup := seen[path]; dup || pages >= maxPlaylistPages {
			return nil, fmt.Errorf("playlist pagination did not terminate (page %d)", pages)
		}
		seen[path] = struct{}{}
		var resp amResponse
		r, err := c.R().SetContext(ctx).SetQueryParams(params).SetResult(&resp).Get(path)
		if err != nil {
			return nil, err
		}
		if r.IsError() {
			return nil, fmt.Errorf("API %s: %s", path, r.Status())
		}
		for _, item := range resp.Data {
			t := PlaylistTrack{
				LibraryID: item.ID,
				CatalogID: item.Attributes.PlayParams.CatalogID,
			}
			if t.CatalogID == "" {
				t.CatalogID = item.Attributes.PlayParams.ID
			}
			all = append(all, t)
		}
		// Apple's next URL omits the limit param on page 2+; re-attach it.
		if resp.Next != "" && !strings.Contains(resp.Next, "limit=") {
			path = resp.Next + fmt.Sprintf("&limit=%d", pageLimit)
		} else {
			path = resp.Next
		}
		params = nil
		// It is joined to the API's address: an absolute URL would send the tokens to whatever host it names.
		if path != "" && !strings.HasPrefix(path, "/") {
			return nil, fmt.Errorf("API: the next page is not a path")
		}
	}
	return all, nil
}
