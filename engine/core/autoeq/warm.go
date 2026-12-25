package autoeq

import (
	"context"
	"log"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"time"
)

// WarmStatus is the progress of the background download of every model's default-target profile into this machine's cache.
type WarmStatus struct {
	Running bool `json:"running"`
	Done    int  `json:"done"`
	Total   int  `json:"total"`
	Failed  int  `json:"failed"`
}

var warmDone, warmTotal, warmFailed atomic.Int64
var warmRunning atomic.Bool

// Warming reports the current progress (zero values before the first run).
func Warming() WarmStatus {
	return WarmStatus{Running: warmRunning.Load(), Done: int(warmDone.Load()), Total: int(warmTotal.Load()), Failed: int(warmFailed.Load())}
}

// Warm downloads the model list and then each model's default-target profile into the cache, one request at a time with a short
// pause, so autoeq.app is not hammered (about 8,850 small requests, roughly an hour). It is resumable: a profile already cached is
// skipped, so every later start only fetches what is missing, and stopping the engine loses nothing. Nothing is shipped or
// redistributed: each user's engine fetches the data for that user, as when picking a model by hand. It runs once at a time.
func Warm(ctx context.Context, pause time.Duration) {
	if !warmRunning.CompareAndSwap(false, true) {
		return
	}
	defer warmRunning.Store(false)
	models, err := FetchIndex(ctx)
	if err != nil || len(models) == 0 {
		return
	}
	warmDone.Store(0)
	warmFailed.Store(0)
	warmTotal.Store(int64(len(models)))
	fails := 0
	for _, m := range models {
		if ctx.Err() != nil {
			return
		}
		if cachedBands(m.Source, m.Form, m.Name, m.Rig) {
			warmDone.Add(1)
			continue
		}
		if _, err := FetchBands(ctx, m.Source, m.Form, m.Name, m.Rig, ""); err != nil {
			warmFailed.Add(1)
			// Offline or the site is down: stop quietly instead of hammering; the next start resumes. A 422 is the site
			// answering that it cannot equalise this one model (it lists a few without a measurement), so it does not count:
			// those stay uncached and would otherwise add up to a pause at the same place on every start.
			if !strings.HasSuffix(err.Error(), "HTTP 422") {
				fails++
			}
			if fails >= 5 {
				log.Printf("[autoeq] warm-up paused after repeated failures: %v", err)
				return
			}
		} else {
			fails = 0
			warmDone.Add(1)
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(pause):
		}
	}
	log.Printf("[autoeq] preset cache complete: %d profiles", warmDone.Load())
}

// cachedBands reports whether the default-target profile of a model is already on disk.
func cachedBands(source, form, name, rig string) bool {
	dir, err := cacheDir()
	if err != nil {
		return false
	}
	_, err = os.Stat(filepath.Join(dir, slugify(source+"_"+name+"_"+DefaultTarget(form))+"_bands.json"))
	return err == nil
}
