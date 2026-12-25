package m3u8safe

// Cross-engine fixture for the Go number parsing and fmt.Sscanf behaviour the playlist parser depends on:
// ADAM_COMPAT_WRITE=<dir> go test ./internal/m3u8safe -run TestScanCompatWrite writes <dir>/goparse/cases.json;
// the Rust port (engine-rs/crates/core, goparse) must agree on every case.

import (
	"bytes"
	"compress/gzip"
	"encoding/json"
	"fmt"
	"math"
	"math/rand"
	"os"
	"path/filepath"
	"strconv"
	"testing"
)

type scanCase struct {
	Fn   string `json:"fn"`
	In   string `json:"in"`
	Err  bool   `json:"err"`
	Out  string `json:"out"`
	Out2 string `json:"out2,omitempty"`
}

func scanInputs() []string {
	pieces := []string{"0", "1", "9", "10", "007", "255", "256", "-", "+", "_", ".", "e", "E", "p", "P", "x", "X", "a", "f", "5", "1e5", "0x", "0x1p3", "inf", "Inf", "infinity", "nan", "NaN", "@", " ", "\t", "\r", "é", "٣", "99999999999999999999", "9223372036854775807", "9223372036854775808", "-9223372036854775808", "1e999", "1e-999", "4.9e-324", "1.7976931348623157e308", "1.7976931348623159e308"}
	out := []string{"", "1", "-1", "+1", "1.5", ".5", "5.", "1_0", "0x1p-2", " 7", "7 ", "12abc", "abc", "1@2", "100@0", "1 @2", "@", "3872@0", "1.5e3", "0x.8p1", "1e", "1e+", "1e1_0", "+.5", "-inf", "+nan", "1__0", "0b1", "0o7", "1.5.5", "٣", "123456789012345678901234567890", "0.1", "2.5", "9.9", "15.123456789", "1e400", "-0", "+0", "00", "0x10", "0X1P+2", "1,5", "1;", "\n1", "1\n"}
	r := rand.New(rand.NewSource(20260303))
	for i := 0; i < 1200; i++ {
		n := 1 + r.Intn(5)
		s := ""
		for j := 0; j < n; j++ {
			s += pieces[r.Intn(len(pieces))]
		}
		out = append(out, s)
	}
	return out
}

func fbits(f float64) string { return strconv.FormatUint(math.Float64bits(f), 16) }

func TestScanCompatWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("ADAM_COMPAT_WRITE not set")
	}
	var cases []scanCase
	for _, in := range scanInputs() {
		add := func(fn string, out, out2 string, err error) {
			cases = append(cases, scanCase{Fn: fn, In: in, Err: err != nil, Out: out, Out2: out2})
		}
		f, err := strconv.ParseFloat(in, 64)
		add("parse_float", fbits(f), "", err)
		i, err := strconv.ParseInt(in, 10, 64)
		add("parse_int", strconv.FormatInt(i, 10), "", err)

		var v int64
		_, err = fmt.Sscanf(in, "%d", &v)
		add("scan_int", strconv.FormatInt(v, 10), "", err)
		var u8 uint8
		_, err = fmt.Sscanf(in, "%d", &u8)
		add("scan_u8", strconv.Itoa(int(u8)), "", err)
		var u64 uint64
		_, err = fmt.Sscanf(in, "%d", &u64)
		add("scan_u64", strconv.FormatUint(u64, 10), "", err)
		var fl float64
		_, err = fmt.Sscanf(in, "%f", &fl)
		add("scan_float", fbits(fl), "", err)
		var s string
		_, err = fmt.Sscanf(in, "%s", &s)
		add("scan_string", s, "", err)
		var a, b int64
		_, err = fmt.Sscanf(in, "%d@%d", &a, &b)
		add("scan_range", strconv.FormatInt(a, 10), strconv.FormatInt(b, 10), err)
		var w uint
		_, err = fmt.Sscanf("#WV-AUDIO-CHANNELS "+in, "#WV-AUDIO-CHANNELS %d", &w)
		add("scan_wv", strconv.FormatUint(uint64(w), 10), "", err)
		var w2 uint
		_, err = fmt.Sscanf("#WV-AUDIO-CHANNELS"+in, "#WV-AUDIO-CHANNELS %d", &w2)
		add("scan_wv_tight", strconv.FormatUint(uint64(w2), 10), "", err)
		var x, y int
		n, _ := fmt.Sscanf(in, "%dx%d", &x, &y)
		add("scan_res", strconv.Itoa(x), strconv.Itoa(y)+"/"+strconv.Itoa(n), nil)
	}
	data, err := json.Marshal(cases)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(dir, "goparse"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "goparse", "cases.json.gz"), gz(t, data), 0o644); err != nil {
		t.Fatal(err)
	}
	fmt.Println("wrote", len(cases), "cases")
}

func gz(t *testing.T, data []byte) []byte {
	var buf bytes.Buffer
	w := gzip.NewWriter(&buf)
	if _, err := w.Write(data); err != nil {
		t.Fatal(err)
	}
	if err := w.Close(); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}
