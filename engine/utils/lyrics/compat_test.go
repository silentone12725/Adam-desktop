package lyrics

// Cross-engine fixture: ADAM_COMPAT_WRITE=<dir> go test ./utils/lyrics -run TestCompatWrite writes
// <dir>/lyrics/{convert,times,fetch}.jsonl.gz. convert records what TtmlToLrc, TtmlToSrt and TtmlToVtt (and so
// etree over encoding/xml) make of random and mutated TTML documents; times records the time-value helpers;
// fetch records the request GetContext sends for scripted replies and what it returns. The Rust port
// (engine-rs/crates/lyrics) must agree on every line.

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
	"unicode/utf8"
)

func gzOut(t *testing.T, dir, name string) (*json.Encoder, func()) {
	t.Helper()
	if err := os.MkdirAll(filepath.Join(dir, "lyrics"), 0o755); err != nil {
		t.Fatal(err)
	}
	f, err := os.Create(filepath.Join(dir, "lyrics", name))
	if err != nil {
		t.Fatal(err)
	}
	gz, _ := gzip.NewWriterLevel(f, gzip.BestCompression)
	enc := json.NewEncoder(gz)
	enc.SetEscapeHTML(false)
	return enc, func() { gz.Close(); f.Close() }
}

func pick(r *rand.Rand, p []string) string { return p[r.Intn(len(p))] }

// chaos lets a document carry the rare malformed constructs; most documents are clean.
var chaos bool

// pickTime favours well-formed times, so most documents convert.
// runeBoundary moves i back to the start of a character: the TTML always comes out of a JSON string, so it is
// valid UTF-8.
func runeBoundary(s string, i int) int {
	for i > 0 && i < len(s) && !utf8.RuneStart(s[i]) {
		i--
	}
	return i
}

func pickTime(r *rand.Rand) string {
	if r.Intn(10) != 0 {
		return timePool[r.Intn(8)]
	}
	return timePool[r.Intn(len(timePool))]
}

var timePool = []string{"0:01.5", "1:02.25", "0", "12.5", "12.05s", "1:02:03.456", "00:00:07.1", "5s", " 3 ", "", "s", "abc", "-5", "-1:30.5",
	"٣", "1:٢٣", "99999999999999999999", "1:99999999999999999999.5", "1.5.5", "::", "1:", ":1", "0:01.", "0:01.123456", "1e3", "+4", "4_0", "١٢.٥", "0:0x1", "ss", "5ss", "1.日本", "0:01.5 "}
var textPool = []string{"Hello", "World", "a & b", "日本語の歌詞", "한국어", "Привет", "emoji 🎵", "  spaced  ", "", "x", "tab\tsep", "line\nbreak", "café"}
var keyPool = []string{"L1", "L2", "L3", "", "k'q", `k"q`, "a[b]", "a/b", "a\\b", "x y", "日", "L1 "}
var entityPool = []string{"&amp;", "&lt;", "&gt;", "&quot;", "&apos;", "&#65;", "&#x1F3B5;", "&#xD800;", "&#0;", "&bogus;", "&amp", "&#;", "&#x;", "&#99999999999;", "&", "&lt", "&#x110000;"}

func esc(s string) string {
	return strings.NewReplacer("&", "&amp;", "<", "&lt;", `"`, "&quot;").Replace(s)
}

func genText(r *rand.Rand) string {
	var b strings.Builder
	for i := 0; i <= r.Intn(3); i++ {
		bad := 1000
		if chaos {
			bad = 14
		}
		switch r.Intn(bad) {
		case 0:
			b.WriteString(pick(r, entityPool[:8]))
		case 9:
			b.WriteString(pick(r, entityPool))
		case 1:
			b.WriteString("<![CDATA[" + pick(r, textPool) + "]]>")
		case 2:
			b.WriteString("<!-- c -->")
		case 3, 10:
			b.WriteString("\r\n")
		case 4:
			b.WriteString("<?pi data?>")
		default:
			b.WriteString(esc(pick(r, textPool)))
		}
	}
	return b.String()
}

func attr(r *rand.Rand, name, val string) string {
	n := 100000
	if chaos {
		n = 120
	}
	switch r.Intn(n) {
	case 0:
		return ""
	case 1, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15:
		return fmt.Sprintf(` %s='%s'`, name, esc(val))
	case 2:
		return fmt.Sprintf(` %s=%s`, name, val) // unquoted
	case 3, 4:
		return fmt.Sprintf(` %s="%s" %s="dup"`, name, esc(val), name)
	}
	return fmt.Sprintf(` %s="%s"`, name, esc(val))
}

func genSpan(r *rand.Rand, begin bool) string {
	a := ""
	if begin {
		a = attr(r, "begin", pickTime(r)) + attr(r, "end", pickTime(r))
	}
	return "<span" + a + ">" + genText(r) + "</span>"
}

func genLine(r *rand.Rand, word bool) string {
	attrs := attr(r, "begin", pickTime(r)) + attr(r, "end", pickTime(r))
	if r.Intn(2) == 0 {
		attrs += attr(r, "itunes:key", pick(r, keyPool))
	}
	if r.Intn(10) == 0 {
		attrs += attr(r, "text", pick(r, textPool))
	}
	var b strings.Builder
	b.WriteString("<p" + attrs + ">")
	for i := 0; i < r.Intn(4); i++ {
		if word || r.Intn(3) == 0 {
			b.WriteString(genSpan(r, word))
		}
		if r.Intn(2) == 0 {
			b.WriteString(genText(r))
		}
		if r.Intn(2) == 0 {
			b.WriteString(" ")
		}
	}
	if r.Intn(25) == 0 {
		b.WriteString("<br/>")
	}
	b.WriteString("</p>")
	if chaos && r.Intn(60) == 0 { // a mismatched close
		return strings.Replace(b.String(), "</p>", "</q>", 1)
	}
	return b.String()
}

func genMeta(r *rand.Rand, word bool) string {
	var b strings.Builder
	b.WriteString("<head><metadata><iTunesMetadata>")
	if r.Intn(2) == 0 {
		b.WriteString("<transliterations><transliteration>")
		for i := 0; i < r.Intn(3); i++ {
			b.WriteString(`<text for="` + esc(pick(r, keyPool)) + `"`)
			if r.Intn(3) == 0 {
				b.WriteString(attr(r, "text", pick(r, textPool)) + "/>")
				continue
			}
			b.WriteString(">")
			for j := 0; j < r.Intn(3); j++ {
				if r.Intn(5) == 0 {
					b.WriteString(genText(r))
				}
				b.WriteString(genSpan(r, true))
			}
			b.WriteString("</text>")
		}
		b.WriteString("</transliteration></transliterations>")
	}
	if r.Intn(2) == 0 {
		b.WriteString("<translations><translation>")
		for i := 0; i < r.Intn(3); i++ {
			group := r.Intn(4) == 0
			if group {
				b.WriteString("<group>")
			}
			b.WriteString(`<text for="` + esc(pick(r, keyPool)) + `"` + attr(r, "text", pick(r, textPool)) + ">" + genText(r) + "</text>")
			if group {
				b.WriteString("</group>")
			}
		}
		b.WriteString("</translation></translations>")
	}
	b.WriteString("</iTunesMetadata></metadata></head>")
	return b.String()
}

func genDoc(r *rand.Rand) string {
	chaos = r.Intn(4) == 0
	var b strings.Builder
	if r.Intn(4) == 0 {
		b.WriteString(pick(r, []string{`<?xml version="1.0" encoding="UTF-8"?>`, `<?xml version="1.0" encoding="ISO-8859-1"?>`, `<?xml version='1.0' encoding='utf-8' standalone="yes"?>`, `<?xml?>`, `<?xml version="1.0"?>`, `<?xml version="1.0" encoding="UTF-8"?>`, `<?xml version="1.0"?>`, `<?xml version="1.0"?>`, `<?xml version="1.0"?>`, `<?xml version="1.0"?>`, `<?xml version="1.1"?>`, `<?xml version="2.0"?>`}) + pick(r, []string{"", "\n"}))
	}
	if r.Intn(10) == 0 {
		b.WriteString(pick(r, []string{`<!DOCTYPE tt>`, `<!DOCTYPE tt [<!ENTITY x "y"> <!-- c -->]>`, `<!-- lead -->`, "<!-", `<!DOCTYPE a "b>`, "text before"}))
	}
	timing := pick(r, []string{"Line", "Word", "None", "Word", "other", ""})
	tt := `<tt xmlns="http://www.w3.org/ns/ttml" xmlns:itunes="http://music.apple.com/lyrics"`
	if timing != "" {
		tt += ` itunes:timing="` + timing + `"`
	}
	if r.Intn(30) == 0 {
		tt = strings.Replace(tt, "itunes:timing", "timing", 1)
	}
	b.WriteString(tt + ">")
	if r.Intn(3) != 0 {
		b.WriteString(genMeta(r, timing == "Word"))
	}
	b.WriteString("<body")
	b.WriteString(attr(r, "dur", pickTime(r)) + ">")
	for d := 0; d <= r.Intn(3); d++ {
		b.WriteString("<div>")
		for l := 0; l <= r.Intn(4); l++ {
			b.WriteString(genLine(r, timing == "Word"))
			if r.Intn(3) == 0 {
				b.WriteString("\n    ")
			}
		}
		b.WriteString("</div>")
	}
	b.WriteString("</body></tt>")
	doc := b.String()
	m := 400
	if chaos {
		m = 40
	}
	switch r.Intn(m) {
	case 0: // truncate
		doc = doc[:runeBoundary(doc, r.Intn(len(doc)+1))]
	case 1, 4: // delete a byte
		if len(doc) > 0 {
			i := runeBoundary(doc, r.Intn(len(doc)))
			_, n := utf8.DecodeRuneInString(doc[i:])
			doc = doc[:i] + doc[i+n:]
		}
	case 2, 5: // insert noise
		i := runeBoundary(doc, r.Intn(len(doc)+1))
		doc = doc[:i] + pick(r, []string{"<", ">", "&", `"`, "'", "\u0000", "\u0001", "￾", "]]>", "<!--", "--", "<a:b:c>", "<1>", "</>", "<é>", "<日本>", "·", "<a·b>"}) + doc[i:]
	case 3:
		doc = pick(r, []string{"", " ", "<tt/>", "<tt><body/></tt>", "<tt><head/></tt>", "<a/><tt><body><div><p begin='1' end='2'>x</p></div></body></tt>", "</tt>", "<tt><body></tt>", "<![CDATA[]]><tt><body/></tt>", "<tt><body><div><p/></div></body></tt>"})
	}
	return doc
}

type convCase struct {
	In     string `json:"in"`
	Lrc    string `json:"lrc"`
	LrcErr string `json:"lrc_err"`
	Srt    string `json:"srt"`
	SrtErr string `json:"srt_err"`
	Vtt    string `json:"vtt"`
	VttErr string `json:"vtt_err"`
}

func try(f func(string) (string, error), in string) (out, errs string) {
	defer func() {
		if p := recover(); p != nil {
			out, errs = "", fmt.Sprintf("panic: %v", p)
		}
	}()
	o, err := f(in)
	if err != nil {
		return o, err.Error()
	}
	return o, ""
}

type timeCase struct {
	In    string `json:"in"`
	Ms    int    `json:"ms"`
	OK    string `json:"ok_ms"`
	OKErr string `json:"ok_err"`
	Lrc   string `json:"lrc"`
	Sub   string `json:"sub"`
}

type fetchCase struct {
	Args   []string          `json:"args"`
	Status int               `json:"status"`
	Body   string            `json:"body"`
	Raw    []byte            `json:"raw"` // the body as sent: Body is lossy where it holds invalid UTF-8
	URL    string            `json:"url"`
	Header map[string]string `json:"header"`
	Out    string            `json:"out"`
	Err    string            `json:"err"`
}

func TestCompatWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("set ADAM_COMPAT_WRITE to record the cross-engine fixture")
	}
	r := rand.New(rand.NewSource(20260106))

	enc, done := gzOut(t, dir, "convert.jsonl.gz")
	for i := 0; i < 5000; i++ {
		c := convCase{In: genDoc(r)}
		c.Lrc, c.LrcErr = try(TtmlToLrc, c.In)
		c.Srt, c.SrtErr = try(TtmlToSrt, c.In)
		c.Vtt, c.VttErr = try(TtmlToVtt, c.In)
		enc.Encode(c)
	}
	done()

	// token soup: mostly malformed XML, to cover the decoder's every error and recovery path
	enc, done = gzOut(t, dir, "soup.jsonl.gz")
	soup := []string{"<", ">", "</", "/>", "/", "<a>", "</a>", "<a b=\"c\">", "<a b='c'>", "<a b=c>", "<a b>", "<a b=\"c\" b=\"d\">", "<!--", "-->", "--", "<!-- x -->", "<![CDATA[", "]]>", "]]", "<![CDATA[x]]>", "<![", "<!", "<?", "?>", "<?xml version=\"1.0\"?>", "<?x y?>",
		"<!DOCTYPE a>", "<!DOCTYPE a [<!ELEMENT b ANY>]>", "<!X \"a>b\">", "<!X <!-- c --> >", "&amp;", "&lt;", "&#x41;", "&#65;", "&#xd800;", "&#0;", "&", "&a", "&a;", "&#", "&#x", "&#xG;", ";", " ", "\n", "\r", "\r\n", "\t", "=", "\"", "'", "a", "b:c", "a:b:c", ":", "a:", ":a", "日本", "é", "\u00b7", "a\u00b7", "\u0000", "\u0001", "\ufffe", "\U0001F3B5",
		`<?xml version=`, `<?xml encoding=é?>`, `<?xml version=é"1.0"?>`, `version="1.0"`, `<?xml version="1.0" encoding=`, "<tt>", "</tt>", "<tt itunes:timing=\"Line\">", "<tt itunes:timing=\"None\">", "<tt itunes:timing=\"Word\">", "<body>", "</body>", "<div>", "</div>", "<p begin=\"1\" end=\"2\">", "<p begin=\"1\">", "</p>", "<span begin=\"1\" end=\"2\">", "</span>", "<head>", "</head>", "<metadata>", "</metadata>", "<iTunesMetadata>", "</iTunesMetadata>", "<p/>", "<br/>", "<a:b>", "</a:b>", "<a:b c:d=\"e\">", "<é>", "</é>", "<日本 日=\"x\">", "<a \u00b7=\"1\">", "<1a>", "<-a>", "<.a>"}
	for i := 0; i < 30000; i++ {
		var b strings.Builder
		for j := 0; j < 1+r.Intn(14); j++ {
			b.WriteString(soup[r.Intn(len(soup))])
		}
		in := b.String()
		if r.Intn(2) == 0 {
			in = "<tt><body><div>" + in + "</div></body></tt>"
		}
		c := convCase{In: in}
		c.Lrc, c.LrcErr = try(TtmlToLrc, in)
		c.Srt, c.SrtErr = try(TtmlToSrt, in)
		enc.Encode(c)
	}
	done()

	// the JSON reply: syntax messages and the lenient field-by-field decode of SongLyrics
	enc, done = gzOut(t, dir, "reply.jsonl.gz")
	for i := 0; i < 30000; i++ {
		doc := []byte(genReply(r))
		switch r.Intn(4) {
		case 0:
			doc = doc[:runeBoundary(string(doc), r.Intn(len(doc)+1))]
		case 1:
			if len(doc) > 0 {
				j := runeBoundary(string(doc), r.Intn(len(doc)))
				_, n := utf8.DecodeRune(doc[j:])
				doc = append(doc[:j:j], doc[j+n:]...)
			}
		case 2:
			j := runeBoundary(string(doc), r.Intn(len(doc)+1))
			noise := pick(r, []string{"{", "}", "[", "]", ",", ":", `"`, `\`, `\u00`, "tru", "nul", "-", ".", "e", "1", " ", "\x00", "\xff", `\n`, `\u0000`, `\ud800`})
			doc = append(doc[:j:j], append([]byte(noise), doc[j:]...)...)
		}
		c := replyCase{Raw: doc}
		var obj *SongLyrics = new(SongLyrics)
		if err := json.Unmarshal(doc, &obj); err != nil {
			if se, ok := err.(*json.SyntaxError); ok {
				c.Syntax = se.Error()
			} else {
				c.TypeErr = true
			}
		}
		if obj == nil {
			c.Nil = true
		} else {
			c.N = len(obj.Data)
			if c.N > 0 {
				c.Ttml, c.Loc = obj.Data[0].Attributes.Ttml, obj.Data[0].Attributes.TtmlLocalizations
			}
		}
		enc.Encode(c)
	}
	done()

	enc, done = gzOut(t, dir, "times.jsonl.gz")
	for _, v := range timePool {
		c := timeCase{In: v, Ms: parseTtmlMs(v), Sub: msToSubTime(parseTtmlMs(v), '.')}
		if ms, err := ttmlTimeMs(v); err != nil {
			c.OKErr = err.Error()
		} else {
			c.OK = fmt.Sprint(ms)
		}
		if s, err := parseSyllableTime(v, 0); err == nil {
			c.Lrc = s
		}
		enc.Encode(c)
	}
	done()

	enc, done = gzOut(t, dir, "fetch.jsonl.gz")
	long := strings.Repeat("m", 60)
	for i := 0; i < 600; i++ {
		c := fetchCase{Args: []string{pick(r, []string{"us", "gb", "a/b", "é", "x y"}), pick(r, []string{"123", "a b/c", "1?2"}), pick(r, []string{"lyrics", "syllable-lyrics", "a/b"}),
			pick(r, []string{"en", "ja&x=1", "a b+c", ""}), pick(r, []string{"lrc", "ttml", "srt", "vtt", "other"}), pick(r, []string{"tok", "t k"}),
			pick(r, []string{long, long + " x", long + ",y", long + ";\"\\z", "short", strings.Repeat("é", 30), long + "\x7f\x01"})}}
		ttml := genDoc(r)
		jb, _ := json.Marshal(ttml)
		loc, _ := json.Marshal(pick(r, []string{"", "<tt/>"}))
		switch r.Intn(14) {
		case 0:
			c.Body = `{"data":[]}`
		case 1:
			c.Body = `{"data":`
		case 2:
			c.Body = `null`
		case 3:
			c.Body = `{"DATA":[{"Attributes":{"TTML":` + string(jb) + `}}]}`
		case 4:
			c.Body = `{"data":[5,{"attributes":{"ttml":"x"}}]}`
		case 5:
			c.Body = `{"data":[{"attributes":{"ttml":5,"ttmlLocalizations":` + string(jb) + `}}]}`
		case 6:
			c.Body = `{"data":[{"attributes":"x"}]}`
		case 7:
			c.Body = `{"data":[{"attributes":{"ttml":"\ud800 \udc00 🎵 é \/"}}]} trailing`
		case 8:
			c.Body = "{\"data\":[{\"attributes\":{\"ttml\":\"bad\xff\xfe utf8\"}}]}"
		case 9:
			c.Body = `{"data":[{"attributes":{"ttml":"aK ſ"}},{"attributes":{}}],"ttml":1}`
		default:
			c.Body = `{"data":[{"id":"1","type":"syllable-lyrics","attributes":{"ttml":` + string(jb) + `,"ttmlLocalizations":` + string(loc) + `}}]}`
		}
		c.Raw = []byte(c.Body)
		c.Status = pick2(r, []int{200, 200, 200, 401, 404, 500})
		prev := lyricsClient
		lyricsClient = &http.Client{Timeout: time.Second, Transport: roundTripFunc(func(rq *http.Request) (*http.Response, error) {
			c.URL = rq.URL.String()
			c.Header = map[string]string{}
			for k := range rq.Header {
				c.Header[k] = rq.Header.Get(k)
			}
			return &http.Response{StatusCode: c.Status, Status: fmt.Sprint(c.Status), Body: io.NopCloser(strings.NewReader(c.Body)), Header: http.Header{}, Request: rq}, nil
		})}
		func() {
			defer func() {
				if p := recover(); p != nil {
					c.Err = "null"
				}
			}()
			a := c.Args
			out, err := GetContext(context.Background(), a[0], a[1], a[2], a[3], a[4], a[5], a[6])
			c.Out = out
			if err != nil {
				c.Err = err.Error()
			}
		}()
		lyricsClient = prev
		enc.Encode(c)
	}
	done()
}

func pick2(r *rand.Rand, p []int) int { return p[r.Intn(len(p))] }

type replyCase struct {
	Raw     []byte `json:"raw"`
	Syntax  string `json:"syntax"`
	TypeErr bool   `json:"type_err"`
	Nil     bool   `json:"nil"`
	N       int    `json:"n"`
	Ttml    string `json:"ttml"`
	Loc     string `json:"loc"`
}

var replyKeys = []string{"data", "DATA", "Data", "dAtA", "attributes", "Attributes", "ATTRIBUTES", "ttml", "TTML", "Ttml", "ttmlLocalizations", "TTMLLOCALIZATIONS", "ttmllocalizations", "tt\u212aml", "ttml\u017f", "attribute\u017f", "id", "type", "playParams", "other", ""}

func genJSON(r *rand.Rand, depth int) string {
	switch k := r.Intn(14); {
	case k < 3 || depth > 4:
		return pick(r, []string{`"x"`, `""`, `"a\u00e9\n\ud83c\udfb5"`, `"\ud800"`, `"\udc00x"`, `"</tt>"`})
	case k == 3:
		return pick(r, []string{"1", "-0", "1.5", "1e3", "12345678901234567890", "1E+2", "0"})
	case k == 4:
		return pick(r, []string{"true", "false"})
	case k == 5:
		return "null"
	case k < 9:
		var parts []string
		for i := 0; i < r.Intn(4); i++ {
			parts = append(parts, genJSON(r, depth+1))
		}
		return "[" + strings.Join(parts, ",") + "]"
	default:
		var parts []string
		for i := 0; i < r.Intn(5); i++ {
			parts = append(parts, `"`+pick(r, replyKeys)+`":`+genJSON(r, depth+1))
		}
		return "{" + strings.Join(parts, ",") + "}"
	}
}

func genReply(r *rand.Rand) string {
	if r.Intn(5) == 0 {
		return genJSON(r, 0)
	}
	attrs := func() string {
		var parts []string
		for _, k := range []string{"ttml", "ttmlLocalizations", "playParams", "id"} {
			if r.Intn(4) == 0 {
				continue
			}
			key := k
			if r.Intn(5) == 0 {
				key = pick(r, replyKeys)
			}
			v := genJSON(r, 3)
			if r.Intn(2) == 0 && (k == "ttml" || k == "ttmlLocalizations") {
				v = pick(r, []string{`"<tt/>"`, `"hello"`, `""`, `"a\u0000b"`})
			}
			parts = append(parts, `"`+key+`":`+v)
		}
		return "{" + strings.Join(parts, ",") + "}"
	}
	entry := func() string {
		if r.Intn(8) == 0 {
			return genJSON(r, 2)
		}
		a := `"attributes":` + attrs()
		if r.Intn(6) == 0 {
			a += `,"attributes":` + attrs()
		}
		if r.Intn(6) == 0 {
			a = `"Attributes":` + attrs() + "," + a
		}
		return "{" + `"id":"1",` + a + "}"
	}
	var es []string
	for i := 0; i < r.Intn(3); i++ {
		es = append(es, entry())
	}
	key := "data"
	if r.Intn(8) == 0 {
		key = pick(r, replyKeys)
	}
	return `{"` + key + `":[` + strings.Join(es, ",") + `]}`
}
