package export

import (
	"io"
	"sync"
	"time"
)

// progressWriter wraps an io.Writer and updates job.BytesDone + Percent on
// each write so the UI can show live byte-based download progress.
type progressWriter struct {
	w   io.Writer
	mu  *sync.RWMutex
	job *ExportJob
}

func (pw *progressWriter) Write(p []byte) (int, error) {
	n, err := pw.w.Write(p)
	if n > 0 {
		pw.mu.Lock()
		pw.job.BytesDone += int64(n)
		if total := pw.job.BytesTotal; total > 0 {
			pct := int(pw.job.BytesDone * 79 / total)
			if pct > 79 {
				pct = 79
			}
			pw.job.Percent = pct
		}
		pw.mu.Unlock()
	}
	return n, err
}

// snapshotLocked copies j for API clients (caller holds m.mu). LimitBps is
// the export limit in force at snapshot time — only a job streaming from the
// network is throttled; nil means unlimited.
func (m *Manager) snapshotLocked(j *ExportJob, pos map[string]int) *ExportJob {
	cp := *j
	cp.QueueIndex = pos[j.ID]
	cp.LimitBps = nil
	if cp.Phase == PhaseDownloading && cp.Source == SourceNetwork && m.bw != nil {
		cp.LimitBps = m.bw.currentLimit()
	}
	cp.Throttled = cp.LimitBps != nil
	return &cp
}

func (m *Manager) resetProgress(job *ExportJob) {
	m.mu.Lock()
	job.BytesDone = 0
	job.Percent = 0
	m.mu.Unlock()
}

func (m *Manager) setSource(job *ExportJob, src string) {
	m.mu.Lock()
	job.Source = src
	m.mu.Unlock()
}

// ── helpers ───────────────────────────────────────────────────────────────────

func (m *Manager) advance(job *ExportJob, phase Phase, pct int) {
	m.mu.Lock()
	// A late update from a goroutine that lost a race (cancel, failure) must not revive or rewind a job.
	if !canTransition(job.Phase, phase) {
		m.mu.Unlock()
		return
	}
	job.Phase = phase
	job.Percent = pct
	job.UpdatedAt = time.Now()
	m.mu.Unlock()
	m.emit(job, pct, "")
}

// fail ends job. A job whose context was cancelled (Cancel on a running job)
// ends in PhaseCancelled rather than PhaseFailed.
func (m *Manager) fail(job *ExportJob, err error) {
	m.mu.Lock()
	if job.Phase.IsTerminal() { // already finished: a late error must not overwrite the outcome
		m.mu.Unlock()
		return
	}
	job.Phase = PhaseFailed
	if job.ctx != nil && job.ctx.Err() != nil {
		job.Phase = PhaseCancelled
	}
	job.Error = err.Error()
	job.UpdatedAt = time.Now()
	m.mu.Unlock()
	m.emit(job, 0, err.Error())
}

func (m *Manager) setOutput(job *ExportJob, path string) {
	m.mu.Lock()
	job.Output = path
	job.UpdatedAt = time.Now()
	m.mu.Unlock()
}

func (m *Manager) emit(job *ExportJob, pct int, errMsg string) {
	if m.sink == nil {
		return
	}
	m.mu.RLock()
	ev := ExportEvent{
		JobID:   job.ID,
		AssetID: job.AssetID,
		Phase:   job.Phase,
		Percent: pct,
		Output:  job.Output,
		Error:   errMsg,
	}
	m.mu.RUnlock()
	m.sink(ev)
}
