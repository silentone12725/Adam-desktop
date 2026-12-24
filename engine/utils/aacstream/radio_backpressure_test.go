package aacstream

import (
	"context"
	"errors"
	"io"
	"sync"
	"testing"
	"time"
)

// The writer waits when the listener is behind, and the first reason a stream ended for is the one kept.
func TestRadioStreamBackpressureAndFirstError(t *testing.T) {
	prev := radioBufMax
	radioBufMax = 4
	t.Cleanup(func() { radioBufMax = prev })

	_, cancel := context.WithCancel(context.Background())
	rs := &RadioStream{cancel: cancel}
	rs.cond = sync.NewCond(&rs.mu)
	if _, err := rs.Write([]byte("abcdef")); err != nil {
		t.Fatal(err)
	}
	wrote := make(chan error, 1)
	go func() {
		_, err := rs.Write([]byte("g"))
		wrote <- err
	}()
	select {
	case err := <-wrote:
		t.Fatalf("a full buffer took more: %v", err)
	case <-time.After(50 * time.Millisecond):
	}
	buf := make([]byte, 16)
	if n, err := rs.Read(buf); n != 6 || err != nil {
		t.Fatalf("read %d %v", n, err)
	}
	select {
	case err := <-wrote:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("reading did not release the writer")
	}

	first := errors.New("first")
	rs.finish(first)
	rs.finish(errors.New("second"))
	if _, err := rs.Write([]byte("h")); !errors.Is(err, io.ErrClosedPipe) {
		t.Errorf("write after the end: %v", err)
	}
	if n, _ := rs.Read(buf); n != 1 {
		t.Errorf("buffered bytes lost: %d", n)
	}
	if _, err := rs.Read(buf); !errors.Is(err, first) {
		t.Errorf("err = %v", err)
	}
}
