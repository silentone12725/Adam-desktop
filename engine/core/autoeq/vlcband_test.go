package autoeq

import (
	"math"
	"testing"
)

func TestVLCEqualizerFollowsTheParametricCurve(t *testing.T) {
	s := &Settings{Preamp: -3, Bands: []Band{{Type: "PK", Freq: 1000, Gain: 6, Q: 1.41, Enabled: true}}}
	pre, amps, ok := s.VLCEqualizer()
	if !ok || pre != -3 {
		t.Fatalf("pre %v ok %v", pre, ok)
	}
	if math.Abs(float64(amps[5])-6) > 0.2 {
		t.Errorf("1 kHz band is %.2f dB, want about 6", amps[5])
	}
	if math.Abs(float64(amps[0])) > 0.5 || math.Abs(float64(amps[9])) > 0.5 {
		t.Errorf("far bands moved: %.2f %.2f", amps[0], amps[9])
	}
	// A low shelf lifts the bottom and leaves the top; gains are held to libvlc's range.
	s = &Settings{Bands: []Band{{Type: "LSC", Freq: 100, Gain: 40, Q: 0.7, Enabled: true}}}
	_, amps, _ = s.VLCEqualizer()
	if amps[0] != 20 || math.Abs(float64(amps[9])) > 0.5 {
		t.Errorf("shelf: %v", amps)
	}
}

func TestVLCEqualizerNeedsAnEnabledBand(t *testing.T) {
	if _, _, ok := (&Settings{}).VLCEqualizer(); ok {
		t.Error("empty settings")
	}
	if _, _, ok := (&Settings{Bands: []Band{{Type: "PK", Freq: 1000, Gain: 6, Q: 1}}}).VLCEqualizer(); ok {
		t.Error("only a disabled band")
	}
	if BandResponseDB(Band{Type: "PK", Freq: 0, Gain: 6, Q: 1}, 1000) != 0 {
		t.Error("a zero frequency has no response")
	}
}
