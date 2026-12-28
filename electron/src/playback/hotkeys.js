// Toast, Love and the in-app keyboard shortcuts.
import { t as _t } from '../engine/i18n.js';
import { getMKAudio } from '../engine/mk-dom.js';
import { _histEscape, _histInjectStyles } from '../engine/queue-history-view.js';
import { _hotkeyNormalize, _hotkeyTypingTarget } from '../engine/hotkeys-util.js';
import { watchDomSettled } from './dom-watch.js';
import { _mkInstance } from './mk-session.js';
import { _queueHistory, _histLoadAsync, _histPush, _histClear } from './history-panel.js';
import { _resumeCurrentPositionSec, _resumeMark, _resumeFlush } from './resume.js';
import { _isPausedNow, _discordUpdateNow, _scrobbleOnTrackChange } from './integrations.js';
import { _scApplyForTrack } from './sound-check.js';
import { shared } from './shared.js';

// ── Toast (transient bottom-centre pill) ──────────────────────────────────────
let _adamToastTimer = null;

export function _adamToast(text) {
    let el = document.getElementById('adam-toast');
    if (!el) {
        el = document.createElement('div');
        el.id = 'adam-toast';
        el.style.cssText = 'position:fixed;left:50%;bottom:96px;transform:translateX(-50%) translateY(10px);' +
            'z-index:99999;padding:9px 18px;border-radius:20px;background:rgb(var(--adam-surface,30 30 32) / 0.92);' +
            'border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.14);color:rgb(var(--adam-ink,255 255 255));font-size:13px;font-weight:500;' +
            'font-family:-apple-system,SF Pro Text,system-ui,sans-serif;pointer-events:none;opacity:0;' +
            'box-shadow:0 8px 30px rgba(0,0,0,0.5);backdrop-filter:blur(24px) saturate(1.8);' +
            '-webkit-backdrop-filter:blur(24px) saturate(1.8);transition:opacity 0.2s,transform 0.2s;';
        document.body.appendChild(el);
    }
    el.textContent = text;
    requestAnimationFrame(() => { el.style.opacity = '1'; el.style.transform = 'translateX(-50%) translateY(0)'; });
    clearTimeout(_adamToastTimer);
    _adamToastTimer = setTimeout(() => {
        el.style.opacity = '0'; el.style.transform = 'translateX(-50%) translateY(10px)';
    }, 1600);
}

// ── Love / Favorite (bidirectional with MPRIS rating) ─────────────────────────
export let _lovedState     = {};   // assetId → boolean (our optimistic love state)

export async function _toggleLove() {
    const mk = _mkInstance, id = shared._currentAssetId;
    if (!mk || !id) return;
    try {
        let loved = _lovedState[id];
        if (loved === undefined) {
            // Fetch current rating from Apple (value === 1 means loved).
            try {
                const r = await mk.api.music(`/v1/me/ratings/songs/${id}`);
                loved = (r?.data?.data?.[0]?.attributes?.value === 1);
            } catch (_) { loved = false; }
        }
        if (loved) {
            await mk.api.music(`/v1/me/ratings/songs/${id}`, {}, { fetchOptions: { method: 'DELETE' } });
            _lovedState[id] = false;
            _adamToast('Removed from Favourites');
        } else {
            await mk.api.music(`/v1/me/ratings/songs/${id}`, {},
                { fetchOptions: { method: 'PUT', body: JSON.stringify({ type: 'rating', attributes: { value: 1 } }) } });
            _lovedState[id] = true;
            _adamToast('♥  Loved');
        }
        shared._reemitMpris?.(); // push the new rating to the desktop applet
    } catch (e) {
        console.warn('[Adam Love] toggle failed:', e?.message);
        _adamToast('Could not update Favourite');
    }
}

// Action list drives both the handler and the settings submenu. `e.key` values
// are stored per action; letters are matched case-insensitively.
export const _HOTKEY_ACTIONS = [
    { id: 'playPause',   label: 'Play / Pause',   def: ' ' },
    { id: 'seekForward', label: 'Seek forward 10s', def: 'ArrowRight' },
    { id: 'seekBack',    label: 'Seek back 10s',  def: 'ArrowLeft' },
    { id: 'volUp',       label: 'Volume up',      def: 'ArrowUp' },
    { id: 'volDown',     label: 'Volume down',    def: 'ArrowDown' },
    { id: 'love',        label: 'Love / Favourite', def: 'l' },
];

export let _hotkeyBindings;

// Human-readable label for a stored key value.
function _hotkeyActionFor(key) {
    const norm = _hotkeyNormalize(key);
    for (const [id, k] of Object.entries(_hotkeyBindings)) {
        if (_hotkeyNormalize(k) === norm) return id;
    }
    return null;
}

function _hotkeyAdjustVolume(delta) {
    const a = shared._activeMvControls ?? getMKAudio(); // a music video plays through its own audio element
    if (!a) return;
    const v = Math.max(0, Math.min(1, (a.volume ?? 1) + delta));
    try { a.volume = v; } catch (_) {}
    _adamToast(`Volume ${Math.round(v * 100)}%`);
}

function _hotkeyRun(action) {
    const mk = _mkInstance;
    if (!mk) return;
    const pos = _resumeCurrentPositionSec();
    switch (action) {
        case 'playPause':   _isPausedNow() ? mk.play?.() : mk.pause?.(); break;
        case 'seekForward': try { mk.seekToTime(pos + 10); } catch (_) {} break;
        case 'seekBack':    try { mk.seekToTime(Math.max(0, pos - 10)); } catch (_) {} break;
        case 'volUp':       _hotkeyAdjustVolume(+0.05); break;
        case 'volDown':     _hotkeyAdjustVolume(-0.05); break;
        case 'love':        _toggleLove(); break;
    }
}

function _installMediaHotkeys() {
    document.addEventListener('keydown', (e) => {
        if (shared._hotkeyCapture) { // reassignment in progress
            e.preventDefault(); e.stopImmediatePropagation();
            const cb = shared._hotkeyCapture; shared._hotkeyCapture = null;
            cb(e.key === 'Escape' ? null : e.key);
            return;
        }
        if (!shared._hotkeysEnabled) return;
        if (e.metaKey || e.ctrlKey || e.altKey) return;
        if (_hotkeyTypingTarget(e.target)) return;
        const action = _hotkeyActionFor(e.key);
        if (!action) return;
        e.preventDefault(); e.stopImmediatePropagation();
        _hotkeyRun(action);
    }, true); // capture phase so we win over the page's own handlers
}

export async function _hotkeySaveBindings() {
    try { await window.adamBridge?.storeWrite('hotkeyBindings', JSON.stringify(_hotkeyBindings)); } catch (_) {}
}

export async function _hotkeysSetup() {
    try {
        const raw = await window.adamBridge?.storeRead('hotkeysEnabled');
        if (raw === 'false' || raw === false) shared._hotkeysEnabled = false;
        const b = await window.adamBridge?.storeRead('hotkeyBindings');
        if (b) { const parsed = JSON.parse(b); for (const a of _HOTKEY_ACTIONS) if (parsed[a.id]) _hotkeyBindings[a.id] = parsed[a.id]; }
    } catch (_) {}
    _installMediaHotkeys();
}

// Unified "track is playing with metadata + duration known" broadcast.
// Called from handleTrackChange once the session is resolved.
export function _broadcastNowPlaying() {
    try { _discordUpdateNow(); } catch (_) {}
    try { _scrobbleOnTrackChange(); } catch (_) {}
    try { _resumeMark(); _resumeFlush(); } catch (_) {}
    try { _scApplyForTrack(); } catch (_) {}
    try { shared._pushMiniStateRef?.(); } catch (_) {}
}

export function _histRender() {
    const section = document.getElementById('adam-history-section');
    if (!section) return;
    if (_queueHistory.length === 0) {
        section.textContent = _t('queueEmpty');
        return;
    }
    // Use data attrs — inline onclick is blocked by Apple Music's CSP.
    // Event delegation listener lives on the section div (set once in _histInject).
    section.innerHTML = `
        <div class="adam-hs-list">
        ${_queueHistory.slice(0, 30).map(h => `
            <button type="button" class="adam-hs-item" data-catalog-id="${_histEscape(h.catalogId)}">
                ${h.artworkUrl
                    ? `<img class="adam-hs-art" alt="" src="${_histEscape(h.artworkUrl)}" loading="lazy">`
                    : `<div class="adam-hs-art adam-hs-art-ph"></div>`}
                <div class="adam-hs-meta">
                    <div class="adam-hs-name">${_histEscape(h.name)}</div>
                    <div class="adam-hs-artist">${_histEscape(h.artist)}</div>
                </div>
                ${h.duration ? `<span class="adam-hs-dur">${_histEscape(h.duration)}</span>` : ''}
            </button>`).join('')}
        </div>`;
}

export function _histInject() {
    // Lyrics and queue share .side-panel; only the queue button identifies its own panel.
    const panelId = document.querySelector('[data-testid="up-next-button"]')?.getAttribute('aria-controls');
    const panel = panelId ? document.getElementById(panelId) : null;
    const existing = document.getElementById('adam-history-section');
    if (existing && (existing.parentElement !== panel || !shared._histEnabled)) existing.remove();
    if (!panel) return;
    if (!shared._histEnabled) {
        panel.querySelector('.adam-queue-tabs')?.remove();
        delete panel.dataset.adamQueueView;
        return;
    }
    if (panel.querySelector('#adam-history-section')) return;
    const div = document.createElement('div');
    div.id = 'adam-history-section';
    div.hidden = true;
    div.addEventListener('click', (e) => {
        const item = e.target.closest('.adam-hs-item');
        if (item?.dataset.catalogId) window._adamHistPlay(item.dataset.catalogId);
    });
    const tabs = document.createElement('div');
    tabs.className = 'adam-queue-tabs';
    tabs.setAttribute('role', 'tablist');
    tabs.setAttribute('aria-label', _t('queueNext'));
    const header = panel.querySelector('.side-panel-header-wrapper');
    div.setAttribute('role', 'tabpanel');
    for (const [view, label] of [['queue', _t('queueNext')], ['history', _t('queueHistory')]]) {
        const button = document.createElement('button');
        button.type = 'button';
        button.textContent = label;
        button.dataset.view = view;
        button.id = `adam-queue-tab-${view}`;
        button.setAttribute('role', 'tab');
        button.setAttribute('aria-selected', String(view === 'queue'));
        // Apple's own queue content is never given attributes: only our history panel is wired to its tab.
        if (view === 'history') { button.setAttribute('aria-controls', div.id); div.setAttribute('aria-labelledby', button.id); }
        button.tabIndex = view === 'queue' ? 0 : -1;
        button.addEventListener('click', () => {
            panel.dataset.adamQueueView = view;
            div.hidden = view !== 'history';
            for (const tab of tabs.children) {
                tab.setAttribute('aria-selected', String(tab === button));
                tab.tabIndex = tab === button ? 0 : -1;
            }
        });
        tabs.appendChild(button);
    }
    tabs.addEventListener('keydown', (event) => {
        const buttons = [...tabs.children];
        const index = buttons.indexOf(event.target);
        const rtl = getComputedStyle(tabs).direction === 'rtl';
        const step = event.key === 'ArrowRight' ? (rtl ? -1 : 1) : event.key === 'ArrowLeft' ? (rtl ? 1 : -1) : 0;
        const target = event.key === 'Home' ? buttons[0] : event.key === 'End' ? buttons.at(-1)
            : step && index >= 0 ? buttons[(index + step + buttons.length) % buttons.length] : null;
        if (!target) return;
        event.preventDefault();
        target.click();
        target.focus();
    });
    panel.dataset.adamQueueView = 'queue';
    if (header) header.after(tabs); else panel.prepend(tabs);
    panel.appendChild(div);
    _histRender();
}

export async function setupQueueHistory(mk) {
    _histInjectStyles();

    window._adamHistClear = _histClear;
    window._adamHistPlay  = (catalogId) => {
        if (!catalogId) return;
        mk.setQueue({ song: catalogId }).then(() => mk.play()).catch(() => {});
    };

    // Load history-enabled pref and history from encrypted store before first render.
    try {
        const pref = await window.adamBridge?.storeRead('historyEnabled');
        if (pref !== null && pref !== undefined) shared._histEnabled = pref !== 'false' && pref !== false;
    } catch (_) {}
    await _histLoadAsync();

    // Push current song to history the moment it changes away.
    mk.addEventListener('nowPlayingItemWillChange', () => _histPush(mk.nowPlayingItem));

    // Watch body for the side-panel to appear (renders at ≥1000px viewport,
    // conditionally mounted by Svelte based on playback state + viewport).
    // Also re-inject when Svelte re-renders wipe the panel children.
    watchDomSettled(_histInject);
}

// Load-time statements, run by engine-playback.js in their original order.
export function initHotkeys() {
    _hotkeyBindings = Object.fromEntries(_HOTKEY_ACTIONS.map(a => [a.id, a.def]));
}
