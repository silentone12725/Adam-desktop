// Quality badge in the player bar and the fullscreen view.
import { _buildQualityPopup } from '../engine/quality-popup.js';
import { dolbyAtmosLabel } from '../engine/dolby-badge.js';
import { ENGINE } from './boot.js';
import { shared } from './shared.js';

// ── Quality badge ─────────────────────────────────────────────────────────────

// Lossless SVG icon (from AMP.UI.Controls, fill switched to white)
const _losslessSVG = `<svg viewBox="0 0 69 44" xmlns="http://www.w3.org/2000/svg" style="height:12px;width:auto;display:block;flex-shrink:0"><path d="M36.8269026,4 C42.3794214,4 45.7184513,10.5183153 48.20334,17.4261699 L48.4450486,18.1066712 L48.6815356,18.788389 L48.9130884,19.4700271 C49.6770268,21.7405814 50.36352,23.9882073 51.0204784,25.9968947 C52.5296562,19.7123189 51.7381954,18.3629096 53.3551269,18.3629096 C53.9565751,18.3629096 54.5652965,18.7717786 54.5652965,19.5168498 C54.5652965,19.8184059 54.0740356,23.0143253 53.391361,26.2165815 L53.2651959,26.7982368 L53.1352128,27.3761743 C52.9156151,28.3341623 52.6817778,29.2605867 52.4420448,30.075084 C59.3914285,48.2833991 64.5514879,24.299737 65.134561,19.3973484 C65.2196627,18.6903693 65.7520794,18.3629223 66.2903224,18.3629223 C67.0092304,18.3629223 67.5985395,18.9043683 67.4862017,19.7191497 C66.2419581,27.647702 64.3284002,40 56.4607867,40 C52.1189889,40 49.6781873,36.6024859 47.7506208,32.7092263 C46.4116896,30.0790205 45.2734117,26.952661 44.2263394,23.8087368 L43.9767371,23.0541028 C43.8940827,22.8026091 43.811956,22.5512479 43.7303009,22.3002645 L43.4866946,21.5486922 C41.1040436,14.1741911 39.0830717,7.34159293 35.9851696,7.34159293 C34.4711899,7.34159293 33.3487598,8.92234593 33.2709954,8.92234593 C33.128169,8.92234593 33.0160746,8.27828447 31.602332,6.51365955 C32.9478242,4.97723054 34.8023002,4 36.8269026,4 Z M11.0614865,4.01937104 C23.4500006,4.01937104 24.5519172,36.7070003 31.5633281,36.7070003 C32.3865195,36.7070003 33.2738509,36.2079668 34.2437613,35.0776923 C34.7806086,35.9871115 35.3308882,36.7945268 35.9004521,37.5054184 C34.500923,39.1028534 32.7595403,39.9988275 30.578884,39.9988275 C22.7448451,39.9977315 19.3788608,26.8790797 16.4819088,18.0220558 C15.7996486,20.8631751 15.4455023,23.434387 15.3068631,24.5887478 C15.2208267,25.3223111 14.6831215,25.6566526 14.1414468,25.6566526 C13.5407541,25.6566526 12.9351571,25.2454896 12.9351571,24.5116332 C12.9351571,24.4569356 12.9385248,24.4004537 12.9455035,24.3422131 C13.346708,21.4307464 14.1551865,17.0196557 15.0604448,13.9441978 C13.8554484,10.7869356 12.3503425,7.33621492 10.1329104,7.33621492 C5.65625092,7.33621492 3.09261157,18.5867088 2.37169324,24.5887478 C2.28565683,25.3223111 1.74795163,25.6566526 1.20627691,25.6566526 C0.605597004,25.6566526 0,25.2454896 0,24.5116332 C0,24.4569356 0.00336770017,24.4004537 0.0103463944,24.3422131 C0.114233957,23.5883333 0.225608359,22.8207923 0.346678477,22.046953 L0.452878843,21.3822914 C0.470991821,21.2713147 0.48931555,21.1602523 0.50785647,21.0491258 L0.621759807,20.3817689 C2.0405473,12.2570738 4.68538356,4.01937104 11.0614865,4.01937104 Z M23.9155499,4.00146557 C26.1404345,4.00146557 28.5270839,5.15921632 30.5844926,7.87545613 C30.6994554,8.00734485 31.8526558,9.79953527 32.2166235,10.4208612 C33.474197,12.6992201 34.5694223,15.4837436 35.5796467,18.378952 L35.8413062,19.1364745 C38.7427747,27.6177062 40.980016,36.7463669 44.4650259,36.7463669 C45.2911112,36.7463669 46.1873164,36.2334422 47.1790849,35.0773864 C47.7158553,35.9867291 48.2660581,36.794068 48.835558,37.5049086 C47.4394606,39.099438 45.6989231,39.9988275 43.5140667,39.9988275 C31.1995909,39.9969924 29.8609621,7.32900175 23.0764932,7.32900175 C21.5454317,7.32900175 20.4138588,8.92244789 20.3357358,8.92244789 C20.1928455,8.92244789 20.0806102,8.27846289 18.6670468,6.51397816 C20.048649,4.9358122 21.9168263,4.00146557 23.9155499,4.00146557 Z" fill="white" fill-rule="nonzero"/></svg>`;

// Shared micro-icons — paths from Android APK vector drawables
// Play: actionsheet_play.xml — viewBox 0 0 24 24
export const _svgPlaySm = `<svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg" style="display:block;margin-left:1px"><path d="M6.483 21.466c.22 0 .432-.035.635-.107.203-.072.428-.179.674-.322L20.578 13.609c.438-.253.759-.498.963-.735.204-.237.305-.523.305-.859 0-.332-.101-.617-.305-.856-.204-.239-.525-.485-.963-.738L7.792 3c-.246-.142-.471-.25-.674-.324-.203-.073-.415-.11-.635-.11-.424 0-.777.153-1.058.458-.281.305-.422.723-.422 1.252v15.486c0 .53.141.946.422 1.249.281.304.634.455 1.058.455z" fill-rule="nonzero"/></svg>`;

// Close (chip/small): ic_m3_chip_close.xml — viewBox 0 0 24 24
export const _svgClose  = `<svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg" style="display:block"><path d="M19 6.41L17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"/></svg>`;

// Close (large overlay): sf_xmark_monochrome_medium_medium.xml — viewBox 0 0 28 28 (rounded SF Symbol X)
export const _svgCloseLg= `<svg width="20" height="20" viewBox="0 0 28 28" fill="currentColor" xmlns="http://www.w3.org/2000/svg" style="display:block"><path d="M7.923 20.075c.132.128.284.214.459.256.174.043.347.043.519 0 .171-.042.319-.125.442-.248L14.002 15.424l4.653 4.656c.127.127.276.211.448.253.171.042.344.041.517-.001.174-.043.325-.129.453-.259.128-.128.213-.279.256-.451.043-.173.044-.345.003-.517-.041-.172-.124-.321-.249-.447L15.429 13.996l4.654-4.653c.125-.127.209-.276.251-.448.043-.171.042-.343-.002-.515-.045-.172-.131-.322-.259-.45-.132-.131-.283-.219-.455-.261-.172-.043-.344-.044-.515-.003-.172.041-.321.126-.448.254L14.002 12.574l-4.659-4.656c-.123-.125-.272-.208-.445-.249-.174-.041-.347-.041-.522 0-.174.041-.325.127-.453.259-.127.128-.21.279-.251.452-.041.174-.041.347 0 .519.041.173.122.32.243.441L12.574 13.996l-4.659 4.667c-.121.121-.204.268-.247.440-.044.171-.045.344-.003.519.042.174.128.325.258.453z" fill-rule="nonzero"/></svg>`;

// Reset: circular arrow (custom SF-style, no Android equivalent)
export const _svgReset  = `<svg width="12" height="12" viewBox="0 0 12 12" fill="none" xmlns="http://www.w3.org/2000/svg" style="display:block"><path d="M10.2 5.5A4.2 4.2 0 1 1 8.1 2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><path d="M7.5 0.5L8.5 2.2L6.5 2.8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>`;

// State shared across showQualityBadge calls (populated by handleTrackChange)
let _qualityBadgeInfo = { codec: null, sampleRate: null, bitDepth: null, spatialAudio: null };

let _qualityBadgeEl = null;       // the badge element, kept across marquee refreshes that detach it

let _qualityPopupCloser = null;   // the one document click listener that closes the popup

// Marquee slot badge state — shared so re-slot can happen on track change
let _slotBadgeObs   = null; // MutationObserver watching the marquee slot

let _slotBadgeRetry = null; // setTimeout handle for slot-find retry

// Insert (or re-insert) the quality badge into the primary marquee slot.
// Retries indefinitely on a back-off schedule — never falls back to position:fixed.
// Clears any forced !important pin from a previous insertion so short-title tracks
// are not locked to the right edge.
function _insertBadgeIntoSlot(badge, attempt) {
    if (_slotBadgeRetry) { clearTimeout(_slotBadgeRetry); _slotBadgeRetry = null; }
    if (_slotBadgeObs)  { _slotBadgeObs.disconnect(); _slotBadgeObs = null; }

    const lcd = document.querySelector(
        '[data-testid="lcd-metadata"], .player-lcd, .web-chrome-playback-lcd'
    );
    const slot  = lcd?.querySelector('.marquee--primary .marquee__menu-slot-container');
    const favEl = slot?.querySelector('.favorite-badge, [data-testid="favorite-button"]');

    if (slot && favEl) {
        // Clear any forced !important pin from a prior track so the slot can
        // return to its natural position for short titles.
        slot.style.removeProperty('inset-inline-start');
        slot.style.removeProperty('inset-inline-end');

        slot.style.display    = 'flex';
        slot.style.alignItems = 'center';
        slot.style.maxHeight  = 'none';
        slot.style.overflow   = 'visible';

        // Move badge into slot (handles first-insert and re-insert after DOM refresh).
        if (badge.parentNode !== slot) {
            if (badge.parentNode) badge.parentNode.removeChild(badge);
            favEl.insertAdjacentElement('afterend', badge);
        }

        // Pin the slot to the LCD right edge only when the marquee animation has
        // scrolled it out of view. When visible, remove the pin so position tracks
        // the title length naturally.
        let _pinning = false;
        const _pinSlot = () => {
            if (_pinning || !badge.isConnected) return;
            const slotRect = slot.getBoundingClientRect();
            const lcdRect  = lcd.getBoundingClientRect();
            const outOfBounds =
                slotRect.right > lcdRect.right + 10 ||
                slotRect.left  < lcdRect.left  - 10;
            if (outOfBounds) {
                _pinning = true;
                slot.style.setProperty('inset-inline-start', 'auto', 'important');
                slot.style.setProperty('inset-inline-end',   '0',    'important');
                requestAnimationFrame(() => { _pinning = false; });
            } else {
                slot.style.removeProperty('inset-inline-start');
                slot.style.removeProperty('inset-inline-end');
            }
        };

        _slotBadgeObs = new MutationObserver(() => {
            if (!slot.isConnected || !badge.isConnected) {
                _slotBadgeObs?.disconnect(); _slotBadgeObs = null;
                _insertBadgeIntoSlot(badge, 0);
                return;
            }
            _pinSlot();
        });
        _slotBadgeObs.observe(slot, { attributes: true, attributeFilter: ['style'] });
        const ml = slot.closest('[data-testid="marquee-line"]');
        if (ml) _slotBadgeObs.observe(ml, { attributes: true, attributeFilter: ['class', 'style'] });
        _pinSlot();
        return;
    }

    // Slot not ready yet — retry with back-off (fast first, then slow, no fixed fallback).
    const delay = attempt < 10 ? 200 : 2000;
    _slotBadgeRetry = setTimeout(() => _insertBadgeIntoSlot(badge, attempt + 1), delay);
}

function _showQualityPopup(anchorEl) {
    const { codec, sampleRate, bitDepth, spatialAudio } = _qualityBadgeInfo;
    const pop = _buildQualityPopup();

    // macOS Music app tooltip style: title + single detail line
    let title = '', detail = '';
    if (spatialAudio === 'binaural-lossless') {
        title  = 'Dolby Atmos';
        detail = 'Spatial Audio · Lossless Binaural';
    } else if (spatialAudio === 'binaural') {
        title  = 'Dolby Atmos';
        detail = 'Spatial Audio · Binaural';
    } else if (codec === 'alac') {
        const hiRes = sampleRate > 48000;
        const khz   = sampleRate ? `${(sampleRate / 1000).toFixed(sampleRate % 1000 ? 1 : 0)} kHz` : '';
        const bits  = bitDepth && bitDepth > 16 ? `${bitDepth}-bit ` : '';
        title  = hiRes ? 'Hi-Res Lossless' : 'Lossless';
        detail = `${bits}${khz} ALAC`.trim();
    }

    pop.innerHTML =
        `<div style="font-size:13px;font-weight:590;letter-spacing:-0.01em;color:rgb(var(--adam-ink,255 255 255));margin-bottom:1px">${title}</div>` +
        `<div style="font-size:12px;font-weight:400;color:rgb(var(--adam-ink,255 255 255) / 0.55)">${detail}</div>`;

    pop.style.display = 'block';
    const r = anchorEl.getBoundingClientRect();
    // Position above the badge, centered
    const pw = pop.offsetWidth || 130;
    const ph = pop.offsetHeight || 52;
    let left = r.left + r.width / 2 - pw / 2;
    left = Math.max(8, Math.min(left, window.innerWidth - pw - 8));
    const top = Math.max(8, r.top - ph - 6);
    pop.style.left = left + 'px';
    pop.style.top  = top + 'px';
}

export function showQualityBadge(codec, sampleRate, bitDepth, spatialAudio) {
    // When codec=null (session teardown / track change), schedule an optimistic
    // lossless badge to appear 80 ms after DOM refresh settles. Firing synchronously
    // here is too early — Apple Music's marquee DOM rebuild detaches any badge we
    // insert during the transition animation. The timeout gives the slot time to
    // re-attach before we insert. If a real session confirms the codec first, the
    // timeout is a no-op.
    if (codec === null && shared._engineCaps.lossless && shared._streamingQuality !== 'high-quality') {
        const optSR = _qualityBadgeInfo.sampleRate ?? 44100;
        const optBD = _qualityBadgeInfo.bitDepth   ?? 16;
        setTimeout(() => {
            if (_qualityBadgeInfo.codec === null) {
                showQualityBadge('alac', optSR, optBD, null);
            }
        }, 80);
    }
    _qualityBadgeInfo = { codec, sampleRate, bitDepth, spatialAudio };
    // getElementById cannot find a badge Apple's marquee refresh detached, which made every refresh build a second
    // badge and another document click listener; the element is kept so the re-slot below can find it.
    let badge = _qualityBadgeEl || document.getElementById('adam-quality-badge');

    let color, isSpatial = false;
    if (spatialAudio === 'binaural-lossless' || spatialAudio === 'binaural') {
        color    = 'rgb(var(--adam-ink,255 255 255) / 0.82)';
        isSpatial = true;
    } else if (codec === 'alac') {
        color    = '#30d158';
    } else {
        if (badge) badge.style.display = 'none';
        document.getElementById('adam-quality-popup')?.style && (document.getElementById('adam-quality-popup').style.display = 'none');
        window._syncNpBadge?.();
        window.adamBridge?.mprisUpdate?.({ qualityBadge: null });
        return;
    }

    if (!badge) {
        badge = document.createElement('div');
        badge.id = 'adam-quality-badge';
        badge.style.cssText =
            'display:inline-flex;align-items:center;gap:3px;' +
            'border-radius:3px;padding:1px 4px;' +
            'cursor:pointer;z-index:9999;white-space:nowrap;' +
            'font-size:7.5px;font-weight:700;letter-spacing:.07em;' +
            'font-family:-apple-system,BlinkMacSystemFont,"SF Pro Text",sans-serif;' +
            'transition:opacity 0.12s;';

        badge.addEventListener('mouseenter', () => { badge.style.opacity = '0.75'; });
        badge.addEventListener('mouseleave', () => {
            badge.style.opacity = '1';
            // Hide popup when mouse leaves badge
            setTimeout(() => {
                const pop = document.getElementById('adam-quality-popup');
                if (pop) pop.style.display = 'none';
            }, 200);
        });
        badge.addEventListener('click', (e) => {
            // Capture-phase: runs before the global close-on-click listener so we
            // can read the popup's pre-click state and toggle correctly.
            e.stopImmediatePropagation();
            e.stopPropagation();
            const pop = document.getElementById('adam-quality-popup');
            if (pop && pop.style.display !== 'none') {
                pop.style.display = 'none';
            } else {
                _showQualityPopup(badge);
            }
        }, true);
        // Click anywhere else closes popup (capture phase, after badge's own handler above)
        if (!_qualityPopupCloser) {
            _qualityPopupCloser = () => {
                const pop = document.getElementById('adam-quality-popup');
                if (pop) pop.style.display = 'none';
            };
            document.addEventListener('click', _qualityPopupCloser, true);
        }
        _qualityBadgeEl = badge;

        badge.style.flexShrink = '0';
        badge.style.alignSelf  = 'center';
        badge.style.marginLeft = '2px';
        _insertBadgeIntoSlot(badge, 0);
    }

    // Re-slot if the badge was detached (Apple Music can refresh the marquee DOM
    // on track change, orphaning the badge from its slot container).
    if (!badge.isConnected) _insertBadgeIntoSlot(badge, 0);

    badge.style.color  = color;
    badge.style.border = 'none';

    if (isSpatial) {
        badge.innerHTML = dolbyAtmosLabel(11);
    } else {
        badge.innerHTML = _losslessSVG;
    }

    badge.style.display = 'inline-flex';

    window._syncNpBadge?.();

    // Mirror badge to miniplayer via MPRIS channel (cheapest path — no new IPC channel).
    window.adamBridge?.mprisUpdate?.({ qualityBadge: { codec, sampleRate, bitDepth, spatialAudio } });
}

export function deleteSession(id) {
    if (id) return fetch(`${ENGINE}/api/v1/playback/${id}`, { method: 'DELETE', signal: AbortSignal.timeout(5000) }).catch(() => {});
}

// Load-time statements, run by engine-playback.js in their original order.
export function initQualityBadge() {
    // ── Now Playing overlay quality badge (fullscreen lyrics + vertical panel) ───
    (function () {
        let _npBadge = null;
        let _npBadgeLast = ''; // last rendered content key — skip DOM write when unchanged

        function _npContent() {
            const { codec, sampleRate, spatialAudio } = _qualityBadgeInfo;
            if (spatialAudio === 'binaural-lossless' || spatialAudio === 'binaural')
                return { show: true, label: 'Dolby Atmos', icon: false, dolby: true };
            if (codec === 'alac') {
                const hi = sampleRate > 48000;
                return { show: true, label: hi ? 'Hi-Res Lossless' : 'Lossless', icon: true };
            }
            return { show: false };
        }

        function _alignBadge() {
            if (!_npBadge?.isConnected || _npBadge.style.display === 'none') return;
            const sr = _npBadge.parentNode;
            const ref = sr?.querySelector?.('.time.elapsed') || sr?.querySelector?.('.time.remaining');
            if (!ref) return;
            const badgeH = _npBadge.offsetHeight || 19;
            const top = ref.offsetTop + (ref.offsetHeight - badgeH) / 2;
            if (top > 0) _npBadge.style.top = top + 'px';
        }

        function _syncBadge() {
            if (!_npBadge) return;
            const { show, label, icon, dolby } = _npContent();
            if (!show) { _npBadge.style.display = 'none'; _npBadgeLast = ''; return; }
            const key = (icon ? '1' : '0') + (dolby ? 'd' : '') + label;
            const changed = key !== _npBadgeLast;
            if (changed) {
                _npBadge.innerHTML = dolby ? dolbyAtmosLabel(12) : (icon ? _losslessSVG : '') + `<span>${label}</span>`;
                _npBadgeLast = key;
            }
            _npBadge.style.display = 'inline-flex';
            if (changed) _alignBadge(); // offsetHeight/offsetTop read only on content change
        }

        function _fmtDur(secs) {
            const m = Math.floor(secs / 60), s = Math.round(secs % 60);
            return `-${m}:${s.toString().padStart(2, '0')}`;
        }

        function _attach(scrubber) {
            if (document.getElementById('adam-np-badge')) return;
            const sr = scrubber.shadowRoot;
            if (!sr) return;

            _npBadge = document.createElement('div');
            _npBadge.id = 'adam-np-badge';
            // A new element is empty; a stale key from the old one would make _syncBadge skip writing its content.
            _npBadgeLast = '';
            _npBadge.style.cssText =
                'display:none;align-items:center;gap:5px;' +
                'padding:3.5px 7px;border-radius:5px;' +
                'font-size:11px;font-weight:500;letter-spacing:0em;' +
                'line-height:1;white-space:nowrap;user-select:none;cursor:pointer;' +
                'color:rgb(var(--adam-ink,255 255 255) / 0.65);' +
                'background:rgb(var(--adam-ink,255 255 255) / 0.08);' +
                'transition:opacity 0.12s;' +
                'position:absolute;top:14px;left:50%;transform:translateX(-50%);z-index:2;';
            _npBadge.addEventListener('click', (e) => {
                e.stopPropagation();
                const pop = document.getElementById('adam-quality-popup');
                if (pop && pop.style.display !== 'none') { pop.style.display = 'none'; }
                else { _showQualityPopup(_npBadge); }
            });
            _npBadge.addEventListener('mouseenter', () => { _npBadge.style.opacity = '0.75'; });
            _npBadge.addEventListener('mouseleave', () => {
                _npBadge.style.opacity = '1';
                setTimeout(() => {
                    const pop = document.getElementById('adam-quality-popup');
                    if (pop) pop.style.display = 'none';
                }, 200);
            });

            // Make scrubber host a positioning context so absolute badge works
            scrubber.style.position = 'relative';
            // Inject directly into shadow root so badge sits between timestamps
            sr.appendChild(_npBadge);
            _syncBadge();
        }

        function _check() {
            if (_npBadge && !_npBadge.isConnected) _npBadge = null;
            if (_npBadge && _npBadge.isConnected) {
                _syncBadge();
                // Fix "--:--" remaining time for VLC tracks
                const dur = window.MusicKit?.getInstance?.()?.currentPlaybackDuration;
                if (dur > 0) {
                    const rem = _npBadge.parentNode?.querySelector?.('.time.remaining');
                    if (rem && rem.textContent === '--:--') rem.textContent = _fmtDur(dur);
                }
                return;
            }

            const scrubber =
                document.querySelector('[data-testid="lyrics-fullscreen-modal"] amp-playback-controls-progress') ||
                document.querySelector('div.now-playing-structure amp-playback-controls-progress');
            if (scrubber) _attach(scrubber);
        }

        setInterval(_check, 300);
        window._syncNpBadge = _syncBadge;
    })();
}
