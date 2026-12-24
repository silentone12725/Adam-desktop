package aacstream

import (
	"encoding/binary"
	"testing"
)

func idxBox(size uint32, typ string, body ...byte) []byte {
	b := binary.BigEndian.AppendUint32(nil, size)
	return append(append(b, typ...), body...)
}

// A damaged stream switches the index off (or skips the box); it never stops the writer.
func TestMVIndexSurvivesDamagedBoxes(t *testing.T) {
	large := func(size uint64) []byte {
		return binary.BigEndian.AppendUint64(idxBox(1, "free"), size)
	}
	for name, c := range map[string]struct {
		data     []byte
		disabled bool
	}{
		"to end of file":      {idxBox(0, "mdat"), true},
		"smaller than header": {idxBox(4, "free"), true},
		"absurd size":         {idxBox(0xffffffff, "free"), true},
		"absurd largesize":    {large(1 << 62), true},
		"small largesize":     {large(8), true},
		"empty box":           {idxBox(8, "free"), false},
		"largesize box":       {append(large(20), 1, 2, 3, 4), false},
		"broken moov":         {idxBox(16, "moov", 0, 0, 0, 2, 'a', 'b', 'c', 'd'), false},
		"moof before moov":    {idxBox(8, "moof"), false},
	} {
		for _, chunk := range []int{1, 1000} {
			m := NewMVLiveIndex()
			for i := 0; i < len(c.data); i += chunk {
				p := c.data[i:min(i+chunk, len(c.data))]
				if n, err := m.Write(p); n != len(p) || err != nil {
					t.Fatalf("%s: write = %d %v", name, n, err)
				}
			}
			m.Write(idxBox(8, "free")) // later writes are still accepted
			if m.ix.disabled != c.disabled || m.FragCount() != 0 {
				t.Errorf("%s/%d: disabled = %v, frags %d", name, chunk, m.ix.disabled, m.FragCount())
			}
		}
	}
}

func TestMVIndexAccessorsOnAnEmptyIndex(t *testing.T) {
	m := NewMVLiveIndex()
	m.Finalize(100)
	if m.AllFragTimings() != nil || m.Timescale() != 0 || m.ParsedBytes() != 0 {
		t.Error("an empty index reported content")
	}
	for _, n := range []int{-1, 0} {
		_, a := m.FragOffByIndex(n)
		_, b := m.FragEndByIndex(n)
		_, c := m.FragLimitByIndex(n)
		_, d := m.FragByIndex(n, 100)
		if a || b || c || d {
			t.Errorf("fragment %d exists", n)
		}
	}
	stream, _, _, offs := buildMVStream(t, 1000, []uint64{10_000, 12_000})
	m.Write(stream)
	m.Finalize(int64(len(stream)))
	if got := m.AllFragTimings(); len(got) != 2 || got[0].T != 0 || got[1].T != 2 || got[1].N != 1 {
		t.Errorf("timings = %+v", got)
	}
	if off, ok := m.FragOffByIndex(1); !ok || off != offs[1] {
		t.Errorf("offset = %d %v", off, ok)
	}
	if end, ok := m.FragEndByIndex(1); !ok || end != int64(len(stream)) {
		t.Errorf("end = %d %v", end, ok)
	}
}
