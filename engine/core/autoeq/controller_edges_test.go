package autoeq

import (
	"math"
	"os"
	"testing"
)

func TestShelfResponsesAndUnknownTypes(t *testing.T) {
	low := Band{Type: "LSC", Freq: 100, Gain: 6, Q: 0.7, Enabled: true}
	high := Band{Type: "HSC", Freq: 8000, Gain: 6, Q: 0.7, Enabled: true}
	for name, c := range map[string]struct {
		b       Band
		f, want float64
	}{"low shelf below": {low, 10, 6}, "low shelf above": {low, 10000, 0}, "high shelf above": {high, 23000, 6},
		"high shelf below": {high, 100, 0}, "unknown": {Band{Type: "XX", Freq: 100, Q: 1, Gain: 6}, 100, 0},
		"no frequency": {Band{Type: "PK", Q: 1, Gain: 6}, 100, 0}} {
		if got := BandResponseDB(c.b, c.f); math.Abs(got-c.want) > 0.3 {
			t.Errorf("%s: %.2f dB, want %.2f", name, got, c.want)
		}
	}
}

// The device store reports a file it cannot read, the audio path falls back to the manual EQ, and a removed preset keeps
// a device only while it has a name.
func TestControllerStoreEdges(t *testing.T) {
	path, err := devicesPath()
	if err != nil {
		t.Fatal(err)
	}
	os.RemoveAll(path)
	t.Cleanup(func() { os.RemoveAll(path) })

	c := &Controller{}
	if err := c.Restore(DeviceStore{}); err != nil {
		t.Fatal(err)
	}
	if st, err := c.Snapshot(); err != nil || st.Devices == nil || len(st.Devices) != 0 {
		t.Errorf("restored = %+v %v", st, err)
	}
	if c.ActiveNow() == nil {
		t.Error("no active settings")
	}
	if err := c.RemovePreset("nobody"); err != nil {
		t.Errorf("removing what is not there: %v", err)
	}
	if err := os.WriteFile(path, []byte(`{}`), 0o600); err != nil {
		t.Fatal(err)
	}
	c.Reset()
	if st, err := c.Snapshot(); err != nil || st.Devices == nil {
		t.Errorf("a file without devices: %+v %v", st, err)
	}

	os.Remove(path)
	if err := os.MkdirAll(path+"/x", 0o700); err != nil {
		t.Fatal(err)
	}
	c.Reset()
	if _, err := c.Snapshot(); err == nil {
		t.Error("an unreadable store was reported as empty")
	}
	if err := c.RemovePreset("k"); err == nil {
		t.Error("removed from an unreadable store")
	}
	if c.Restore(DeviceStore{}) == nil {
		t.Error("wrote over a directory")
	}
	if c.ActiveNow() == nil {
		t.Error("the audio path lost its settings")
	}
}
