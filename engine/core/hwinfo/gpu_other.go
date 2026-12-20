//go:build !linux && !windows

package hwinfo

// Detect has no source on this platform (macOS reports through Electron, which sees the one GPU there is).
func Detect() []GPU { return nil }
