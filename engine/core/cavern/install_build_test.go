package cavern

import (
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

// fakeTools puts scripted git and dotnet commands alone on PATH.
func fakeTools(t *testing.T, scripts map[string]string) {
	t.Helper()
	if runtime.GOOS == "windows" {
		t.Skip("shell scripts")
	}
	dir := t.TempDir()
	for name, body := range scripts {
		if err := os.WriteFile(filepath.Join(dir, name), []byte("#!/bin/sh\n"+body+"\n"), 0o755); err != nil {
			t.Fatal(err)
		}
	}
	t.Setenv("PATH", dir+":/usr/bin:/bin")
	for _, tool := range []string{"git", "dotnet"} { // the real ones must not be found
		if _, ok := scripts[tool]; !ok {
			t.Setenv("PATH", dir)
		}
	}
}

const (
	gitOK    = `[ "$1" = init ] && /bin/mkdir -p "$3"; exit 0`
	dotnetOK = `if [ "$1" = --version ]; then echo 8.0.100; exit 0; fi
while [ $# -gt 0 ]; do if [ "$1" = --output ]; then out=$2; fi; shift; done
/bin/mkdir -p "$out"; echo server > "$out/CavernPipeServer"`
)

func TestBuildAndInstallPublishesAndInstallsTheServer(t *testing.T) {
	fakeTools(t, map[string]string{"git": gitOK, "dotnet": dotnetOK})
	dest := filepath.Join(t.TempDir(), "sub", "CavernPipeServer")
	var notes []string
	got, err := BuildAndInstallTo(dest, func(m string) { notes = append(notes, m) })
	if err != nil || got != dest {
		t.Fatalf("%q, %v (%v)", got, err, notes)
	}
	b, _ := os.ReadFile(dest)
	st, _ := os.Stat(dest)
	if string(b) != "server\n" || st.Mode().Perm()&0o100 == 0 {
		t.Errorf("installed %q mode %v", b, st.Mode())
	}
	if len(notes) < 5 || notes[len(notes)-1] != "installing" {
		t.Errorf("progress = %q", notes)
	}
}

func TestBuildAndInstallFailures(t *testing.T) {
	note := func(string) {}
	for name, c := range map[string]struct {
		scripts map[string]string
		want    string
	}{
		"no git":     {map[string]string{}, "git is needed"},
		"no dotnet":  {map[string]string{"git": gitOK}, ".NET SDK 8.0 is needed"},
		"old dotnet": {map[string]string{"git": gitOK, "dotnet": `echo 6.0.400`}, "found 6.0.400"},
		"fetch fails": {map[string]string{"git": `case "$*" in init*) /bin/mkdir -p "$3";; --version) echo git;; *fetch*) echo no network; exit 1;; esac`, "dotnet": dotnetOK},
			"downloading Cavern failed"},
		"patch fails": {map[string]string{"git": `case "$*" in init*) /bin/mkdir -p "$3";; --version) echo git;; *apply*) printf '1\n2\n3\n4\n5\n6\n7\n8\n'; exit 1;; esac`, "dotnet": dotnetOK},
			"applying the pipe patch failed"},
		"publish fails": {map[string]string{"git": gitOK, "dotnet": `[ "$1" = --version ] && { echo 8.0.1; exit 0; }; exit 2`},
			"building CavernPipeServer"},
		"no binary": {map[string]string{"git": gitOK, "dotnet": `echo 9.0.1`}, "produced no CavernPipeServer"},
	} {
		fakeTools(t, c.scripts)
		_, err := BuildAndInstallTo(filepath.Join(t.TempDir(), "x"), note)
		if err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("%s: %v, want %q", name, err, c.want)
		}
		if name == "patch fails" && err != nil && strings.Contains(err.Error(), "\n1\n") {
			t.Errorf("only the last lines of the output belong in the error: %v", err)
		}
	}
}

func TestBuildAndInstallUsesTheDefaultPathAndReportsAnUnwritableOne(t *testing.T) {
	fakeTools(t, map[string]string{"git": gitOK, "dotnet": dotnetOK})
	blocker := filepath.Join(t.TempDir(), "file")
	os.WriteFile(blocker, nil, 0o600)
	if _, err := BuildAndInstallTo(filepath.Join(blocker, "x"), func(string) {}); err == nil {
		t.Error("installing under a regular file succeeded")
	}
	// a directory in the way of the destination fails the rename
	dest := filepath.Join(t.TempDir(), "d")
	os.MkdirAll(filepath.Join(dest, "keep"), 0o755)
	if _, err := BuildAndInstallTo(dest, func(string) {}); err == nil {
		t.Error("installing over a non-empty directory succeeded")
	}
	if err := installFile(filepath.Join(blocker, "missing"), filepath.Join(t.TempDir(), "y")); err == nil {
		t.Error("copying a missing binary succeeded")
	}
}

func TestToolVersion(t *testing.T) {
	fakeTools(t, map[string]string{"git": `echo "  git 9"; echo more`, "dotnet": `exit 0`, "quiet": `exit 0`})
	if got := ToolVersion("git"); got != "git 9" {
		t.Errorf("first line = %q", got)
	}
	if got := ToolVersion("quiet"); got != "quiet" {
		t.Errorf("a silent tool still runs: %q", got)
	}
	if got := ToolVersion("no-such-tool"); got != "" {
		t.Errorf("missing = %q", got)
	}
}
