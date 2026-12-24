package playback

import (
	"bytes"
	"context"
	"errors"
	"io"
	"reflect"
	"testing"

	"engine/core/media"
	"engine/core/pipeline"
)

type seekSource struct{ from float64 }

func (s seekSource) Stream(_ context.Context, w io.Writer) error {
	if s.from > 0 {
		_, err := io.WriteString(w, "seeked")
		return err
	}
	_, err := io.WriteString(w, "start")
	return err
}
func (s seekSource) SourceFrom(sec float64) (pipeline.Source, float64) {
	return seekSource{sec}, float64(int(sec/4) * 4)
}
func (s seekSource) SegmentTimings() []float64 { return []float64{0, 4, 8} }
func (s seekSource) DirectSourceFrom(_ context.Context, sec float64) (pipeline.Source, pipeline.DirectInfo, error) {
	if sec < 0 {
		return nil, pipeline.DirectInfo{}, errors.New("before the start")
	}
	return seekSource{sec}, pipeline.DirectInfo{}, nil
}

type plainSource struct{}

func (plainSource) Stream(context.Context, io.Writer) error { return nil }

type oneSource struct{ src pipeline.Source }

func (p oneSource) Open(context.Context, media.OpenRequest) (*media.Session, error) {
	return &media.Session{Kind: "song", Tracks: []media.Track{{
		Kind: pipeline.KindAudio, Codec: pipeline.CodecAAC,
		Open: func(context.Context) (*pipeline.Stream, error) {
			return &pipeline.Stream{Source: p.src, Kind: pipeline.KindAudio, Codec: pipeline.CodecAAC}, nil
		},
	}}}, nil
}

func openOne(t *testing.T, src pipeline.Source) (*Manager, string) {
	t.Helper()
	m := NewWithProvider(oneSource{src})
	t.Cleanup(m.Close)
	s, err := m.Open(context.Background(), OpenRequest{AssetID: "1", Storefront: "us"})
	if err != nil {
		t.Fatal(err)
	}
	return m, s.ID
}

func TestSeeking(t *testing.T) {
	m, id := openOne(t, seekSource{})
	ctx := context.Background()
	const kind = pipeline.KindAudio

	var b bytes.Buffer
	if at, err := m.StreamFrom(ctx, id, kind, 9, &b); err != nil || at != 8 || b.String() != "seeked" {
		t.Errorf("StreamFrom = %v %v %q", at, err, b.String())
	}
	if at, ok := m.GetSeekStart(id, kind, 6); !ok || at != 4 {
		t.Errorf("seek start = %v %v", at, ok)
	}
	if got, ok := m.GetSegmentTimings(id, kind); !ok || !reflect.DeepEqual(got, []float64{0, 4, 8}) {
		t.Errorf("timings = %v %v", got, ok)
	}
	src, _, err := m.PrepareDirectSeek(ctx, id, kind, 5)
	if err != nil {
		t.Fatal(err)
	}
	b.Reset()
	if err := m.StreamSource(ctx, id, kind, src, &b); err != nil || b.String() != "seeked" {
		t.Errorf("StreamSource = %v %q", err, b.String())
	}
	if _, _, err := m.PrepareDirectSeek(ctx, id, kind, -1); err == nil {
		t.Error("the source's refusal was lost")
	}
	if m.IsStreaming() {
		t.Error("streams were not unregistered")
	}
}

func TestSeekRefusals(t *testing.T) {
	m, id := openOne(t, plainSource{})
	ctx := context.Background()
	for name, c := range map[string]struct {
		id   string
		kind pipeline.StreamKind
	}{"unknown session": {"nope", pipeline.KindAudio}, "missing stream": {id, pipeline.KindVideo}, "not seekable": {id, pipeline.KindAudio}} {
		if _, err := m.StreamFrom(ctx, c.id, c.kind, 1, io.Discard); err == nil {
			t.Errorf("%s: StreamFrom", name)
		}
		if _, _, err := m.PrepareDirectSeek(ctx, c.id, c.kind, 1); err == nil {
			t.Errorf("%s: PrepareDirectSeek", name)
		}
		if _, ok := m.GetSeekStart(c.id, c.kind, 1); ok {
			t.Errorf("%s: GetSeekStart", name)
		}
		if _, ok := m.GetSegmentTimings(c.id, c.kind); ok {
			t.Errorf("%s: GetSegmentTimings", name)
		}
	}
	if err := m.StreamSource(ctx, "nope", pipeline.KindAudio, plainSource{}, io.Discard); err == nil {
		t.Error("StreamSource on an unknown session")
	}
	if err := m.StreamSource(ctx, id, pipeline.KindVideo, plainSource{}, io.Discard); err == nil {
		t.Error("StreamSource on a missing stream")
	}
}
