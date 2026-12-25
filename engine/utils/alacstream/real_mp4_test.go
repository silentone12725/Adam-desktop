package alacstream

// Local-only check against a real fMP4 file, never run in CI:
//
//	ADAM_REAL_MP4=<file> ADAM_REAL_MP4_OUT=<json> go test ./utils/alacstream -run TestRealMP4Summary
//
// writes what the fork makes of it (the init and every fragment, re-encoded and hashed) for engine-rs to compare.

import (
	"bytes"
	"encoding/json"
	"os"
	"testing"
)

func TestRealMP4Summary(t *testing.T) {
	path, out := os.Getenv("ADAM_REAL_MP4"), os.Getenv("ADAM_REAL_MP4_OUT")
	if path == "" || out == "" {
		t.Skip("ADAM_REAL_MP4 and ADAM_REAL_MP4_OUT not set")
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	r := bytes.NewReader(data)
	init, off, err := ReadInitSegment(r)
	if err != nil {
		t.Fatal(err)
	}
	var ib bytes.Buffer
	_ = init.Encode(&ib)
	sum := map[string]any{"init_hash": fnv64(ib.Bytes()), "init_len": ib.Len(), "offset": off}
	var frags []map[string]any
	for {
		frag, o, err := ReadNextFragment(r, off)
		if err != nil || frag == nil {
			sum["end_err"] = err != nil
			break
		}
		off = o
		samples, _ := frag.GetFullSamples(nil)
		var b bytes.Buffer
		_ = frag.Encode(&b)
		frags = append(frags, map[string]any{"hash": fnv64(b.Bytes()), "len": b.Len(), "samples": len(samples)})
	}
	sum["fragments"] = frags
	sum["file_len"] = len(data)
	sum["consumed"] = off
	j, _ := json.Marshal(sum)
	if err := os.WriteFile(out, j, 0o600); err != nil {
		t.Fatal(err)
	}
}
