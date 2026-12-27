//go:build !windows

package main

import "os"

func openPrivateVLCFile(dir string) (*os.File, error) { return openAnonymousVLCFile(dir) }
