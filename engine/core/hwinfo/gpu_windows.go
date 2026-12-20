//go:build windows

package hwinfo

import (
	"encoding/binary"
	"golang.org/x/sys/windows/registry"
)

// The display adapter class: one numbered subkey per adapter, written by the driver that owns it.
const displayClassKey = `SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}`

// Detect lists the PCI display adapters the drivers registered.
func Detect() []GPU {
	class, err := registry.OpenKey(registry.LOCAL_MACHINE, displayClassKey, registry.ENUMERATE_SUB_KEYS)
	if err != nil {
		return nil
	}
	defer class.Close()
	names, err := class.ReadSubKeyNames(-1)
	if err != nil {
		return nil
	}
	var out []GPU
	for _, n := range names {
		k, err := registry.OpenKey(registry.LOCAL_MACHINE, displayClassKey+`\`+n, registry.QUERY_VALUE)
		if err != nil {
			continue
		}
		id, _, err := k.GetStringValue("MatchingDeviceId")
		if err == nil {
			if vendor, device, ok := ParseWindowsDeviceID(id); ok {
				out = append(out, newGPU(vendor, device, dedicatedMemory(k)))
			}
		}
		k.Close()
	}
	return out
}

// dedicatedMemory reads HardwareInformation.qwMemorySize (a QWORD, though some drivers store it as 8 raw bytes).
func dedicatedMemory(k registry.Key) int64 {
	if n, _, err := k.GetIntegerValue("HardwareInformation.qwMemorySize"); err == nil {
		return int64(n)
	}
	if b, _, err := k.GetBinaryValue("HardwareInformation.qwMemorySize"); err == nil && len(b) >= 8 {
		return int64(binary.LittleEndian.Uint64(b))
	}
	return -1
}
