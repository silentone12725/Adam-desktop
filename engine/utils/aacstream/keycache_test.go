package aacstream

import (
	"fmt"
	"sync"
	"testing"
)

func TestKeyLRUEvictsLeastRecentlyUsed(t *testing.T) {
	c := newKeyLRU(3)
	for i := 0; i < 3; i++ {
		c.Store(fmt.Sprint(i), KeyAndIV{Key: []byte{byte(i)}})
	}
	if _, ok := c.Load("0"); !ok { // 0 becomes the most recently used
		t.Fatal("0 missing")
	}
	c.Store("3", KeyAndIV{Key: []byte{3}}) // evicts 1, the least recently used
	if _, ok := c.Load("1"); ok {
		t.Fatal("1 should have been evicted")
	}
	for _, k := range []string{"0", "2", "3"} {
		if _, ok := c.Load(k); !ok {
			t.Fatalf("%s should still be cached", k)
		}
	}
	if c.Len() != 3 {
		t.Fatalf("len = %d, want 3", c.Len())
	}
}

func TestKeyLRUStoreReplacesAndDeleteRemoves(t *testing.T) {
	c := newKeyLRU(2)
	c.Store("a", KeyAndIV{Key: []byte{1}})
	c.Store("a", KeyAndIV{Key: []byte{2}})
	if v, _ := c.Load("a"); v.Key[0] != 2 || c.Len() != 1 {
		t.Fatalf("replace failed: %v len=%d", v, c.Len())
	}
	c.Delete("a")
	c.Delete("missing")
	if _, ok := c.Load("a"); ok || c.Len() != 0 {
		t.Fatal("delete failed")
	}
}

func TestKeyLRUStaysBoundedUnderConcurrentUse(t *testing.T) {
	c := newKeyLRU(64)
	var wg sync.WaitGroup
	for g := 0; g < 8; g++ {
		wg.Add(1)
		go func(g int) {
			defer wg.Done()
			for i := 0; i < 2000; i++ {
				k := fmt.Sprint((g*31 + i) % 200)
				c.Store(k, KeyAndIV{Key: []byte{byte(i)}})
				c.Load(k)
				if i%7 == 0 {
					c.Delete(k)
				}
			}
		}(g)
	}
	wg.Wait()
	if n := c.Len(); n > 64 {
		t.Fatalf("len = %d, want <= 64", n)
	}
}
