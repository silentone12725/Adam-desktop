package main

import (
	"bufio"
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
)

type sseFrame struct {
	ID    string
	Event string
	Meta  struct {
		ID         int64  `json:"id"`
		Generation uint64 `json:"generation"`
		Reason     string `json:"reason"`
		Snapshot   bool   `json:"snapshot"`
	}
	Payload json.RawMessage
}

func readFrame(t *testing.T, br *bufio.Reader) (sseFrame, error) {
	t.Helper()
	var f sseFrame
	var data string
	for {
		line, err := br.ReadString('\n')
		if err != nil {
			return f, err
		}
		line = strings.TrimRight(line, "\r\n")
		switch {
		case line == "":
			if f.Event == "" {
				continue
			}
			var env struct {
				Meta    json.RawMessage `json:"meta"`
				Payload json.RawMessage `json:"payload"`
			}
			if err := json.Unmarshal([]byte(data), &env); err != nil {
				t.Fatalf("bad frame data %q: %v", data, err)
			}
			_ = json.Unmarshal(env.Meta, &f.Meta)
			f.Payload = env.Payload
			return f, nil
		case strings.HasPrefix(line, "id: "):
			f.ID = strings.TrimPrefix(line, "id: ")
		case strings.HasPrefix(line, "event: "):
			f.Event = strings.TrimPrefix(line, "event: ")
		case strings.HasPrefix(line, "data: "):
			data = strings.TrimPrefix(line, "data: ")
		}
	}
}

type sseServer struct {
	s      *APIServer
	url    string
	cancel context.CancelFunc // cancels the server's shutdown context
}

func newSSEServer(t *testing.T) *sseServer {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	epoch := newEpochManager()
	s := &APIServer{events: newEventBus(epoch), epoch: epoch, lifecycle: newEngineLifecycle(epoch), shutdownCtx: ctx}
	mux := http.NewServeMux()
	s.registerSystemRoutes(newRouteTable(mux))
	ts := httptest.NewServer(corsPreflightHandler(mux))
	t.Cleanup(func() { cancel(); ts.Close() })
	return &sseServer{s: s, url: ts.URL + "/api/v1/events", cancel: cancel}
}

func (ss *sseServer) connect(t *testing.T, lastID string) (*bufio.Reader, context.CancelFunc, *http.Response) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	req, _ := http.NewRequestWithContext(ctx, "GET", ss.url, nil)
	if lastID != "" {
		req.Header.Set("Last-Event-ID", lastID)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { resp.Body.Close() })
	return bufio.NewReader(resp.Body), cancel, resp
}

func (ss *sseServer) waitClients(t *testing.T, n int) {
	t.Helper()
	waitFor(t, "subscriber count", func() bool {
		ss.s.events.mu.Lock()
		defer ss.s.events.mu.Unlock()
		return len(ss.s.events.clients) == n
	})
}

func TestEventsStartWithASnapshotThenDeliverLiveEvents(t *testing.T) {
	ss := newSSEServer(t)
	br, _, resp := ss.connect(t, "")
	if ct := resp.Header.Get("Content-Type"); ct != "text/event-stream" {
		t.Fatalf("Content-Type = %q", ct)
	}

	snap, err := readFrame(t, br)
	if err != nil {
		t.Fatal(err)
	}
	if snap.Event != "engine.snapshot" || !snap.Meta.Snapshot || snap.Meta.Generation != 1 || snap.Meta.Reason != "engine-start" {
		t.Fatalf("first frame = %+v, want an engine-start snapshot at generation 1", snap)
	}
	var body struct {
		Snapshot struct {
			Capabilities map[string]bool `json:"capabilities"`
		} `json:"snapshot"`
	}
	if err := json.Unmarshal(snap.Payload, &body); err != nil || !body.Snapshot.Capabilities["musicVideo"] {
		t.Fatalf("snapshot payload %s (err %v)", snap.Payload, err)
	}

	ss.waitClients(t, 1)
	ss.s.events.emit("custom.event", map[string]string{"k": "v"})
	ev, err := readFrame(t, br)
	if err != nil {
		t.Fatal(err)
	}
	if ev.Event != "custom.event" || ev.Meta.Snapshot || ev.Meta.ID <= snap.Meta.ID {
		t.Fatalf("live frame = %+v after snapshot id %d", ev, snap.Meta.ID)
	}

	ss.s.epoch.Advance(EpochSessionChanged)
	ss.s.events.emit("after.advance", nil)
	ev, _ = readFrame(t, br)
	if ev.Event != "after.advance" || ev.Meta.Generation != 2 {
		t.Fatalf("a frame after the epoch advanced carries generation %d, want 2", ev.Meta.Generation)
	}
}

func TestEventsReplayWhatTheClientMissed(t *testing.T) {
	ss := newSSEServer(t)
	for i := 0; i < 3; i++ {
		ss.s.events.emit("missed", map[string]int{"n": i})
	}
	br, _, _ := ss.connect(t, "1") // saw event 1; 2 and 3 were missed

	snap, _ := readFrame(t, br)
	if snap.Event != "engine.snapshot" {
		t.Fatalf("first frame %q", snap.Event)
	}
	var ids []int64
	for i := 0; i < 2; i++ {
		f, err := readFrame(t, br)
		if err != nil || f.Event != "missed" {
			t.Fatalf("replay frame %d = %+v (err %v)", i, f, err)
		}
		ids = append(ids, f.Meta.ID)
	}
	if ids[0] != 2 || ids[1] != 3 {
		t.Fatalf("replayed ids %v, want [2 3]", ids)
	}
}

func TestEventsAskTheClientToResyncWhenItsHistoryIsUnknown(t *testing.T) {
	ss := newSSEServer(t)
	br, _, _ := ss.connect(t, "99999") // from a previous engine run: this bus never issued it
	if f, _ := readFrame(t, br); f.Event != "engine.snapshot" {
		t.Fatalf("first frame %q", f.Event)
	}
	f, err := readFrame(t, br)
	if err != nil || f.Event != "replay.truncated" {
		t.Fatalf("second frame = %+v (err %v), want replay.truncated", f, err)
	}
	var p struct {
		Requested int64  `json:"requestedAfter"`
		Reason    string `json:"reason"`
	}
	_ = json.Unmarshal(f.Payload, &p)
	if p.Requested != 99999 || p.Reason != "history_evicted" {
		t.Fatalf("payload %s", f.Payload)
	}
}

func TestEventsIgnoreAMalformedLastEventID(t *testing.T) {
	ss := newSSEServer(t)
	ss.s.events.emit("old", nil)
	br, _, _ := ss.connect(t, "not-a-number")
	if f, _ := readFrame(t, br); f.Event != "engine.snapshot" {
		t.Fatalf("first frame %q", f.Event)
	}
	ss.waitClients(t, 1)
	ss.s.events.emit("fresh", nil)
	if f, _ := readFrame(t, br); f.Event != "fresh" {
		t.Fatalf("got %q; a bad Last-Event-ID must behave like a first connect (no replay)", f.Event)
	}
}

func TestEventsUnsubscribeWhenTheClientLeaves(t *testing.T) {
	ss := newSSEServer(t)
	br, cancel, _ := ss.connect(t, "")
	readFrame(t, br)
	ss.waitClients(t, 1)
	cancel()
	ss.waitClients(t, 0)
}

func TestEventsEndWhenTheServerShutsDown(t *testing.T) {
	ss := newSSEServer(t)
	br, _, _ := ss.connect(t, "")
	readFrame(t, br)
	ss.waitClients(t, 1)
	ss.cancel()
	done := make(chan error, 1)
	go func() { _, err := io.Copy(io.Discard, br); done <- err }()
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("the stream outlived the server's shutdown context")
	}
	ss.waitClients(t, 0)
}

func TestEventsTellASlowClientToReconnect(t *testing.T) {
	ss := newSSEServer(t)
	br, _, _ := ss.connect(t, "")
	readFrame(t, br)
	ss.waitClients(t, 1)

	// Without reading, flood the stream until the handler blocks on the socket and its queue overflows.
	pad := strings.Repeat("x", 8<<10)
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) {
		ss.s.events.emit("flood", pad)
		ss.s.events.mu.Lock()
		n := len(ss.s.events.clients)
		ss.s.events.mu.Unlock()
		if n == 0 {
			break
		}
	}

	var sawLagged bool
	for {
		f, err := readFrame(t, br)
		if err != nil {
			break
		}
		if f.Event == "stream.lagged" {
			sawLagged = true
			break
		}
	}
	if !sawLagged {
		t.Fatal("a client that fell behind was cut off without a stream.lagged event")
	}
}

// ── server lifecycle over loopback TLS ───────────────────────────────────────

func freePort(t *testing.T) int {
	t.Helper()
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	return l.Addr().(*net.TCPAddr).Port
}

func newLifecycleServer(t *testing.T, port int) *APIServer {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	mux := http.NewServeMux()
	s := &APIServer{port: port, shutdownCtx: ctx, shutdownStop: cancel}
	s.registerSystemRoutes(newRouteTable(mux))
	s.srv = &http.Server{Handler: corsPreflightHandler(mux)}
	return s
}

func TestStartServesTheAPIOverPinnedLoopbackTLSAndStopReleasesThePort(t *testing.T) {
	certDir := t.TempDir()
	t.Setenv(loopbackCertDirEnv, certDir)
	port := freePort(t)
	s := newLifecycleServer(t, port)
	if err := s.Start(); err != nil {
		t.Fatal(err)
	}
	stopped := false
	t.Cleanup(func() {
		if !stopped {
			s.Stop()
		}
	})

	pemBytes, err := os.ReadFile(filepath.Join(certDir, loopbackCertPEMFile))
	if err != nil {
		t.Fatalf("the certificate was not published before serving: %v", err)
	}
	pool := x509.NewCertPool()
	if !pool.AppendCertsFromPEM(pemBytes) {
		t.Fatal("published PEM is not a certificate")
	}
	client := &http.Client{Timeout: 5 * time.Second, Transport: &http.Transport{TLSClientConfig: &tls.Config{RootCAs: pool, ServerName: "127.0.0.1"}}}
	resp, err := client.Get("https://127.0.0.1:" + strconv.Itoa(port) + "/api/v1/status")
	if err != nil {
		t.Fatal(err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK || strings.TrimSpace(string(body)) != `{"status":"ok"}` {
		t.Fatalf("%d %s", resp.StatusCode, body)
	}

	// A client that does not hold the pinned certificate is refused at the handshake.
	strict := &http.Client{Timeout: 5 * time.Second}
	if _, err := strict.Get("https://127.0.0.1:" + strconv.Itoa(port) + "/api/v1/status"); err == nil {
		t.Fatal("a client with default trust accepted the engine's self-signed certificate")
	}

	s.Stop()
	stopped = true
	if c, err := net.DialTimeout("tcp", "127.0.0.1:"+strconv.Itoa(port), 500*time.Millisecond); err == nil {
		c.Close()
		t.Fatal("the port still accepts connections after Stop")
	}
}

func TestStartFailsCleanlyWhenThePortIsTaken(t *testing.T) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	s := newLifecycleServer(t, l.Addr().(*net.TCPAddr).Port)
	if err := s.Start(); err == nil {
		s.Stop()
		t.Fatal("Start succeeded on a port that is already in use")
	}
}

func TestStartReleasesThePortWhenThePinnedCertCannotBePublished(t *testing.T) {
	notADir := filepath.Join(t.TempDir(), "file")
	if err := os.WriteFile(notADir, []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
	t.Setenv(loopbackCertDirEnv, filepath.Join(notADir, "sub"))
	port := freePort(t)
	s := newLifecycleServer(t, port)
	if err := s.Start(); err == nil {
		s.Stop()
		t.Fatal("Start succeeded although the certificate could not be published for pinning")
	}
	l, err := net.Listen("tcp", "127.0.0.1:"+strconv.Itoa(port))
	if err != nil {
		t.Fatalf("a failed Start left the port bound: %v", err)
	}
	l.Close()
}
