// Package eqplay plays a committed lossless file through the exact parametric EQ. libvlc's own equalizer has ten fixed bands, so
// a parametric curve can only be approximated there; instead FFmpeg decodes the file, applies the biquad chain at full precision
// and hands libvlc float32 PCM as an ordinary WAV, with the exact length in its header so seeking works. The source implements
// vlc.Source (io.ReadSeeker, Size, Abort, Close) without importing the cgo package.
//
// The chain can change while the track plays (SetChain restarts FFmpeg at the current position), and libvlc's own equalizer stays
// flat for such a track, so the EQ is never applied twice.
package eqplay

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"os/exec"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"time"
)

const (
	headerLen     = 44
	bytesPerFrame = 4 // float32 per channel
	// A forward seek this short is cheaper to read through than to restart FFmpeg for.
	skipAhead = 256 << 10
)

var (
	ErrUnsupported = errors.New("eqplay: only mono and stereo files are supported")
	ErrAborted     = errors.New("eqplay: aborted")
)

// Info is what the file says about itself.
type Info struct {
	Rate     int
	Channels int
	Frames   int64
}

// A file on a stalled mount must not hold the caller for good.
var probeTimeout = 10 * time.Second

// Probe reads the sample rate, channel count and exact length of a file with ffprobe, or with ffmpeg when ffprobe is missing.
func Probe(ffmpegPath, path string) (Info, error) {
	ctx, cancel := context.WithTimeout(context.Background(), probeTimeout)
	defer cancel()
	if probe, err := exec.LookPath(strings.TrimSuffix(ffmpegPath, "ffmpeg") + "ffprobe"); err == nil {
		out, err := exec.CommandContext(ctx, probe, "-v", "error", "-select_streams", "a:0", "-show_entries",
			"stream=sample_rate,channels,duration:format=duration", "-of", "json", path).Output()
		if err == nil {
			return parseProbeJSON(out)
		}
	}
	var stderr bytes.Buffer
	cmd := exec.CommandContext(ctx, ffmpegPath, "-hide_banner", "-i", path)
	cmd.Stderr = &stderr
	cmd.WaitDelay = time.Second
	_ = cmd.Run() // exits 1: no output file was asked for
	return parseFFmpegBanner(stderr.String())
}

func parseProbeJSON(raw []byte) (Info, error) {
	var d struct {
		Streams []struct {
			Rate     string `json:"sample_rate"`
			Channels int    `json:"channels"`
			Duration string `json:"duration"`
		} `json:"streams"`
		Format struct {
			Duration string `json:"duration"`
		} `json:"format"`
	}
	if err := json.Unmarshal(raw, &d); err != nil || len(d.Streams) == 0 {
		return Info{}, errors.New("eqplay: no audio stream")
	}
	s := d.Streams[0]
	rate, _ := strconv.Atoi(s.Rate)
	dur, _ := strconv.ParseFloat(s.Duration, 64)
	if dur <= 0 {
		dur, _ = strconv.ParseFloat(d.Format.Duration, 64)
	}
	return finish(rate, s.Channels, dur)
}

var (
	reDur = regexp.MustCompile(`Duration: (\d+):(\d+):(\d+(?:\.\d+)?)`)
	reAud = regexp.MustCompile(`Audio: [^\n]*?, (\d+) Hz, (mono|stereo|[\w.()]+)`)
)

func parseFFmpegBanner(s string) (Info, error) {
	d, a := reDur.FindStringSubmatch(s), reAud.FindStringSubmatch(s)
	if d == nil || a == nil {
		return Info{}, errors.New("eqplay: could not read the file's format")
	}
	h, _ := strconv.Atoi(d[1])
	m, _ := strconv.Atoi(d[2])
	sec, _ := strconv.ParseFloat(d[3], 64)
	rate, _ := strconv.Atoi(a[1])
	ch := 0
	switch a[2] {
	case "mono":
		ch = 1
	case "stereo":
		ch = 2
	}
	return finish(rate, ch, float64(h*3600+m*60)+sec)
}

func finish(rate, ch int, dur float64) (Info, error) {
	if rate <= 0 || dur <= 0 {
		return Info{}, errors.New("eqplay: unknown length or rate")
	}
	if ch < 1 || ch > 2 {
		return Info{}, ErrUnsupported
	}
	frames := int64(math.Round(dur * float64(rate)))
	if frames > (math.MaxUint32-headerLen)/int64(ch*bytesPerFrame) {
		return Info{}, errors.New("eqplay: too long for a WAV file")
	}
	return Info{Rate: rate, Channels: ch, Frames: frames}, nil
}

// wavHeader is a canonical 44-byte header for float32 PCM with a known data size.
func wavHeader(i Info) []byte {
	data := uint32(i.Frames * int64(i.Channels) * bytesPerFrame)
	b := make([]byte, headerLen)
	copy(b[0:], "RIFF")
	binary.LittleEndian.PutUint32(b[4:], 36+data)
	copy(b[8:], "WAVEfmt ")
	binary.LittleEndian.PutUint32(b[16:], 16)
	binary.LittleEndian.PutUint16(b[20:], 3) // IEEE float
	binary.LittleEndian.PutUint16(b[22:], uint16(i.Channels))
	binary.LittleEndian.PutUint32(b[24:], uint32(i.Rate))
	binary.LittleEndian.PutUint32(b[28:], uint32(i.Rate*i.Channels*bytesPerFrame))
	binary.LittleEndian.PutUint16(b[32:], uint16(i.Channels*bytesPerFrame))
	binary.LittleEndian.PutUint16(b[34:], 32)
	copy(b[36:], "data")
	binary.LittleEndian.PutUint32(b[40:], data)
	return b
}

// Source is the filtered file as a seekable WAV.
type Source struct {
	ffmpeg, path string
	info         Info
	hdr          []byte
	size         int64

	mu      sync.Mutex
	chain   string
	cur     int64 // offset in the virtual WAV the next Read returns
	cmd     *exec.Cmd
	out     io.ReadCloser
	outAt   int64 // offset the process's next byte corresponds to
	gen     int   // bumps on every restart so a blocked Read can tell its pipe is gone
	aborted bool
	closed  bool
	onClose func()
}

// New opens path for playback through chain (an FFmpeg -af fragment; "" is flat). onClose runs once from Close.
func New(ffmpegPath, path, chain string, onClose func()) (*Source, error) {
	info, err := Probe(ffmpegPath, path)
	if err != nil {
		return nil, err
	}
	s := &Source{ffmpeg: ffmpegPath, path: path, info: info, chain: chain, onClose: onClose, hdr: wavHeader(info)}
	s.size = headerLen + info.Frames*int64(info.Channels)*bytesPerFrame
	return s, nil
}

func (s *Source) Size() int64 { return s.size }

func (s *Source) frameBytes() int64 { return int64(s.info.Channels) * bytesPerFrame }

// SetChain changes the EQ while playing: FFmpeg restarts at the current position with the new chain (libvlc's read-ahead buffer
// plays out first, so the change is heard within about a second).
func (s *Source) SetChain(chain string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if chain == s.chain {
		return
	}
	s.chain = chain
	s.stopLocked()
}

func (s *Source) stopLocked() {
	if s.cmd != nil {
		_ = s.cmd.Process.Kill()
		go func(c *exec.Cmd) { _ = c.Wait() }(s.cmd)
	}
	if s.out != nil {
		_ = s.out.Close()
	}
	s.cmd, s.out = nil, nil
	s.gen++
}

func (s *Source) startLocked() error {
	at := s.cur - headerLen
	frame := at / s.frameBytes()
	skip := at - frame*s.frameBytes()
	af := s.chain
	if af == "" {
		af = "anull"
	}
	args := []string{"-nostdin", "-v", "error", "-ss", fmt.Sprintf("%.6f", float64(frame)/float64(s.info.Rate)),
		"-i", s.path, "-vn", "-map", "0:a:0", "-af", af, "-f", "f32le", "-acodec", "pcm_f32le", "-"}
	cmd := exec.Command(s.ffmpeg, args...)
	out, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	if err := cmd.Start(); err != nil {
		return err
	}
	s.cmd, s.out = cmd, out
	s.outAt = s.cur - skip // the pipe starts on a frame boundary, at most skip bytes before cur
	if skip > 0 {
		if _, err := io.CopyN(io.Discard, out, skip); err != nil {
			s.stopLocked()
			return err
		}
		s.outAt = s.cur
	}
	return nil
}

// Read never returns (0, nil): a chain change or a seek that moves FFmpeg under a blocked read just asks again at the new position.
func (s *Source) Read(p []byte) (int, error) {
	for {
		n, again, err := s.read(p)
		if !again {
			return n, err
		}
	}
}

func (s *Source) read(p []byte) (int, bool, error) {
	if len(p) == 0 {
		return 0, false, nil
	}
	s.mu.Lock()
	if s.aborted || s.closed {
		s.mu.Unlock()
		return 0, false, ErrAborted
	}
	if s.cur >= s.size {
		s.mu.Unlock()
		return 0, false, io.EOF
	}
	if s.cur < headerLen {
		n := copy(p, s.hdr[s.cur:])
		s.cur += int64(n)
		s.mu.Unlock()
		return n, false, nil
	}
	if remain := s.size - s.cur; int64(len(p)) > remain {
		p = p[:remain]
	}
	if s.out != nil && s.outAt != s.cur {
		if d := s.cur - s.outAt; d > 0 && d <= skipAhead { // a short forward seek: read through
			if _, err := io.CopyN(io.Discard, s.out, d); err != nil {
				s.stopLocked()
			} else {
				s.outAt = s.cur
			}
		} else {
			s.stopLocked()
		}
	}
	if s.out == nil {
		if err := s.startLocked(); err != nil {
			s.mu.Unlock()
			return 0, false, err
		}
	}
	out, gen := s.out, s.gen
	s.mu.Unlock()

	n, err := out.Read(p) // blocks: the lock is not held, so Abort and SetChain can run

	s.mu.Lock()
	defer s.mu.Unlock()
	if s.aborted || s.closed {
		return 0, false, ErrAborted
	}
	if gen != s.gen { // the chain changed or a seek moved the process: these bytes belong to a position we left
		return 0, false, nil
	}
	s.cur += int64(n)
	s.outAt = s.cur
	if err == io.EOF && n == 0 {
		// FFmpeg ended: the file was a little shorter than its header says. Pad with silence to the declared end so the
		// length libvlc was told is honoured, instead of a truncated read.
		if short := s.size - s.cur; short > int64(s.info.Rate)*s.frameBytes() {
			// More than a second missing is not a rounding difference: FFmpeg failed (a chain it rejects, a damaged file).
			// Silence for the rest of the track would hide that, so the read fails and the log says why.
			return 0, false, fmt.Errorf("eqplay: ffmpeg ended %d s early", short/(int64(s.info.Rate)*s.frameBytes()))
		}
		if s.cur < s.size {
			pad := int64(len(p))
			if pad > s.size-s.cur {
				pad = s.size - s.cur
			}
			for i := range p[:pad] {
				p[i] = 0
			}
			s.cur += pad
			s.outAt = s.cur
			return int(pad), false, nil
		}
		return 0, false, io.EOF
	}
	if err == io.EOF {
		err = nil
	}
	return n, false, err
}

func (s *Source) Seek(offset int64, whence int) (int64, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	switch whence {
	case io.SeekStart:
	case io.SeekCurrent:
		offset += s.cur
	case io.SeekEnd:
		offset += s.size
	default:
		return 0, errors.New("eqplay: bad whence")
	}
	if offset < 0 {
		return 0, errors.New("eqplay: negative seek")
	}
	if offset > s.size {
		offset = s.size
	}
	s.cur = offset // Read decides whether the running FFmpeg can serve it or must restart
	return offset, nil
}

// Abort unblocks a Read in progress and makes later ones fail.
func (s *Source) Abort() {
	s.mu.Lock()
	s.aborted = true
	s.stopLocked()
	s.mu.Unlock()
}

func (s *Source) Close() {
	s.mu.Lock()
	if s.closed {
		s.mu.Unlock()
		return
	}
	s.closed = true
	s.stopLocked()
	cb := s.onClose
	s.mu.Unlock()
	if cb != nil {
		cb()
	}
}
