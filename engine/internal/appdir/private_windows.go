//go:build windows

package appdir

import "os"

// The per-user temp directory on Windows is already private to the user. The mode bits say nothing here: every
// directory reports 0777.
func privateToUser(os.FileInfo) bool { return true }
