package apple

import "engine/core/pipeline"

// SpatialKind describes how an Atmos track is rendered.
type SpatialKind struct {
	Label    string // what the session reports as spatialAudio
	Channels int    // channels of the rendered stream
	Lossy    bool   // AAC fMP4 (the AAC path plays it as it is); otherwise a streaming float32 WAV
}

// SpatialRenderer renders an EC-3 source to stereo or to a speaker layout. The provider does not know how (Cavern JOC or an
// FFmpeg HRTF): it asks which renderer exists, describes the track accordingly and wraps the stream's source.
type SpatialRenderer interface {
	// Kind is the renderer available now; false leaves the track as EC-3.
	Kind() (SpatialKind, bool)
	// Wrap is the source rendered the Kind way.
	Wrap(k SpatialKind, inner pipeline.Source) pipeline.Source
}

// WithSpatial renders Atmos tracks through r when it has a renderer.
func WithSpatial(r SpatialRenderer) Option { return func(p *appleMusicProvider) { p.spatial = r } }
