package main

import (
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"log"
	"math"
	"os"
	"strings"
	"sync"

	"engine/core/pipeline"
)

// checkedAtmos remembers the Atmos cache files (path, size, modification time) that already passed the check.
var checkedAtmos sync.Map

// errImplausibleAtmos marks a cached Atmos file that cannot be played: not a WAV, or no real audio in it.
var errImplausibleAtmos = errors.New("cached Atmos file holds no playable audio")

// cachedAtmosPlayable reports whether a committed Atmos cache file (the renderer's float32 WAV) is usable. Only a
// positive finding condemns it: a header that is not a WAV, samples that are not finite floats, or windows spread over
// the whole file that are all silent. A file that cannot be read at all is kept, as for ALAC.
func cachedAtmosPlayable(f *os.File, fi os.FileInfo, assetID, codec string) bool {
	if !strings.HasPrefix(codec, string(pipeline.CodecAtmos)) {
		return true
	}
	key := fmt.Sprintf("%s|%d|%d", f.Name(), fi.Size(), fi.ModTime().UnixNano())
	if _, ok := checkedAtmos.Load(key); ok {
		return true
	}
	err := scanAtmosWAV(f, fi.Size())
	if errors.Is(err, errImplausibleAtmos) {
		log.Printf("[vlc] cached Atmos asset %s failed the audio check (%v); rendering it again", assetID, err)
		return false
	}
	checkedAtmos.Store(key, struct{}{})
	return true
}

// scanAtmosWAV reads the header and 16 windows spread over the data chunk.
func scanAtmosWAV(r io.ReaderAt, size int64) error {
	var head [12]byte
	if _, err := r.ReadAt(head[:], 0); err != nil {
		return nil // unreadable: not a finding
	}
	if string(head[0:4]) != "RIFF" || string(head[8:12]) != "WAVE" {
		return fmt.Errorf("%w: no RIFF/WAVE header", errImplausibleAtmos)
	}
	// Walk the chunks up to "data".
	pos := int64(12)
	var dataStart int64 = -1
	for pos+8 <= size && pos < 4096 {
		var ch [8]byte
		if _, err := r.ReadAt(ch[:], pos); err != nil {
			return nil
		}
		n := int64(binary.LittleEndian.Uint32(ch[4:8]))
		if string(ch[0:4]) == "data" {
			dataStart = pos + 8
			break
		}
		pos += 8 + n + n&1
	}
	if dataStart < 0 {
		return fmt.Errorf("%w: no data chunk", errImplausibleAtmos)
	}
	const win = 4096
	span := size - dataStart
	if span < 16*win {
		return fmt.Errorf("%w: only %d bytes of audio", errImplausibleAtmos, span)
	}
	buf := make([]byte, win)
	loud := false
	for i := range int64(16) {
		off := dataStart + (span-win)*i/15
		off -= off % 4
		if _, err := r.ReadAt(buf, off); err != nil {
			return nil
		}
		for j := 0; j+4 <= win; j += 4 {
			v := math.Float32frombits(binary.LittleEndian.Uint32(buf[j:]))
			if math.IsNaN(float64(v)) || math.IsInf(float64(v), 0) || v > 16 || v < -16 {
				return fmt.Errorf("%w: not float32 samples", errImplausibleAtmos)
			}
			if v > 1e-6 || v < -1e-6 {
				loud = true
			}
		}
	}
	if !loud {
		return fmt.Errorf("%w: silent throughout", errImplausibleAtmos)
	}
	return nil
}
