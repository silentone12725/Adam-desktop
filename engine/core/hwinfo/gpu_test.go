package hwinfo

import "testing"

func TestClassify(t *testing.T) {
	cases := []struct {
		name           string
		vendor, device uint16
		vram           int64
		want           Kind
	}{
		{"nvidia is discrete", 0x10de, 0x2504, -1, Discrete},
		{"intel uhd is integrated", 0x8086, 0x9a49, -1, Integrated},
		{"intel arc alchemist is discrete", 0x8086, 0x56a0, -1, Discrete},
		{"intel arc battlemage is discrete", 0x8086, 0xe20b, -1, Discrete},
		{"amd apu with a small carve-out is integrated", 0x1002, 0x1681, 512 << 20, Integrated},
		{"amd card with its own memory is discrete", 0x1002, 0x73bf, 16 << 30, Discrete},
		{"amd with unknown memory stays unknown", 0x1002, 0x73bf, -1, Unknown},
		{"apple is integrated", 0x106b, 0x0001, -1, Integrated},
		{"an unlisted vendor is unknown", 0x1a03, 0x2000, -1, Unknown},
	}
	for _, c := range cases {
		if got := Classify(c.vendor, c.device, c.vram); got != c.want {
			t.Errorf("%s: got %s, want %s", c.name, got, c.want)
		}
	}
}

func TestParseWindowsDeviceID(t *testing.T) {
	v, d, ok := ParseWindowsDeviceID(`PCI\VEN_10DE&DEV_2504&SUBSYS_88ED1043&REV_A1`)
	if !ok || v != 0x10de || d != 0x2504 {
		t.Fatalf("got %x %x %v", v, d, ok)
	}
	for _, bad := range []string{``, `ROOT\BasicDisplay`, `USB\VID_1234&PID_5678`, `PCI\VEN_ZZZZ&DEV_0000`} {
		if _, _, ok := ParseWindowsDeviceID(bad); ok {
			t.Errorf("%q should be refused", bad)
		}
	}
}

func TestSummaryReportsBothAndPrefersTheDiscreteOne(t *testing.T) {
	gpus := []GPU{{"Intel", Integrated}, {"NVIDIA", Discrete}}
	if v, i, d := Summary(gpus); v != "NVIDIA" || i != "Intel" || d != "NVIDIA" {
		t.Fatalf("got %q %q %q", v, i, d)
	}
	if v, i, d := Summary([]GPU{{"AMD", Integrated}}); v != "AMD" || i != "AMD" || d != "" {
		t.Fatalf("igpu only: got %q %q %q", v, i, d)
	}
	if v, i, d := Summary([]GPU{{"Other", Unknown}}); v != "Other" || i != "" || d != "" {
		t.Fatalf("unknown only: got %q %q %q", v, i, d)
	}
	if v, i, d := Summary(nil); v != "" || i != "" || d != "" {
		t.Fatalf("none: got %q %q %q", v, i, d)
	}
}
