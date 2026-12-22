package fairplay

// Cross-engine fixture for the CBCS sources: ADAM_COMPAT_WRITE=<dir> go test ./core/fairplay -run TestCompatCBCSWrite
// writes <dir>/fairplay/cbcs.jsonl.gz. Each case is an encrypted fMP4 (built with the fork's own protect helpers), the
// key service's behaviour (keys, and an optional drop after N chunks on the first connection), how the source was
// run, and what Go produced: the output bytes, whether it failed and the keys the service saw opened. The Rust test
// replays the file through its own sources and a service built on the same rules, and must produce the same bytes.
// Patch and moov cases carry the fragment or init as Go encoded it before the patch and after.

import (
	"bufio"
	"bytes"
	"compress/gzip"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"io"
	"math/rand"
	"net"
	"os"
	"path/filepath"
	"sync"
	"testing"
	"time"

	"github.com/itouakirai/mp4ff/mp4"

	"engine/core/hls"
	"engine/utils/alacstream"
)

func fpGzOut(t *testing.T, dir, name string) (*json.Encoder, func()) {
	t.Helper()
	p := filepath.Join(dir, "fairplay")
	if err := os.MkdirAll(p, 0o755); err != nil {
		t.Fatal(err)
	}
	f, err := os.Create(filepath.Join(p, name))
	if err != nil {
		t.Fatal(err)
	}
	zw, _ := gzip.NewWriterLevel(f, gzip.BestCompression)
	return json.NewEncoder(zw), func() { zw.Close(); f.Close() }
}

func b64(b []byte) string { return base64.StdEncoding.EncodeToString(b) }

type trackOpts struct {
	frags, prefetchFrags int
	samples              int  // samples per fragment
	splitTruns           int  // split the run into this many runs (0: one)
	noTfdt               bool // drop the tfdt, as a fragment without one
}

// buildCompatTrack is buildEncryptedTrackWithPrefetch with options for the shapes the Rust side must also handle.
func buildCompatTrack(t *testing.T, o trackOpts) []byte {
	t.Helper()
	rng := rand.New(rand.NewSource(1))
	init := mp4.CreateEmptyInit()
	init.AddEmptyTrack(44100, "audio", "en")
	if err := init.Moov.Trak.SetAACDescriptor(2, 44100); err != nil {
		t.Fatal(err)
	}
	ipd, err := mp4.InitProtect(init, prefetchAK, testIV, "cbcs", make(mp4.UUID, 16), nil)
	if err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := init.Encode(&out); err != nil {
		t.Fatal(err)
	}
	for f := 0; f < o.frags; f++ {
		frag, err := mp4.CreateFragment(uint32(f+1), 1)
		if err != nil {
			t.Fatal(err)
		}
		for s := 0; s < o.samples; s++ {
			data := make([]byte, 200+rng.Intn(300))
			rng.Read(data)
			frag.AddFullSample(mp4.FullSample{Sample: mp4.Sample{Dur: sampleDur, Size: uint32(len(data))}, DecodeTime: 0, Data: data})
		}
		key := contentAK
		if f < o.prefetchFrags {
			key = prefetchAK
		}
		if err := mp4.EncryptFragment(frag, key, testIV, ipd); err != nil {
			t.Fatal(err)
		}
		traf := frag.Moof.Traf
		if o.splitTruns > 1 && len(traf.Truns) == 1 {
			first := traf.Truns[0]
			all := first.Samples
			per := (len(all) + o.splitTruns - 1) / o.splitTruns
			first.Samples = all[:per]
			for i := 1; i < o.splitTruns && i*per < len(all); i++ {
				end := min((i+1)*per, len(all))
				tr := mp4.CreateTrun(uint32(i))
				tr.Flags = first.Flags
				for _, s := range all[i*per : end] {
					tr.AddSample(s)
				}
				traf.AddChild(tr)
			}
		}
		if o.noTfdt {
			traf.Tfdt = nil
			var kids []mp4.Box
			for _, c := range traf.Children {
				if c.Type() != "tfdt" {
					kids = append(kids, c)
				}
			}
			traf.Children = kids
		}
		if err := frag.Encode(&out); err != nil {
			t.Fatal(err)
		}
	}
	return out.Bytes()
}

// recordingService is the fake key service with a log shared by every connection and an optional drop.
type recordingService struct {
	ln     net.Listener
	keys   map[string][]byte
	mu     sync.Mutex
	opened []string
	conns  int
	dropAt int // on the first connection, close after this many decrypted chunks (0: never)
}

func newRecordingService(t *testing.T, keys map[string][]byte, dropAt int) *recordingService {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	s := &recordingService{ln: ln, keys: keys, dropAt: dropAt}
	t.Cleanup(func() { ln.Close() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			s.mu.Lock()
			s.conns++
			first := s.conns == 1
			s.mu.Unlock()
			go s.handle(c, first)
		}
	}()
	return s
}

func (s *recordingService) handle(c net.Conn, first bool) {
	defer c.Close()
	r := bufio.NewReader(c)
	chunks := 0
	for {
		adam, err := readShort(r)
		if err != nil || adam == "" {
			return
		}
		uri, err := readShort(r)
		if err != nil {
			return
		}
		s.mu.Lock()
		s.opened = append(s.opened, adam+" "+uri)
		s.mu.Unlock()
		want := testAdamID
		if uri == cbcsPrefetchKey {
			want = "0"
		}
		key, ok := s.keys[uri]
		if !ok || adam != want {
			return
		}
		block, _ := aes.NewCipher(key)
		for {
			var sz [4]byte
			if _, err := io.ReadFull(r, sz[:]); err != nil {
				return
			}
			n := binary.LittleEndian.Uint32(sz[:])
			if n == 0 {
				break
			}
			buf := make([]byte, n)
			if _, err := io.ReadFull(r, buf); err != nil {
				return
			}
			if first && s.dropAt > 0 && chunks >= s.dropAt {
				return
			}
			chunks++
			cipher.NewCBCDecrypter(block, testIV).CryptBlocks(buf, buf)
			if _, err := c.Write(buf); err != nil {
				return
			}
		}
	}
}

func (s *recordingService) log() []string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return append([]string{}, s.opened...)
}

func TestCompatCBCSWrite(t *testing.T) {
	dir := os.Getenv("ADAM_COMPAT_WRITE")
	if dir == "" {
		t.Skip("set ADAM_COMPAT_WRITE to record the cross-engine fixture")
	}
	enc, done := fpGzOut(t, dir, "cbcs.jsonl.gz")
	defer done()
	r := rand.New(rand.NewSource(20260112))

	// ── fragment patching ──
	for i := 0; i < 400; i++ {
		nTruns := []int{1, 1, 2, 3, 11}[r.Intn(5)]
		per := 1 + r.Intn(16)
		dur := uint32([]int{1, 1024, 4096, 0}[r.Intn(4)])
		frag := alacLikeFragment(t, nTruns, per, dur)
		traf := frag.Moof.Traf
		if r.Intn(4) == 0 { // no tfdt
			traf.Tfdt = nil
			var kids []mp4.Box
			for _, c := range traf.Children {
				if c.Type() != "tfdt" {
					kids = append(kids, c)
				}
			}
			traf.Children = kids
		}
		if r.Intn(3) == 0 { // a default sample duration in the tfhd
			traf.Tfhd.Flags |= 0x08
			traf.Tfhd.DefaultSampleDuration = uint32(r.Intn(8000))
		}
		if r.Intn(3) == 0 {
			for _, tr := range traf.Truns {
				tr.Flags &^= 0x100 // no per-sample durations in the runs
			}
		}
		var before bytes.Buffer
		if err := frag.Encode(&before); err != nil {
			continue
		}
		dec, _, err := alacstream.ReadNextFragment(bufio.NewReader(bytes.NewReader(before.Bytes())), 0)
		if err != nil || dec == nil {
			continue
		}
		acc := uint64(r.Int63n(1 << uint(r.Intn(40)+1)))
		seq := r.Intn(100)
		skipDelta := skipFragTfdtDelta(dec)
		var next uint64
		withSeq := r.Intn(2) == 0
		if withSeq {
			next = patchAlacFragmentSeq(dec, seq, acc)
		} else {
			next = patchAlacFragment(dec, acc)
		}
		var after bytes.Buffer
		if err := dec.Encode(&after); err != nil {
			t.Fatal(err)
		}
		enc.Encode(map[string]any{"kind": "patch", "before": b64(before.Bytes()), "acc": acc, "seq": seq, "with_seq": withSeq,
			"skip_delta": skipDelta, "next": next, "after": b64(after.Bytes())})
	}

	// ── moov duration ──
	for i := 0; i < 60; i++ {
		init := mp4.CreateEmptyInit()
		for k := 0; k < 1+r.Intn(2); k++ {
			init.AddEmptyTrack(uint32([]int{44100, 48000, 96000, 22050}[r.Intn(4)]), "audio", "en")
		}
		init.Moov.Mvhd.Timescale = uint32([]int{1000, 0, 90000, 600}[r.Intn(4)])
		var before bytes.Buffer
		init.Encode(&before)
		dec, _, err := alacstream.ReadInitSegment(bufio.NewReader(bytes.NewReader(before.Bytes())))
		if err != nil {
			t.Fatal(err)
		}
		ms := []int{0, -5, 1, 298144, 12345678}[r.Intn(5)]
		patchMoovDuration(dec, ms)
		var after bytes.Buffer
		dec.Encode(&after)
		enc.Encode(map[string]any{"kind": "moov", "before": b64(before.Bytes()), "ms": ms, "after": b64(after.Bytes())})
	}

	// ── pipeline ──
	type pcase struct {
		name string
		opts trackOpts
		keys []string
		with map[string][]byte // key table (nil = both)
	}
	both := map[string][]byte{cbcsPrefetchKey: prefetchAK, testContentKey: contentAK}
	pc := []pcase{
		{"one-fragment", trackOpts{1, 1, samplesPerFrag, 0, false}, []string{cbcsPrefetchKey}, both},
		{"prefetch-then-content", trackOpts{5, 1, samplesPerFrag, 0, false}, []string{cbcsPrefetchKey, testContentKey, "", "", ""}, both},
		{"late-content-key", trackOpts{4, 2, samplesPerFrag, 0, false}, []string{cbcsPrefetchKey, "", testContentKey, "skd://itunes.apple.com/p1/c99"}, both},
		{"twelve-fragments", trackOpts{12, 1, samplesPerFrag, 0, false}, append([]string{cbcsPrefetchKey, testContentKey}, make([]string, 10)...), both},
		{"split-runs", trackOpts{3, 1, 22, 11, false}, []string{cbcsPrefetchKey, testContentKey, ""}, both},
		{"no-tfdt", trackOpts{3, 1, samplesPerFrag, 0, false}, []string{cbcsPrefetchKey, testContentKey, ""}, both},
		{"unknown-key", trackOpts{3, 1, samplesPerFrag, 0, false}, []string{cbcsPrefetchKey, testContentKey, ""}, map[string][]byte{cbcsPrefetchKey: prefetchAK}},
	}
	pc[5].opts.noTfdt = true
	segDur := float64(samplesPerFrag*sampleDur) / 44100
	for _, c := range pc {
		file := buildCompatTrack(t, c.opts)
		segs := make([]float64, c.opts.frags)
		for i := range segs {
			segs[i] = segDur
		}
		type run struct {
			mode        string
			startSec    float64
			dropAt      int
			durationMs  int
			wantFailure bool
		}
		runs := []run{{"full", 0, 0, 0, false}, {"full", 0, 0, 215000, false}, {"full", 0, 3, 0, false}}
		if c.opts.frags >= 3 {
			runs = append(runs, run{"seek", 0.0001, 0, 0, false}, run{"seek", 1.5 * segDur, 0, 0, false}, run{"seek", 1.5 * segDur, 5, 0, false}, run{"seek", 1000, 0, 0, false})
		}
		for _, ru := range runs {
			svc := newRecordingService(t, c.with, ru.dropAt)
			srv := serveFile(t, file)
			dialer := DialerFromAddr(svc.ln.Addr().String())
			ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
			var out bytes.Buffer
			var err error
			var actual float64
			if ru.mode == "full" {
				err = CBCSSource(testAdamID, dialer, srv, c.keys, ru.durationMs).Stream(ctx, &out)
			} else {
				media := &hls.CBCSMedia{FileURL: srv, KeyURIs: c.keys, SegmentDurations: segs}
				var src interface {
					Stream(context.Context, io.Writer) error
				}
				s, a := CBCSSeekableSource(testAdamID, dialer, media, ru.durationMs).SourceFrom(ru.startSec)
				src, actual = s, a
				err = src.Stream(ctx, &out)
			}
			cancel()
			time.Sleep(30 * time.Millisecond)
			keys := map[string]string{}
			for k, v := range c.with {
				keys[k] = b64(v)
			}
			enc.Encode(map[string]any{"kind": "stream", "name": c.name, "mode": ru.mode, "file": b64(file), "keys": c.keys, "table": keys,
				"drop_at": ru.dropAt, "duration_ms": ru.durationMs, "start_sec": ru.startSec, "segments": segs, "actual_start": actual,
				"failed": err != nil, "output": b64(out.Bytes()), "opened": svc.log()})
		}
	}
	// the first-audio key and key tables
	for i := 0; i < 80; i++ {
		var ks []string
		for j := 0; j < r.Intn(6); j++ {
			ks = append(ks, pick(r, []string{"", cbcsPrefetchKey, "SKD://ITUNES.APPLE.COM/P000000000/S1/E1", testContentKey, "skd://x/y"}))
		}
		idx := r.Intn(8)
		enc.Encode(map[string]any{"kind": "keys", "in": ks, "upstream": upstreamKeyURIs(ks), "first": FirstAudioKeyURI(ks), "idx": idx, "effective": effectiveKeyURI(ks, idx)})
	}
}

func pick(r *rand.Rand, s []string) string { return s[r.Intn(len(s))] }
