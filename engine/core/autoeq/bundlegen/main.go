// Command bundlegen builds autoeq-presets.bin.gz: every model in AutoEQ's index with its default-target parametric profile,
// fetched from autoeq.app. It runs at release time (scripts/build-autoeq-bundle.sh), never in routine builds.
package main

import (
	"compress/gzip"
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"log"
	"os"
	"sync"
	"time"

	"engine/core/autoeq"
)

func main() {
	out := flag.String("out", "autoeq-presets.bin.gz", "output file")
	par := flag.Int("parallel", 4, "requests at a time")
	limit := flag.Int("limit", 0, "stop after this many models (testing)")
	flag.Parse()
	ctx := context.Background()
	models, err := autoeq.FetchIndex(ctx)
	if err != nil {
		log.Fatal(err)
	}
	if *limit > 0 && len(models) > *limit {
		models = models[:*limit]
	}
	entries := make([]autoeq.BundleEntry, len(models))
	ok := make([]bool, len(models))
	var wg sync.WaitGroup
	sem := make(chan struct{}, *par)
	for i, m := range models {
		wg.Add(1)
		sem <- struct{}{}
		go func(i int, m autoeq.Model) {
			defer wg.Done()
			defer func() { <-sem }()
			var s *autoeq.Settings
			for try := 0; try < 3 && s == nil; try++ {
				s, err = autoeq.FetchBands(ctx, m.Source, m.Form, m.Name, m.Rig, "")
				if err != nil {
					time.Sleep(time.Duration(try+1) * time.Second)
				}
			}
			if s == nil {
				return
			}
			e := autoeq.BundleEntry{Name: m.Name, Source: m.Source, Rig: m.Rig, Form: m.Form, Preamp: s.Preamp}
			for _, b := range s.Bands {
				e.Raw = append(e.Raw, []any{b.Type, b.Freq, b.Gain, b.Q})
			}
			entries[i], ok[i] = e, true
		}(i, m)
	}
	wg.Wait()
	b := autoeq.Bundle{Date: time.Now().UTC().Format("2006-01-02")}
	for i := range entries {
		if ok[i] {
			b.Entries = append(b.Entries, entries[i])
		}
	}
	f, err := os.Create(*out)
	if err != nil {
		log.Fatal(err)
	}
	zw, _ := gzip.NewWriterLevel(f, gzip.BestCompression)
	if err := json.NewEncoder(zw).Encode(b); err != nil {
		log.Fatal(err)
	}
	if err := zw.Close(); err != nil {
		log.Fatal(err)
	}
	f.Close()
	fmt.Printf("%d of %d models written to %s\n", len(b.Entries), len(models), *out)
}
