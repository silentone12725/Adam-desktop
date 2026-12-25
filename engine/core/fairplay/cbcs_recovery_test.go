package fairplay

import (
	"bytes"
	"context"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"engine/core/hls"
)

// flakyDialer hands out connections that are already dead for the calls listed in dead, and fails
// outright for those in refuse (1-based).
type flakyDialer struct {
	real         CBCSDialer
	calls        atomic.Int32
	dead, refuse map[int32]bool
}

func (d *flakyDialer) DialCBCS(ctx context.Context) (net.Conn, error) {
	n := d.calls.Add(1)
	if d.refuse[n] {
		return nil, errors.New("refused")
	}
	if d.dead[n] {
		a, b := net.Pipe()
		b.Close()
		return a, nil
	}
	return d.real.DialCBCS(ctx)
}

func recoveryFixture(t *testing.T) (encryptedTrack, CBCSDialer, []string, *hls.CBCSMedia) {
	t.Helper()
	tr := buildEncryptedTrack(t, 4)
	fp := newFakeFairPlay(t, map[string][]byte{cbcsPrefetchKey: prefetchAK, testContentKey: contentAK})
	keys := []string{cbcsPrefetchKey, testContentKey, "", ""}
	segDur := float64(samplesPerFrag*sampleDur) / 44100
	media := &hls.CBCSMedia{FileURL: serveFile(t, tr.file), KeyURIs: keys, SegmentDurations: []float64{segDur, segDur, segDur, segDur}}
	return tr, DialerFromAddr(fp.ln.Addr().String()), keys, media
}

// A connection that dies on a fragment is replaced once and the fragment decrypted again from its ciphertext.
func TestCBCSRecoversFromADeadConnection(t *testing.T) {
	tr, real, keys, media := recoveryFixture(t)
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()

	d := &flakyDialer{real: real, dead: map[int32]bool{1: true}}
	var out bytes.Buffer
	if err := CBCSSource(testAdamID, d, media.FileURL, keys, 0).Stream(ctx, &out); err != nil {
		t.Fatal(err)
	}
	checkFragments(t, decodeOutput(t, out.Bytes()), tr.plain, 0)

	d = &flakyDialer{real: real, dead: map[int32]bool{1: true}}
	seek, _ := CBCSSeekableSource(testAdamID, d, media, 0).SourceFrom(media.SegmentDurations[0] * 2.5)
	out.Reset()
	if err := seek.Stream(ctx, &out); err != nil {
		t.Fatal(err)
	}
	checkFragments(t, decodeOutput(t, out.Bytes()), tr.plain, 2)
}

// When the replacement cannot be had, or is just as dead, the stream fails; no ciphertext is emitted.
func TestCBCSGivesUpWhenReconnectFails(t *testing.T) {
	_, real, keys, media := recoveryFixture(t)
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	for name, d := range map[string]*flakyDialer{
		"refused":    {real: real, dead: map[int32]bool{1: true}, refuse: map[int32]bool{2: true}},
		"dead again": {real: real, dead: map[int32]bool{1: true, 2: true}},
		"first dial": {real: real, refuse: map[int32]bool{1: true, 2: true, 3: true}},
	} {
		var out bytes.Buffer
		if err := CBCSSource(testAdamID, d, media.FileURL, keys, 0).Stream(ctx, &out); err == nil {
			t.Errorf("%s: source succeeded", name)
		}
		if got := decodeOutputPrefix(out.Bytes()); len(got) != 0 {
			t.Errorf("%s: fragments %v written", name, got)
		}
		d.calls.Store(0)
		seek, _ := CBCSSeekableSource(testAdamID, d, media, 0).SourceFrom(media.SegmentDurations[0] * 1.5)
		if err := seek.Stream(ctx, io.Discard); err == nil {
			t.Errorf("%s: seek succeeded", name)
		}
	}
}

func TestCBCSDownloadAndContentErrors(t *testing.T) {
	tr, real, keys, media := recoveryFixture(t)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/junk":
			w.Write([]byte("this is not an mp4 file at all"))
		case "/noinit":
		case "/cutfrag":
			w.Write(tr.file[:len(tr.file)-50])
		case "/cutearly":
			w.Write(tr.file[:len(tr.file)/3])
		default:
			http.NotFound(w, r)
		}
	}))
	defer srv.Close()
	for _, u := range []string{":bad", "http://127.0.0.1:1/x", srv.URL + "/404", srv.URL + "/junk", srv.URL + "/noinit", srv.URL + "/cutfrag", srv.URL + "/cutearly"} {
		t.Run(u, func(t *testing.T) {
			t.Parallel()
			ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
			defer cancel()
			if err := CBCSSource(testAdamID, real, u, keys, 0).Stream(ctx, io.Discard); err == nil {
				t.Error("source succeeded")
			}
			m := *media
			m.FileURL = u
			seek, _ := CBCSSeekableSource(testAdamID, real, &m, 0).SourceFrom(media.SegmentDurations[0] * 2.5)
			if err := seek.Stream(ctx, io.Discard); err == nil {
				t.Error("seek succeeded")
			}
		})
	}
}

// A consumer that stops accepting bytes ends the stream with its error.
func TestCBCSReportsWriteFailures(t *testing.T) {
	_, real, keys, media := recoveryFixture(t)
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	for _, limit := range []int{0, 1, 2} {
		if err := CBCSSource(testAdamID, real, media.FileURL, keys, 0).Stream(ctx, &shortWriter{limit}); err == nil {
			t.Errorf("source ignored a failure after %d writes", limit)
		}
		seek, _ := CBCSSeekableSource(testAdamID, real, media, 0).SourceFrom(media.SegmentDurations[0] * 1.5)
		if err := seek.Stream(ctx, &shortWriter{limit}); err == nil {
			t.Errorf("seek ignored a failure after %d writes", limit)
		}
	}
	cancelled, stop := context.WithCancel(context.Background())
	stop()
	if err := CBCSSource(testAdamID, real, media.FileURL, keys, 0).Stream(cancelled, io.Discard); err == nil {
		t.Error("cancelled stream succeeded")
	}
}

type shortWriter struct{ n int }

func (w *shortWriter) Write(p []byte) (int, error) {
	if w.n <= 0 {
		return 0, io.ErrClosedPipe
	}
	w.n--
	return len(p), nil
}

func TestIdleConnectionIsRefreshed(t *testing.T) {
	_, real, _, _ := recoveryFixture(t)
	d := &flakyDialer{real: real, refuse: map[int32]bool{2: true}}
	ctx := context.Background()
	conn, err := d.DialCBCS(ctx)
	if err != nil {
		t.Fatal(err)
	}
	dc := newDRMConn(ctx, d, conn)
	defer dc.close()
	if dc.refreshIfNeeded() {
		t.Error("a fresh connection was replaced")
	}
	dc.lastUsed = time.Now().Add(-2 * drmConnIdleTimeout)
	if dc.refreshIfNeeded() || dc.conn != conn {
		t.Error("a failed redial must keep the current connection")
	}
	if !dc.refreshIfNeeded() || dc.conn == conn || dc.fragsSinceConnect != 0 {
		t.Error("an idle connection was not replaced")
	}
	dc.inProcess = true
	dc.lastUsed = time.Now().Add(-2 * drmConnIdleTimeout)
	if dc.refreshIfNeeded() {
		t.Error("an in-process pipe was replaced for being idle")
	}
	WarmCBCSKey(ctx, nil, testAdamID, testContentKey)
	WarmCBCSKey(ctx, &flakyDialer{refuse: map[int32]bool{1: true}}, testAdamID, testContentKey)
}
