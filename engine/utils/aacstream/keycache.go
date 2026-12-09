package aacstream

import (
	"container/list"
	"sync"
)

// maxCachedKeys bounds the key cache: one entry is about a hundred bytes, so this is well under a megabyte.
const maxCachedKeys = 4096

// keyLRU is a size-bounded, least-recently-used cache of acquired content keys.
type keyLRU struct {
	mu    sync.Mutex
	max   int
	order *list.List // front = most recently used; elements hold *keyEntry
	items map[string]*list.Element
}

type keyEntry struct {
	key string
	val KeyAndIV
}

func newKeyLRU(max int) *keyLRU {
	return &keyLRU{max: max, order: list.New(), items: make(map[string]*list.Element)}
}

func (c *keyLRU) Load(key string) (KeyAndIV, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	el, ok := c.items[key]
	if !ok {
		return KeyAndIV{}, false
	}
	c.order.MoveToFront(el)
	return el.Value.(*keyEntry).val, true
}

func (c *keyLRU) Store(key string, val KeyAndIV) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if el, ok := c.items[key]; ok {
		el.Value.(*keyEntry).val = val
		c.order.MoveToFront(el)
		return
	}
	c.items[key] = c.order.PushFront(&keyEntry{key: key, val: val})
	for c.order.Len() > c.max {
		oldest := c.order.Back()
		c.order.Remove(oldest)
		delete(c.items, oldest.Value.(*keyEntry).key)
	}
}

func (c *keyLRU) Delete(key string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if el, ok := c.items[key]; ok {
		c.order.Remove(el)
		delete(c.items, key)
	}
}

func (c *keyLRU) Len() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.order.Len()
}
