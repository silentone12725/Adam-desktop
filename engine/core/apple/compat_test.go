package apple

// Cross-engine fixture: ADAM_COMPAT_WRITE=<dir> go test ./core/apple -run TestCompatWrite writes
// <dir>/apple/{web,fmt}.jsonl.gz. web records the webplayback request the provider sends and what it makes of
// random and malformed replies; fmt records the log-line and duration helpers. The Rust port
// (engine-rs/crates/apple) must agree on every line.

import (
	"compress/gzip"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"math/rand"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"engine/core/hls"
)

func gzOut(t *testing.T, dir, name string) (*json.Encoder, func()) {
	t.Helper()
	if err := os.MkdirAll(filepath.Join(dir, "apple"), 0o755); err != nil {
		t.Fatal(err)
	}
	f, err := os.Create(filepath.Join(dir, "apple", name))
	if err != nil {
		t.Fatal(err)
	}
	gz, _ := gzip.NewWriterLevel(f, gzip.BestCompression)
	enc := json.NewEncoder(gz)
	enc.SetEscapeHTML(false)
	return enc, func() { gz.Close(); f.Close() }
}

func pick(r *rand.Rand, p []string) string { return p[r.Intn(len(p))] }

type webCase struct {
	ID         string            `json:"id"`
	Storefront string            `json:"storefront"`
	Token      string            `json:"token"`
	Mut        string            `json:"mut"`
	Status     int               `json:"status"`
	Raw        []byte            `json:"raw"`
	ReqBody    string            `json:"req_body"`
	ReqHeader  map[string]string `json:"req_header"`
	ReqURL     string            `json:"req_url"`
	URLOut     string            `json:"url_out"`
	URLErr     string            `json:"url_err"`
	Flavor     string            `json:"flavor"`
	AssetOut   string            `json:"asset_out"`
	AssetErr   string            `json:"asset_err"`
}

var webKeys = []string{"songList", "SONGLIST", "songlist", "assets", "Assets", "hls-playlist-url", "HLS-PLAYLIST-URL", "flavor", "Flavor", "URL", "url", "Url", "other", "id"}

func genWebValue(r *rand.Rand, depth int) string {
	switch k := r.Intn(12); {
	case k < 3 || depth > 3:
		return pick(r, []string{`"x"`, `"https://cdn/a.m3u8"`, `""`, `"28:ctrp256"`, `"éé"`})
	case k == 3:
		return pick(r, []string{"1", "1.5", "-2"})
	case k == 4:
		return pick(r, []string{"true", "false", "null"})
	case k < 7:
		var parts []string
		for i := 0; i < r.Intn(3); i++ {
			parts = append(parts, genWebValue(r, depth+1))
		}
		return "[" + strings.Join(parts, ",") + "]"
	default:
		var parts []string
		for i := 0; i < r.Intn(4); i++ {
			parts = append(parts, `"`+pick(r, webKeys)+`":`+genWebValue(r, depth+1))
		}
		return "{" + strings.Join(parts, ",") + "}"
	}
}

func genWebBody(r *rand.Rand) string {
	if r.Intn(6) == 0 {
		return genWebValue(r, 0)
	}
	asset := func() string {
		return fmt.Sprintf(`{"flavor":%s,"URL":%s}`, pick(r, []string{`"28:ctrp256"`, `"34:cbcp64"`, `"30:cbcp256"`, `"x"`, "1", "null"}), pick(r, []string{`"https://cdn/a.m3u8"`, `""`, "null", "2"}))
	}
	var as []string
	for i := 0; i < r.Intn(4); i++ {
		if r.Intn(15) == 0 {
			as = append(as, genWebValue(r, 2))
		} else {
			as = append(as, asset())
		}
	}
	entry := func() string {
		hls := pick(r, []string{`"https://cdn/master.m3u8"`, `""`, "null", "5", `["x"]`})
		return fmt.Sprintf(`{"hls-playlist-url":%s,"assets":[%s]}`, hls, strings.Join(as, ","))
	}
	var es []string
	for i := 0; i < r.Intn(3); i++ {
		if r.Intn(12) == 0 {
			es = append(es, genWebValue(r, 2))
		} else {
			es = append(es, entry())
		}
	}
	body := `{"songList":[` + strings.Join(es, ",") + `]}`
	if r.Intn(10) == 0 {
		body = strings.Replace(body, `"songList"`, pick(r, webKeys), 1)
	}
	switch r.Intn(14) {
	case 0:
		body = body[:r.Intn(len(body)+1)]
	case 1:
		body = `{"songList":` + genWebValue(r, 1) + `}`
	}
	return body
}

type fmtCase struct {
	Kind string   `json:"kind"`
	In   []string `json:"in"`
	Out  string   `json:"out"`
}

func TestCompatWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("set ADAM_COMPAT_WRITE to record the cross-engine fixture")
	}
	r := rand.New(rand.NewSource(20260107))

	enc, done := gzOut(t, dir, "web.jsonl.gz")
	for i := 0; i < 4000; i++ {
		c := webCase{
			ID:         pick(r, []string{"123", "1", "a\"b", "<x>&", "日本", "line\nbreak", ""}),
			Storefront: pick(r, []string{"us", "gb", "GB", "", "jp", "ß", "ǆ", "é"}),
			Token:      pick(r, []string{"tok", "t k"}),
			Mut:        pick(r, []string{"mut", ""}),
			Status:     pick2(r, []int{200, 200, 200, 200, 401, 503}),
			Flavor:     pick(r, []string{"28:ctrp256", "34:cbcp64", "30:cbcp256", "x"}),
		}
		c.Raw = []byte(genWebBody(r))
		prev := webplaybackClient
		webplaybackClient = &http.Client{Timeout: time.Second, Transport: roundTripFunc(func(rq *http.Request) (*http.Response, error) {
			b, _ := io.ReadAll(rq.Body)
			c.ReqBody, c.ReqURL = string(b), rq.URL.String()
			c.ReqHeader = map[string]string{}
			for k := range rq.Header {
				c.ReqHeader[k] = rq.Header.Get(k)
			}
			return &http.Response{StatusCode: c.Status, Status: fmt.Sprint(c.Status), Body: io.NopCloser(strings.NewReader(string(c.Raw))), Header: http.Header{}, Request: rq}, nil
		})}
		p := &appleMusicProvider{}
		u, err := p.webplaybackURL(context.Background(), c.ID, c.Storefront, c.Token, c.Mut)
		c.URLOut = u
		if err != nil {
			c.URLErr = err.Error()
		}
		a, err := p.webplaybackAssetURL(context.Background(), c.ID, c.Storefront, c.Token, c.Mut, AssetFlavor(c.Flavor))
		c.AssetOut = a
		if err != nil {
			c.AssetErr = err.Error()
		}
		webplaybackClient = prev
		enc.Encode(c)
	}
	done()

	enc, done = gzOut(t, dir, "fmt.jsonl.gz")
	for i := 0; i < 1500; i++ {
		var vs []hls.Variant
		for j := 0; j < r.Intn(8); j++ {
			res := pick(r, []string{"", "1920x1080", "3840x2160", "1280x720", "640x360", "x", "1x1"})
			vs = append(vs, hls.Variant{URL: fmt.Sprint("u", r.Intn(4)), Codecs: pick(r, []string{"avc1.640028,mp4a.40.2", "hvc1.2.4.L153", "avc1", "", ".x", "a.b.c"}), Resolution: res,
				VideoRange: pick(r, []string{"SDR", "PQ", ""}), HDCPLevel: pick(r, []string{"TYPE-0", "NONE", ""}), AllowedCPC: pick(r, []string{"", "com.apple.fps:SW,com.widevine.alpha:HW", "x:y"}), Bandwidth: uint32(r.Intn(40_000_000))})
		}
		enc.Encode(fmtCase{Kind: "describe", Out: describeVariants(vs), In: variantStrings(vs)})
		if len(vs) >= 2 {
			req := []int{0, 720, 1080, 2160, 4320}[r.Intn(5)]
			enc.Encode(fmtCase{Kind: "quality", In: append(variantStrings(vs[:2]), fmt.Sprint(req)), Out: qualityLine("42", req, vs[0], vs[1])})
		}
		var ds []float64
		for j := 0; j < r.Intn(6); j++ {
			ds = append(ds, []float64{9.5, 4.25, 0, -1, 0.0004, 3.0005, 1e6, 0.5}[r.Intn(8)])
		}
		b, _ := json.Marshal(ds)
		enc.Encode(fmtCase{Kind: "duration", In: []string{string(b)}, Out: fmt.Sprint(declaredDurationMs(ds))})
		tmpl := pick(r, []string{"https://img/{w}x{h}.jpg", "{w}{w}{h}", "none", "", "{W}{h}"})
		enc.Encode(fmtCase{Kind: "artwork", In: []string{tmpl, fmt.Sprint(r.Intn(2000))}, Out: fmtArtwork(tmpl, 500)})
		h := []int{0, 480, 720, 1080, 2160, 4320, -5}[r.Intn(7)]
		enc.Encode(fmtCase{Kind: "name", In: []string{fmt.Sprint(h)}, Out: qualityName(h)})
	}
	done()
}

func variantStrings(vs []hls.Variant) []string {
	b, _ := json.Marshal(vs)
	return []string{string(b)}
}

func pick2(r *rand.Rand, p []int) int { return p[r.Intn(len(p))] }
