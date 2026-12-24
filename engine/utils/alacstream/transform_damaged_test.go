package alacstream

import (
	"testing"

	"github.com/itouakirai/mp4ff/mp4"
)

func TestTransformInitRefusesADamagedSegment(t *testing.T) {
	moov := &mp4.MoovBox{Traks: []*mp4.TrakBox{{}}}
	moov.Trak = moov.Traks[0]
	if _, err := TransformInit(&mp4.InitSegment{Moov: moov}); err == nil {
		t.Fatal("a track without boxes was accepted")
	}
}
