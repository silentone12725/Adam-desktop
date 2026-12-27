//go:build windows

package main

import (
	"crypto/rand"
	"fmt"
	"os"
	"path/filepath"
	"syscall"
)

const (
	fileAttributeTemporary = 0x00000100
	fileFlagDeleteOnClose  = 0x04000000
)

// openPrivateVLCFile makes a spool that Windows deletes when its handle closes, which it also does for a killed
// process. No share mode: nothing else can open it.
func openPrivateVLCFile(dir string) (*os.File, error) {
	name := filepath.Join(dir, "adam-vlc-"+rand.Text())
	p, err := syscall.UTF16PtrFromString(name)
	if err != nil {
		return nil, fmt.Errorf("VLC spool name: %w", err)
	}
	h, err := syscall.CreateFile(p, syscall.GENERIC_READ|syscall.GENERIC_WRITE, 0, nil, syscall.CREATE_NEW,
		fileAttributeTemporary|fileFlagDeleteOnClose, 0)
	if err != nil {
		return nil, fmt.Errorf("create VLC spool: %w", err)
	}
	return os.NewFile(uintptr(h), name), nil
}
