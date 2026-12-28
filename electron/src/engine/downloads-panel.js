// Downloads panel UI + job polling. Extracted verbatim from engine-playback.js's
// `initAMLDownloads` IIFE — this module's own top-level scope replaces that IIFE, so it
// still runs its setup exactly once, the moment the bundle loads. No session/playback state:
// everything here only talks to the engine's /api/v1/export job list.
import { ENGINE } from '../playback/boot.js';

// Inject download panel CSS once
if (!document.getElementById('adam-dl-kf')) {
    const _kfs = document.createElement('style');
    _kfs.id = 'adam-dl-kf';
    _kfs.textContent = `
@keyframes adam-dl-pulse{0%,100%{opacity:0.55}50%{opacity:1}}
@keyframes adam-dl-dot{0%,100%{opacity:.35}50%{opacity:1}}
@keyframes adam-dl-skel{0%{opacity:.4}50%{opacity:.8}100%{opacity:.4}}
.adam-dl-pill{display:inline-flex;align-items:center;padding:2px 7px;border-radius:20px;font-size:10px;font-weight:500;letter-spacing:0.1px;flex-shrink:0}
.adam-dl-pill-q{background:rgb(var(--adam-ink,255 255 255) / 0.07);color:rgb(var(--adam-ink,255 255 255) / 0.38)}
.adam-dl-pill-r{background:rgba(255,214,10,0.13);color:rgba(255,210,80,0.85)}
.adam-dl-pill-dl{background:rgb(var(--adam-ink,255 255 255) / 0.10);color:rgb(var(--adam-ink,255 255 255) / 0.60)}
.adam-dl-pill-ok{background:rgba(48,209,88,0.14);color:#30d158}
.adam-dl-pill-err{background:rgba(255,69,58,0.15);color:#ff453a}
.adam-dl-pill-x{background:rgb(var(--adam-ink,255 255 255) / 0.05);color:rgb(var(--adam-ink,255 255 255) / 0.25)}
.adam-dl-skel-line{border-radius:3px;background:rgb(var(--adam-ink,255 255 255) / 0.10);animation:adam-dl-skel 1.4s ease-in-out infinite}
.adam-dl-art-skel{background:linear-gradient(135deg,rgb(var(--adam-ink,255 255 255) / 0.08) 0%,rgb(var(--adam-ink,255 255 255) / 0.04) 100%);animation:adam-dl-skel 1.4s ease-in-out infinite}`;
    document.head.appendChild(_kfs);
}

let _panelEl        = null;
let _pollTimer      = null;
let _countdownTimer = null; // 1-s ticker to refresh auto-retry countdown labels
const _failedAt = new Map(); // jobId → { timer, deadline }

export function openDownloadsPanel() {
    if (!_panelEl) _panelEl = buildDownloadsPanel();
    if (!document.body.contains(_panelEl)) document.body.appendChild(_panelEl);
    _panelEl.style.display = 'flex';
    startPolling();
}

function closeDownloadsPanel() {
    if (_panelEl) _panelEl.style.display = 'none';
    stopPolling();
}

window.__adamToggleDownloads = () => {
    if (!_panelEl || _panelEl.style.display === 'none') openDownloadsPanel();
    else closeDownloadsPanel();
};

function _sidebarWidth() {
    const nav = document.querySelector('nav.navigation') ||
                document.querySelector('[class*="web-navigation"]') ||
                document.querySelector('.side-panel');
    const w = nav ? nav.offsetWidth : 0;
    return w > 160 ? w : 240;
}
void _sidebarWidth; // not currently called by buildDownloadsPanel's layout; kept as-is from the original file

function buildDownloadsPanel() {
    const panel = document.createElement('div');
    panel.id = 'adam-downloads-panel';
    panel.style.cssText = [
        'position:fixed',
        'bottom:72px',
        'left:8px',
        'width:320px',
        'max-height:520px',
        'background:rgb(var(--adam-surface,24 24 26) / 0.92)',
        'backdrop-filter:blur(40px) saturate(1.8)',
        '-webkit-backdrop-filter:blur(40px) saturate(1.8)',
        'border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.12)',
        'border-radius:14px',
        'box-shadow:0 16px 48px rgba(0,0,0,0.75),0 1px 0 rgb(var(--adam-ink,255 255 255) / 0.06) inset',
        'z-index:99999',
        'display:flex',
        'flex-direction:column',
        'overflow:hidden',
        'font-family:-apple-system,SF Pro Text,system-ui,sans-serif',
    ].join(';');

    // Header
    const hdr = document.createElement('div');
    hdr.style.cssText = 'display:flex;align-items:center;justify-content:space-between;padding:15px 16px 13px;border-bottom:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.09);flex-shrink:0;gap:8px;';

    const titleGroup = document.createElement('div');
    titleGroup.style.cssText = 'display:flex;align-items:baseline;gap:8px;flex:1;min-width:0;';
    const title = document.createElement('span');
    title.textContent = 'Downloads';
    title.style.cssText = 'color:rgb(var(--adam-ink,255 255 255));font-size:15px;font-weight:600;letter-spacing:-0.3px;';
    const countBadge = document.createElement('span');
    countBadge.id = 'adam-dl-count';
    countBadge.style.cssText = 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.30);font-weight:400;display:none;';
    titleGroup.append(title, countBadge);

    const btnGroup = document.createElement('div');
    btnGroup.style.cssText = 'display:flex;align-items:center;gap:6px;flex-shrink:0;';

    const clearBtn = document.createElement('button');
    clearBtn.id = 'adam-dl-cleardone';
    clearBtn.textContent = 'Clear done';
    clearBtn.style.cssText = 'background:none;border:none;color:rgb(var(--adam-ink,255 255 255) / 0.32);cursor:pointer;font-size:12px;padding:3px 7px;border-radius:5px;transition:color 0.15s,background 0.15s;display:none;';
    clearBtn.onmouseenter = () => { clearBtn.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.75)'; clearBtn.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.07)'; };
    clearBtn.onmouseleave = () => { clearBtn.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.32)'; clearBtn.style.background = 'none'; };
    clearBtn.onclick = clearDoneJobs;

    const closeBtn = document.createElement('button');
    closeBtn.innerHTML = `<svg viewBox="0 0 14 14" fill="currentColor" width="14" height="14"><path d="M1.4 1.4a1 1 0 0 1 1.414 0L7 5.586l4.186-4.186a1 1 0 1 1 1.414 1.414L8.414 7l4.186 4.186a1 1 0 1 1-1.414 1.414L7 8.414 2.814 12.6A1 1 0 0 1 1.4 11.186L5.586 7 1.4 2.814A1 1 0 0 1 1.4 1.4z"/></svg>`;
    closeBtn.style.cssText = 'background:none;border:none;color:rgb(var(--adam-ink,255 255 255) / 0.40);cursor:pointer;padding:4px;display:flex;align-items:center;border-radius:50%;transition:color 0.15s,background 0.15s;';
    closeBtn.onmouseenter = () => { closeBtn.style.color = '#fff'; closeBtn.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.10)'; };
    closeBtn.onmouseleave = () => { closeBtn.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.40)'; closeBtn.style.background = 'none'; };
    closeBtn.onclick = closeDownloadsPanel;

    btnGroup.append(clearBtn, closeBtn);
    hdr.append(titleGroup, btnGroup);
    panel.appendChild(hdr);

    // Job list
    const list = document.createElement('div');
    list.id = 'adam-downloads-list';
    list.style.cssText = 'flex:1;overflow-y:auto;padding:6px 0;';
    panel.appendChild(list);

    return panel;
}

// A retry makes a NEW job and leaves the failed one in the list. Without a record that it was retried, every poll saw
// the old job still failed and scheduled another retry from it, so one failing download spawned a new job every
// retry interval, and each of those did the same. Each failed job is retried once, and an asset at most three times
// in a row on its own: a download that cannot work (not available, no rights) stops instead of looping.
const _retriedJobs = new Set();
const _autoRetries = new Map(); // assetId -> automatic retries since it last succeeded
const MAX_AUTO_RETRIES = 3;

function syncJobRetry(job, retryEnabled, retryDelay) {
    if (job.phase === 'done') _autoRetries.delete(job.assetId);
    if (job.phase === 'failed' && retryEnabled && !_retriedJobs.has(job.jobId)
            && (_autoRetries.get(job.assetId) ?? 0) < MAX_AUTO_RETRIES) {
        if (!_failedAt.has(job.jobId)) {
            const deadline = Date.now() + retryDelay;
            const t = setTimeout(() => {
                _failedAt.delete(job.jobId);
                _autoRetries.set(job.assetId, (_autoRetries.get(job.assetId) ?? 0) + 1);
                retryJob(job.jobId);
            }, retryDelay);
            _failedAt.set(job.jobId, { timer: t, deadline });
        }
    } else {
        const entry = _failedAt.get(job.jobId);
        if (entry !== undefined) { clearTimeout(entry.timer); _failedAt.delete(job.jobId); }
    }
}

// Cached prefs for renderJobs — it is sync, so it cannot await getPrefs() itself.
// pollJobs refreshes this before each render; {} yields the documented defaults.
let _dlPrefs = {};

function renderJobs(jobs) {
    const list = document.getElementById('adam-downloads-list');
    if (!list) return;

    const countEl = document.getElementById('adam-dl-count');
    const clearEl = document.getElementById('adam-dl-cleardone');

    if (!jobs?.length) {
        list.innerHTML = '';
        const empty = document.createElement('div');
        empty.setAttribute('data-dl-empty', '');
        empty.style.cssText = 'padding:44px 20px;text-align:center;color:rgb(var(--adam-ink,255 255 255) / 0.28);font-size:12.5px;letter-spacing:-0.1px;';
        empty.textContent = 'No downloads yet';
        list.appendChild(empty);
        if (countEl) { countEl.textContent = ''; countEl.style.display = 'none'; }
        if (clearEl) clearEl.style.display = 'none';
        return;
    }

    list.querySelector('[data-dl-empty]')?.remove();

    // Update count badge
    const active = jobs.filter(j => j.phase !== 'done' && j.phase !== 'failed' && j.phase !== 'cancelled').length;
    const done   = jobs.filter(j => j.phase === 'done' || j.phase === 'failed' || j.phase === 'cancelled').length;
    if (countEl) {
        countEl.textContent = active > 0 ? `${active} active` : `${jobs.length}`;
        countEl.style.display = '';
    }
    if (clearEl) clearEl.style.display = done > 0 ? '' : 'none';

    // FIFO order — sort by createdAt ascending (enqueue order = artist/playlist order)
    jobs.sort((a, b) => (a.queuePos ?? 0) - (b.queuePos ?? 0));

    // Remove rows for jobs that no longer exist
    const newIds = new Set(jobs.map(j => j.jobId));
    list.querySelectorAll('[data-job-id]').forEach(el => {
        if (!newIds.has(el.dataset.jobId)) el.remove();
    });

    // Update existing rows in-place; insert new rows at the correct sorted position.
    // Existing rows are NEVER moved — that causes visible jumping on every poll tick.
    for (let i = 0; i < jobs.length; i++) {
        const job = jobs[i];
        let row = list.querySelector(`[data-job-id="${job.jobId}"]`);
        if (row) {
            updateJobRow(row, job);
        } else {
            row = buildJobRow(job);
            // Find the first already-rendered row that belongs after this one
            let anchor = null;
            for (let j = i + 1; j < jobs.length; j++) {
                anchor = list.querySelector(`[data-job-id="${jobs[j].jobId}"]`);
                if (anchor) break;
            }
            list.insertBefore(row, anchor); // anchor=null → appendChild
        }
    }

    // Auto-retry failed jobs after the configured timeout
    const retryEnabled = _dlPrefs['retry-on-fail'] !== false;
    const retryDelay   = (parseInt(_dlPrefs['retry-timeout'] ?? '30', 10) || 30) * 1000;
    for (const job of jobs) syncJobRetry(job, retryEnabled, retryDelay);
}

const PHASE_LABEL = {
    queued:      'Queued',
    resolving:   'Resolving…',
    downloading: 'Downloading',
    tagging:     'Tagging…',
    moving:      'Saving…',
    done:        'Done',
    failed:      'Failed',
    cancelled:   'Cancelled',
};

function _fmtBytes(n) {
    if (!n) return '';
    if (n < 1024) return n + ' B';
    if (n < 1048576) return (n / 1024).toFixed(1) + ' KB';
    if (n < 1073741824) return (n / 1048576).toFixed(1) + ' MB';
    return (n / 1073741824).toFixed(2) + ' GB';
}

function _artThumb(url, size) {
    if (!url) return '';
    return url.replace('{w}', size).replace('{h}', size);
}

const PILL_CLASS = {
    queued:      'adam-dl-pill adam-dl-pill-q',
    resolving:   'adam-dl-pill adam-dl-pill-r',
    downloading: 'adam-dl-pill adam-dl-pill-dl',
    tagging:     'adam-dl-pill adam-dl-pill-dl',
    moving:      'adam-dl-pill adam-dl-pill-dl',
    done:        'adam-dl-pill adam-dl-pill-ok',
    failed:      'adam-dl-pill adam-dl-pill-err',
    cancelled:   'adam-dl-pill adam-dl-pill-x',
};

function buildJobRow(job) {
    const row = document.createElement('div');
    row.dataset.jobId = job.jobId;
    row.style.cssText = 'padding:12px 16px;border-bottom:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.06);display:flex;gap:13px;align-items:flex-start;';

    // Artwork thumbnail
    const art = document.createElement('div');
    art.className = 'adam-dl-art';
    art.style.cssText = 'width:48px;height:48px;border-radius:9px;flex-shrink:0;overflow:hidden;box-shadow:0 2px 8px rgba(0,0,0,0.5);margin-top:1px;';
    const artImg = document.createElement('img');
    artImg.style.cssText = 'width:100%;height:100%;object-fit:cover;display:none;';
    art.appendChild(artImg);
    // Skeleton fills art until image loads
    const artSkel = document.createElement('div');
    artSkel.className = 'adam-dl-art-skel';
    artSkel.style.cssText = 'width:100%;height:100%;';
    art.appendChild(artSkel);

    // Right column
    const col = document.createElement('div');
    col.className = 'adam-dl-col';
    col.style.cssText = 'flex:1;min-width:0;display:flex;flex-direction:column;gap:5px;';

    // Row 1: title + cancel
    const titleRow = document.createElement('div');
    titleRow.style.cssText = 'display:flex;align-items:center;gap:6px;';

    const name = document.createElement('span');
    name.className = 'adam-dl-name';
    name.style.cssText = 'flex:1;color:rgb(var(--adam-ink,255 255 255) / 0.92);font-size:13px;font-weight:590;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;letter-spacing:-0.2px;';

    const cancelBtn = document.createElement('button');
    cancelBtn.className = 'adam-dl-cancel';
    cancelBtn.innerHTML = `<svg viewBox="0 0 10 10" width="9" height="9"><line x1="1.5" y1="1.5" x2="8.5" y2="8.5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><line x1="8.5" y1="1.5" x2="1.5" y2="8.5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/></svg>`;
    cancelBtn.style.cssText = 'background:none;border:none;color:rgb(var(--adam-ink,255 255 255) / 0.20);cursor:pointer;padding:3px;display:flex;align-items:center;flex-shrink:0;border-radius:4px;transition:color 0.15s;';
    cancelBtn.onmouseenter = () => { cancelBtn.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.65)'; };
    cancelBtn.onmouseleave = () => { cancelBtn.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.20)'; };
    cancelBtn.onclick = () => cancelJob(job.jobId);
    titleRow.append(name, cancelBtn);

    // Row 2: artist + pill
    const metaRow = document.createElement('div');
    metaRow.style.cssText = 'display:flex;align-items:center;justify-content:space-between;gap:6px;';

    const artist = document.createElement('span');
    artist.className = 'adam-dl-artist';
    artist.style.cssText = 'color:rgb(var(--adam-ink,255 255 255) / 0.40);font-size:11.5px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;flex:1;';

    const pill = document.createElement('span');
    pill.className = 'adam-dl-pill adam-dl-pill-q';
    metaRow.append(artist, pill);

    // Row 3: progress bar + size (hidden for non-active)
    const progRow = document.createElement('div');
    progRow.className = 'adam-dl-prog-row';
    progRow.style.cssText = 'display:flex;align-items:center;gap:8px;';

    const bar = document.createElement('div');
    bar.style.cssText = 'flex:1;height:3px;background:rgb(var(--adam-ink,255 255 255) / 0.08);border-radius:2px;overflow:hidden;';
    const fill = document.createElement('div');
    fill.className = 'adam-dl-fill';
    fill.style.cssText = 'height:100%;border-radius:2px;width:0%;transition:width 0.4s ease;background:rgb(var(--adam-ink,255 255 255) / 0.85);';
    bar.appendChild(fill);

    const sizeLabel = document.createElement('span');
    sizeLabel.className = 'adam-dl-size';
    sizeLabel.style.cssText = 'font-size:10.5px;color:rgb(var(--adam-ink,255 255 255) / 0.28);flex-shrink:0;font-variant-numeric:tabular-nums;min-width:52px;text-align:right;';
    progRow.append(bar, sizeLabel);

    col.append(titleRow, metaRow, progRow);
    row.append(art, col);
    updateJobRow(row, job);
    return row;
}

function _applyJobNameArtist(name, artist, hasTitle, job) {
    if (name) {
        if (hasTitle) {
            name.textContent = job.title || job.output.split(/[\\/]/).pop();
            name.style.cssText = 'flex:1;color:rgb(var(--adam-ink,255 255 255) / 0.92);font-size:13px;font-weight:590;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;letter-spacing:-0.2px;';
        } else {
            name.textContent = '';
            name.style.cssText = 'flex:1;height:11px;margin:1px 0;border-radius:3px;background:rgb(var(--adam-ink,255 255 255) / 0.10);animation:adam-dl-skel 1.4s ease-in-out infinite;max-width:70%;';
        }
    }
    if (artist) {
        if (hasTitle) {
            artist.textContent = job.artistName || '';
            artist.style.cssText = 'color:rgb(var(--adam-ink,255 255 255) / 0.40);font-size:11.5px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;flex:1;';
        } else {
            artist.textContent = '';
            artist.style.cssText = 'flex:1;height:9px;margin:1px 0;border-radius:3px;background:rgb(var(--adam-ink,255 255 255) / 0.07);animation:adam-dl-skel 1.4s ease-in-out infinite;max-width:45%;';
        }
    }
}

function _applyJobFill(fill, phase, isActive, isTerminal, job) {
    if (!fill) return;
    const BG = { done: '#30d158', failed: '#ff453a', cancelled: 'rgb(var(--adam-ink,255 255 255) / 0.10)' };
    const pct = isTerminal ? 100 : (job.percent ?? 0);
    const bg  = BG[phase] || 'rgb(var(--adam-ink,255 255 255) / 0.85)';
    if (phase === 'downloading') {
        // Real byte-based fill — smooth transition, no animation
        fill.style.cssText = `height:100%;border-radius:2px;width:${pct}%;transition:width 0.6s ease;background:${bg};animation:none;`;
    } else if (isActive) {
        // Indeterminate pulse for resolving/tagging/moving
        fill.style.cssText = `height:100%;border-radius:2px;width:${pct}%;transition:width 0.4s ease;background:${bg};animation:adam-dl-pulse 1.2s ease-in-out infinite;`;
    } else {
        fill.style.cssText = `height:100%;border-radius:2px;width:${pct}%;transition:width 0.4s ease;background:${bg};animation:none;`;
    }
}

function _applyJobRetry(row, job, phase) {
    const col       = row.querySelector('.adam-dl-col');
    let retryBtn    = row.querySelector('.adam-dl-retry');
    let countdownEl = row.querySelector('.adam-dl-countdown');
    if (phase === 'failed' || phase === 'cancelled') {
        if (!retryBtn && col) {
            retryBtn = document.createElement('button');
            retryBtn.className = 'adam-dl-retry';
            retryBtn.style.cssText = 'margin-top:2px;padding:3px 10px;background:rgba(252,60,68,0.13);border:0.5px solid rgba(252,60,68,0.30);border-radius:5px;color:#fc3c44;font-size:10px;cursor:pointer;font-weight:500;transition:background 0.15s;align-self:flex-start;';
            retryBtn.onmouseenter = () => { retryBtn.style.background = 'rgba(252,60,68,0.28)'; };
            retryBtn.onmouseleave = () => { retryBtn.style.background = 'rgba(252,60,68,0.13)'; };
            retryBtn.onclick = () => {
                // Cancel any pending auto-retry, then retry now
                const entry = _failedAt.get(job.jobId);
                if (entry) { clearTimeout(entry.timer); _failedAt.delete(job.jobId); }
                retryBtn.textContent = 'Retrying…';
                retryBtn.disabled = true;
                if (countdownEl) countdownEl.textContent = '';
                retryJob(job.jobId);
            };
            col.appendChild(retryBtn);
        }
        if (retryBtn) retryBtn.textContent = retryBtn.disabled ? 'Retrying…' : 'Retry';
        // Countdown label for auto-retry
        const entry = _failedAt.get(job.jobId);
        if (entry && phase === 'failed') {
            if (!countdownEl && col) {
                countdownEl = document.createElement('span');
                countdownEl.className = 'adam-dl-countdown';
                countdownEl.style.cssText = 'font-size:10px;color:rgb(var(--adam-ink,255 255 255) / 0.28);margin-top:1px;align-self:flex-start;';
                col.appendChild(countdownEl);
            }
            if (countdownEl) {
                const secs = Math.max(0, Math.ceil((entry.deadline - Date.now()) / 1000));
                countdownEl.textContent = secs > 0 ? `Auto-retry in ${secs}s` : 'Retrying…';
            }
        } else {
            countdownEl?.remove();
        }
    } else {
        retryBtn?.remove();
        countdownEl?.remove();
    }
}

function _applyJobMedia(artImg, artSkel, size, progRow, cancelBtn, phase, isTerminal, job) {
    if (size) {
        if (phase === 'downloading' && job.bytesTotal && job.bytesDone) {
            size.textContent = `${_fmtBytes(job.bytesDone)} / ${_fmtBytes(job.bytesTotal)}`;
        } else {
            size.textContent = _fmtBytes(job.bytesDone);
        }
    }
    if (progRow) progRow.style.display = (phase === 'queued' || phase === 'cancelled') ? 'none' : 'flex';
    if (artImg && job.artworkUrl) {
        if (artImg.style.display === 'none') {
            artImg.src = _artThumb(job.artworkUrl, 84);
            artImg.style.display = 'block';
        }
        if (artSkel) artSkel.style.display = 'none';
    }
    if (cancelBtn) cancelBtn.style.display = isTerminal ? 'none' : 'flex';
}

function updateJobRow(row, job) {
    const name      = row.querySelector('.adam-dl-name');
    const artist    = row.querySelector('.adam-dl-artist');
    const pill      = row.querySelector('.adam-dl-pill');
    const fill      = row.querySelector('.adam-dl-fill');
    const size      = row.querySelector('.adam-dl-size');
    const artEl     = row.querySelector('.adam-dl-art');
    const artImg    = artEl?.querySelector('img');
    const artSkel   = artEl?.querySelector('.adam-dl-art-skel');
    const cancelBtn = row.querySelector('.adam-dl-cancel');
    const progRow   = row.querySelector('.adam-dl-prog-row');
    const phase      = job.phase || '';
    const hasTitle   = !!(job.title || job.output);
    const isTerminal = phase === 'done' || phase === 'failed' || phase === 'cancelled';
    const isActive   = phase === 'downloading' || phase === 'tagging' || phase === 'moving' || phase === 'resolving';

    _applyJobNameArtist(name, artist, hasTitle, job);

    if (pill) {
        pill.className = PILL_CLASS[phase] || 'adam-dl-pill adam-dl-pill-q';
        pill.textContent = PHASE_LABEL[phase] || phase;
    }

    _applyJobFill(fill, phase, isActive, isTerminal, job);
    _applyJobMedia(artImg, artSkel, size, progRow, cancelBtn, phase, isTerminal, job);
    _applyJobRetry(row, job, phase);
}

async function clearDoneJobs() {
    const res = await fetch(`${ENGINE}/api/v1/export`).then(r => r.json()).catch(() => []);
    const terminal = (Array.isArray(res) ? res : []).filter(j => j.phase === 'done' || j.phase === 'failed' || j.phase === 'cancelled');
    await Promise.all(terminal.map(j => fetch(`${ENGINE}/api/v1/export/${j.jobId}`, { method: 'DELETE' }).catch(() => {})));
    pollJobs();
}

async function cancelJob(id) {
    await fetch(`${ENGINE}/api/v1/export/${id}`, { method: 'DELETE' }).catch(() => {});
    pollJobs();
}

async function retryJob(id) {
    _retriedJobs.add(id);
    await fetch(`${ENGINE}/api/v1/export/${id}/retry`, { method: 'POST' }).catch(() => {});
    pollJobs();
}

let _pollSeq = 0;
async function pollJobs() {
    const seq = ++_pollSeq;
    try {
        const jobs = await fetch(`${ENGINE}/api/v1/export`).then(r => r.json());
        _dlPrefs = await window.adamBridge?.getPrefs().catch(() => ({})) || {};
        if (seq === _pollSeq) renderJobs(Array.isArray(jobs) ? jobs : []);
    } catch (_) {}
}

function _tickCountdowns() {
    document.querySelectorAll('.adam-dl-countdown').forEach(el => {
        const jobId = el.closest('[data-job-id]')?.dataset.jobId;
        if (!jobId) return;
        const entry = _failedAt.get(jobId);
        if (!entry) { el.textContent = ''; return; }
        const secs = Math.max(0, Math.ceil((entry.deadline - Date.now()) / 1000));
        el.textContent = secs > 0 ? `Auto-retry in ${secs}s` : 'Retrying…';
    });
}

function startPolling() {
    if (_pollTimer) return;
    // Nothing to poll for while the window is hidden — the panel is not being read.
    // The visibilitychange listener below restarts us as soon as it comes back.
    if (document.visibilityState === 'hidden') return;
    pollJobs();
    _pollTimer = setInterval(pollJobs, 2000);
    _countdownTimer = setInterval(_tickCountdowns, 1000);
}

function stopPolling() {
    if (_pollTimer) { clearInterval(_pollTimer); _pollTimer = null; }
    if (_countdownTimer) { clearInterval(_countdownTimer); _countdownTimer = null; }
}

// Open panel + hidden window used to keep a 2s and a 1s timer running forever.
// Suspend them while hidden and resume on return; _panelOpen() keeps us from
// restarting polling for a panel the user already closed.
const _panelOpen = () => !!_panelEl && _panelEl.style.display !== 'none';
document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'hidden') stopPolling();
    else if (_panelOpen()) startPolling();
});
