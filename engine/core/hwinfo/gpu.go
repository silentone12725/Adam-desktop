// Package hwinfo reads host hardware facts the engine can see and Electron cannot: Electron only reports the one GPU
// Chromium chose, and nothing at all when its GPU process is disabled or running in software. Only vendor and kind
// are kept (no model, serial or driver), because that is all the telemetry and the bug reporter need.
package hwinfo

import (
	"fmt"
	"regexp"
	"strconv"
	"strings"
)

// Kind says whether a GPU shares memory with the CPU (integrated) or has its own (discrete).
type Kind string

const (
	Integrated Kind = "integrated"
	Discrete   Kind = "discrete"
	Unknown    Kind = "unknown"
)

// GPU is one display adapter.
type GPU struct {
	Vendor string `json:"vendor"`
	Kind   Kind   `json:"kind"`
}

var vendors = map[uint16]string{
	0x10de: "NVIDIA", 0x1002: "AMD", 0x1022: "AMD", 0x8086: "Intel", 0x106b: "Apple", 0x1414: "Microsoft",
}

// VendorName is the display name for a PCI vendor id ("Other" for the rest).
func VendorName(id uint16) string {
	if n, ok := vendors[id]; ok {
		return n
	}
	return "Other"
}

// amdIntegratedMaxVRAM is the largest dedicated memory an AMD adapter can report and still be called integrated.
// An APU carves its "VRAM" out of system memory (typically 512 MiB to 2 GiB); a discrete card has its own. A card with
// 2 GiB or less of its own memory is therefore the one case this gets wrong, and a BIOS carve-out above 2 GiB the other.
const amdIntegratedMaxVRAM = 2 << 30

// Classify decides integrated or discrete from the PCI ids and the dedicated memory in bytes (vram < 0: not known).
func Classify(vendor, device uint16, vram int64) Kind {
	switch vendor {
	case 0x10de: // NVIDIA's desktop and laptop parts are all discrete
		return Discrete
	case 0x106b: // Apple silicon
		return Integrated
	case 0x8086:
		// Intel Arc (Alchemist 0x5690-0x56cf, Battlemage 0xe200-0xe2ff) is discrete; everything else is on the CPU.
		if (device >= 0x5690 && device <= 0x56cf) || (device >= 0xe200 && device <= 0xe2ff) {
			return Discrete
		}
		return Integrated
	case 0x1002, 0x1022:
		if vram < 0 {
			return Unknown
		}
		if vram <= amdIntegratedMaxVRAM {
			return Integrated
		}
		return Discrete
	}
	return Unknown
}

var windowsPCIID = regexp.MustCompile(`(?i)^pci\\ven_([0-9a-f]{4})&dev_([0-9a-f]{4})`)

// ParseWindowsDeviceID reads "PCI\VEN_10DE&DEV_2504&SUBSYS_..." into its vendor and device ids. Anything that is not a
// PCI adapter (a virtual or remote display driver, for instance) is refused.
func ParseWindowsDeviceID(id string) (vendor, device uint16, ok bool) {
	m := windowsPCIID.FindStringSubmatch(strings.TrimSpace(id))
	if m == nil {
		return 0, 0, false
	}
	v, err1 := strconv.ParseUint(m[1], 16, 16)
	d, err2 := strconv.ParseUint(m[2], 16, 16)
	if err1 != nil || err2 != nil {
		return 0, 0, false
	}
	return uint16(v), uint16(d), true
}

func newGPU(vendor, device uint16, vram int64) GPU {
	return GPU{Vendor: VendorName(vendor), Kind: Classify(vendor, device, vram)}
}

// Summary is what the telemetry sends: one vendor per kind, the discrete one first when both exist.
// "vendor" is the GPU doing the work (discrete if there is one), so older readers of that field keep their meaning.
func Summary(gpus []GPU) (vendor, igpu, dgpu string) {
	for _, g := range gpus {
		switch g.Kind {
		case Integrated:
			if igpu == "" {
				igpu = g.Vendor
			}
		case Discrete:
			if dgpu == "" {
				dgpu = g.Vendor
			}
		}
	}
	switch {
	case dgpu != "":
		vendor = dgpu
	case igpu != "":
		vendor = igpu
	case len(gpus) > 0:
		vendor = gpus[0].Vendor
	}
	return vendor, igpu, dgpu
}

// hex16 parses "0x10de" from a sysfs file.
func hex16(s string) (uint16, error) {
	n, err := strconv.ParseUint(strings.TrimPrefix(strings.TrimSpace(s), "0x"), 16, 32)
	if err != nil || n > 0xffff {
		return 0, fmt.Errorf("bad pci id %q", s)
	}
	return uint16(n), nil
}
