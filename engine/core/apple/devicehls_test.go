package apple

import (
	"context"
	"errors"
	"testing"

	"engine/core/hls"
	"engine/core/media"
)

type fakeHLSSource struct {
	AccountTokenSource
	url   string
	err   error
	asked []uint64
}

func (f *fakeHLSSource) GetHLSURL(_ context.Context, id uint64) (string, error) {
	f.asked = append(f.asked, id)
	return f.url, f.err
}

func master(rates ...int) *hls.Master {
	m := &hls.Master{}
	for _, r := range rates {
		m.Variants = append(m.Variants, hls.Variant{URL: "v", Codecs: "alac", SampleRate: r, Bandwidth: uint32(r)})
	}
	return m
}

func TestDeviceMaster(t *testing.T) {
	t.Parallel()
	catalog, device := master(48000), master(48000, 96000)
	opener := func(want string, m *hls.Master, err error) func(context.Context, string) (*hls.Master, error) {
		return func(_ context.Context, u string) (*hls.Master, error) {
			if u != want {
				t.Errorf("opened %q, want %q", u, want)
			}
			return m, err
		}
	}
	const dev = "https://aod.itunes.apple.com/p/master.m3u8"
	req := media.OpenRequest{AssetID: "123", HiRes: true}
	cases := []struct {
		name   string
		p      appleMusicProvider
		src    *fakeHLSSource
		req    media.OpenRequest
		trait  bool
		want   *hls.Master
		asked  int
		nilSrc bool
	}{
		{"hi-res track, catalog lacks the tier: device playlist", appleMusicProvider{deviceHLS: true, openMaster: opener(dev, device, nil)}, &fakeHLSSource{url: dev}, req, true, device, 1, false},
		{"catalog already has the tier: not asked", appleMusicProvider{deviceHLS: true}, &fakeHLSSource{url: dev}, req, true, master(48000, 192000), 0, false},
		{"setting off: not asked", appleMusicProvider{}, &fakeHLSSource{url: dev}, req, true, catalog, 0, false},
		{"hi-res off in the request: not asked", appleMusicProvider{deviceHLS: true}, &fakeHLSSource{url: dev}, media.OpenRequest{AssetID: "123"}, true, catalog, 0, false},
		{"track without the trait: not asked", appleMusicProvider{deviceHLS: true}, &fakeHLSSource{url: dev}, req, false, catalog, 0, false},
		{"mode all asks for any track", appleMusicProvider{deviceHLS: true, deviceHLSAll: true, openMaster: opener(dev, device, nil)}, &fakeHLSSource{url: dev}, req, false, device, 1, false},
		{"lookup fails: catalog kept", appleMusicProvider{deviceHLS: true}, &fakeHLSSource{err: errors.New("no asset")}, req, true, catalog, 1, false},
		{"answer is not a playlist: catalog kept", appleMusicProvider{deviceHLS: true}, &fakeHLSSource{url: "https://x/y.mp4"}, req, true, catalog, 1, false},
		{"device playlist cannot be read: catalog kept", appleMusicProvider{deviceHLS: true, openMaster: opener(dev, nil, errors.New("boom"))}, &fakeHLSSource{url: dev}, req, true, catalog, 1, false},
		{"device playlist has no higher tier: catalog kept", appleMusicProvider{deviceHLS: true, openMaster: opener(dev, master(48000), nil)}, &fakeHLSSource{url: dev}, req, true, catalog, 1, false},
		{"id that is not a number: not asked", appleMusicProvider{deviceHLS: true}, &fakeHLSSource{url: dev}, media.OpenRequest{AssetID: "x", HiRes: true}, true, catalog, 0, false},
		{"source cannot give a playlist: catalog kept", appleMusicProvider{deviceHLS: true}, nil, req, true, catalog, 0, true},
	}
	for _, c := range cases {
		p := c.p
		in := catalog
		if c.name == "catalog already has the tier: not asked" {
			in = c.want
		}
		if c.nilSrc {
			p.acct = nil
		} else {
			p.acct = c.src
		}
		if got := p.deviceMaster(context.Background(), in, c.req, c.trait); got != c.want {
			t.Errorf("%s: wrong master chosen", c.name)
		}
		if c.src != nil && len(c.src.asked) != c.asked {
			t.Errorf("%s: asked %d times, want %d", c.name, len(c.src.asked), c.asked)
		}
	}
}
