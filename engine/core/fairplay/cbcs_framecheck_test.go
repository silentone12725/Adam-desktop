package fairplay

import (
	"bytes"
	"context"
	"errors"
	"testing"
	"time"

	"engine/utils/alacstream"
)

// wrongContentKey makes FairPlay "succeed" on the content key with the wrong
// bytes, which is the failure behind silent, undecodable cached ALAC.
var wrongContentKey = bytes.Repeat([]byte{0x77}, 16)

func TestCBCSRefusesDecryptThatSucceedsWithTheWrongKey(t *testing.T) {
	tr := buildTrack(t, 4, 1, 12, true)
	fp := newFakeFairPlay(t, map[string][]byte{cbcsPrefetchKey: prefetchAK, testContentKey: wrongContentKey})
	keys := []string{cbcsPrefetchKey, testContentKey, "", ""}

	var out bytes.Buffer
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	err := CBCSSource(testAdamID, DialerFromAddr(fp.ln.Addr().String()), serveFile(t, tr.file), keys, 0).Stream(ctx, &out)
	if err == nil {
		t.Fatal("stream succeeded although the content key decrypted to noise")
	}
	if !errors.Is(err, alacstream.ErrImplausibleAudio) {
		t.Fatalf("error = %v, want ErrImplausibleAudio", err)
	}
	if errors.Is(err, context.DeadlineExceeded) {
		t.Fatal("stream hung instead of failing")
	}
	for _, f := range decodeOutputPrefix(out.Bytes()) {
		if f > 0 {
			t.Fatalf("fragment %d of noise was written", f)
		}
	}
}

func TestCBCSAcceptsRealLookingFrames(t *testing.T) {
	tr := buildTrack(t, 4, 1, 12, true)
	fp := newFakeFairPlay(t, map[string][]byte{cbcsPrefetchKey: prefetchAK, testContentKey: contentAK})
	keys := []string{cbcsPrefetchKey, testContentKey, "", ""}

	var out bytes.Buffer
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if err := CBCSSource(testAdamID, DialerFromAddr(fp.ln.Addr().String()), serveFile(t, tr.file), keys, 0).Stream(ctx, &out); err != nil {
		t.Fatal(err)
	}
	checkFragments(t, decodeOutput(t, out.Bytes()), tr.plain, 0)
}
