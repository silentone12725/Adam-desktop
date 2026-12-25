package pipeline

import (
	"context"
	"testing"
)

func TestSeekValuesTravelInTheContext(t *testing.T) {
	ctx := context.Background()
	if _, ok := ActualStartFromContext(ctx); ok {
		t.Error("actual start set on an empty context")
	}
	if _, ok := SeekTargetFromContext(ctx); ok {
		t.Error("seek target set on an empty context")
	}
	ctx = ContextWithSeekTarget(ContextWithActualStart(ctx, 8), 9.5)
	a, ok1 := ActualStartFromContext(ctx)
	s, ok2 := SeekTargetFromContext(ctx)
	if !ok1 || !ok2 || a != 8 || s != 9.5 {
		t.Errorf("got %v %v %v %v", a, ok1, s, ok2)
	}
	for kind, want := range map[StreamKind]string{KindAudio: "audio", KindVideo: "video", StreamKind(99): "unknown"} {
		if got := kind.String(); got != want {
			t.Errorf("%d = %q", kind, got)
		}
	}
}
