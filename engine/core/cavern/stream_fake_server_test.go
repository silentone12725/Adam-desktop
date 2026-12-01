package cavern

import (
	"bytes"
	"context"
	"encoding/binary"
	"errors"
	"io"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
)

// This test binary doubles as a stand-in for CavernPipeServer: when FAKE_CAVERN is set it serves the Unix socket
// the real server would, so Stream can be exercised end to end without .NET.
//
//	FAKE_CAVERN=echo   returns each input chunk as PCM, then the end-of-stream marker
//	FAKE_CAVERN=hang   accepts the connection and never answers
//	FAKE_CAVERN=exit   exits without opening the socket
func TestMain(m *testing.M) {
	if mode := os.Getenv("FAKE_CAVERN"); mode != "" {
		os.Exit(runFakeServer(mode))
	}
	os.Exit(m.Run())
}

func runFakeServer(mode string) int {
	if mode == "exit" {
		return 3
	}
	ln, err := net.Listen("unix", filepath.Join(os.Getenv("TMPDIR"), pipeName))
	if err != nil {
		return 2
	}
	defer ln.Close()
	conn, err := ln.Accept()
	if err != nil {
		return 2
	}
	defer conn.Close()
	var hdr [8]byte
	if _, err := io.ReadFull(conn, hdr[:]); err != nil || hdr[0] != 32 || hdr[1] != 1 || binary.LittleEndian.Uint16(hdr[2:4]) != 2 || binary.LittleEndian.Uint32(hdr[4:8]) != 1024 {
		return 4 // the handshake is part of the protocol
	}
	if mode == "hang" {
		time.Sleep(time.Minute)
		return 0
	}
	for {
		var lb [4]byte
		if _, err := io.ReadFull(conn, lb[:]); err != nil {
			return 5
		}
		n := int32(binary.LittleEndian.Uint32(lb[:]))
		if n < 0 {
			conn.Write([]byte{0xFF, 0xFF, 0xFF, 0xFF}) // end of stream
			return 0
		}
		data := make([]byte, n)
		if _, err := io.ReadFull(conn, data); err != nil {
			return 5
		}
		conn.Write(lb[:])
		conn.Write(data)
	}
}

func useFakeServer(t *testing.T, mode string) {
	t.Helper()
	if runtime.GOOS == "windows" {
		t.Skip("Cavern is Unix-only")
	}
	self, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv("HOME", t.TempDir())
	t.Setenv("ADAM_CAVERN", self)
	t.Setenv("FAKE_CAVERN", mode)
}

func TestStreamEndToEndThroughTheServer(t *testing.T) {
	useFakeServer(t, "echo")
	input := bytes.Repeat([]byte("ec3-frame-"), 1000) // larger than one 4096-byte feed chunk
	var out bytes.Buffer
	if err := NewCavernSource(bytesSource{data: input}).Stream(context.Background(), &out); err != nil {
		t.Fatal(err)
	}
	got := out.Bytes()
	if len(got) < 44 || string(got[:4]) != "RIFF" || string(got[8:12]) != "WAVE" || binary.LittleEndian.Uint32(got[40:44]) != 0xFFFFFFFF {
		t.Fatalf("the output must start with an open-ended WAV header, got %q", got[:min(len(got), 44)])
	}
	if !bytes.Equal(got[44:], input) {
		t.Errorf("the PCM the server returns must follow the header unchanged (%d bytes, want %d)", len(got)-44, len(input))
	}
}

func TestStreamReportsAServerThatNeverAppears(t *testing.T) {
	useFakeServer(t, "exit")
	ctx, cancel := context.WithTimeout(context.Background(), 400*time.Millisecond)
	defer cancel()
	err := NewCavernSource(bytesSource{data: []byte("x")}).Stream(ctx, io.Discard)
	if err == nil {
		t.Fatal("a server that exits without a socket must be an error")
	}
	if !errors.Is(err, context.DeadlineExceeded) && !strings.Contains(err.Error(), "socket") {
		t.Errorf("got %v", err)
	}
}

func TestStreamStopsWhenTheContextIsCancelled(t *testing.T) {
	useFakeServer(t, "hang")
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- NewCavernSource(bytesSource{data: []byte("x")}).Stream(ctx, io.Discard) }()
	time.Sleep(150 * time.Millisecond)
	cancel()
	select {
	case err := <-done:
		if err == nil {
			t.Error("a cancelled stream must report an error")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("Stream did not return after the context was cancelled; the server process would leak")
	}
}

func TestStreamReportsAFailingWriter(t *testing.T) {
	useFakeServer(t, "echo")
	err := NewCavernSource(bytesSource{data: []byte("x")}).Stream(context.Background(), errWriter{})
	if err == nil {
		t.Error("a writer that fails must be an error")
	}
}

type errWriter struct{}

func (errWriter) Write([]byte) (int, error) { return 0, errors.New("closed") }
