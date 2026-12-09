package tracer

import (
	"context"
	"testing"
)

func TestTracerIsAnInertNonNilStub(t *testing.T) {
	tr := FromContext(context.Background())
	if tr == nil {
		t.Fatal("FromContext returned nil; callers use the result without a nil check")
	}
	var noCtx context.Context // a nil context must not panic either
	if FromContext(noCtx) == nil {
		t.Fatal("FromContext(nil) returned nil")
	}
	for _, record := range []func(){
		tr.RecordWebplaybackStart, tr.RecordWebplaybackEnd,
		tr.RecordCatalogFetchStart, tr.RecordCatalogFetchEnd,
		tr.RecordLicenseStart, tr.RecordLicenseEnd,
		tr.RecordPlaybackReady, tr.RecordRetry,
		tr.RecordCBCSDialStart, tr.RecordCBCSDialConnected, tr.RecordCBCSDownloadStart,
	} {
		record()
	}
	var nilTracer *Tracer
	nilTracer.RecordRetry() // methods ignore the receiver, so a nil tracer is safe
}
