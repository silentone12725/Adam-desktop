package fairplay

import (
	"bytes"
	"context"
	"testing"
	"time"
)

// Seeking to the start is the whole track through the same seekable source.
func TestCBCSSeekableSourceFromTheStart(t *testing.T) {
	tr, dialer, _, media := recoveryFixture(t)
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	src, actual := CBCSSeekableSource(testAdamID, dialer, media, 0).SourceFrom(0)
	if actual != 0 {
		t.Errorf("actual start = %v", actual)
	}
	var out bytes.Buffer
	if err := src.Stream(ctx, &out); err != nil {
		t.Fatal(err)
	}
	checkFragments(t, decodeOutput(t, out.Bytes()), tr.plain, 0)
}
