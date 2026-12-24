package drm_test

import (
	"context"
	"errors"
	"testing"
	"time"

	"engine/core/drm"
)

// Every operation that needs DRM refuses without a session and never starts the backend.
func TestOperationsWithoutASessionNeverStartTheBackend(t *testing.T) {
	b := newMockBackend()
	m, _ := newUnitManager(t, b)
	ctx := context.Background()
	_, m3u8 := m.GetM3U8(ctx, 1)
	_, _, mv := m.GetProgressiveMVURL(ctx, 1)
	_, itun := m.DecryptItunSamples(ctx, 1, nil)
	_, cbcs := m.DialCBCS(ctx)
	for i, err := range []error{m3u8, mv, itun, cbcs} {
		if !errors.Is(err, drm.ErrNotAuthenticated) {
			t.Errorf("operation %d: %v", i, err)
		}
	}
	m.NoteWebSession()
	m.SetWebSession(func() (string, string) { return "mut", "us" })
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.startCalled != 0 {
		t.Errorf("backend started %d times", b.startCalled)
	}
	if m.InProcess() {
		t.Error("the mock is not in-process")
	}
}

func TestOperationsReuseTheSavedSession(t *testing.T) {
	b := newMockBackend()
	b.m3u8URL = "https://example.invalid/x.m3u8"
	m, dir := newUnitManager(t, b)
	makeSession(t, dir)
	ctx := context.Background()
	if u, err := m.GetM3U8(ctx, 1); err != nil || u != b.m3u8URL {
		t.Fatalf("m3u8 = %q %v", u, err)
	}
	// backend errors come back unchanged
	if _, _, err := m.GetProgressiveMVURL(ctx, 1); err == nil {
		t.Error("mv error lost")
	}
	if _, err := m.DecryptItunSamples(ctx, 1, nil); err == nil {
		t.Error("itun error lost")
	}
	if _, err := m.DialCBCS(ctx); err == nil {
		t.Error("dial error lost")
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.startCalled != 1 {
		t.Errorf("backend started %d times, want 1", b.startCalled)
	}
}

func TestWebSessionStartsTheBackendInTheBackground(t *testing.T) {
	b := newMockBackend()
	m, dir := newUnitManager(t, b)
	makeSession(t, dir)
	m.SetMUTSource(func() string { return "mut" })
	m.NoteWebSession()
	deadline := time.Now().Add(3 * time.Second)
	for !b.Running() && time.Now().Before(deadline) {
		time.Sleep(5 * time.Millisecond)
	}
	if !b.Running() {
		t.Fatal("never started")
	}
	m.NoteWebSession() // already running: nothing more to start
	if st := m.Status().State; st.Authentication != drm.AuthSignedIn || st.Session != drm.SessionValid {
		t.Errorf("state = %+v", st)
	}
	m.Shutdown()
	m.NoteWebSession()
	if b.Running() {
		t.Error("a closed manager restarted the backend")
	}
}

func TestSessionRestoreFailureIsReported(t *testing.T) {
	b := newMockBackend()
	b.startErr = errors.New("boom")
	m, dir := newUnitManager(t, b)
	makeSession(t, dir)
	if _, err := m.GetM3U8(context.Background(), 1); err == nil {
		t.Fatal("start error lost")
	}
	if st := m.Status(); st.State.Manager != drm.ManagerFailed || st.State.Session != drm.SessionExpired {
		t.Errorf("status = %+v", st)
	}
}
