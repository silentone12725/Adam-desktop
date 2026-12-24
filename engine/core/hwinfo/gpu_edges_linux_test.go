package hwinfo

import (
	"io/fs"
	"testing"
	"testing/fstest"
)

func TestDetectFSOddAdapters(t *testing.T) {
	sys := fstest.MapFS{}
	add := func(card, vendor, device, vram string) {
		d := "class/drm/" + card + "/device/"
		sys[d+"class"] = &fstest.MapFile{Data: []byte("0x030000\n")}
		sys[d+"vendor"] = &fstest.MapFile{Data: []byte(vendor)}
		sys[d+"device"] = &fstest.MapFile{Data: []byte(device)}
		if vram != "" {
			sys[d+"mem_info_vram_total"] = &fstest.MapFile{Data: []byte(vram)}
		}
	}
	add("card0", "0x10de", "0x2484", "not a number")
	add("card1", "0x10000", "0x1", "") // not a PCI id
	add("card2", "0x8086", "zz", "")
	if got := detectFS(sys); len(got) != 1 || got[0].Vendor != VendorName(0x10de) {
		t.Errorf("gpus = %+v", got)
	}
	// one adapter linked under two card names is counted once
	link := &fstest.MapFile{Mode: fs.ModeSymlink, Data: []byte("../../pci0/0000:01:00.0")}
	linked := linkFS{sys, map[string]string{"class/drm/card0/device": string(link.Data), "class/drm/card3/device": string(link.Data)}}
	add("card3", "0x10de", "0x2484", "8589934592")
	if got := detectFS(linked); len(got) != 1 {
		t.Errorf("linked adapter counted %d times", len(got))
	}
}

type linkFS struct {
	fstest.MapFS
	links map[string]string
}

func (l linkFS) ReadLink(name string) (string, error) {
	if t, ok := l.links[name]; ok {
		return t, nil
	}
	return "", fs.ErrNotExist
}
