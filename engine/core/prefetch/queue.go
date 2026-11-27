package prefetch

import (
	"container/heap"
	"sync"
)

// maxQueueDepth bounds pending warm items. Workers yield to playback for up to
// playbackYieldCap per item, so without a bound every context update (up to 25
// items) would accumulate while the user listens.
const maxQueueDepth = 512

// workHeap implements heap.Interface for a max-heap ordered by baseScore.
// baseScore is fixed at submission time; effectiveScore (aging) is not used
// for heap ordering since dynamic scores would require O(n) re-heapify on pop.
// With queue depth bounded at maxQueueDepth and fast worker turnover,
// starvation is negligible without aging.
type workHeap []*workItem

func (h workHeap) Len() int           { return len(h) }
func (h workHeap) Less(i, j int) bool { return h[i].baseScore > h[j].baseScore } // max-heap
func (h workHeap) Swap(i, j int)      { h[i], h[j] = h[j], h[i] }
func (h *workHeap) Push(x any)        { *h = append(*h, x.(*workItem)) }
func (h *workHeap) Pop() any {
	old := *h
	n := len(old)
	x := old[n-1]
	old[n-1] = nil
	*h = old[:n-1]
	return x
}

// workQueue is a thread-safe priority queue backed by a max-heap.
// pop blocks until an item is available or the queue is closed.
type workQueue struct {
	mu   sync.Mutex
	cond *sync.Cond
	h    workHeap
	done bool
}

func newWorkQueue() *workQueue {
	wq := &workQueue{h: make(workHeap, 0, 64)}
	wq.cond = sync.NewCond(&wq.mu)
	return wq
}

// push enqueues item. When the queue is full, the lowest-scored item — the new
// one or a queued one — is evicted and returned so the caller can account for
// it; otherwise push returns nil.
func (q *workQueue) push(item *workItem) (evicted *workItem) {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.done {
		return item // no worker will ever pop it; hand it back so its job can finish
	}
	if q.h.Len() >= maxQueueDepth {
		minI := 0
		for i := range q.h {
			if q.h[i].baseScore < q.h[minI].baseScore {
				minI = i
			}
		}
		if item.baseScore <= q.h[minI].baseScore {
			return item
		}
		evicted = heap.Remove(&q.h, minI).(*workItem)
	}
	heap.Push(&q.h, item)
	q.cond.Signal()
	return evicted
}

func (q *workQueue) pop() (*workItem, bool) {
	q.mu.Lock()
	defer q.mu.Unlock()
	for q.h.Len() == 0 && !q.done {
		q.cond.Wait()
	}
	if q.h.Len() == 0 {
		return nil, false // queue closed
	}
	return heap.Pop(&q.h).(*workItem), true
}

// close wakes every blocked pop; once the queue is drained pop reports it is closed.
func (q *workQueue) close() {
	q.mu.Lock()
	q.done = true
	q.mu.Unlock()
	q.cond.Broadcast()
}

func (q *workQueue) depth() int {
	q.mu.Lock()
	n := q.h.Len()
	q.mu.Unlock()
	return n
}
