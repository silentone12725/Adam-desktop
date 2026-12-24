package drm_test

import (
	"context"
	"errors"
	"testing"

	"engine/core/drm"
)

func TestAuthenticateOutcomesAndIdleControls(t *testing.T) {
	ctx := context.Background()
	for name, c := range map[string]struct {
		creds    drm.Credentials
		startErr error
		session  bool
		auth     drm.AuthState
	}{
		"nothing to sign in with":   {startErr: errors.New("no session"), auth: drm.AuthSignedOut},
		"restart without a session": {auth: drm.AuthSignedOut},
		"cancelled":                 {creds: drm.Credentials{Email: "a@example.test", Password: "x"}, startErr: drm.ErrSignInCancelled, auth: drm.AuthSignedOut},
		"rejected":                  {creds: drm.Credentials{Email: "a@example.test", Password: "x"}, startErr: errors.New("refused"), auth: drm.AuthFailed},
		"accepted":                  {creds: drm.Credentials{Email: "a@example.test", Password: "x"}, auth: drm.AuthSignedIn},
	} {
		b := newMockBackend()
		b.startErr = c.startErr
		m, _ := newUnitManager(t, b)
		err := m.Authenticate(ctx, c.creds)
		if !errors.Is(err, c.startErr) {
			t.Errorf("%s: err = %v", name, err)
		}
		if got := m.Status().State.Authentication; got != c.auth {
			t.Errorf("%s: authentication = %v, want %v", name, got, c.auth)
		}
		if m.SignInRunning() || m.CancelSignIn() || m.SignInPausedFor() != 0 {
			t.Errorf("%s: a finished sign-in is still active", name)
		}
		if m.SubmitChallenge(ctx, "123456") == nil {
			t.Errorf("%s: a code was accepted with nothing waiting for it", name)
		}
		m.Shutdown()
	}
}

func TestWebSessionFallbackAndCancelledStart(t *testing.T) {
	b := newMockBackend()
	m, _ := newUnitManager(t, b)
	defer m.Shutdown()
	m.SetWebSession(func() (string, string) { return "", "" })
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, _, err := m.GetProgressiveMVURL(ctx, 1); err == nil {
		t.Error("started for a caller that had gone")
	}
	if _, _, err := m.GetProgressiveMVURL(context.Background(), 1); !errors.Is(err, drm.ErrNotAuthenticated) {
		t.Errorf("without a session: %v", err)
	}
}
