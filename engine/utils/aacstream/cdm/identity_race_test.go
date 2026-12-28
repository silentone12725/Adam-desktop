package wv

import (
	"sync"
	"testing"
)

// Every key request reloads the identity while others are being built from it (meaningful under -race).
func TestDefaultCDMWhileIdentityReloads(t *testing.T) {
	t.Setenv("ADAM_ADAMPLAY_DIR", t.TempDir())
	InitConstants()
	initData := make([]byte, 32)
	var wg sync.WaitGroup
	for range 4 {
		wg.Go(InitConstants)
		wg.Go(func() {
			if _, err := NewDefaultCDM(initData); err != nil {
				t.Error(err)
			}
		})
	}
	wg.Wait()
}
