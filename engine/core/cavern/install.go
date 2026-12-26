package cavern

import (
	_ "embed"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"sync"

	"engine/internal/appdir"
)

// CavernCommit is the pinned Cavern commit; keep equal to CAVERN_COMMIT in scripts/install-cavern.sh.
const (
	CavernCommit = "42c5850c3ead324e303c87e8e6d99142851e3b17"
	CavernRepo   = "https://github.com/VoidXH/Cavern"
	project      = "CavernSamples/CavernPipeServer.Multiplatform"
)

// pipePatch makes Cavern's pipe server usable as a stream renderer: it cannot read from its own queue or stream replies as
// it stands. It equals scripts/cavern-pipe.patch (a test keeps them identical).
//
//go:embed cavern-pipe.patch
var pipePatch []byte

// InstalledPath is where the engine puts the server it built.
func InstalledPath() string { return filepath.Join(appdir.Config(), "cavern", "CavernPipeServer") }

func installed() string {
	p := InstalledPath()
	if st, err := os.Stat(p); err == nil && st.Mode().IsRegular() {
		return p
	}
	return ""
}

// Phase is the state of an install.
type Phase string

const (
	PhaseIdle    Phase = "idle"
	PhaseRunning Phase = "running"
	PhaseDone    Phase = "done"
	PhaseFailed  Phase = "failed"
)

// Status is what the status route shows of an install.
type Status struct {
	Phase   Phase  `json:"phase"`
	Message string `json:"message"`
}

// Installer runs one install at a time and keeps its progress readable.
type Installer struct {
	mu sync.Mutex
	st Status
}

// NewInstaller returns an idle installer.
func NewInstaller() *Installer { return &Installer{st: Status{Phase: PhaseIdle}} }

// Status returns the current state.
func (i *Installer) Status() Status {
	i.mu.Lock()
	defer i.mu.Unlock()
	return i.st
}

// Start runs build on its own goroutine unless one is running (it then returns false). build reports progress through the
// function it is given and returns the finished server's path.
func (i *Installer) Start(build func(note func(string)) (string, error)) bool {
	i.mu.Lock()
	if i.st.Phase == PhaseRunning {
		i.mu.Unlock()
		return false
	}
	i.st = Status{Phase: PhaseRunning, Message: "starting"}
	i.mu.Unlock()
	go func() {
		note := func(m string) {
			i.mu.Lock()
			i.st.Message = m
			i.mu.Unlock()
		}
		p, err := build(note)
		i.mu.Lock()
		defer i.mu.Unlock()
		if err != nil {
			i.st = Status{Phase: PhaseFailed, Message: err.Error()}
			return
		}
		i.st = Status{Phase: PhaseDone, Message: p}
	}()
	return true
}

// ToolVersion reports whether a tool runs (--version) and what it printed first; "" when it does not.
func ToolVersion(tool string) string {
	out, err := exec.Command(tool, "--version").Output()
	if err != nil {
		return ""
	}
	line, _, _ := strings.Cut(string(out), "\n")
	if line = strings.TrimSpace(line); line != "" {
		return line
	}
	return tool
}

// dotnetMajor is the major version of `dotnet --version` output such as 8.0.100.
func dotnetMajor(v string) (int, bool) {
	n, err := strconv.Atoi(strings.TrimSpace(strings.SplitN(v, ".", 2)[0]))
	return n, err == nil
}

func run(note func(string), what string, cmd *exec.Cmd) error {
	note(what)
	out, err := cmd.CombinedOutput()
	if err != nil {
		lines := strings.Split(strings.TrimSpace(string(out)), "\n")
		if len(lines) > 6 {
			lines = lines[len(lines)-6:]
		}
		return fmt.Errorf("%s failed: %v: %s", what, err, strings.Join(lines, "\n"))
	}
	return nil
}

// BuildAndInstall fetches the pinned commit, applies the pipe patch, publishes the pipe server self-contained and installs
// it atomically.
func BuildAndInstall(note func(string)) (string, error) {
	return BuildAndInstallTo(InstalledPath(), note)
}

// BuildAndInstallTo is BuildAndInstall to a given path.
func BuildAndInstallTo(dest string, note func(string)) (string, error) {
	if runtime.GOOS == "windows" {
		//lint:ignore ST1005 Cavern is a product name; the Rust engine answers with the same words
		return "", errors.New("Cavern rendering is not available on Windows; the FFmpeg binaural path is used there")
	}
	if ToolVersion("git") == "" {
		return "", errors.New("git is needed to fetch Cavern and was not found")
	}
	v := ToolVersion("dotnet")
	if v == "" {
		return "", errors.New("the .NET SDK 8.0 is needed to build Cavern and was not found; install dotnet-sdk")
	}
	if n, ok := dotnetMajor(v); !ok || n < 8 {
		return "", fmt.Errorf("the .NET SDK 8.0 or newer is needed (found %s); install dotnet-sdk", v)
	}
	root, err := appdir.PrivateTemp()
	if err != nil {
		return "", fmt.Errorf("private temp folder: %w", err)
	}
	work, err := os.MkdirTemp(root, "cavern-build-")
	if err != nil {
		return "", fmt.Errorf("private temp folder: %w", err)
	}
	defer os.RemoveAll(work)

	src := filepath.Join(work, "Cavern")
	steps := []struct {
		what string
		cmd  *exec.Cmd
	}{
		{"preparing the source folder", exec.Command("git", "init", "-q", src)},
		{"downloading Cavern", gitIn(src, "fetch", "-q", "--depth=1", CavernRepo, CavernCommit)},
		{"checking out the pinned commit", gitIn(src, "checkout", "-q", "FETCH_HEAD")},
	}
	for _, s := range steps {
		if err := run(note, s.what, s.cmd); err != nil {
			return "", err
		}
	}
	patch := filepath.Join(work, "cavern-pipe.patch")
	if err := os.WriteFile(patch, pipePatch, 0o600); err != nil {
		return "", fmt.Errorf("write the patch: %w", err)
	}
	if err := run(note, "applying the pipe patch", gitIn(src, "apply", "--whitespace=nowarn", patch)); err != nil {
		return "", err
	}
	out := filepath.Join(work, "publish")
	if err := run(note, "building CavernPipeServer (this takes a few minutes)", exec.Command("dotnet", "publish",
		filepath.Join(src, project), "--configuration", "Release", "--runtime", "linux-x64", "--self-contained", "true",
		"-p:PublishSingleFile=true", "--output", out)); err != nil {
		return "", err
	}
	bin := ""
	for _, n := range []string{"CavernPipeServer", "CavernPipeServer.Multiplatform"} {
		if st, err := os.Stat(filepath.Join(out, n)); err == nil && st.Mode().IsRegular() {
			bin = filepath.Join(out, n)
			break
		}
	}
	if bin == "" {
		return "", errors.New("the build produced no CavernPipeServer executable")
	}
	note("installing")
	if err := installFile(bin, dest); err != nil {
		return "", err
	}
	return dest, nil
}

func gitIn(dir string, args ...string) *exec.Cmd {
	c := exec.Command("git", args...)
	c.Dir = dir
	return c
}

// installFile copies bin to dest through a temp name and a rename, mode 0755.
func installFile(bin, dest string) error {
	dir := filepath.Dir(dest)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return fmt.Errorf("create %s: %w", dir, err)
	}
	data, err := os.ReadFile(bin)
	if err != nil {
		return fmt.Errorf("copy the server: %w", err)
	}
	tmp := filepath.Join(dir, ".CavernPipeServer.tmp")
	if err := os.WriteFile(tmp, data, 0o755); err != nil {
		return fmt.Errorf("copy the server: %w", err)
	}
	if err := os.Rename(tmp, dest); err != nil {
		return fmt.Errorf("install the server: %w", err)
	}
	return nil
}
