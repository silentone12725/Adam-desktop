package hls

// Cross-engine fixture for playlist parsing: ADAM_COMPAT_WRITE=<dir> go test ./core/hls -run TestCompatWrite
// writes <dir>/hls/cases.json.gz, recording what parseMedia, parseMaster and parseMediaCBCS (which sit on
// grafov/m3u8 and net/url) make of a few thousand playlists, plus what the selection functions return for
// each parsed result. The Rust port (engine-rs/crates/hls) must agree on every case.

import (
	"bytes"
	"compress/gzip"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"log"
	"math"
	"math/rand"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"unicode/utf8"
)

type compatVariant struct {
	URL, Codecs, Resolution, VideoRange, HDCP, CPC string
	Bandwidth, AvgBandwidth                        uint32
	SampleRate, BitDepth                           int
}

type compatAlt struct{ Group, Name, URI string }

type compatMedia struct {
	Init      string      `json:"init"`
	Segs      []string    `json:"segs"`
	DurBits   []string    `json:"dur_bits"`
	Enc       *compatEnc  `json:"enc"`
	URLsFrom  []compatURL `json:"urls_from,omitempty"`
	Cumulated []string    `json:"cum_bits,omitempty"`
}

type compatEnc struct {
	Prefix, KID, Method, KeyFormat string
	KeyCount                       int
}

type compatURL struct {
	T          string   `json:"t"`
	Urls       []string `json:"urls"`
	ActualBits string   `json:"actual_bits"`
	ExactUrls  []string `json:"exact_urls"`
	ExactBits  string   `json:"exact_bits"`
	Idx        int      `json:"idx"`
	SegBits    string   `json:"seg_bits"`
	SegOK      bool     `json:"seg_ok"`
}

type compatMaster struct {
	Variants []compatVariant `json:"variants"`
	Alts     []compatAlt     `json:"alts"`
	Select   map[string]any  `json:"select"`
}

type compatCBCS struct {
	FileURL string   `json:"file_url"`
	Keys    []string `json:"keys"`
	KID     string   `json:"kid"`
	DurBits []string `json:"dur_bits"`
}

// compatCase is one input and what each of the three parsers made of it. An absent result means the parser
// failed. Strings are written with every byte that is not valid UTF-8 as the character U+10F700+byte (the Rust
// port's stand-in for a byte Go strings can hold and Rust strings cannot).
type compatCase struct {
	URL      string        `json:"url"`
	Input    string        `json:"input,omitempty"`
	InputB64 string        `json:"input_b64,omitempty"`
	Media    *compatMedia  `json:"media,omitempty"`
	M        *compatMaster `json:"master,omitempty"`
	CBCS     *compatCBCS   `json:"cbcs,omitempty"`
}

// mk maps bytes that are not valid UTF-8 to U+10F700+byte.
func mk(s string) string {
	if utf8.ValidString(s) {
		return s
	}
	var sb strings.Builder
	for i := 0; i < len(s); {
		r, n := utf8.DecodeRuneInString(s[i:])
		if r == utf8.RuneError && n == 1 {
			sb.WriteRune(0x10F700 + rune(s[i]))
		} else {
			sb.WriteString(s[i : i+n])
		}
		i += n
	}
	return sb.String()
}

func mkAll(in []string) []string {
	out := make([]string, len(in))
	for i, s := range in {
		out[i] = mk(s)
	}
	return out
}

func bits(f float64) string { return strconv.FormatUint(math.Float64bits(f), 16) }

func bitsAll(fs []float64) []string {
	out := make([]string, len(fs))
	for i, f := range fs {
		out[i] = bits(f)
	}
	return out
}

func recordMedia(raw string, body []byte) *compatMedia {
	m, err := parseMedia(raw, body)
	if err != nil {
		return nil
	}
	cm := &compatMedia{Init: mk(m.InitURL), Segs: mkAll(m.SegmentURLs), DurBits: bitsAll(m.SegmentDurations), Cumulated: bitsAll(m.CumulativeSegmentTimes())}
	if m.Encryption != nil {
		e := m.Encryption
		cm.Enc = &compatEnc{mk(e.URIPrefix), mk(e.KIDBase64), mk(e.Method), mk(e.KeyFormat), e.KeyCount}
	}
	for _, t := range []float64{-5, 0.5, 9.9, 25, 1e9} {
		u := compatURL{T: bits(t)}
		var a, b float64
		u.Urls, a = m.URLsFrom(t)
		u.ExactUrls, b = m.URLsFromExact(t)
		u.Urls, u.ExactUrls = mkAll(u.Urls), mkAll(u.ExactUrls)
		u.ActualBits, u.ExactBits = bits(a), bits(b)
		idx, s, ok := m.SegmentFor(t)
		u.Idx, u.SegBits, u.SegOK = idx, bits(s), ok
		cm.URLsFrom = append(cm.URLsFrom, u)
	}
	return cm
}

func recordMaster(raw string, body []byte) *compatMaster {
	base, err := url.Parse(raw)
	if err != nil {
		return nil
	}
	m, err := parseMaster(base, raw, body)
	if err != nil {
		return nil
	}
	cm := &compatMaster{Select: map[string]any{}}
	for _, v := range m.Variants {
		cm.Variants = append(cm.Variants, compatVariant{mk(v.URL), mk(v.Codecs), mk(v.Resolution), mk(v.VideoRange), mk(v.HDCPLevel), mk(v.AllowedCPC), v.Bandwidth, v.AverageBandwidth, v.SampleRate, v.BitDepth})
	}
	for _, a := range m.Alternatives {
		cm.Alts = append(cm.Alts, compatAlt{mk(a.GroupID), mk(a.Name), mk(a.URI)})
	}
	for i, pr := range [][]string{nil, {"audio-alac-stereo-48000-24"}, {"audio-stereo-256", "audio-stereo-128"}, {"a", "b", "c"}, {"stereo", "alac"}} {
		u, err := m.SelectAudioVariant(pr)
		cm.Select[fmt.Sprintf("audio%d", i)] = []any{mk(u), err != nil}
	}
	for _, h := range []int{0, 240, 480, 720, 1080, 1440, 2160, 99999} {
		u, codecs, res, err := m.SelectVideoVariantWithCodec(h)
		cm.Select[fmt.Sprintf("video%d", h)] = []any{mk(u), mk(codecs), mk(res), err != nil}
	}
	for _, codec := range []string{"", "alac", "mp4a", "avc1", "hvc1", "ec-3", "zzz"} {
		cm.Select["codec_"+codec] = mk(m.SelectByCodec(codec))
	}
	for _, hi := range []bool{false, true} {
		v, ok := m.SelectALAC(hi)
		cm.Select[fmt.Sprintf("alac%v", hi)] = []any{mk(v.URL), v.SampleRate, v.BitDepth, ok}
	}
	cm.Select["heights"] = m.VideoHeights()
	var fb []any
	for _, v := range m.Variants {
		f, ok := m.VideoFallback(v)
		fb = append(fb, []any{v.Height(), mk(f.URL), ok})
		if got, ok := m.VariantFor(v.URL); !ok || got.URL != v.URL {
			fb = append(fb, "variantfor-mismatch")
		}
	}
	cm.Select["fallback"] = fb
	return cm
}

func recordCBCS(raw string, body []byte) *compatCBCS {
	m, err := parseMediaCBCS(raw, body)
	if err != nil {
		return nil
	}
	return &compatCBCS{mk(m.FileURL), mkAll(m.KeyURIs), mk(m.KIDBase64), bitsAll(m.SegmentDurations)}
}

// lines the generator draws from; "%s" slots are filled from the value pools below.
var genLines = []string{
	"#EXTM3U", "#EXTM3U", "#EXT-X-VERSION:%v", "#EXT-X-TARGETDURATION:%f", "#EXT-X-MEDIA-SEQUENCE:%i", "#EXT-X-PLAYLIST-TYPE:%w",
	"#EXT-X-DISCONTINUITY-SEQUENCE:%i", "#EXT-X-START:TIME-OFFSET=%f,PRECISE=%b", "#EXT-X-ENDLIST", "#EXT-X-INDEPENDENT-SEGMENTS",
	"#EXT-X-MAP:URI=%u,BYTERANGE=%r", "#EXT-X-MAP:URI=%u", "#EXT-X-MAP:BYTERANGE=%r",
	"#EXT-X-KEY:METHOD=%m,URI=%k,KEYFORMAT=%kf,KEYFORMATVERSIONS=\"1\"", "#EXT-X-KEY:METHOD=NONE", "#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x,AAAA\"",
	"#EXTINF:%f,", "#EXTINF:%f,Title", "#EXTINF:%f", "#EXTINF:,", "#EXTINF:%f,", "#EXTINF:%f,", "#EXTINF:%f,",
	"#EXT-X-BYTERANGE:%br", "#EXT-X-BYTERANGE:%br", "#EXT-X-DISCONTINUITY", "#EXT-X-PROGRAM-DATE-TIME:%t", "#EXT-X-I-FRAMES-ONLY",
	"#EXT-SCTE35:CUE=\"abc\",ID=\"1\",TIME=2.5", "#EXT-OATCLS-SCTE35:abcd", "#EXT-X-CUE-OUT:30", "#EXT-X-CUE-OUT-CONT:SCTE35=abc,Duration=3", "#EXT-X-CUE-IN",
	"#WV-AUDIO-CHANNELS %i", "#WV-CYPHER-VERSION", "#WV-CYPHER-VERSION x", "#WV-VIDEO-RESOLUTION", "#WV-ECM abc", "#WV-VIDEO-SAR 1:1", "#WV-VIDEO-FRAME-RATE 24",
	"#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=%g,NAME=%n,DEFAULT=%yn,AUTOSELECT=YES,URI=%u,SAMPLE-RATE=%i,BIT-DEPTH=%i",
	"#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=%g,NAME=%n,URI=%u", "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"x\",URI=%u",
	"#EXT-X-STREAM-INF:BANDWIDTH=%i,AVERAGE-BANDWIDTH=%i,CODECS=%c,RESOLUTION=%res,AUDIO=%g,FRAME-RATE=%f,VIDEO-RANGE=SDR,HDCP-LEVEL=TYPE-1,ALLOWED-CPC=\"com.apple.streamingkeydelivery:Main\"",
	"#EXT-X-STREAM-INF:BANDWIDTH=%i,CODECS=%c", "#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=%i,NAME=\"x\",CLOSED-CAPTIONS=NONE",
	"#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=%i,URI=%u,CODECS=%c", "#EXT-X-SESSION-KEY:METHOD=AES-128", "# a comment", "#UNKNOWN-TAG:1",
	"%uri", "%uri", "%uri", "%uri", "", " ", "\r", "   #EXTINF:3.0,", "\t#EXT-X-ENDLIST  ",
}

func genValue(r *rand.Rand, slot string) string {
	// The first four values of each pool are valid; the rest are the malformed ones, drawn one time in seven.
	pick := func(s ...string) string {
		if r.Intn(7) != 0 {
			return s[r.Intn(min(len(s), 4))]
		}
		return s[r.Intn(len(s))]
	}
	switch slot {
	case "v":
		return pick("3", "6", "7", "0", "255", "256", "-1", "x", "", "1.5", " 4", "+3")
	case "f":
		return pick("9.9", "10", "4.0", "15.123456789", "0", "1e1", "-1", "x", "", "NaN", "inf", "+Inf", "0x1p3", "1_0", "1e999", ".5", "5.", " 5", "7,5")
	case "i":
		return pick("1", "256000", "48000", "24", "0", "-5", "4294967296", "99999999999999999999", "x", "", "+7", "1_0")
	case "w":
		return pick("VOD", "EVENT", "OTHER", "")
	case "b":
		return pick("YES", "NO", "maybe")
	case "u":
		return pick("\"init.mp4\"", "\"a/b/seg.m4s\"", "\"../up.mp4\"", "\"https://cdn.test/x/y.mp4?tk=1&a=2\"", "\"\"", "plain.mp4", "\"sp ace.mp4\"", "\"a%20b.mp4\"", "\"%zz.mp4\"", "\"http://[::1\"", "\"ü.mp4\"", "\"x.mp4#frag\"", "\"//other.test/p.mp4\"")
	case "uri":
		return pick("seg0.m4s", "seg1.m4s", "a/b/seg2.mp4", "../seg3.mp4", "https://cdn.test/s.m4s?x=1", "track.mp4", "sp ace.m4s", "%zz.m4s", "http://[::1", "ü.m4s", "v/prog.m3u8", "audio.m3u8", "#notauri")
	case "r":
		return pick("\"100@0\"", "\"3872@0\"", "\"3872@0\"", "\"100@0\"", "\"100\"", "\"x@y\"", "\"@0\"", "\"-5@3\"", "\"1@2@3\"", "")
	case "br":
		return pick("100@0", "2432024@3872", "500", "0@0", "7@7", "-1@5", "x", "5@x", "", "@4", "9223372036854775807@1")
	case "m":
		return pick("SAMPLE-AES", "AES-128", "NONE", "SAMPLE-AES-CTR")
	case "k":
		return pick("\"skd://itunes.apple.com/P000000000/s1/e1\"", "\"https://license.test/k,AAAABBBB\"", "\"urn:uuid:x,abcd==\"", "\"no-comma\"", "\"a,b,c\"", "\"\"", "\"skd://x,\"")
	case "kf":
		return pick("\"com.apple.streamingkeydelivery\"", "\"identity\"", "\"urn:uuid:edef8ba9\"", "\"com.microsoft.playready\"")
	case "t":
		return pick("2024-01-02T03:04:05Z", "2024-01-02T03:04:05.123+01:00", "2024-01-02T03:04:05+0100", "2024-01-02T03:04:05+01", "2024-13-02T03:04:05Z", "2024-02-30T03:04:05Z", "garbage", "2024-01-02T03:04:05,5Z", "2024-01-02T24:00:00Z", "2024-01-02T03:04:60Z", "")
	case "g":
		return pick("\"audio-alac-stereo-48000-24\"", "\"audio-alac-stereo-96000-24\"", "\"audio-stereo-256\"", "\"audio-stereo-128\"", "\"stereo\"", "\"a\"", "\"audio-alac-stereo-44100-16\"", "audio-x", "\"\"")
	case "n":
		return pick("\"English\"", "\"Stereo\"", "\"\"", "x", "\"a,b\"")
	case "yn":
		return pick("YES", "NO", "yes", "maybe", "")
	case "c":
		return pick("\"alac\"", "\"mp4a.40.2\"", "\"avc1.640028,mp4a.40.2\"", "\"hvc1.2.4.L150,mp4a.40.2\"", "\"ec-3\"", "\"avc1.4d401f\"", "\"hev1.1.6.L93\"", "\"\"", "alac")
	case "res":
		return pick("1920x1080", "1280x720", "3840x1920", "640x360", "x", "0x0", "1080", "")
	}
	return slot
}

func genLine(r *rand.Rand, tmpl string) string {
	var sb strings.Builder
	for i := 0; i < len(tmpl); i++ {
		if tmpl[i] != '%' {
			sb.WriteByte(tmpl[i])
			continue
		}
		j := i + 1
		for j < len(tmpl) && (tmpl[j] >= 'a' && tmpl[j] <= 'z') {
			j++
		}
		slot := tmpl[i+1 : j]
		if slot == "" {
			sb.WriteByte('%')
			continue
		}
		sb.WriteString(genValue(r, slot))
		i = j - 1
	}
	return sb.String()
}

func mutate(r *rand.Rand, s string) string {
	if s == "" || r.Intn(25) != 0 {
		return s
	}
	b := []byte(s)
	i := r.Intn(len(b))
	switch r.Intn(4) {
	case 0:
		b = append(b[:i], b[i+1:]...)
	case 1:
		b = append(b[:i+1], append([]byte{b[i]}, b[i+1:]...)...)
	case 2:
		b[i] = "=,\":# \t,@"[r.Intn(9)]
	default:
		b = b[:i]
	}
	return string(b)
}

// genClean writes a well-formed media (mode 3) or master (mode 4) playlist with small variations.
func genClean(r *rand.Rand, mode int) string {
	var sb strings.Builder
	sep := "\n"
	if r.Intn(5) == 0 {
		sep = "\r\n"
	}
	w := func(l string) {
		sb.WriteString(l + sep)
		if r.Intn(12) == 0 {
			sb.WriteString(sep)
		}
	}
	w("#EXTM3U")
	if mode == 3 {
		w("#EXT-X-VERSION:" + genValue(r, "v"))
		w("#EXT-X-TARGETDURATION:15")
		if r.Intn(3) != 0 {
			w(genLine(r, "#EXT-X-MAP:URI=%u,BYTERANGE=%r"))
		}
		if r.Intn(2) == 0 {
			w(genLine(r, "#EXT-X-KEY:METHOD=%m,URI=%k,KEYFORMAT=%kf,KEYFORMATVERSIONS=\"1\""))
		}
		n := 1 + r.Intn(6)
		for i := 0; i < n; i++ {
			if r.Intn(5) == 0 {
				w(genLine(r, "#EXT-X-KEY:METHOD=%m,URI=%k,KEYFORMAT=%kf"))
			}
			if r.Intn(8) == 0 {
				w(genLine(r, "#EXT-X-MAP:URI=%u"))
			}
			w(genLine(r, "#EXTINF:%f,"))
			if r.Intn(2) == 0 {
				w(genLine(r, "#EXT-X-BYTERANGE:%br"))
			}
			w(genLine(r, "%uri"))
		}
		if r.Intn(2) == 0 {
			w("#EXT-X-ENDLIST")
		}
	} else {
		w("#EXT-X-VERSION:6")
		for i, n := 0, 1+r.Intn(4); i < n; i++ {
			w(genLine(r, "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=%g,NAME=%n,DEFAULT=%yn,URI=%u,SAMPLE-RATE=%i,BIT-DEPTH=%i"))
		}
		for i, n := 0, 1+r.Intn(5); i < n; i++ {
			w(genLine(r, "#EXT-X-STREAM-INF:BANDWIDTH=%i,AVERAGE-BANDWIDTH=%i,CODECS=%c,RESOLUTION=%res,AUDIO=%g,VIDEO-RANGE=SDR,ALLOWED-CPC=\"com.apple.streamingkeydelivery:Main,com.microsoft.playready:SL3000\""))
			w(genLine(r, "%uri"))
		}
	}
	return sb.String()
}

func genPlaylist(r *rand.Rand, mode int) string {
	if mode >= 3 {
		return genClean(r, mode)
	}
	var sb strings.Builder
	sep := "\n"
	if r.Intn(6) == 0 {
		sep = "\r\n"
	}
	if r.Intn(10) != 0 {
		sb.WriteString("#EXTM3U" + sep)
	}
	n := 2 + r.Intn(14)
	for i := 0; i < n; i++ {
		var l string
		switch mode {
		case 0: // media-shaped: EXTINF, optional BYTERANGE, uri
			switch r.Intn(5) {
			case 0, 1:
				l = genLine(r, "#EXTINF:%f,") + sep
				if r.Intn(2) == 0 {
					l += genLine(r, "#EXT-X-BYTERANGE:%br") + sep
				}
				l += genLine(r, "%uri")
			default:
				l = genLine(r, genLines[r.Intn(len(genLines))])
			}
		case 1: // master-shaped
			switch r.Intn(4) {
			case 0:
				l = genLine(r, genLines[r.Intn(len(genLines))])
			default:
				if r.Intn(2) == 0 {
					l = genLine(r, "#EXT-X-STREAM-INF:BANDWIDTH=%i,AVERAGE-BANDWIDTH=%i,CODECS=%c,RESOLUTION=%res,AUDIO=%g") + sep + genLine(r, "%uri")
				} else {
					l = genLine(r, "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=%g,NAME=%n,URI=%u,SAMPLE-RATE=%i,BIT-DEPTH=%i")
				}
			}
		default:
			l = genLine(r, genLines[r.Intn(len(genLines))])
		}
		sb.WriteString(mutate(r, l) + sep)
	}
	out := sb.String()
	if r.Intn(5) == 0 {
		out = strings.TrimSuffix(out, sep)
	}
	return out
}

func TestCompatWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("ADAM_COMPAT_WRITE not set")
	}
	log.SetOutput(io.Discard)
	var inputs []string
	files, _ := filepath.Glob("testdata/*.m3u8")
	for _, f := range files {
		b, err := os.ReadFile(f)
		if err != nil {
			t.Fatal(err)
		}
		inputs = append(inputs, string(b))
	}
	fz, _ := filepath.Glob("testdata/fuzz/*/*")
	for _, f := range fz {
		b, _ := os.ReadFile(f)
		// go test fuzz v1 files: []byte("...") — take the quoted literal.
		if i := strings.Index(string(b), "(\""); i >= 0 {
			if s, err := strconv.Unquote(strings.TrimSuffix(strings.TrimSpace(string(b)[i+1:]), ")")); err == nil {
				inputs = append(inputs, s)
			}
		}
	}
	inputs = append(inputs, "", "#EXTM3U", "#EXTM3U\n", "\n\n", "#EXTM3U\n#EXT-X-MAP\n#EXTINF:1,\na.mp4", "#EXTM3U\n#EXT-X-KEY:METHOD=NONE\nseg.mp4",
		"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n\nv.m3u8\n", "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n#EXT-X-STREAM-INF:BANDWIDTH=2\nv.m3u8\n",
		"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nv.m3u8\n#EXT-X-VERSION:3\n")
	r := rand.New(rand.NewSource(20260302))
	for i := 0; i < 1300; i++ {
		inputs = append(inputs, genPlaylist(r, 0))
	}
	for i := 0; i < 1300; i++ {
		inputs = append(inputs, genPlaylist(r, 1))
	}
	for i := 0; i < 800; i++ {
		inputs = append(inputs, genPlaylist(r, 2))
	}
	for i := 0; i < 800; i++ {
		inputs = append(inputs, genPlaylist(r, 3), genPlaylist(r, 4))
	}
	// The same playlists with bytes that are not UTF-8 dropped into them (URIs, queries, attribute values).
	junk := []string{"\xff", "\xc3", "\x80", "\xe2\x82", "\xf0\x9f"}
	for i, n := 0, len(inputs); i < n; i += 9 {
		b := []byte(inputs[i])
		if len(b) == 0 {
			continue
		}
		at := r.Intn(len(b) + 1)
		inputs = append(inputs, string(b[:at])+junk[r.Intn(len(junk))]+string(b[at:]))
	}
	bases := []string{"https://example.test/a/p.m3u8", "https://aod.itunes.apple.com/x/y/z/master.m3u8?t=1#f", "https://h.test", "relative/p.m3u8", "http://[::1"}
	var cases []compatCase
	for i, in := range inputs {
		raw := bases[i%len(bases)]
		if i < len(files)+len(fz) {
			raw = bases[0]
		}
		c := compatCase{URL: raw, Media: recordMedia(raw, []byte(in)), M: recordMaster(raw, []byte(in)), CBCS: recordCBCS(raw, []byte(in))}
		if utf8.ValidString(in) {
			c.Input = in
		} else {
			c.InputB64 = base64.StdEncoding.EncodeToString([]byte(in))
		}
		cases = append(cases, c)
	}
	var buf bytes.Buffer
	zw := gzip.NewWriter(&buf)
	enc := json.NewEncoder(zw)
	for _, c := range cases {
		if err := enc.Encode(c); err != nil {
			t.Fatal(err)
		}
	}
	zw.Close()
	if err := os.MkdirAll(filepath.Join(dir, "hls"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "hls", "cases.jsonl.gz"), buf.Bytes(), 0o644); err != nil {
		t.Fatal(err)
	}
	ok := map[string]int{}
	invalid := 0
	for _, c := range cases {
		if c.Media != nil {
			ok["media"]++
		}
		if c.M != nil {
			ok["master"]++
		}
		if c.CBCS != nil {
			ok["cbcs"]++
		}
		if c.InputB64 != "" {
			invalid++
		}
	}
	fmt.Println("wrote", len(cases), "inputs;", invalid, "not valid UTF-8; successes:", ok, "bytes:", buf.Len())
}
