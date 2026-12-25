package drm

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// Every state is sent to the client by name, never as a number.
func TestStatesMarshalAsText(t *testing.T) {
	for _, v := range []interface{ String() string }{
		ProcessState(1), AuthState(1), FairPlayState(1), SessionState(1), RecoveryState(1), AuthChallengeType(1),
	} {
		b, err := json.Marshal(v)
		if err != nil || string(b) != `"`+v.String()+`"` || v.String() == "" {
			t.Errorf("%T: %s %v", v, b, err)
		}
	}
}

func TestSignInPausedMessageNeverSaysZeroMinutes(t *testing.T) {
	for until, want := range map[time.Duration]string{time.Second: "for 1 more", -time.Hour: "for 1 more", 10 * time.Minute: "for 10 more"} {
		if msg := (&SignInPausedError{Until: time.Now().Add(until)}).Error(); !strings.Contains(msg, want) {
			t.Errorf("%v: %q", until, msg)
		}
	}
}

type accountStub struct {
	DRMProvider
	err   error
	calls *int
}

func (a accountStub) GetAccount(context.Context) (AccountInfo, error) {
	*a.calls++
	return AccountInfo{}, a.err
}

func TestSessionValidityNeedsFilesThenALiveOrRecentSuccess(t *testing.T) {
	ctx := context.Background()
	dir := t.TempDir()
	s := NewSessionManager(dir)
	calls := 0
	check := func(want bool, p DRMProvider) {
		t.Helper()
		if got, err := s.IsSessionValid(ctx, p); got != want || err != nil {
			t.Errorf("valid = %v %v, want %v", got, err, want)
		}
	}
	ok := accountStub{calls: &calls}
	check(false, ok) // nothing on disk
	if s.SessionInfo() != nil {
		t.Error("info without files")
	}
	write(t, dir, "session-ready", "1")
	check(false, ok) // no token or storefront
	write(t, dir, "MUSIC_TOKEN", strings.Repeat("m", 60))
	write(t, dir, "STOREFRONT_ID", "143441")
	check(false, nil)
	check(false, accountStub{err: errors.New("expired"), calls: &calls})
	check(true, ok)
	before := calls
	check(true, accountStub{err: errors.New("unused"), calls: &calls})
	if calls != before {
		t.Error("a recent success was checked again")
	}
	if info := s.SessionInfo(); info == nil || info.StorefrontID == "" || info.MusicToken == "" {
		t.Errorf("info = %+v", info)
	}
	if s.StateFilePath() != filepath.Join(dir, "drm-state") || s.TwoFAFilePath() != filepath.Join(dir, "2fa.txt") {
		t.Error("control file paths")
	}
}

func TestDeviceIDFailures(t *testing.T) {
	file := filepath.Join(t.TempDir(), "f")
	if err := os.WriteFile(file, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := DeviceInfo(filepath.Join(file, "sub")); err == nil {
		t.Error("a device ID was made under a file")
	}
	// a directory squatting on the ID file: neither link nor rename can publish an ID
	dir := t.TempDir()
	if err := os.MkdirAll(filepath.Join(dir, deviceIDFile, "x"), 0o700); err != nil {
		t.Fatal(err)
	}
	if _, err := DeviceInfo(dir); err == nil {
		t.Error("published over a directory")
	}
	// a garbled file is replaced
	dir = t.TempDir()
	write(t, dir, deviceIDFile, "not hex")
	a, err := DeviceInfo(dir)
	b, _ := DeviceInfo(dir)
	if err != nil || a != b || strings.Contains(a, "not hex") {
		t.Errorf("%q %q %v", a, b, err)
	}
}
