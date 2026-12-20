//go:build linux

package hwinfo

import (
	"testing"
	"testing/fstest"
)

func TestDetectFSFindsIntegratedAndDiscreteAndSkipsConnectors(t *testing.T) {
	sys := fstest.MapFS{
		"class/drm/card0/device/class":  {Data: []byte("0x030000\n")},
		"class/drm/card0/device/vendor": {Data: []byte("0x8086\n")},
		"class/drm/card0/device/device": {Data: []byte("0x9a49\n")},
		"class/drm/card1/device/class":  {Data: []byte("0x030200\n")},
		"class/drm/card1/device/vendor": {Data: []byte("0x10de\n")},
		"class/drm/card1/device/device": {Data: []byte("0x2504\n")},
		"class/drm/card0-eDP-1/status":  {Data: []byte("connected\n")},
		"class/drm/renderD128/x":        {Data: []byte("x")},
		"class/drm/card2/device/class":  {Data: []byte("0x060400\n")}, // a bridge, not a display
		"class/drm/card2/device/vendor": {Data: []byte("0x8086\n")},
		"class/drm/card2/device/device": {Data: []byte("0x0001\n")},
	}
	got := detectFS(sys)
	if len(got) != 2 || got[0] != (GPU{"Intel", Integrated}) || got[1] != (GPU{"NVIDIA", Discrete}) {
		t.Fatalf("got %+v", got)
	}
}

func TestDetectFSWithNoDRMReturnsNothing(t *testing.T) {
	if got := detectFS(fstest.MapFS{}); got != nil {
		t.Fatalf("got %+v", got)
	}
}
