package export

import "testing"

func TestToolPathRefusesNetworkShares(t *testing.T) {
	for _, p := range []string{`\\host\share\ffmpeg.exe`, `//host/share/ffmpeg.exe`, `\\?\UNC\host\share\ffmpeg.exe`} {
		if validToolPath(p, "ffmpeg") {
			t.Errorf("accepted %s", p)
		}
	}
	for _, p := range []string{`C:\tools\ffmpeg.exe`, `ffmpeg.exe`} {
		if !validToolPath(p, "ffmpeg") {
			t.Errorf("refused %s", p)
		}
	}
}
