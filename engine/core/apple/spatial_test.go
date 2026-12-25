package apple

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"engine/core/media"
	"engine/core/pipeline"
)

type fakeSpatial struct {
	kind SpatialKind
	ok   bool
}

func (f fakeSpatial) Kind() (SpatialKind, bool) { return f.kind, f.ok }

func (f fakeSpatial) Wrap(_ SpatialKind, inner pipeline.Source) pipeline.Source { return inner }

// An Atmos track is advertised as what the renderer will actually produce.
func TestAtmosIsAdvertisedAsTheRendererOutput(t *testing.T) {
	f := installAPIFakes(t)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.HasSuffix(r.URL.Path, "master.m3u8") {
			io.WriteString(w, enhancedMaster)
			return
		}
		io.WriteString(w, "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://k/c1\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n"+
			"#EXT-X-MAP:URI=\"t.mp4\",BYTERANGE=\"10@0\"\n#EXTINF:4,\n#EXT-X-BYTERANGE:10@10\nt.mp4\n#EXT-X-ENDLIST\n")
	}))
	t.Cleanup(srv.Close)
	f.song = songJSON(t, srv.URL+"/master.m3u8", "atmos")
	req := media.OpenRequest{AssetID: "1", Storefront: "us", Token: "t", Atmos: true}
	for name, c := range map[string]struct {
		r       fakeSpatial
		codec   pipeline.Codec
		rate    int
		ch      int
		label   string
		mimeHas string
	}{
		"lossless": {fakeSpatial{SpatialKind{Label: "5.1", Channels: 6}, true}, pipeline.CodecAtmos, 48000 * 6 * 32, 6, "5.1", "audio/wav"},
		"lossy":    {fakeSpatial{SpatialKind{Label: "binaural", Channels: 2, Lossy: true}, true}, pipeline.CodecAAC, 256_000, 2, "binaural", "mp4a.40.2"},
		"none":     {fakeSpatial{}, pipeline.CodecAtmos, 768_000, 8, "", ""},
	} {
		p := &appleMusicProvider{cbcsDialer: noDialer{}}
		for _, o := range []Option{WithSpatial(c.r), WithALACMax(48000), WithDeviceHLS(false, false)} {
			o(p)
		}
		sess, err := p.openSong(context.Background(), req)
		if err != nil {
			t.Fatal(name, err)
		}
		tr := sess.Tracks[0]
		if tr.Codec != c.codec || tr.BitRate != c.rate || tr.ChannelCount != c.ch || tr.SpatialAudio != c.label {
			t.Errorf("%s: track = %+v", name, tr)
		}
		if c.r.ok {
			st, err := tr.Open(context.Background())
			if err != nil {
				t.Fatal(name, err)
			}
			if c.r.kind.Lossy && st.Codec != pipeline.CodecAAC {
				t.Errorf("%s: stream codec %v", name, st.Codec)
			}
		}
	}
}
