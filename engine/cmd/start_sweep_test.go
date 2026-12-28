package main

import (
	"context"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"testing"

	"engine/core/diskcache"
)

// A second engine that cannot start must leave the running one's unfinished downloads alone; the engine that does start
// drops the orphans. The servers are built by hand: NewAPIServer would warm a connection to Apple.
func TestUnfinishedDownloadsAreSweptOnlyByTheEngineThatStarts(t *testing.T) {
	t.Setenv("ADAM_AUTOEQ_WARM", "0")
	dir := t.TempDir()
	tmp := filepath.Join(dir, "sweep-alac.m4a.tmp")
	if err := os.WriteFile(tmp, []byte("partial"), 0o600); err != nil {
		t.Fatal(err)
	}
	server := func(port int) *APIServer {
		dc, err := diskcache.New(dir)
		if err != nil {
			t.Fatal(err)
		}
		ctx, cancel := context.WithCancel(context.Background())
		t.Cleanup(cancel)
		return &APIServer{port: port, diskCache: dc, shutdownCtx: ctx, shutdownStop: cancel, srv: &http.Server{}}
	}

	busy, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer busy.Close()
	if err := server(busy.Addr().(*net.TCPAddr).Port).Start(); err == nil {
		t.Fatal("started on a port that is in use")
	}
	if _, err := os.Stat(tmp); err != nil {
		t.Fatalf("an engine that never started removed a download in progress: %v", err)
	}

	first := server(0)
	if err := first.Start(); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(tmp); !os.IsNotExist(err) {
		t.Errorf("the orphaned download survived the start: %v", err)
	}
	first.Stop()
}
