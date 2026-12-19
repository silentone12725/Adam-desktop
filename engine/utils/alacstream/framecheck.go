package alacstream

import (
	"bufio"
	"errors"
	"fmt"
	"io"

	"github.com/itouakirai/mp4ff/mp4"
)

// ErrImplausibleAudio reports a fragment whose decrypted samples do not look
// like ALAC frames. FairPlay can answer a decrypt call with success while the
// key context behind it is the wrong one, and the output is then noise that
// FFmpeg and VLC reject ("invalid samples per frame"). Without this check
// that noise is cached and replayed for as long as the file stays on disk.
var ErrImplausibleAudio = errors.New("decrypted audio is not valid ALAC")

// An ALAC frame starts with a 3-bit element tag: 0 is a single channel
// element (mono) and 1 a channel pair element (stereo). Apple Music serves
// mono or stereo ALAC only, so a correctly decrypted frame begins with 0 or 1.
// Random bytes begin with 0 or 1 a quarter of the time.
const (
	alacTagSCE = 0
	alacTagCPE = 1

	// minCheckedSamples is the fewest checkable samples worth judging. Below
	// it (the last short fragment of a track) a verdict would be luck.
	minCheckedSamples = 8
	// maxImplausibleShare is the share of checked samples allowed to start
	// with another tag. Real audio has none; noise has about three quarters.
	maxImplausibleShare = 0.4
)

// DecryptOption tunes DecryptFragment.
type DecryptOption func(*decryptConfig)

type decryptConfig struct {
	checkFrames bool
}

// WithFrameCheck makes DecryptFragment verify that the decrypted samples look
// like ALAC and return ErrImplausibleAudio when they do not. Pass the track's
// channel count: the check applies to mono and stereo only (0, or more than
// two channels, leaves it off, since other layouts start with other tags).
func WithFrameCheck(channels int) DecryptOption {
	return func(c *decryptConfig) { c.checkFrames = channels == 1 || channels == 2 }
}

// InitChannelCount returns the channel count of the first audio sample entry
// in init, or 0 when it cannot be read.
func InitChannelCount(init *mp4.InitSegment) int {
	if init == nil || init.Moov == nil {
		return 0
	}
	for _, trak := range init.Moov.Traks {
		if trak.Mdia == nil || trak.Mdia.Minf == nil || trak.Mdia.Minf.Stbl == nil || trak.Mdia.Minf.Stbl.Stsd == nil {
			continue
		}
		stsd := trak.Mdia.Minf.Stbl.Stsd
		if stsd.Enca != nil {
			return int(stsd.Enca.ChannelCount)
		}
		for _, child := range stsd.Children {
			if entry, ok := child.(*mp4.AudioSampleEntryBox); ok {
				return int(entry.ChannelCount)
			}
		}
	}
	return 0
}

// checkALACFrames judges decrypted samples by their first element tag. A
// sample is checked only when its first 16 bytes were decrypted (the sample is
// at least 16 bytes and its first subsample has no clear prefix).
func checkALACFrames(samples []mp4.FullSample, senc *mp4.SencBox) error {
	checked, implausible := 0, 0
	for i := range samples {
		data := samples[i].Data
		if len(data) < 16 {
			continue
		}
		if senc != nil && i < len(senc.SubSamples) && len(senc.SubSamples[i]) > 0 && senc.SubSamples[i][0].BytesOfClearData != 0 {
			continue
		}
		checked++
		if tag := data[0] >> 5; tag != alacTagSCE && tag != alacTagCPE {
			implausible++
		}
	}
	if checked < minCheckedSamples {
		return nil
	}
	if float64(implausible) > maxImplausibleShare*float64(checked) {
		return fmt.Errorf("%w: %d of %d samples do not start with an ALAC channel element", ErrImplausibleAudio, implausible, checked)
	}
	return nil
}

// ScanDecrypted reads a finished, decrypted fMP4 file and returns an error
// wrapping ErrImplausibleAudio for the first fragment whose samples are not
// ALAC frames. Any other error means the file could not be read as fragments,
// which says nothing about its audio.
func ScanDecrypted(r io.Reader) error {
	br := bufio.NewReaderSize(r, 1<<20)
	init, offset, err := ReadInitSegment(br)
	if err != nil {
		return err
	}
	if init == nil || init.Moov == nil || init.Moov.Mvex == nil || init.Moov.Mvex.Trex == nil {
		return errors.New("alacstream: no track defaults in the init segment")
	}
	for i := 0; ; i++ {
		frag, next, err := ReadNextFragment(br, offset)
		if err != nil {
			return err
		}
		if frag == nil {
			return nil
		}
		offset = next
		samples, err := frag.GetFullSamples(init.Moov.Mvex.Trex)
		if err != nil {
			return err
		}
		if err := checkALACFrames(samples, nil); err != nil {
			return fmt.Errorf("fragment %d: %w", i, err)
		}
	}
}
