package vlog

import (
	"bytes"
	"log"
	"strings"
	"testing"
)

func capture(t *testing.T) *bytes.Buffer {
	t.Helper()
	var buf bytes.Buffer
	prevOut, prevFlags, prevEnabled := log.Writer(), log.Flags(), enabled
	log.SetOutput(&buf)
	log.SetFlags(log.Lshortfile)
	t.Cleanup(func() { log.SetOutput(prevOut); log.SetFlags(prevFlags); enabled = prevEnabled })
	return &buf
}

func TestPrintfIsSilentUnlessEnabled(t *testing.T) {
	buf := capture(t)
	enabled = false
	Printf("hidden %d", 1)
	if buf.Len() != 0 {
		t.Fatalf("printed while disabled: %q", buf.String())
	}
}

func TestPrintfFormatsAndReportsTheCaller(t *testing.T) {
	buf := capture(t)
	enabled = true
	Printf("track %s took %dms", "abc", 42)
	got := buf.String()
	if !strings.Contains(got, "track abc took 42ms") {
		t.Fatalf("message not formatted: %q", got)
	}
	if !strings.Contains(got, "vlog_test.go") {
		t.Fatalf("the log line should name the caller, not vlog.go: %q", got)
	}
}
