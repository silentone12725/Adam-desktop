package autoeq

import (
	"sync"
	"testing"
)

// A read while another request saves the EQ must see one whole file, never a truncated one.
func TestLoadSettingsDuringSave(t *testing.T) {
	t.Setenv("HOME", t.TempDir())
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
	s := &Settings{Bands: make([]Band, 64)}
	if err := SaveSettings(s); err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	wg.Go(func() {
		for range 300 {
			if err := SaveSettings(s); err != nil {
				t.Error(err)
				return
			}
		}
	})
	for range 3000 {
		if got, err := LoadSettings(); err != nil || len(got.Bands) != 64 {
			t.Errorf("read a partial file: %v", err)
			break
		}
	}
	wg.Wait()
}
