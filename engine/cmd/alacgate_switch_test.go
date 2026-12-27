package main

import (
	"context"
	"testing"
	"time"
)

// A writer parked behind one track must go on as soon as its own track becomes the one the player waits on.
func TestALACGateWakesAWriterThatBecomesForeground(t *testing.T) {
	g := newALACGate()
	g.Foreground("a", true)
	done := make(chan error, 1)
	go func() { done <- g.wait(context.Background(), "b", nil) }()
	select {
	case <-done:
		t.Fatal("a background writer was not parked")
	case <-time.After(50 * time.Millisecond):
	}
	g.Foreground("b", true)
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("the new foreground writer stayed parked")
	}
}
