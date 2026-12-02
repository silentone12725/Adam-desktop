package drm

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

func setAuth(m *DRMManager, a AuthState) {
	m.mu.Lock()
	m.snapshot.State.Authentication = a
	m.mu.Unlock()
}

func identityManager(t *testing.T) (*DRMManager, string, *IdentityStore) {
	t.Helper()
	t.Setenv(deviceProfileEnv, "")
	base := newIdentityDir(t)
	m := newTestManager(t, base, newFake())
	return m, base, NewIdentityStore(base)
}

func TestChangeIdentityRefusesUnlessSignedOut(t *testing.T) {
	for name, state := range map[string]AuthState{
		"signed in": AuthSignedIn, "signing in": AuthSigningIn, "waiting for a code": AuthChallenging,
	} {
		m, base, s := identityManager(t)
		writeSignedIn(t, base, "aaaaaaaaaaaaaaaa")
		setAuth(m, state)
		ran := false
		err := m.ChangeIdentity(context.Background(), func() error { ran = true; return nil })
		if !errors.Is(err, ErrIdentityLocked) || ran {
			t.Errorf("%s: err %v, step ran %v", name, err, ran)
		}
		if !exists(base, "adi.pb") || !exists(base, "device-id") || !exists(base, "MUSIC_TOKEN") {
			t.Errorf("%s: a refused change must not touch any file", name)
		}
		if err := m.IdentityLocked(); !errors.Is(err, ErrIdentityLocked) {
			t.Errorf("%s: IdentityLocked = %v", name, err)
		}
		_ = s
	}
}

func TestChangeIdentityRefusesWhileASignInRunsOrALogoutIsPending(t *testing.T) {
	m, base, _ := identityManager(t)
	m.signingIn.Store(true)
	if err := m.ChangeIdentity(context.Background(), func() error { return nil }); !errors.Is(err, ErrIdentityLocked) {
		t.Fatalf("while signing in: %v", err)
	}
	if !m.signingIn.Load() {
		t.Fatal("a refused change must leave the sign-in flag as it was")
	}
	m.signingIn.Store(false)

	if err := m.session.MarkLogoutPending(scopeAccount); err != nil {
		t.Fatal(err)
	}
	if err := m.ChangeIdentity(context.Background(), func() error { return nil }); !errors.Is(err, ErrIdentityLocked) {
		t.Fatalf("with a sign-out pending: %v", err)
	}
	_ = base
}

func TestChangeIdentityWipesThenAppliesBeforeTheGateReopens(t *testing.T) {
	m, base, s := identityManager(t)
	writeSignedIn(t, base, "aaaaaaaaaaaaaaaa")
	setAuth(m, AuthSignedOut)

	var gateDuringStep gateState
	var filesDuringStep []string
	err := m.ChangeIdentity(context.Background(), func() error {
		gateDuringStep = m.gateNow()
		for _, n := range append(append([]string{}, deviceNames...), accountNames...) {
			if exists(base, n) {
				filesDuringStep = append(filesDuringStep, n)
			}
		}
		return s.SetPreset("pixel-8")
	})
	if err != nil {
		t.Fatal(err)
	}
	if gateDuringStep != gateSigningOut {
		t.Fatalf("the step must run while the gate is closed, was %v", gateDuringStep)
	}
	if len(filesDuringStep) != 0 {
		t.Fatalf("the step must run after the wipe, but these existed: %v", filesDuringStep)
	}
	if m.gateNow() != gateOpen {
		t.Fatal("the gate must reopen afterwards")
	}
	assertGone(t, base, "adi.pb", "IC-Info.sids", "fsi.pdat", "MUSIC_TOKEN", "session-ready")
	if a := s.Active(); a.Profile != "pixel-8" || a.Registered {
		t.Fatalf("after the change: %+v", a)
	}
	info, err := DeviceInfo(base)
	if err != nil || !strings.Contains(info, "/Android/14/Google Pixel 8/") || strings.HasSuffix(info, "aaaaaaaaaaaaaaaa") {
		t.Fatalf("the next start must use the new model and a new Android ID: %q %v", info, err)
	}
	if m.signingIn.Load() {
		t.Fatal("the sign-in flag must be released")
	}
}

func TestChangeIdentityRestoresASavedIdentityAndKeepsItsAndroidID(t *testing.T) {
	m, base, s := identityManager(t)
	putIdentity(t, base, "aaaaaaaaaaaaaaaa", "pixel-8", true)
	saved, err := s.Save("Mine")
	if err != nil {
		t.Fatal(err)
	}
	// Move to another identity, then back.
	if err := m.ChangeIdentity(context.Background(), func() error { return s.SetPreset("nothing-2") }); err != nil {
		t.Fatal(err)
	}
	if id := s.activeAndroidID(); id == "aaaaaaaaaaaaaaaa" {
		t.Fatal("the wipe must have removed the old Android ID")
	}
	if err := m.ChangeIdentity(context.Background(), func() error { return s.Restore(saved.ID) }); err != nil {
		t.Fatal(err)
	}
	if id := s.activeAndroidID(); id != "aaaaaaaaaaaaaaaa" {
		t.Fatalf("restored Android ID %q", id)
	}
	if a := s.Active(); a.Profile != "pixel-8" || !a.Registered || a.SavedAs != saved.ID {
		t.Fatalf("restored identity: %+v", a)
	}
	info, _ := DeviceInfo(base)
	if !strings.HasSuffix(info, "aaaaaaaaaaaaaaaa") || !strings.Contains(info, "Google Pixel 8") {
		t.Fatalf("device string after restore: %q", info)
	}
}

func TestChangeIdentityReportsAFailedStepAndStillReopensTheGate(t *testing.T) {
	m, base, _ := identityManager(t)
	writeSignedIn(t, base, "aaaaaaaaaaaaaaaa")
	boom := errors.New("boom")
	if err := m.ChangeIdentity(context.Background(), func() error { return boom }); !errors.Is(err, boom) {
		t.Fatalf("the step's error must reach the caller: %v", err)
	}
	if m.gateNow() != gateOpen || m.signingIn.Load() {
		t.Fatal("a failed step must not leave the manager closed")
	}
	// The wipe happened: the identity is gone, and a fresh one is made at the next start.
	assertGone(t, base, "adi.pb", "device-id")
}

func TestChangeIdentityKeepsASignInOutWhileItRuns(t *testing.T) {
	m, base, s := identityManager(t)
	writeSignedIn(t, base, "aaaaaaaaaaaaaaaa")
	inStep, release := make(chan struct{}), make(chan struct{})
	done := make(chan error, 1)
	go func() {
		done <- m.ChangeIdentity(context.Background(), func() error {
			close(inStep)
			<-release
			return s.SetPreset("xiaomi-13")
		})
	}()
	<-inStep
	// While the change runs: no sign-in, no second change, no sign-out.
	if err := m.Authenticate(context.Background(), Credentials{}); !errors.Is(err, ErrSignInRunning) {
		t.Errorf("a sign-in during a change must be refused, got %v", err)
	}
	if err := m.ChangeIdentity(context.Background(), func() error { return nil }); !errors.Is(err, ErrIdentityLocked) {
		t.Errorf("a second change must be refused, got %v", err)
	}
	if err := m.IdentityLocked(); !errors.Is(err, ErrIdentityLocked) {
		t.Errorf("IdentityLocked during a change: %v", err)
	}
	close(release)
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("the change did not finish")
	}
	if err := m.IdentityLocked(); err != nil {
		t.Fatalf("after the change: %v", err)
	}
}

// Many callers at once: exactly one change runs at a time, the others are refused, nothing deadlocks, and the data
// race detector stays quiet.
func TestChangeIdentityConcurrentCallers(t *testing.T) {
	m, base, s := identityManager(t)
	writeSignedIn(t, base, "aaaaaaaaaaaaaaaa")
	var wg sync.WaitGroup
	var mu sync.Mutex
	ok, locked := 0, 0
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			err := m.ChangeIdentity(context.Background(), func() error { time.Sleep(20 * time.Millisecond); return s.SetPreset("pixel-8") })
			mu.Lock()
			defer mu.Unlock()
			switch {
			case err == nil:
				ok++
			case errors.Is(err, ErrIdentityLocked):
				locked++
			default:
				t.Errorf("unexpected error: %v", err)
			}
		}()
	}
	wg.Wait()
	if ok < 1 || ok+locked != 8 {
		t.Fatalf("ok %d locked %d", ok, locked)
	}
}

func TestChangeIdentityRefusesAfterShutdown(t *testing.T) {
	m, _, _ := identityManager(t)
	m.closed.Store(true)
	if err := m.ChangeIdentity(context.Background(), func() error { return nil }); err == nil {
		t.Fatal("a closed manager must refuse")
	}
}

func TestSignOutStillBehavesAsBefore(t *testing.T) {
	// The after-wipe step is optional: a plain sign-out and a forget-device pass through signOutWith unchanged.
	dir := t.TempDir()
	writeSignedIn(t, dir, "bbbbbbbbbbbbbbbb")
	m := newTestManager(t, dir, newFake())
	if _, err := m.Logout(context.Background()); err != nil {
		t.Fatal(err)
	}
	assertKept(t, dir, "device-id", "adi.pb")
	if _, err := m.ForgetDevice(context.Background()); err != nil {
		t.Fatal(err)
	}
	assertGone(t, dir, "device-id", "adi.pb")
	_ = filepath.Join
	_ = os.Remove
}
