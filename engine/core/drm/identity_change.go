package drm

import (
	"context"
	"errors"
)

// BaseDir is the folder that holds this manager's session and device files.
func (m *DRMManager) BaseDir() string { return m.session.baseDir }

// accountIdle reports whether the account is signed out and no sign-out work is pending. It does not look at
// the sign-in flag, so ChangeIdentity can set that flag itself first.
func (m *DRMManager) accountIdle() bool {
	switch m.Status().State.Authentication {
	case AuthUnknown, AuthSignedOut, AuthFailed:
	default:
		return false
	}
	m.gateMu.Lock()
	defer m.gateMu.Unlock()
	return m.gate == gateOpen && m.cleanup == nil && !m.session.hasPending()
}

// IdentityLocked reports why the device identity cannot change now, or nil. It can change only while signed out:
// not while signed in, signing in, waiting for a code, or finishing a sign-out.
func (m *DRMManager) IdentityLocked() error {
	if m.signingIn.Load() || !m.accountIdle() {
		return ErrIdentityLocked
	}
	return nil
}

// ChangeIdentity wipes the device identity (like Forget This Device) and then runs apply, all before any session
// can start, so a warm start cannot create a new Android ID in between. It refuses unless the account is signed out,
// and a sign-in cannot begin while it runs.
func (m *DRMManager) ChangeIdentity(ctx context.Context, apply func() error) error {
	if m.closed.Load() {
		return errors.New("the engine is shutting down")
	}
	if !m.signingIn.CompareAndSwap(false, true) { // keeps Authenticate out until the change is done
		return ErrIdentityLocked
	}
	defer m.signingIn.Store(false)
	if !m.accountIdle() {
		return ErrIdentityLocked
	}
	res, err := m.signOutWith(ctx, scopeDevice, apply)
	if res.Restart {
		return errors.Join(err, errors.New("the engine must restart to finish this change"))
	}
	return err
}
