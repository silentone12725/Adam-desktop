package eqplay

import "testing"

// The WAV header holds the data size in 32 bits: a longer track must fall back, not wrap around.
func TestTooLongForWAVIsUnsupported(t *testing.T) {
	if _, err := finish(192000, 2, 3600); err == nil {
		t.Fatal("accepted a track whose float32 PCM exceeds 4 GiB")
	}
	if _, err := finish(192000, 2, 600); err != nil {
		t.Fatal(err)
	}
}
