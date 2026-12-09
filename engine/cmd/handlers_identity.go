package main

import (
	"crypto/rand"
	"crypto/subtle"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"log"
	"net/http"
	"sync"
	"time"

	"engine/core/drm"
)

// Device identity routes. They only change anything while the account is signed out (the manager enforces it),
// and every change needs the short-lived token that GET hands out, so a request that was not made by this page's
// own code cannot switch or delete an identity blind. The API never returns an Android ID or an Apple record, and
// never logs a label, a passphrase or file content.

const (
	identityTokenHeader = "X-Adam-Identity-Token"
	identityTokenTTL    = 10 * time.Minute
	maxIdentityBody     = 400 << 10 // base64 of the largest bundle plus a passphrase
)

// identityAPI holds the store (created on first use) and the change token.
type identityAPI struct {
	mu      sync.Mutex
	store   *drm.IdentityStore
	baseDir string
	tok     string
	prev    string
	issued  time.Time
}

func (a *identityAPI) storeFor(baseDir string) *drm.IdentityStore {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.store == nil || a.baseDir != baseDir {
		a.store, a.baseDir = drm.NewIdentityStore(baseDir), baseDir
	}
	return a.store
}

// token returns the current token, issuing a new one when the old is past its time. The previous one stays valid
// for one more period so a page that fetched just before a rotation still works.
func (a *identityAPI) token() string {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.tok == "" || time.Since(a.issued) > identityTokenTTL {
		b := make([]byte, 16)
		if _, err := rand.Read(b); err != nil {
			return ""
		}
		a.prev, a.tok, a.issued = a.tok, hex.EncodeToString(b), time.Now()
	}
	return a.tok
}

func (a *identityAPI) valid(t string) bool {
	if t == "" || len(t) > 64 {
		return false
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	// A token nobody has renewed is not left valid forever: both the current and the previous one lapse two periods
	// after the last issue, whether or not anyone has asked for a new one since.
	if a.issued.IsZero() || time.Since(a.issued) > 2*identityTokenTTL {
		return false
	}
	ok := a.tok != "" && subtle.ConstantTimeCompare([]byte(t), []byte(a.tok)) == 1
	if a.prev != "" && subtle.ConstantTimeCompare([]byte(t), []byte(a.prev)) == 1 {
		ok = true
	}
	return ok
}

func (s *APIServer) registerIdentityRoutes(t *routeTable) {
	t.handleFunc("GET /api/v1/drm/identity", routeJSON, cors(s.handleIdentityState))
	t.handleFunc("POST /api/v1/drm/identity/apply", routeJSON, cors(s.handleIdentityApply))
	t.handleFunc("POST /api/v1/drm/identity/save", routeJSON, cors(s.handleIdentitySave))
	t.handleFunc("POST /api/v1/drm/identity/delete", routeJSON, cors(s.handleIdentityDelete))
	t.handleFunc("POST /api/v1/drm/identity/export", routeStream, cors(s.handleIdentityExport))
	t.handleFunc("POST /api/v1/drm/identity/import", routeJSON, cors(s.handleIdentityImport))
}

type identityState struct {
	Active        drm.IdentityInfo   `json:"active"`
	Presets       []drm.IdentityInfo `json:"presets"`
	Saved         []drm.IdentityInfo `json:"saved"`
	Locked        bool               `json:"locked"`
	LockReason    string             `json:"lockReason,omitempty"`
	MaxSaved      int                `json:"maxSaved"`
	MinPassphrase int                `json:"minPassphrase"`
	Token         string             `json:"token"`
}

// identityGate returns the store, or answers 503 when this build has no DRM layer.
func (s *APIServer) identityGate(w http.ResponseWriter) *drm.IdentityStore {
	if s.dm == nil {
		http.Error(w, "DRM backend not available", http.StatusServiceUnavailable)
		return nil
	}
	return s.identity.storeFor(s.dm.BaseDir())
}

// identityMutation checks the origin-independent part of a change: the token.
func (s *APIServer) identityMutation(w http.ResponseWriter, r *http.Request) bool {
	if !s.identity.valid(r.Header.Get(identityTokenHeader)) {
		http.Error(w, "identity change token missing or expired; reload the settings", http.StatusForbidden)
		return false
	}
	return true
}

func (s *APIServer) handleIdentityState(w http.ResponseWriter, r *http.Request) {
	store := s.identityGate(w)
	if store == nil {
		return
	}
	st := identityState{
		Active:        store.Active(),
		Saved:         store.List(),
		MaxSaved:      drm.MaxSavedIdentities,
		MinPassphrase: drm.MinPassphraseRunes,
		Token:         s.identity.token(),
	}
	for _, n := range drm.PresetNames() {
		if p, ok := drm.PresetInfo(n); ok {
			st.Presets = append(st.Presets, p)
		}
	}
	if st.Saved == nil {
		st.Saved = []drm.IdentityInfo{}
	}
	if err := s.dm.IdentityLocked(); err != nil {
		st.Locked, st.LockReason = true, "Sign out to change the device identity."
	}
	w.Header().Set("Cache-Control", "no-store")
	writeJSON(w, http.StatusOK, st)
}

// identityFailure maps an error to a status and a message that is safe to show.
func identityFailure(w http.ResponseWriter, err error) {
	status := http.StatusBadRequest
	switch {
	case errors.Is(err, drm.ErrIdentityLocked), errors.Is(err, drm.ErrIdentityEnv), errors.Is(err, drm.ErrIdentityChanged):
		status = http.StatusConflict
	case errors.Is(err, drm.ErrIdentityNotFound):
		status = http.StatusNotFound
	case errors.Is(err, drm.ErrThrottled):
		status = http.StatusTooManyRequests
	case errors.Is(err, drm.ErrIdentityLimit), errors.Is(err, drm.ErrIdentityLabelUsed), errors.Is(err, drm.ErrIdentityDuplicate),
		errors.Is(err, drm.ErrIdentityLabel), errors.Is(err, drm.ErrPassphrase), errors.Is(err, drm.ErrBundleInvalid),
		errors.Is(err, drm.ErrIdentityInvalid):
		status = http.StatusBadRequest
	default:
		log.Printf("[identity] change failed") // no detail: it could name a label or a path
		status = http.StatusInternalServerError
		err = errors.New("the identity could not be changed")
	}
	http.Error(w, err.Error(), status)
}

func decodeIdentityBody(w http.ResponseWriter, r *http.Request, limit int64, v any) bool {
	r.Body = http.MaxBytesReader(w, r.Body, limit)
	dec := json.NewDecoder(r.Body)
	dec.DisallowUnknownFields()
	if err := dec.Decode(v); err != nil {
		http.Error(w, "invalid request", http.StatusBadRequest)
		return false
	}
	if _, err := dec.Token(); err != io.EOF {
		http.Error(w, "invalid request", http.StatusBadRequest)
		return false
	}
	return true
}

type identityApplyRequest struct {
	Kind          string `json:"kind"` // "preset" or "saved"
	Value         string `json:"value"`
	SaveCurrentAs string `json:"saveCurrentAs,omitempty"`
}

func (s *APIServer) handleIdentityApply(w http.ResponseWriter, r *http.Request) {
	store := s.identityGate(w)
	if store == nil || !s.identityMutation(w, r) {
		return
	}
	var req identityApplyRequest
	if !decodeIdentityBody(w, r, 4<<10, &req) {
		return
	}
	switch req.Kind {
	case "preset":
		if _, ok := drm.PresetInfo(req.Value); !ok {
			identityFailure(w, drm.ErrIdentityInvalid)
			return
		}
		if store.Active().FromEnv {
			identityFailure(w, drm.ErrIdentityEnv)
			return
		}
	case "saved":
		if _, ok := store.Get(req.Value); !ok {
			identityFailure(w, drm.ErrIdentityNotFound)
			return
		}
	default:
		identityFailure(w, drm.ErrIdentityInvalid)
		return
	}
	if err := s.dm.IdentityLocked(); err != nil {
		identityFailure(w, err)
		return
	}
	// Save the current identity first when asked; one that is already saved needs nothing.
	if req.SaveCurrentAs != "" && store.Active().SavedAs == "" {
		if _, err := store.Save(req.SaveCurrentAs); err != nil && !errors.Is(err, drm.ErrIdentityDuplicate) {
			identityFailure(w, err)
			return
		}
	}
	err := s.dm.ChangeIdentity(r.Context(), func() error {
		if req.Kind == "saved" {
			return store.Restore(req.Value)
		}
		return store.SetPreset(req.Value)
	})
	if err != nil {
		identityFailure(w, err)
		return
	}
	s.handleIdentityState(w, r)
}

type identitySaveRequest struct {
	Label string `json:"label"`
}

func (s *APIServer) handleIdentitySave(w http.ResponseWriter, r *http.Request) {
	store := s.identityGate(w)
	if store == nil || !s.identityMutation(w, r) {
		return
	}
	var req identitySaveRequest
	if !decodeIdentityBody(w, r, 2<<10, &req) {
		return
	}
	if _, err := store.Save(req.Label); err != nil {
		identityFailure(w, err)
		return
	}
	s.handleIdentityState(w, r)
}

type identityDeleteRequest struct {
	ID string `json:"id"`
}

func (s *APIServer) handleIdentityDelete(w http.ResponseWriter, r *http.Request) {
	store := s.identityGate(w)
	if store == nil || !s.identityMutation(w, r) {
		return
	}
	var req identityDeleteRequest
	if !decodeIdentityBody(w, r, 1<<10, &req) {
		return
	}
	if err := store.Delete(req.ID); err != nil {
		identityFailure(w, err)
		return
	}
	s.handleIdentityState(w, r)
}

type identityExportRequest struct {
	Source     string `json:"source"` // "active" or "saved"
	ID         string `json:"id,omitempty"`
	Label      string `json:"label,omitempty"` // active only: the name stored in the file
	Passphrase string `json:"passphrase"`
}

func (s *APIServer) handleIdentityExport(w http.ResponseWriter, r *http.Request) {
	store := s.identityGate(w)
	if store == nil || !s.identityMutation(w, r) {
		return
	}
	var req identityExportRequest
	if !decodeIdentityBody(w, r, 4<<10, &req) {
		return
	}
	var (
		data []byte
		err  error
	)
	switch req.Source {
	case "active":
		data, err = store.ExportActive(req.Label, req.Passphrase)
	case "saved":
		data, err = store.ExportSaved(req.ID, req.Passphrase)
	default:
		err = drm.ErrIdentityInvalid
	}
	if err != nil {
		identityFailure(w, err)
		return
	}
	w.Header().Set("Content-Type", "application/zip")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(http.StatusOK)
	_, _ = w.Write(data)
}

type identityImportRequest struct {
	Passphrase string `json:"passphrase"`
	Data       string `json:"data"` // the file, base64
}

func (s *APIServer) handleIdentityImport(w http.ResponseWriter, r *http.Request) {
	store := s.identityGate(w)
	if store == nil || !s.identityMutation(w, r) {
		return
	}
	var req identityImportRequest
	if !decodeIdentityBody(w, r, maxIdentityBody, &req) {
		return
	}
	if base64.StdEncoding.DecodedLen(len(req.Data)) > drm.MaxBundleBytes+4 {
		identityFailure(w, drm.ErrBundleInvalid)
		return
	}
	data, err := base64.StdEncoding.Strict().DecodeString(req.Data)
	if err != nil || len(data) > drm.MaxBundleBytes {
		identityFailure(w, drm.ErrBundleInvalid)
		return
	}
	if _, err := store.Import(data, req.Passphrase); err != nil {
		identityFailure(w, err)
		return
	}
	s.handleIdentityState(w, r)
}
