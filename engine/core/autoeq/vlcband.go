package autoeq

import "math"

// VLCBands are libvlc's ten equalizer band centres, in Hz.
var VLCBands = [10]float64{31.25, 62.5, 125, 250, 500, 1000, 2000, 4000, 8000, 16000}

// BandResponseDB is the magnitude in dB at f Hz of one RBJ biquad (EqualizerAPO's PK, LSC and HSC) at 48 kHz.
func BandResponseDB(b Band, f float64) float64 {
	const fs = 48000.0
	if !(b.Freq > 0 && b.Q > 0) {
		return 0
	}
	a := math.Pow(10, b.Gain/40)
	w0 := 2 * math.Pi * b.Freq / fs
	sw, cw := math.Sin(w0), math.Cos(w0)
	alpha := sw / (2 * b.Q)
	sq := 2 * math.Sqrt(a) * alpha
	var b0, b1, b2, a0, a1, a2 float64
	switch b.Type {
	case "PK":
		b0, b1, b2 = 1+alpha*a, -2*cw, 1-alpha*a
		a0, a1, a2 = 1+alpha/a, -2*cw, 1-alpha/a
	case "LSC":
		b0, b1, b2 = a*((a+1)-(a-1)*cw+sq), 2*a*((a-1)-(a+1)*cw), a*((a+1)-(a-1)*cw-sq)
		a0, a1, a2 = (a+1)+(a-1)*cw+sq, -2*((a-1)+(a+1)*cw), (a+1)+(a-1)*cw-sq
	case "HSC":
		b0, b1, b2 = a*((a+1)+(a-1)*cw+sq), -2*a*((a-1)+(a+1)*cw), a*((a+1)+(a-1)*cw-sq)
		a0, a1, a2 = (a+1)-(a-1)*cw+sq, 2*((a-1)-(a+1)*cw), (a+1)-(a-1)*cw-sq
	default:
		return 0
	}
	w := 2 * math.Pi * f / fs
	c1, s1, c2, s2 := math.Cos(w), math.Sin(w), math.Cos(2*w), math.Sin(2*w)
	num := math.Hypot(b0+b1*c1+b2*c2, b1*s1+b2*s2)
	den := math.Hypot(a0+a1*c1+a2*c2, a1*s1+a2*s2)
	if den == 0 {
		return 0
	}
	return 20 * math.Log10(num/den)
}

// VLCEqualizer is these settings as libvlc's fixed ten-band equalizer: an approximation of the parametric curve, with gains
// held to its +-20 dB range. ok is false without an enabled band.
func (s *Settings) VLCEqualizer() (preamp float32, amps [10]float32, ok bool) {
	var on []Band
	for _, b := range s.Bands {
		if b.Enabled {
			on = append(on, b)
		}
	}
	if len(on) == 0 {
		return 0, amps, false
	}
	clamp := func(v float64) float32 { return float32(math.Max(-20, math.Min(20, v))) }
	for i, f := range VLCBands {
		var db float64
		for _, b := range on {
			db += BandResponseDB(b, f)
		}
		amps[i] = clamp(db)
	}
	return clamp(s.Preamp), amps, true
}
