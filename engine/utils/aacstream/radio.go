package aacstream

import (
	"bufio"
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"github.com/Eyevinn/mp4ff/aac"
	"github.com/itouakirai/mp4ff/mp4"
	"io"
	"log"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"sync"
	"time"

	"engine/internal/safehttp"
	wv "engine/utils/aacstream/cdm"
)

// Live radio (Apple Music 1 and the other live stations): an HLS live playlist of CMAF AAC segments encrypted with
// Widevine (cbcs). The key is asked of the station's key server, and it rotates every few segments, so each segment
// is decrypted with the key of the EXT-X-KEY line in force for it.

var (
	radioKeyLine = regexp.MustCompile(`^#EXT-X-KEY:.*URI="(data:text/plain;[^"]*?base64,([A-Za-z0-9+/=]+))".*KEYFORMAT="urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed"`)
	radioMapLine = regexp.MustCompile(`^#EXT-X-MAP:URI="([^"]+)"`)
	radioSeqLine = regexp.MustCompile(`^#EXT-X-MEDIA-SEQUENCE:(\d+)`)
)

// radioSegment is one media segment with the key line and init map that apply to it.
type radioSegment struct {
	seq      uint64
	uri      string // absolute
	initURI  string // absolute
	pssh     string // base64 of the whole pssh box
	keyURI   string // the data: URI, as the key server wants it
	duration float64
}

func parseRadioMedia(base *url.URL, text string) []radioSegment {
	var (
		out          []radioSegment
		seq          uint64
		pssh, keyURI string
		initURI      string
		dur          float64
		haveSeq      bool
		resolve      = func(ref string) string {
			u, err := base.Parse(ref)
			if err != nil {
				return ref
			}
			return u.String()
		}
	)
	for _, line := range strings.Split(text, "\n") {
		line = strings.TrimSpace(line)
		switch {
		case radioSeqLine.MatchString(line):
			seq, _ = parseUint(radioSeqLine.FindStringSubmatch(line)[1])
			haveSeq = true
		case radioKeyLine.MatchString(line):
			m := radioKeyLine.FindStringSubmatch(line)
			keyURI, pssh = m[1], m[2]
		case radioMapLine.MatchString(line):
			initURI = resolve(radioMapLine.FindStringSubmatch(line)[1])
		case strings.HasPrefix(line, "#EXTINF:"):
			f := strings.TrimSuffix(strings.SplitN(strings.TrimPrefix(line, "#EXTINF:"), ",", 2)[0], " ")
			fmt.Sscanf(f, "%f", &dur)
		case line != "" && !strings.HasPrefix(line, "#"):
			if haveSeq {
				out = append(out, radioSegment{seq: seq, uri: resolve(line), initURI: initURI, pssh: pssh, keyURI: keyURI, duration: dur})
			}
			seq++
		}
	}
	return out
}

func parseUint(s string) (uint64, error) {
	var v uint64
	_, err := fmt.Sscanf(s, "%d", &v)
	return v, err
}

// RadioAssets is the answer of Apple's play/assets endpoint for a station.
type RadioAssets struct {
	PlaylistURL  string
	KeyServerURL string
}

// FetchRadioAssets asks for the stream of a live station.
func FetchRadioAssets(ctx context.Context, stationID, stationHash, token, mut string) (RadioAssets, error) {
	q := url.Values{"format": {"stream"}, "hasDrm": {"true"}, "id": {stationID}, "kind": {"radioStation"}, "mediaType": {"0"}, "keyFormat": {"web"}}
	if stationHash != "" {
		q.Set("stationHash", stationHash)
	}
	body, err := radioGet(ctx, "https://amp-api.music.apple.com/v1/play/assets?"+q.Encode(), map[string]string{
		"Authorization": "Bearer " + token, "Media-User-Token": mut, "Origin": "https://music.apple.com",
	})
	if err != nil {
		return RadioAssets{}, err
	}
	var r struct {
		Results struct {
			Assets []struct {
				URL          string `json:"url"`
				KeyServerURL string `json:"keyServerUrl"`
			} `json:"assets"`
		} `json:"results"`
	}
	if err := json.Unmarshal(body, &r); err != nil || len(r.Results.Assets) == 0 {
		return RadioAssets{}, fmt.Errorf("radio assets: no stream for %s", stationID)
	}
	a := r.Results.Assets[0]
	return RadioAssets{PlaylistURL: a.URL, KeyServerURL: a.KeyServerURL}, nil
}

func radioGet(ctx context.Context, u string, hdr map[string]string) ([]byte, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, u, nil)
	if err != nil {
		return nil, err
	}
	for k, v := range hdr {
		req.Header.Set(k, v)
	}
	resp, err := radioHTTP.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	b, err := io.ReadAll(io.LimitReader(resp.Body, 32<<20))
	if err != nil {
		return nil, err
	}
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("GET %s: HTTP %d", strings.SplitN(u, "?", 2)[0], resp.StatusCode)
	}
	return b, nil
}

var radioCDMInit sync.Once

var radioHTTP = &http.Client{Timeout: 30 * time.Second, CheckRedirect: safehttp.CheckRedirect}

// radioKey asks the station's key server for the content key of one pssh.
func radioKey(ctx context.Context, keyServer, psshB64, keyURI, token, mut string) ([]byte, error) {
	radioCDMInit.Do(wv.InitConstants)
	pssh, err := base64.StdEncoding.DecodeString(psshB64)
	if err != nil {
		return nil, err
	}
	cdm, err := wv.NewDefaultCDM(pssh)
	if err != nil {
		return nil, err
	}
	lr, err := cdm.GetLicenseRequest()
	if err != nil {
		return nil, err
	}
	body, _ := json.Marshal(map[string]any{
		"challenge": base64.StdEncoding.EncodeToString(lr), "uri": keyURI, "key-system": "com.widevine.alpha", "event": "beats1",
	})
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, keyServer, bytes.NewReader(body))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Authorization", "Bearer "+token)
	req.Header.Set("X-Apple-Music-User-Token", mut)
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Accept", "application/json")
	req.Header.Set("X-Apple-Renewal", "true")
	req.Header.Set("Origin", "https://music.apple.com")
	resp, err := radioHTTP.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	rb, _ := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	var lic struct {
		License   string `json:"license"`
		ErrorCode int    `json:"errorCode"`
	}
	if err := json.Unmarshal(rb, &lic); err != nil || lic.License == "" {
		return nil, fmt.Errorf("radio licence refused (HTTP %d, code %d)", resp.StatusCode, lic.ErrorCode)
	}
	lb, err := base64.StdEncoding.DecodeString(lic.License)
	if err != nil {
		return nil, err
	}
	keys, err := cdm.GetLicenseKeys(lr, lb)
	if err != nil {
		return nil, fmt.Errorf("radio licence: %w", err)
	}
	for _, k := range keys {
		if k.Type == wv.License_KeyContainer_CONTENT && len(k.Value) == 16 {
			return k.Value, nil
		}
	}
	return nil, errors.New("radio licence has no content key")
}

// RadioStream is a live station as a seekless byte stream of decrypted AAC in ADTS frames: a live stream needs no
// container index, which libvlc's mp4 demuxer waits for.
// It implements the libvlc source interface of core/vlc.
type RadioStream struct {
	cancel context.CancelFunc
	mu     sync.Mutex
	cond   *sync.Cond
	buf    bytes.Buffer
	err    error
	done   bool
	pos    int64
}

// radioBufMax bounds how far the fetch may run ahead of the listener (about two minutes of audio), so a paused
// station does not grow without end.
var radioBufMax = 4 << 20

// A live station is one long run of requests, so a single failed one is asked again, from a fresh playlist, after a
// growing pause. radioRetries failures in a row end the stream.
const radioRetries = 5

var radioRetryDelay = time.Second

// StartRadio begins fetching and decrypting a station. The stream stays live until Abort or Close.
func StartRadio(parent context.Context, stationID, stationHash, token, mut string) (*RadioStream, error) {
	ctx, cancel := context.WithCancel(parent)
	assets, err := FetchRadioAssets(ctx, stationID, stationHash, token, mut)
	if err != nil {
		cancel()
		return nil, err
	}
	rs := &RadioStream{cancel: cancel}
	rs.cond = sync.NewCond(&rs.mu)
	go rs.run(ctx, assets, token, mut)
	return rs, nil
}

// finish ends the stream; the first reason given stands.
func (rs *RadioStream) finish(err error) {
	rs.mu.Lock()
	if !rs.done {
		rs.err, rs.done = err, true
		if err != nil && !errors.Is(err, io.EOF) {
			log.Printf("[radio] stream failed: %s", radioReason(err))
		}
	}
	rs.mu.Unlock()
	rs.cond.Broadcast()
}

func (rs *RadioStream) Write(p []byte) (int, error) {
	rs.mu.Lock()
	for rs.buf.Len() >= radioBufMax && !rs.done {
		rs.cond.Wait()
	}
	if rs.done {
		rs.mu.Unlock()
		return 0, io.ErrClosedPipe
	}
	rs.buf.Write(p)
	rs.mu.Unlock()
	rs.cond.Broadcast()
	return len(p), nil
}

func (rs *RadioStream) run(ctx context.Context, assets RadioAssets, token, mut string) {
	// The segments come from the network: a malformed one must end this stream, not the engine.
	defer func() {
		if r := recover(); r != nil {
			rs.finish(fmt.Errorf("radio: bad stream: %v", r))
		}
	}()
	master, err := radioGet(ctx, assets.PlaylistURL, nil)
	if err != nil {
		rs.finish(err)
		return
	}
	mb, _ := url.Parse(assets.PlaylistURL)
	var variant string
	for _, l := range strings.Split(string(master), "\n") {
		l = strings.TrimSpace(l)
		if strings.HasPrefix(l, "http") || (l != "" && !strings.HasPrefix(l, "#")) {
			if u, err := mb.Parse(l); err == nil {
				variant = u.String() // the first variant is the higher-rate AAC-LC one
				break
			}
		}
	}
	if variant == "" {
		rs.finish(errors.New("radio: no variant in playlist"))
		return
	}
	vb, _ := url.Parse(variant)
	var (
		next    uint64
		started bool
		keyID   string
		key     []byte
		initURI string
		init    []byte
		fails   int
	)
	// pull reads the playlist and plays every segment not played yet. fatal means asking again cannot help.
	pull := func() (fatal bool, err error) {
		text, err := radioGet(ctx, variant, nil)
		if err != nil {
			return false, err
		}
		segs := parseRadioMedia(vb, string(text))
		if len(segs) == 0 {
			return false, errors.New("radio: empty playlist")
		}
		if !started {
			// A few segments behind the live edge, so playback has something to chew on.
			i := len(segs) - 3
			if i < 0 {
				i = 0
			}
			next, started = segs[i].seq, true
		}
		for _, sg := range segs {
			if sg.seq < next {
				continue
			}
			if sg.pssh == "" {
				return true, errors.New("radio: segment without a Widevine key line")
			}
			if sg.pssh != keyID || key == nil {
				k, err := radioKey(ctx, assets.KeyServerURL, sg.pssh, sg.keyURI, token, mut)
				if err != nil {
					return false, err
				}
				key, keyID = k, sg.pssh
			}
			if init == nil || sg.initURI != initURI {
				b, err := radioGet(ctx, sg.initURI, nil)
				if err != nil {
					return false, err
				}
				init, initURI = b, sg.initURI
			}
			seg, err := radioGet(ctx, sg.uri, nil)
			if err != nil {
				return false, err
			}
			// A segment that failed part way has been partly played: it is not asked for again.
			if err := decryptToADTS(ctx, io.MultiReader(bytes.NewReader(init), bytes.NewReader(seg)), key, rs); err != nil {
				return true, fmt.Errorf("radio decrypt: %w", err)
			}
			next, fails = sg.seq+1, 0
		}
		return false, nil
	}
	for ctx.Err() == nil {
		fatal, err := pull()
		wait := 4 * time.Second
		switch {
		case err == nil:
			fails = 0
		case ctx.Err() != nil: // stopped
		case fatal || fails >= radioRetries:
			rs.finish(err)
			return
		default:
			fails++
			wait = time.Duration(fails) * radioRetryDelay
			log.Printf("[radio] %s; trying again", radioReason(err))
		}
		select {
		case <-ctx.Done():
		case <-time.After(wait):
		}
	}
	rs.finish(io.EOF)
	log.Printf("[radio] stream stopped")
}

// radioReason is err as it may be logged: a failed request names its URL, whose query can be a signature.
func radioReason(err error) string {
	var ue *url.Error
	if errors.As(err, &ue) {
		return fmt.Sprintf("%s %s: %v", ue.Op, safehttp.RedactURL(ue.URL), ue.Err)
	}
	return err.Error()
}

// Read blocks until bytes are available; a live stream has no end until stopped.
func (rs *RadioStream) Read(p []byte) (int, error) {
	rs.mu.Lock()
	defer rs.mu.Unlock()
	for rs.buf.Len() == 0 && !rs.done {
		rs.cond.Wait()
	}
	if rs.buf.Len() > 0 {
		n, _ := rs.buf.Read(p)
		rs.pos += int64(n)
		rs.cond.Broadcast() // room for the writer
		return n, nil
	}
	if rs.err != nil {
		return 0, rs.err
	}
	return 0, io.EOF
}

// Seek only reports the position: a live stream cannot move.
func (rs *RadioStream) Seek(off int64, whence int) (int64, error) {
	rs.mu.Lock()
	defer rs.mu.Unlock()
	if whence == io.SeekCurrent && off == 0 || whence == io.SeekStart && off == rs.pos {
		return rs.pos, nil
	}
	return rs.pos, errors.New("live stream is not seekable")
}

func (rs *RadioStream) Size() int64 { return -1 }

func (rs *RadioStream) Abort() {
	rs.cancel()
	rs.finish(io.EOF)
}

func (rs *RadioStream) Close() { rs.Abort() }

// decryptToADTS decrypts one init+segment and writes its AAC-LC samples as ADTS frames.
func decryptToADTS(ctx context.Context, r io.Reader, key []byte, w io.Writer) error {
	br := bufio.NewReaderSize(r, 1<<20)
	init, offset, err := readInitSegment(br)
	if err != nil {
		return err
	}
	info, err := mp4.DecryptInit(init)
	if err != nil {
		return err
	}
	var trex *mp4.TrexBox
	if init.Moov != nil && init.Moov.Mvex != nil {
		trex = init.Moov.Mvex.Trex
	}
	freq, ch := 48000, byte(2)
	if init.Moov != nil && len(init.Moov.Traks) > 0 {
		if md := init.Moov.Traks[0].Mdia; md != nil && md.Minf != nil && md.Minf.Stbl != nil {
			if st := md.Minf.Stbl.Stsd; st != nil && st.Mp4a != nil {
				freq, ch = int(st.Mp4a.SampleRate), byte(st.Mp4a.ChannelCount)
			}
		}
	}
	for ctx.Err() == nil {
		frag, err := readNextFragment(br, &offset)
		if errors.Is(err, io.EOF) {
			return nil
		}
		if err != nil {
			return err
		}
		if err := mp4.DecryptFragment(frag, info, key); err != nil && !isNoSencBox(err) {
			return err
		}
		samples, err := frag.GetFullSamples(trex)
		if err != nil {
			return err
		}
		for _, sm := range samples {
			h, err := aac.NewADTSHeader(freq, ch, aac.AAClc, uint16(len(sm.Data)))
			if err != nil {
				return err
			}
			if _, err := w.Write(append(h.Encode(), sm.Data...)); err != nil {
				return err
			}
		}
	}
	return ctx.Err()
}
