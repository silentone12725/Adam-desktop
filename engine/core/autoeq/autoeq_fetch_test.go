package autoeq

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"io"
	"math"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// The config and cache directories are resolved once per process (appdir caches them), so the whole
// package points them at one throw-away tree before anything resolves them.
func TestMain(m *testing.M) {
	root, err := os.MkdirTemp("", "autoeq-test-")
	if err != nil {
		panic(err)
	}
	os.Setenv("XDG_CONFIG_HOME", filepath.Join(root, "config"))
	os.Setenv("XDG_CACHE_HOME", filepath.Join(root, "cache"))
	code := m.Run()
	os.RemoveAll(root)
	os.Exit(code)
}

type roundTripFunc func(*http.Request) (*http.Response, error)

func (f roundTripFunc) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

// fakeAutoEQ routes every request the package makes to h without touching the network, counts the
// requests, and wipes the caches the earlier tests wrote.
func fakeAutoEQ(t *testing.T, h http.HandlerFunc) *int32 {
	t.Helper()
	var n int32
	prev := httpClient
	httpClient = &http.Client{Timeout: time.Second, Transport: roundTripFunc(func(r *http.Request) (*http.Response, error) {
		atomic.AddInt32(&n, 1)
		rec := httptest.NewRecorder()
		h(rec, r)
		return rec.Result(), nil
	})}
	dir, err := cacheDir()
	if err != nil {
		t.Fatal(err)
	}
	os.RemoveAll(dir)
	t.Cleanup(func() { httpClient = prev; os.RemoveAll(dir) })
	return &n
}

func TestSlugify(t *testing.T) {
	cases := map[string]string{
		"oratory1990_Sennheiser HD 600_Harman over-ear 2018": "oratory1990_sennheiser_hd_600_harman_over_ear_2018",
		"":       "",
		"A/b\\c": "a_b_c",
		"Ünï":    "_n_",
	}
	for in, want := range cases {
		if got := slugify(in); got != want {
			t.Errorf("slugify(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestF16ToF32(t *testing.T) {
	cases := []struct {
		h    uint16
		want float64
	}{
		{0x0000, 0}, {0x3C00, 1}, {0xC000, -2}, {0x3800, 0.5}, {0x4900, 10}, {0x7BFF, 65504},
		{0x0001, math.Ldexp(1, -24)}, // the smallest subnormal
		{0x03FF, 1023 * math.Ldexp(1, -24)},
		{0x7C00, math.Inf(1)}, {0xFC00, math.Inf(-1)},
	}
	for _, c := range cases {
		if got := float64(f16ToF32(c.h)); got != c.want {
			t.Errorf("f16ToF32(%#04x) = %v, want %v", c.h, got, c.want)
		}
	}
	if !math.IsNaN(float64(f16ToF32(0x7E00))) {
		t.Error("0x7E00 must decode to NaN")
	}
	if got := f16ToF32(0x8000); got != 0 || !math.Signbit(float64(got)) {
		t.Errorf("0x8000 must be negative zero, got %v", got)
	}
}

func f16Bytes(vals ...uint16) []byte {
	b := make([]byte, 0, len(vals)*2)
	for _, v := range vals {
		b = append(b, byte(v), byte(v>>8))
	}
	return b
}

func TestDecodeFRCurveKeepsOnlyTheAudibleRange(t *testing.T) {
	// 10 Hz (0x4900 = 10) is below 20 Hz and is dropped; 1000 Hz is 0x63D0, 20 Hz is 0x4D00.
	freq := f16Bytes(0x4900, 0x4D00, 0x63D0)
	gain := f16Bytes(0x3C00, 0x4000, 0xC000)
	pts, err := decodeFRCurve(freq, gain)
	if err != nil {
		t.Fatal(err)
	}
	if len(pts) != 2 || pts[0].Freq != 20 || pts[0].Gain != 2 || pts[1].Freq != 1000 || pts[1].Gain != -2 {
		t.Fatalf("points = %+v", pts)
	}
	for _, bad := range [][2][]byte{{nil, nil}, {f16Bytes(0x3C00), f16Bytes(0x3C00, 0x3C00)}} {
		if _, err := decodeFRCurve(bad[0], bad[1]); err == nil {
			t.Errorf("mismatched or empty input %v must be an error", bad)
		}
	}
}

func TestDefaultTarget(t *testing.T) {
	if DefaultTarget("in-ear") != "Harman in-ear 2019" || DefaultTarget("IN-EAR") != "Harman in-ear 2019" {
		t.Error("in-ear must get the in-ear target, case-insensitively")
	}
	if DefaultTarget("over-ear") != "Harman over-ear 2018" || DefaultTarget("") != "Harman over-ear 2018" {
		t.Error("everything else gets the over-ear target")
	}
}

func TestFFmpegChain(t *testing.T) {
	if got := (&Settings{Preamp: -3}).FFmpegChain(); got != "" {
		t.Errorf("no bands must give no chain, got %q", got)
	}
	s := &Settings{Preamp: -2.5, Bands: []Band{
		{Type: "PK", Freq: 1000, Gain: 3, Q: 1.41, Enabled: true},
		{Type: "lsc", Freq: 105, Gain: -4, Q: 0.7, Enabled: true},
		{Type: "HSC", Freq: 8000, Gain: 1, Q: 0.7, Enabled: true},
		{Type: "PK", Freq: 500, Gain: 1, Q: 1, Enabled: false}, // disabled
		{Type: "PK", Freq: 0, Gain: 1, Q: 1, Enabled: true},    // ffmpeg would reject the chain
		{Type: "PK", Freq: 500, Gain: 1, Q: 0, Enabled: true},  // likewise
		{Type: "XYZ", Freq: 500, Gain: 1, Q: 1, Enabled: true}, // unknown type
		{Type: "PK", Freq: math.NaN(), Gain: 1, Q: 1, Enabled: true},
	}}
	want := "volume=-2.50dB,equalizer=f=1000:t=q:w=1.4100:g=3.00,lowshelf=f=105:t=q:w=0.7000:g=-4.00,highshelf=f=8000:t=q:w=0.7000:g=1.00"
	if got := s.FFmpegChain(); got != want {
		t.Errorf("chain = %q\nwant    %q", got, want)
	}
}

func TestSettingsRoundTripAndBadFiles(t *testing.T) {
	dir, _ := configDir()
	path := filepath.Join(dir, "eq.json")
	os.Remove(path)

	s, err := LoadSettings()
	if err != nil || s == nil || len(s.Bands) != 0 {
		t.Fatalf("a missing file must load as empty settings, got %+v, %v", s, err)
	}
	in := &Settings{Preamp: -1.5, Bands: []Band{{Type: "PK", Freq: 250, Gain: 2, Q: 1, Enabled: true}}}
	if err := SaveSettings(in); err != nil {
		t.Fatal(err)
	}
	if fi, _ := os.Stat(path); fi.Mode().Perm() != 0o600 {
		t.Errorf("eq.json mode = %v, want 0600", fi.Mode().Perm())
	}
	out, err := LoadSettings()
	if err != nil || out.Preamp != -1.5 || len(out.Bands) != 1 || out.Bands[0].Freq != 250 {
		t.Fatalf("round trip = %+v, %v", out, err)
	}
	os.WriteFile(path, []byte("{not json"), 0o600)
	if _, err := LoadSettings(); err == nil {
		t.Error("a corrupt eq.json must be an error, not silently empty")
	}
	os.Remove(path)
}

func TestParseAPOIgnoresNoiseAndRequiresABand(t *testing.T) {
	text := "# comment\nPreamp: -6.2 dB\nFilter 1: ON PK Fc 31 Hz Gain 5.8 dB Q 1.41\nFilter 2: OFF PK Fc 62 Hz Gain 1 dB Q 1\ngarbage\nFilter 3: on hsc Fc 10000 Hz Gain -2.0 dB Q 0.70\n"
	s, err := parseAPO(text)
	if err != nil {
		t.Fatal(err)
	}
	if s.Preamp != -6.2 || len(s.Bands) != 2 || s.Bands[1].Type != "HSC" || s.Bands[1].Gain != -2 {
		t.Fatalf("parsed %+v", s)
	}
	if _, err := parseAPO("Preamp: -3 dB\n"); err == nil {
		t.Error("a file with no filters must be an error")
	}
}

func TestFetchIndexParsesAndCaches(t *testing.T) {
	n := fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/entries" {
			http.NotFound(w, r)
			return
		}
		io.WriteString(w, `{"HD 600":[{"form":"over-ear","rig":"GRAS 43AG-7","source":"oratory1990"},{"form":"over-ear","rig":null,"source":"crinacle"}]}`)
	})
	models, err := FetchIndex(context.Background())
	if err != nil || len(models) != 2 {
		t.Fatalf("models = %+v, %v", models, err)
	}
	for _, m := range models {
		if m.Name != "HD 600" || m.Form != "over-ear" {
			t.Errorf("bad model %+v", m)
		}
		if m.Source == "crinacle" && m.Rig != "" {
			t.Errorf("a null rig must be empty, got %q", m.Rig)
		}
	}
	if again, err := FetchIndex(context.Background()); err != nil || len(again) != 2 || *n != 1 {
		t.Fatalf("second call must come from the cache: %d requests, %v", *n, err)
	}
}

func TestFetchIndexErrors(t *testing.T) {
	fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) { http.Error(w, "down", http.StatusBadGateway) })
	if _, err := FetchIndex(context.Background()); err == nil || !strings.Contains(err.Error(), "502") {
		t.Errorf("an HTTP error must surface with its status, got %v", err)
	}
	fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, "[1,2") })
	if _, err := FetchIndex(context.Background()); err == nil {
		t.Error("malformed JSON must be an error")
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) {})
	httpClient.Transport = roundTripFunc(func(r *http.Request) (*http.Response, error) { return nil, r.Context().Err() })
	if _, err := FetchIndex(ctx); err == nil {
		t.Error("a cancelled context must be an error")
	}
}

func TestFetchTargetsParsesAndCaches(t *testing.T) {
	n := fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) {
		io.WriteString(w, `[{"label":"Harman over-ear 2018","compatible":[{"source":"oratory1990","form":"over-ear","rig":"GRAS"},{"source":"crinacle","form":"over-ear","rig":null}]}]`)
	})
	got, err := FetchTargets(context.Background())
	if err != nil || len(got) != 1 || len(got[0].Compatible) != 2 || got[0].Compatible[1].Rig != "" {
		t.Fatalf("targets = %+v, %v", got, err)
	}
	if _, err := FetchTargets(context.Background()); err != nil || *n != 1 {
		t.Fatalf("second call must be cached: %d requests, %v", *n, err)
	}
	fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) { http.Error(w, "x", 500) })
	if _, err := FetchTargets(context.Background()); err == nil {
		t.Error("HTTP 500 must be an error")
	}
}

func peqBody(target string) string {
	return `{"parametric_eq":{"fs":48000,"preamp":-4.1,"filters":[` +
		`{"type":"LOW_SHELF","fc":105,"q":0.7,"gain":3},{"type":"PEAKING","fc":1000,"q":1.4,"gain":-2},` +
		`{"type":"HIGH_SHELF","fc":9000,"q":0.7,"gain":1},{"type":"MYSTERY","fc":500,"q":1,"gain":1}]}}`
}

func TestFetchBandsMapsFilterTypesAndCaches(t *testing.T) {
	var sent equalizeRequest
	n := fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost || r.URL.Path != "/equalize" || r.Header.Get("Origin") != "https://autoeq.app" {
			t.Errorf("bad request %s %s origin=%q", r.Method, r.URL.Path, r.Header.Get("Origin"))
		}
		json.NewDecoder(r.Body).Decode(&sent)
		io.WriteString(w, peqBody(sent.Target))
	})
	s, err := FetchBands(context.Background(), "oratory1990", "over-ear", "HD 600", "GRAS", "")
	if err != nil {
		t.Fatal(err)
	}
	if sent.Target != "Harman over-ear 2018" || sent.Name != "HD 600" || !sent.ParametricEQ || sent.GraphicEQ {
		t.Errorf("request = %+v", sent)
	}
	if s.Preamp != -4.1 || len(s.Bands) != 4 {
		t.Fatalf("settings = %+v", s)
	}
	for i, want := range []string{"LSC", "PK", "HSC", "PK"} { // an unknown API type degrades to a peaking filter
		if s.Bands[i].Type != want || !s.Bands[i].Enabled {
			t.Errorf("band %d = %+v, want type %s enabled", i, s.Bands[i], want)
		}
	}
	if again, err := FetchBands(context.Background(), "oratory1990", "over-ear", "HD 600", "GRAS", ""); err != nil || len(again.Bands) != 4 || *n != 1 {
		t.Fatalf("second call must be cached: %d requests, %v", *n, err)
	}
}

func TestFetchBandsFallsBackToTheDefaultTarget(t *testing.T) {
	var targets []string
	fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) {
		var req equalizeRequest
		json.NewDecoder(r.Body).Decode(&req)
		targets = append(targets, req.Target)
		if req.Target == "Odd Target" {
			http.Error(w, "unknown target", http.StatusBadRequest)
			return
		}
		io.WriteString(w, peqBody(req.Target))
	})
	s, err := FetchBands(context.Background(), "src", "in-ear", "IEM", "", "Odd Target")
	if err != nil || len(s.Bands) == 0 {
		t.Fatalf("%+v, %v", s, err)
	}
	if len(targets) != 2 || targets[0] != "Odd Target" || targets[1] != "Harman in-ear 2019" {
		t.Errorf("targets tried = %v", targets)
	}
}

func TestFetchBandsFailures(t *testing.T) {
	fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) { http.Error(w, "no", 500) })
	if _, err := FetchBands(context.Background(), "s", "over-ear", "X", "", ""); err == nil {
		t.Error("a failing API must be an error")
	}
	fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) { io.WriteString(w, `{"parametric_eq":{"filters":[]}}`) })
	if _, err := FetchBands(context.Background(), "s", "over-ear", "X", "", ""); err == nil || !strings.Contains(err.Error(), "no parametric EQ") {
		t.Errorf("an empty filter list must be an error, got %v", err)
	}
}

func b64f16(vals ...uint16) string { return base64.StdEncoding.EncodeToString(f16Bytes(vals...)) }

func TestFetchFRDecodesCurvesAndCaches(t *testing.T) {
	n := fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) {
		fr := map[string]string{
			"frequency":          b64f16(0x4D00, 0x63D0),
			"smoothed":           b64f16(0x3C00, 0x4000),
			"equalized_smoothed": b64f16(0x0000, 0xC000),
		}
		json.NewEncoder(w).Encode(map[string]any{"fr": fr})
	})
	d, err := FetchFR(context.Background(), "src", "over-ear", "HD 600", "", "")
	if err != nil {
		t.Fatal(err)
	}
	if len(d.Original) != 2 || d.Original[1].Freq != 1000 || d.Original[1].Gain != 2 || len(d.Corrected) != 2 || d.Corrected[1].Gain != -2 {
		t.Fatalf("data = %+v", d)
	}
	if _, err := FetchFR(context.Background(), "src", "over-ear", "HD 600", "", ""); err != nil || *n != 1 {
		t.Fatalf("second call must be cached: %d requests, %v", *n, err)
	}
}

func TestFetchFRRejectsIncompleteResponses(t *testing.T) {
	for name, fr := range map[string]any{
		"missing smoothed": map[string]string{"frequency": b64f16(0x4D00)},
		"bad base64":       map[string]string{"frequency": "!!!", "smoothed": "!!!"},
		"all out of range": map[string]string{"frequency": b64f16(0x4900), "smoothed": b64f16(0x3C00)},
		"not a map":        []int{1},
	} {
		fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) { json.NewEncoder(w).Encode(map[string]any{"fr": fr}) })
		if _, err := FetchFR(context.Background(), "s", "over-ear", "X", "", ""); err == nil {
			t.Errorf("%s: want an error", name)
		}
	}
	fakeAutoEQ(t, func(w http.ResponseWriter, r *http.Request) { http.Error(w, "x", 500) })
	if _, err := FetchFR(context.Background(), "s", "over-ear", "X", "", ""); err == nil {
		t.Error("an API failure must be an error")
	}
}
