package autoeq

import (
	"context"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestFetchFailuresAreErrors(t *testing.T) {
	ctx := context.Background()
	for name, h := range map[string]http.HandlerFunc{
		"status": func(w http.ResponseWriter, _ *http.Request) { http.Error(w, "x", http.StatusBadGateway) },
		"body":   func(w http.ResponseWriter, _ *http.Request) { io.WriteString(w, "<html>") },
	} {
		calls := fakeAutoEQ(t, h)
		if _, err := FetchTargets(ctx); err == nil {
			t.Errorf("%s: targets", name)
		}
		if _, err := FetchIndex(ctx); err == nil {
			t.Errorf("%s: index", name)
		}
		*calls = 0
		if _, err := FetchBands(ctx, "s", "in-ear", "n", "r", ""); err == nil {
			t.Errorf("%s: bands", name)
		}
		if *calls != 1 {
			t.Errorf("%s: the default target was retried against itself (%d calls)", name, *calls)
		}
		*calls = 0
		if _, err := FetchFR(ctx, "s", "over-ear", "n", "r", "My Target"); err == nil {
			t.Errorf("%s: response", name)
		}
		if *calls != 2 {
			t.Errorf("%s: an unusable target must be retried once with the default (%d calls)", name, *calls)
		}
	}
}

func TestIndexFallsBackToTheStaleCacheAndBadSettingsAreReported(t *testing.T) {
	fakeAutoEQ(t, func(w http.ResponseWriter, _ *http.Request) { http.Error(w, "down", 500) })
	dir, err := cacheDir()
	if err != nil {
		t.Fatal(err)
	}
	p := filepath.Join(dir, "index.json")
	os.WriteFile(p, []byte(`[{"name":"n"}]`), 0o600)
	old := time.Now().Add(-48 * time.Hour)
	os.Chtimes(p, old, old)
	if got, err := FetchIndex(context.Background()); err != nil || len(got) != 1 || got[0].Name != "n" {
		t.Errorf("stale index = %v %v", got, err)
	}

	cfg, err := configDir()
	if err != nil {
		t.Fatal(err)
	}
	eq := filepath.Join(cfg, "eq.json")
	os.Remove(eq)
	if s, err := LoadSettings(); err != nil || len(s.Bands) != 0 {
		t.Errorf("no file = %+v %v", s, err)
	}
	if err := os.MkdirAll(filepath.Join(eq, "x"), 0o700); err != nil {
		t.Fatal(err)
	}
	defer os.RemoveAll(eq)
	if _, err := LoadSettings(); err == nil {
		t.Error("an unreadable eq.json was reported as empty")
	}
	if SaveSettings(&Settings{}) == nil {
		t.Error("saved over a directory")
	}
}
