//go:build linux

package hwinfo

import (
	"io/fs"
	"os"
	"path"
	"strconv"
	"strings"
)

// Detect lists the display adapters the kernel knows about.
func Detect() []GPU { return detectFS(os.DirFS("/sys")) }

// detectFS reads /sys/class/drm/card<N>/device/{class,vendor,device,mem_info_vram_total}. Connector entries
// ("card0-eDP-1") and render nodes are skipped, and one adapter reached by two names is counted once.
func detectFS(sys fs.FS) []GPU {
	entries, err := fs.ReadDir(sys, "class/drm")
	if err != nil {
		return nil
	}
	var out []GPU
	seen := map[string]bool{}
	for _, e := range entries {
		name := e.Name()
		if !strings.HasPrefix(name, "card") || strings.ContainsRune(name, '-') {
			continue
		}
		dev := path.Join("class/drm", name, "device")
		class, err := read(sys, path.Join(dev, "class"))
		if err != nil || !strings.HasPrefix(strings.TrimPrefix(class, "0x"), "03") { // 0x03xxxx: display controller
			continue
		}
		vendor, err1 := readHex(sys, path.Join(dev, "vendor"))
		device, err2 := readHex(sys, path.Join(dev, "device"))
		if err1 != nil || err2 != nil {
			continue
		}
		key := strconv.Itoa(int(vendor)) + ":" + strconv.Itoa(int(device)) + ":" + readLink(sys, dev)
		if seen[key] {
			continue
		}
		seen[key] = true
		vram := int64(-1)
		if s, err := read(sys, path.Join(dev, "mem_info_vram_total")); err == nil {
			if n, err := strconv.ParseInt(s, 10, 64); err == nil {
				vram = n
			}
		}
		out = append(out, newGPU(vendor, device, vram))
	}
	return out
}

func read(sys fs.FS, name string) (string, error) {
	b, err := fs.ReadFile(sys, name)
	return strings.TrimSpace(string(b)), err
}

func readHex(sys fs.FS, name string) (uint16, error) {
	s, err := read(sys, name)
	if err != nil {
		return 0, err
	}
	return hex16(s)
}

// readLink distinguishes two identical cards (same ids) by where they sit on the bus, when the filesystem can say.
func readLink(sys fs.FS, name string) string {
	if l, ok := sys.(fs.ReadLinkFS); ok {
		if t, err := l.ReadLink(name); err == nil {
			return t
		}
	}
	return name
}
