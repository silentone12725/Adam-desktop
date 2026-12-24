package aacstream

import (
	"bytes"
	"context"
	"encoding/binary"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// flakyServer answers 503 for the first fail requests of each path, then serves body.
func flakyServer(fail int32, body []byte) (*httptest.Server, *atomic.Int32) {
	var n atomic.Int32
	return httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if n.Add(1) <= fail || strings.HasPrefix(r.URL.Path, "/down") {
			http.Error(w, "busy", http.StatusServiceUnavailable)
			return
		}
		if r.URL.Path == "/cut" { // promises more than it sends
			w.Header().Set("Content-Length", "1000")
			w.Write([]byte("abc"))
			return
		}
		if rg := r.Header.Get("Range"); rg != "" && r.URL.Path != "/ignores-range" {
			w.Header().Set("Content-Range", "bytes 0-2/3")
			w.WriteHeader(http.StatusPartialContent)
		}
		w.Write(body)
	})), &n
}

func TestOneBusyReplyIsRetried(t *testing.T) {
	ctx := context.Background()
	for name, get := range map[string]func(string) (string, error){
		"segment": func(u string) (string, error) { b, err := fetchSegment(ctx, u); return string(b), err },
		"mv":      func(u string) (string, error) { b, err := fetchMVSegment(ctx, u); return string(b), err },
		"mvrange": func(u string) (string, error) { b, err := fetchMVSegment(ctx, u+"#bytes=0-2"); return string(b), err },
		"direct": func(u string) (string, error) {
			var w bytes.Buffer
			err := streamMVSegmentDirect(ctx, u+"#bytes=0-2", &w)
			return w.String(), err
		},
		"range": func(u string) (string, error) {
			var w bytes.Buffer
			err := streamRange(ctx, u, 0, 2, &w)
			return w.String(), err
		},
		"prefetch": func(u string) (string, error) {
			var w bytes.Buffer
			err := DownloadMVSegmentsStreaming(ctx, []string{u + "/a", u + "/b#bytes=0-2"}, &w, 1)
			return strings.TrimPrefix(w.String(), "abc"), err
		},
	} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			fail := int32(1)
			srv, n := flakyServer(fail, []byte("abc"))
			defer srv.Close()
			got, err := get(srv.URL + "/" + name)
			if err != nil || got != "abc" {
				t.Fatalf("got %q, %v", got, err)
			}
			if n.Load() < 2 {
				t.Errorf("requests = %d", n.Load())
			}
		})
	}
}

func TestPersistentFailuresAreReported(t *testing.T) {
	srv, _ := flakyServer(0, []byte("abc"))
	defer srv.Close()
	dead := httptest.NewServer(http.NotFoundHandler())
	deadURL := dead.URL
	dead.Close()
	ctx := context.Background()
	for name, u := range map[string]string{"status": srv.URL + "/down", "refused": deadURL + "/x", "cut": srv.URL + "/cut", "range ignored": srv.URL + "/ignores-range#bytes=0-2", "bad url": ":bad"} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			if _, err := fetchSegment(ctx, u); err == nil {
				t.Error("fetchSegment succeeded")
			}
			if _, err := fetchMVSegment(ctx, u); err == nil {
				t.Error("fetchMVSegment succeeded")
			}
			if err := streamMVSegmentDirect(ctx, u, io.Discard); err == nil {
				t.Error("streamMVSegmentDirect succeeded")
			}
			if err := DownloadMVSegmentsStreaming(ctx, []string{srv.URL + "/ok-" + strings.ReplaceAll(name, " ", ""), u}, io.Discard, 4); err == nil {
				t.Error("a failing second segment was ignored")
			}
			if err := DownloadMVSegmentsStreaming(ctx, []string{u}, io.Discard, 4); err == nil {
				t.Error("a failing first segment was ignored")
			}
		})
	}
	// streamRange: a wrong length is an error too
	for _, u := range []string{srv.URL + "/down", deadURL, srv.URL + "/short"} {
		if err := streamRange(ctx, u, 0, 9, io.Discard); err == nil {
			t.Errorf("streamRange(%s) succeeded", u)
		}
	}
}

func TestCancelledFetches(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	srv, _ := flakyServer(0, []byte("abc"))
	defer srv.Close()
	if _, err := fetchSegment(ctx, srv.URL+"/c1"); !errors.Is(err, context.Canceled) {
		t.Errorf("segment: %v", err)
	}
	if err := streamRange(ctx, srv.URL+"/c2", 0, 2, io.Discard); !errors.Is(err, context.Canceled) {
		t.Errorf("range: %v", err)
	}
	if err := streamMVSegmentDirect(ctx, srv.URL+"/c3", io.Discard); !errors.Is(err, context.Canceled) {
		t.Errorf("direct: %v", err)
	}
	if _, err := fetchMVSegment(ctx, srv.URL+"/c4#bytes=0-2"); !errors.Is(err, context.Canceled) {
		t.Errorf("mv: %v", err)
	}
	// the cancelled MV fetch is completed in the background
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		busy := false
		mvBgDownloads.Range(func(any, any) bool { busy = true; return false })
		if !busy {
			break
		}
		time.Sleep(5 * time.Millisecond)
	}
	for _, u := range []string{":bad", srv.URL + "/down", "http://127.0.0.1:1/x"} {
		kickMVSegmentBackground("k"+u, u, "")
	}
}

func TestFetchRangeAndContentRange(t *testing.T) {
	var reply func(w http.ResponseWriter)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { reply(w) }))
	defer srv.Close()
	ctx := context.Background()
	status := func(code int, cr string) func(http.ResponseWriter) {
		return func(w http.ResponseWriter) {
			if cr != "" {
				w.Header().Set("Content-Range", cr)
			}
			w.WriteHeader(code)
		}
	}
	for name, c := range map[string]struct {
		reply func(http.ResponseWriter)
		want  error
	}{
		"past end":      {status(416, ""), io.EOF},
		"ignored":       {status(200, ""), ErrDirectUnsupported},
		"no total":      {status(206, "bytes 0-1"), ErrDirectUnsupported},
		"unknown total": {status(206, "bytes 0-1/*"), ErrDirectUnsupported},
		"server error":  {status(500, ""), nil},
	} {
		reply = c.reply
		_, _, err := fetchRange(ctx, srv.URL, 0, 1)
		if err == nil || (c.want != nil && !errors.Is(err, c.want)) {
			t.Errorf("%s: %v", name, err)
		}
	}
	if _, _, err := fetchRange(ctx, ":bad", 0, 1); err == nil {
		t.Error("bad url")
	}
	if _, _, err := fetchRange(ctx, "http://127.0.0.1:1", 0, 1); err == nil {
		t.Error("refused")
	}
	if _, err := PlanDirectSeek(ctx, srv.URL+"/i#bytes=0-1", srv.URL, nil, 0); !errors.Is(err, ErrDirectUnsupported) {
		t.Errorf("byte range playlist: %v", err)
	}
	reply = status(500, "")
	if _, err := PlanDirectSeek(ctx, srv.URL+"/pi", srv.URL+"/ps", nil, 0); err == nil {
		t.Error("init failure ignored")
	}
}

func TestMapFragmentsRefusesCorruptSegments(t *testing.T) {
	seg, offs := buildSegment(t, 0, 3, 100)
	moofSize := int(binary.BigEndian.Uint32(seg))
	mutate := func(at int, v []byte) []byte {
		b := bytes.Clone(seg)
		copy(b[at:], v)
		return b
	}
	u32 := func(v uint32) []byte { return binary.BigEndian.AppendUint32(nil, v) }
	for name, b := range map[string][]byte{
		"short":            seg[:10],
		"huge moof":        mutate(0, u32(1<<30)),
		"not a moof":       mutate(4, []byte("free")),
		"moof past file":   mutate(0, u32(uint32(len(seg)+100))),
		"broken moof":      mutate(8, []byte{0xff, 0xff, 0xff, 0xff}),
		"not mdat":         mutate(moofSize+4, []byte("free")),
		"tiny mdat":        mutate(moofSize, u32(4)),
		"mdat past file":   mutate(moofSize, u32(1<<20)),
		"largesize cut":    mutate(moofSize, u32(1))[:moofSize+10],
		"largesize absurd": mutate(moofSize, u32(1)),
		"no mdat":          seg[:moofSize],
	} {
		p := &DirectPlan{}
		if err := p.mapFragments(context.Background(), memRange(b), testTimescale, 99); err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
	p := &DirectPlan{}
	if err := p.mapFragments(context.Background(), memRange(seg), testTimescale, -5); err != nil || p.fragOff != 0 {
		t.Errorf("negative offset: %v, %d", err, p.fragOff)
	}
	// Stream from a cached segment starts at the chosen fragment
	var w bytes.Buffer
	plan := &DirectPlan{initBytes: []byte("init"), segCached: seg, fragOff: int64(offs[1])}
	if err := plan.Stream(context.Background(), &w); err != nil || !bytes.Equal(w.Bytes(), append([]byte("init"), seg[offs[1]:]...)) {
		t.Errorf("stream: %v", err)
	}
	for limit := range 2 {
		if err := plan.Stream(context.Background(), &failWrites{limit}); err == nil {
			t.Errorf("write failure %d ignored", limit)
		}
	}
}

type failWrites struct{ n int }

func (f *failWrites) Write(p []byte) (int, error) {
	if f.n <= 0 {
		return 0, io.ErrClosedPipe
	}
	f.n--
	return len(p), nil
}
