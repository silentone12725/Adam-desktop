package drm

// Cross-engine fixture for the DRM state vocabulary: ADAM_COMPAT_WRITE=<dir> go test ./core/drm -run TestCompatStateWrite
// writes <dir>/drm/state.jsonl.gz: SnapshotForStateString for the wrapper's state strings and for noise, and the JSON of
// snapshots that carry a challenge or a failure.

import (
	"encoding/json"
	"math/rand"
	"os"
	"testing"
	"time"
)

func TestCompatStateWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("set ADAM_COMPAT_WRITE to record the cross-engine fixture")
	}
	r := rand.New(rand.NewSource(20260111))
	enc, done := gzOut(t, dir, "state.jsonl.gz")
	defer done()
	names := []string{"STARTING", "LOGIN", "WAITING_2FA", "WAITING_DIALOG", "INITIALIZING_FAIRPLAY", "RUNNING", "RECOVERY", "FAILED", "STOPPED", "", "running", " RUNNING\n", "WHAT", "RUNNING ", "\tFAILED"}
	for _, n := range names {
		for _, ready := range []bool{false, true} {
			s := SnapshotForStateString(n, ready)
			s.Timestamp = time.Time{}
			b, _ := json.Marshal(s)
			res := ParseStateFile(n)
			enc.Encode(map[string]any{"kind": "state", "name": n, "ready": ready, "json": string(b), "parsed": []int{int(res.Process), int(res.FairPlay), int(res.Auth), int(res.Recovery)}})
		}
	}
	for i := 0; i < 300; i++ {
		s := DRMSnapshot{
			State:        DRMState{Manager: ManagerState(r.Intn(7) - 1), Process: ProcessState(r.Intn(5)), Authentication: AuthState(r.Intn(6)), FairPlay: FairPlayState(r.Intn(4)), Session: SessionState(r.Intn(4)), Recovery: RecoveryState(r.Intn(5))},
			Capabilities: CapabilityState{r.Intn(2) == 0, r.Intn(2) == 0, r.Intn(2) == 0, r.Intn(2) == 0},
			Message:      pick(r, []string{"", "state change: RUNNING", "café <b> & \"q\""}),
		}
		if r.Intn(2) == 0 {
			md := map[string]string(nil)
			if r.Intn(2) == 0 {
				md = map[string]string{"z": "1", "a": "device & <x>", "buttons": "a\nb"}
			}
			s.Challenge = &AuthChallenge{ID: uint64(r.Intn(3)), Type: AuthChallengeType(r.Intn(4)), Title: pick(r, []string{"Verify", "", "Té"}), Description: pick(r, []string{"", "desc"}), Metadata: md}
		}
		if r.Intn(2) == 0 {
			s.Failure = &SignInFailure{Kind: FailureKind(pick(r, []string{"locked", "timeout", "unknown"})), Message: pick(r, []string{"m", "a & b"}), URL: pick(r, []string{"", "https://x.test/?a=1&b=2"})}
		}
		if ManagerState(s.State.Manager) < 0 {
			s.State.Manager = ManagerUnknown
		}
		s.Timestamp = time.Time{}
		b, err := json.Marshal(s)
		if err != nil {
			t.Fatal(err)
		}
		in, _ := json.Marshal(map[string]any{"manager": int(s.State.Manager), "process": int(s.State.Process), "auth": int(s.State.Authentication), "fairplay": int(s.State.FairPlay), "session": int(s.State.Session), "recovery": int(s.State.Recovery),
			"caps": []bool{s.Capabilities.CBCS, s.Capabilities.ALAC, s.Capabilities.Atmos, s.Capabilities.HiRes}, "message": s.Message, "challenge": s.Challenge, "failure": s.Failure})
		enc.Encode(map[string]any{"kind": "snapshot", "in": string(in), "json": string(b)})
	}
}
