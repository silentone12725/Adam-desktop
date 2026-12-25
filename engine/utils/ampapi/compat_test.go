package ampapi

// Cross-engine fixture: ADAM_COMPAT_WRITE=<dir> go test ./utils/ampapi -run TestCompatWrite writes
// <dir>/ampapi/{decode,calls}.jsonl.gz. decode records what each response type makes of random documents
// (decoded, then marshalled again); calls records, for random arguments and scripted replies, the requests the
// fetchers send and what they return. The Rust port (engine-rs/crates/ampapi) must agree on every line.

import (
	"bytes"
	"compress/gzip"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"math/rand"
	"net/http"
	"os"
	"path/filepath"
	"reflect"
	"sort"
	"strings"
	"testing"
	"time"
)

var compatTypes = map[string]reflect.Type{}

func init() {
	for _, v := range []any{AlbumResp{}, SongResp{}, MusicVideoResp{}, PlaylistResp{}, TrackResp{}, LibraryPlaylistTrackResp{}, SearchResp{}} {
		t := reflect.TypeOf(v)
		compatTypes[t.Name()] = t
	}
}

var compatStrings = []string{"", "a", "Hello", "tok/en", "<b>&amp;</b>", "日本語", "a b", "emoji 🎵", "quote\"back\\slash", "line\nbreak\ttab", "https://x.test/a?b=c&d=e", "0", "-1", "\u0000nul"}

func genValue(r *rand.Rand, t reflect.Type, depth int) any {
	switch t.Kind() {
	case reflect.String:
		if r.Intn(25) == 0 {
			return r.Intn(100) // wrong type on purpose
		}
		return compatStrings[r.Intn(len(compatStrings))]
	case reflect.Int, reflect.Int64, reflect.Int32:
		switch r.Intn(30) {
		case 0:
			return 1.5
		case 1:
			return "7"
		case 2:
			return json.Number("9223372036854775807")
		case 3:
			return json.Number("-9223372036854775808")
		case 4:
			return json.Number("1e2")
		}
		return r.Intn(5000) - 100
	case reflect.Bool:
		if r.Intn(30) == 0 {
			return "true"
		}
		return r.Intn(2) == 0
	case reflect.Slice:
		switch r.Intn(6) {
		case 0:
			return nil
		case 1:
			return []any{}
		}
		n := 1 + r.Intn(3)
		if depth > 6 {
			n = 0
		}
		out := make([]any, n)
		for i := range out {
			if r.Intn(12) == 0 {
				continue // a null element
			}
			out[i] = genValue(r, t.Elem(), depth+1)
		}
		return out
	case reflect.Map:
		m := map[string]any{}
		for i := 0; i < r.Intn(3); i++ {
			m[compatStrings[r.Intn(len(compatStrings))]] = genValue(r, t.Elem(), depth+1)
		}
		return m
	case reflect.Interface:
		return []any{1, "x", nil, map[string]any{"k": true}}[r.Intn(4)]
	case reflect.Pointer:
		if r.Intn(4) == 0 {
			return nil
		}
		return genValue(r, t.Elem(), depth)
	case reflect.Struct:
		m := map[string]any{}
		for i := 0; i < t.NumField(); i++ {
			f := t.Field(i)
			name := strings.Split(f.Tag.Get("json"), ",")[0]
			switch r.Intn(8) {
			case 0: // missing
				continue
			case 1:
				m[name] = nil
				continue
			}
			if depth > 6 {
				continue
			}
			m[name] = genValue(r, f.Type, depth+1)
		}
		if r.Intn(4) == 0 {
			m["unknown"+fmt.Sprint(r.Intn(9))] = []any{1, 2}
		}
		return m
	}
	panic("unsupported kind " + t.Kind().String())
}

func gzWriter(t *testing.T, dir, name string) (*json.Encoder, func()) {
	t.Helper()
	if err := os.MkdirAll(filepath.Join(dir, "ampapi"), 0o755); err != nil {
		t.Fatal(err)
	}
	f, err := os.Create(filepath.Join(dir, "ampapi", name))
	if err != nil {
		t.Fatal(err)
	}
	gz, _ := gzip.NewWriterLevel(f, gzip.BestCompression)
	enc := json.NewEncoder(gz)
	enc.SetEscapeHTML(false)
	return enc, func() { gz.Close(); f.Close() }
}

type decodeCase struct {
	Type  string `json:"type"`
	Input string `json:"input"`
	Err   bool   `json:"err"`
	Out   string `json:"out"`
}

type reqRec struct {
	URL     string            `json:"url"`
	Headers map[string]string `json:"headers"`
}

type reply struct {
	Status int    `json:"status"`
	Body   string `json:"body"`
}

type callCase struct {
	Fn     string   `json:"fn"`
	Args   []string `json:"args"`
	Script []reply  `json:"script"`
	Reqs   []reqRec `json:"reqs"`
	Err    string   `json:"err"`
	Out    string   `json:"out"`
}

func TestCompatWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("set ADAM_COMPAT_WRITE to record the cross-engine fixture")
	}
	r := rand.New(rand.NewSource(20260105))

	enc, done := gzWriter(t, dir, "decode.jsonl.gz")
	var names []string
	for n := range compatTypes {
		names = append(names, n)
	}
	sort.Strings(names)
	for _, n := range names {
		for i := 0; i < 400; i++ {
			doc, _ := json.Marshal(genValue(r, compatTypes[n], 0))
			if r.Intn(40) == 0 {
				doc = doc[:r.Intn(len(doc)+1)] // truncated
			}
			if r.Intn(40) == 0 {
				doc = append(doc, []byte(` {"trailing":1}`)...)
			}
			v := reflect.New(compatTypes[n])
			c := decodeCase{Type: n, Input: string(doc)}
			if err := json.NewDecoder(bytes.NewReader(doc)).Decode(v.Interface()); err != nil {
				c.Err = true
			} else {
				out, _ := json.Marshal(v.Interface())
				c.Out = string(out)
			}
			enc.Encode(c)
		}
	}
	done()

	enc, done = gzWriter(t, dir, "calls.jsonl.gz")
	for i := 0; i < 3000; i++ {
		enc.Encode(recordCall(t, r))
	}
	done()
}

var callPool = []string{"us", "gb", "", "us/../x", "a b/c", "é", "日本", "x?y#z", "a;b,c", "%41", "1234567890", "p.AbC", "a+b=c&d"}
var langPool = []string{"en-US", "", "ja&x=1", "a b+c", "fr"}
var tokPool = []string{"tok", "", "t+/=", "a b"}
var nextPool = []string{"", "/more", "/more?offset=100", "/more?a=1&a=2;b&c=%zz&omit[resource]=zzz", "/m%20x?l=é", "/p3?include=tracks&extend=none"}

func pick(r *rand.Rand, p []string) string { return p[r.Intn(len(p))] }

func tokenScript(r *rand.Rand) []reply {
	const jwt = "eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJ4In0.c2ln-_="
	switch r.Intn(6) {
	case 0:
		return []reply{{200, "<html>no script</html>"}}
	case 1:
		return []reply{{200, `x /assets/index~abc.js y`}, {200, "no token here"}}
	case 2:
		return []reply{{200, `/assets/index~a/b.js /assets/index~z9.js`}, {200, "x" + jwt + "." + jwt}}
	}
	return []reply{{200, `<script src="/assets/index~abc123.js"></script>`}, {200, `var x=1;const t="` + jwt + `";`}}
}

func pageJSON(r *rand.Rand, ids string, withNext bool) string {
	next := ""
	if withNext {
		next = pick(r, nextPool)
	}
	return fmt.Sprintf(`{"next":%q,"data":[{"id":%q}]}`, next, ids)
}

func mainJSON(r *rand.Rand, kind string) string {
	switch r.Intn(9) {
	case 0:
		return `{"data":[]}`
	case 1:
		return `{"data":`
	case 2:
		return `null`
	case 3:
		return `{}`
	}
	next := pick(r, nextPool)
	return fmt.Sprintf(`{"data":[{"id":"1","type":%q,"relationships":{"tracks":{"next":%q,"data":[{"id":"t1"}]}}}]}`, kind, next)
}

func scriptFor(r *rand.Rand, fn string) []reply {
	status := func() int {
		if r.Intn(8) == 0 {
			return []int{401, 403, 404, 429, 500, 503}[r.Intn(6)]
		}
		return 200
	}
	var s []reply
	switch fn {
	case "library":
		for i := 0; i < 1+r.Intn(3); i++ {
			next := ""
			if i < 2 && r.Intn(2) == 0 {
				next = []string{"/v1/me/library/playlists/p.1/tracks?page=2", "https://amp-api.music.apple.com/x?y=1", ""}[r.Intn(3)]
			}
			body := fmt.Sprintf(`{"next":%q,"data":[{"id":"l%d","attributes":{"playParams":{"catalogId":"c%d","kind":"song"}}}]}`, next, i, i)
			if r.Intn(10) == 0 {
				body = `{"data":[]}`
			}
			if r.Intn(14) == 0 {
				body = "nope"
			}
			s = append(s, reply{status(), body})
		}
	case "recs":
		s = append(s, reply{status(), []string{`{"data":[{"id":"r"}],"extra":{"kept":true}}`, ``, `not json`}[r.Intn(3)]})
	case "pages":
		for i := 0; i < r.Intn(5); i++ {
			s = append(s, reply{status(), pageJSON(r, fmt.Sprintf("t%d", i), r.Intn(4) != 0)})
		}
		if len(s) == 0 {
			s = append(s, reply{200, pageJSON(r, "t0", false)})
		}
	default:
		kind := map[string]string{"album": "albums", "album_ctx": "albums", "song": "songs", "mv": "music-videos", "playlist": "playlists", "playlist_ctx": "playlists"}[fn]
		s = append(s, reply{status(), mainJSON(r, kind)})
		for i := 0; i < r.Intn(4); i++ {
			s = append(s, reply{status(), pageJSON(r, fmt.Sprintf("t%d", i+2), r.Intn(3) != 0)})
		}
	}
	return s
}

func recordCall(t *testing.T, r *rand.Rand) (recorded callCase) {
	fns := []string{"album", "album_ctx", "song", "mv", "playlist", "playlist_ctx", "library", "recs", "pages", "token"}
	c := callCase{Fn: fns[r.Intn(len(fns))]}
	sf, id, lang, tok, mut := pick(r, callPool), pick(r, callPool), pick(r, langPool), pick(r, tokPool), pick(r, []string{"", "mut", "m+u/t"})
	switch c.Fn {
	case "recs":
		kind := []string{"recommendations", "heavy-rotation", "recently-played", "bogus"}[r.Intn(4)]
		limit, off := []string{"0", "5", "-3", "50"}[r.Intn(4)], []string{"0", "10", "-1"}[r.Intn(3)]
		c.Args = []string{kind, tok, mut, pick(r, langPool), limit, off, pick(r, []string{"", "albums,playlists", "a b"})}
	case "library":
		c.Args = []string{id, lang, tok, mut}
	case "pages":
		c.Args = []string{pick(r, nextPool[1:]), tok, mut}
	case "token":
		c.Args = nil
	case "playlist_ctx":
		c.Args = []string{sf, id, lang, tok, mut}
	default:
		c.Args = []string{sf, id, lang, tok}
	}
	c.Script = scriptFor(r, c.Fn)
	needToken := (c.Fn == "token") || (tok == "" && c.Fn != "album_ctx" && c.Fn != "pages" && !(c.Fn == "recs" && c.Args[2] == "" && false))
	if needToken {
		c.Script = append(tokenScript(r), c.Script...)
	}

	idx := 0
	prev := apiClient
	prevBase, prevAMP := apiBase, AMPBaseURL
	apiClient = &http.Client{Timeout: time.Second, Transport: roundTripFunc(func(rq *http.Request) (*http.Response, error) {
		h := map[string]string{}
		for k := range rq.Header {
			h[k] = rq.Header.Get(k)
		}
		c.Reqs = append(c.Reqs, reqRec{URL: rq.URL.String(), Headers: h})
		rp := reply{500, "{}"}
		if idx < len(c.Script) {
			rp = c.Script[idx]
		}
		idx++
		return &http.Response{StatusCode: rp.Status, Status: fmt.Sprintf("%d %s", rp.Status, http.StatusText(rp.Status)), Body: io.NopCloser(strings.NewReader(rp.Body)), Header: http.Header{}, Request: rq}, nil
	})}
	defer func() { apiClient = prev; apiBase, AMPBaseURL = prevBase, prevAMP }()

	ctx := context.Background()
	var out any
	var err error
	a := c.Args
	// A `null` body leaves Decode(&obj) with a nil pointer: GetAlbumResp and GetPlaylistResp then dereference it
	// and panic, GetSongRespContext and GetMusicVideoRespContext return (nil, nil). Rust reports both as "null".
	defer func() {
		if p := recover(); p != nil {
			c.Err, c.Out = "null", ""
			recorded = c
		}
	}()
	switch c.Fn {
	case "album":
		out, err = GetAlbumResp(a[0], a[1], a[2], a[3])
	case "album_ctx":
		out, err = GetAlbumRespContext(ctx, a[0], a[1], a[2], a[3])
	case "song":
		out, err = GetSongRespContext(ctx, a[0], a[1], a[2], a[3])
	case "mv":
		out, err = GetMusicVideoRespContext(ctx, a[0], a[1], a[2], a[3])
	case "playlist":
		out, err = GetPlaylistResp(a[0], a[1], a[2], a[3])
	case "playlist_ctx":
		out, err = GetPlaylistRespContext(ctx, a[0], a[1], a[2], a[3], a[4])
	case "library":
		out, err = GetLibraryPlaylistTracksContext(ctx, a[0], a[1], a[2], a[3])
	case "recs":
		var o RecommendationsOptions
		o.Language = a[3]
		fmt.Sscan(a[4], &o.Limit)
		fmt.Sscan(a[5], &o.Offset)
		o.Types = a[6]
		var raw json.RawMessage
		raw, err = GetRecommendations(ctx, RecommendationKind(a[0]), a[1], a[2], o)
		out = string(raw)
	case "pages":
		out, err = fetchTrackPages(ctx, a[0], a[1], a[2])
	case "token":
		out, err = GetToken()
	}
	if err == nil && (c.Fn == "song" || c.Fn == "mv") && reflect.ValueOf(out).IsNil() {
		c.Err = "null"
		return c
	}
	if err != nil {
		var se *StatusError
		switch {
		case asJSONErr(err):
			c.Err = "json"
		case asStatus(err, &se):
			c.Err = fmt.Sprintf("status %d %s", se.Status, se.Body)
		default:
			c.Err = err.Error()
		}
	}
	if err == nil || c.Fn == "pages" {
		b, _ := json.Marshal(out)
		c.Out = string(b)
	}
	return c
}

func asJSONErr(err error) bool {
	switch err.(type) {
	case *json.SyntaxError, *json.UnmarshalTypeError:
		return true
	}
	return err == io.ErrUnexpectedEOF || err == io.EOF
}

func asStatus(err error, target **StatusError) bool {
	se, ok := err.(*StatusError)
	*target = se
	return ok
}
