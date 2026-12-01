package fairplay

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"engine/core/hls"
	"github.com/itouakirai/mp4ff/mp4"
)

// The segment caches live under the user's cache directory; nothing here may touch the real one. appdir resolves
// its directories once per process, so they are redirected before any test runs.
func TestMain(m *testing.M) {
	root, err := os.MkdirTemp("", "fairplay-test-")
	if err != nil {
		panic(err)
	}
	os.Setenv("XDG_CACHE_HOME", filepath.Join(root, "cache"))
	os.Setenv("XDG_CONFIG_HOME", filepath.Join(root, "config"))
	code := m.Run()
	os.RemoveAll(root)
	os.Exit(code)
}

type timeoutErr struct{}

func (timeoutErr) Error() string   { return "i/o timeout" }
func (timeoutErr) Timeout() bool   { return true }
func (timeoutErr) Temporary() bool { return true }

var _ net.Error = timeoutErr{}

func TestShouldEvictKeyOnlyForDecryptFailures(t *testing.T) {
	cancelled, cancel := context.WithCancel(context.Background())
	cancel()
	live := context.Background()
	for name, c := range map[string]struct {
		ctx  context.Context
		err  error
		want bool
	}{
		"no error":             {live, nil, false},
		"cancelled request":    {cancelled, errors.New("decrypt fragment: bad"), false},
		"context.Canceled":     {live, context.Canceled, false},
		"closed downstream":    {live, io.ErrClosedPipe, false},
		"short download":       {live, fmt.Errorf("read fragment: %w", io.ErrUnexpectedEOF), false},
		"network error":        {live, fmt.Errorf("fetch: %w", timeoutErr{}), false},
		"a real decrypt error": {live, errors.New("decrypt fragment: cipher: invalid"), true},
	} {
		if got := shouldEvictKey(c.ctx, c.err); got != c.want {
			t.Errorf("%s: shouldEvictKey = %v, want %v", name, got, c.want)
		}
	}
}

// clearStream is a tiny unencrypted fMP4: init segment plus n one-sample fragments.
func clearStream(t *testing.T, n int) []byte {
	t.Helper()
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(44100, "audio", "und")
	var buf bytes.Buffer
	if err := init.Encode(&buf); err != nil {
		t.Fatal(err)
	}
	for i := 1; i <= n; i++ {
		f, _ := mp4.CreateFragment(uint32(i), 1)
		f.AddFullSample(mp4.FullSample{Sample: mp4.Sample{Flags: mp4.SyncSampleFlags, Dur: 1024, Size: 4}, DecodeTime: uint64(i * 1024), Data: []byte{1, 2, 3, 4}})
		if err := f.Encode(&buf); err != nil {
			t.Fatal(err)
		}
	}
	return buf.Bytes()
}

func countFragments(t *testing.T, b []byte) int {
	t.Helper()
	f, err := mp4.DecodeFile(bytes.NewReader(b))
	if err != nil {
		t.Fatalf("output is not a valid fMP4: %v", err)
	}
	n := 0
	for _, s := range f.Segments {
		n += len(s.Fragments)
	}
	return n
}

func TestPassthroughDecryptorKeepsEveryFragment(t *testing.T) {
	var out bytes.Buffer
	if err := PassthroughDecryptor().Decrypt(context.Background(), bytes.NewReader(clearStream(t, 3)), &out); err != nil {
		t.Fatal(err)
	}
	if got := countFragments(t, out.Bytes()); got != 3 {
		t.Errorf("%d fragments, want 3", got)
	}
	if err := PassthroughDecryptor().Decrypt(context.Background(), bytes.NewReader([]byte("not mp4")), io.Discard); err == nil {
		t.Error("garbage input must be an error")
	}
}

func TestFairplayDecryptorPassesClearFragmentsAndReportsGarbage(t *testing.T) {
	d := &fairplayDecryptor{key: []byte("0123456789abcdef"), iv: make([]byte, 16), kid: "kid-x", uriPrefix: "skd://x"}
	var out bytes.Buffer
	if err := d.Decrypt(context.Background(), bytes.NewReader(clearStream(t, 2)), &out); err != nil {
		t.Fatal(err)
	}
	if got := countFragments(t, out.Bytes()); got != 2 {
		t.Errorf("%d fragments, want 2", got)
	}
	if err := d.Decrypt(context.Background(), bytes.NewReader([]byte("garbage")), io.Discard); err == nil {
		t.Error("a stream that is not an fMP4 must be an error (and the cached key is evicted)")
	}
}

func segmentServer(t *testing.T) *httptest.Server {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		fmt.Fprintf(w, "<%s>", strings.TrimPrefix(r.URL.Path, "/"))
	}))
	t.Cleanup(srv.Close)
	return srv
}

func testMedia(base string) *hls.Media {
	return &hls.Media{
		InitURL:          base + "/fp-init",
		SegmentURLs:      []string{base + "/fp-s0", base + "/fp-s1", base + "/fp-s2"},
		SegmentDurations: []float64{10, 10, 10},
	}
}

func TestHLSSeekableSourceStreamsInOrderAndSeeks(t *testing.T) {
	srv := segmentServer(t)
	med := testMedia(srv.URL)
	src := HLSSeekableSource(med)
	var out bytes.Buffer
	if err := src.Stream(context.Background(), &out); err != nil {
		t.Fatal(err)
	}
	if out.String() != "<fp-init><fp-s0><fp-s1><fp-s2>" {
		t.Errorf("stream = %q", out.String())
	}
	from, actual := src.SourceFrom(15)
	if actual > 15 || actual < 0 {
		t.Errorf("a seek may start at or before the target, got %v", actual)
	}
	var tail bytes.Buffer
	if err := from.Stream(context.Background(), &tail); err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(tail.String(), "<fp-init>") || !strings.HasSuffix(tail.String(), "<fp-s2>") || strings.Contains(tail.String(), "<fp-s0>") && actual >= 10 {
		t.Errorf("seek stream = %q (actual start %v)", tail.String(), actual)
	}
}

func TestHLSMVVideoSourceStreamsSeeksAndTimes(t *testing.T) {
	srv := segmentServer(t)
	med := testMedia(srv.URL)
	src := HLSMVVideoSource(med).(*hlsMVVideoSource)
	var out bytes.Buffer
	if err := src.Stream(context.Background(), &out); err != nil {
		t.Fatal(err)
	}
	if out.String() != "<fp-init><fp-s0><fp-s1><fp-s2>" {
		t.Errorf("stream = %q", out.String())
	}
	from, actual := src.SourceFrom(12)
	if actual != 10 {
		t.Errorf("an exact seek starts at the segment boundary, got %v", actual)
	}
	var tail bytes.Buffer
	if err := from.Stream(context.Background(), &tail); err != nil {
		t.Fatal(err)
	}
	if tail.String() != "<fp-init><fp-s1><fp-s2>" {
		t.Errorf("seek stream = %q", tail.String())
	}
	if got := src.SegmentTimings(); len(got) == 0 {
		t.Errorf("segment timings = %v", got)
	}
}

func TestHLSMVVideoDirectSeekNeedsAnInitSegment(t *testing.T) {
	src := HLSMVVideoSource(&hls.Media{SegmentURLs: []string{"http://127.0.0.1:1/s0"}, SegmentDurations: []float64{10}}).(*hlsMVVideoSource)
	if _, _, err := src.DirectSourceFrom(context.Background(), 3); err == nil {
		t.Error("a playlist with no init segment cannot plan a fragment-level seek")
	}
	past := HLSMVVideoSource(&hls.Media{InitURL: "http://127.0.0.1:1/i", SegmentURLs: []string{"http://127.0.0.1:1/s0"}, SegmentDurations: []float64{10}}).(*hlsMVVideoSource)
	if _, _, err := past.DirectSourceFrom(context.Background(), 999); err == nil {
		t.Error("a seek past the end must be refused")
	}
}

func TestSourcesStopOnCancel(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	med := testMedia("http://127.0.0.1:1")
	if err := HLSSeekableSource(med).Stream(ctx, io.Discard); err == nil {
		t.Error("a cancelled download must be an error")
	}
	if err := HLSMVVideoSource(med).Stream(ctx, io.Discard); err == nil {
		t.Error("a cancelled MV download must be an error")
	}
}

func TestLicenseProviderWrapsAcquisitionFailures(t *testing.T) {
	cancelled, cancel := context.WithCancel(context.Background())
	cancel()
	p := New()
	dec, err := p.Open(cancelled, LicenseRequest{AssetID: "a", KIDBase64: "AAAAAAAAAAAAAAAAAAAAAA", URIPrefix: "skd://x", Token: "t", MediaUserToken: "m"})
	if err == nil || dec != nil || !strings.Contains(err.Error(), "fairplay licence") {
		t.Errorf("a failed licence must be wrapped and return no decryptor, got %v %v", dec, err)
	}
}

func TestWarmLicensePoolReturnsWhenCancelled(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	WarmLicensePool(ctx)
}
