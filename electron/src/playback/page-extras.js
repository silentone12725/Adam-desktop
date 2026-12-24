// Search suggestions, tracklist stats and album-art theming.
import { navColorWithAlphaVar } from '../engine/sidebar-glass.js';
import {
    extractPalette as _extractPalette, paletteRoles as _paletteRoles, rgbToHsl as _rgbToHsl,
} from '../engine/artpalette.js';
import { watchDomSettled } from './dom-watch.js';

// Load-time statements, run by engine-playback.js in their original order.
export function initPageExtras() {
    // ── Search suggestions portal ──────────────────────────────────────────────
    // backdrop-filter on search-input-wrapper creates a compositing layer that traps
    // descendants' blur. Portal moves .search-suggestions to <body> so both blur
    // independently. Two triggers:
    //   1. MutationObserver (synchronous, no rAF) — catches Svelte's DOM insertion
    //   2. Input/focus listeners on the search field — proactively poll as soon as
    //      the user types, before Svelte finishes rendering the suggestions node
    (function initSearchSuggestionsPortal() {
        let portaled = null;

        function positionPortal(el) {
            const bar = document.querySelector('.search-input-wrapper');
            if (!bar) return;
            const r = bar.getBoundingClientRect();
            el.style.setProperty('position', 'fixed', 'important');
            el.style.setProperty('top', (r.bottom + 6) + 'px', 'important');
            el.style.setProperty('left', r.left + 'px', 'important');
            el.style.setProperty('width', r.width + 'px', 'important');
            el.style.setProperty('z-index', '9999', 'important');
        }

        function doPortal(sugg) {
            if (portaled === sugg) return;
            portaled = sugg;
            sugg.remove();
            positionPortal(sugg);
            document.body.appendChild(sugg);
        }

        // Try to portal whatever suggestions exist inside the wrapper right now.
        // Returns true if portaled, false if not found yet.
        function tryScan() {
            const bar = document.querySelector('.search-input-wrapper');
            if (!bar) return false;
            const sugg = bar.querySelector('[class*="search-suggestions"]');
            if (!sugg) return false;
            doPortal(sugg);
            return true;
        }

        // Synchronous MutationObserver — no rAF, fires before browser paint
        const observer = new MutationObserver(mutations => {
            for (const m of mutations) {
                for (const node of m.addedNodes) {
                    if (node.nodeType !== 1) continue;
                    const sugg = node.matches('[class*="search-suggestions"]') ? node
                        : node.querySelector('[class*="search-suggestions"]');
                    if (sugg && sugg.closest('.search-input-wrapper')) {
                        doPortal(sugg);
                        return;
                    }
                }
                for (const node of m.removedNodes) {
                    if (node.nodeType !== 1) continue;
                    const gone = node.matches('[class*="search-suggestions"]') ? node
                        : node.querySelector('[class*="search-suggestions"]');
                    if (gone === portaled) portaled = null;
                }
            }
        });
        observer.observe(document.body, { childList: true, subtree: true });

        // Wire input/focus listeners onto the search field so we poll immediately
        // on text change — Svelte renders suggestions a microtask after input fires,
        // so a tight poll (30 ms × 20 attempts = 600 ms window) catches it early.
        function wireSearchInput(input) {
            if (!input || input._adamPortalWired) return;
            input._adamPortalWired = true;

            function startPoll() {
                if (tryScan()) return;
                let attempts = 0;
                const t = setInterval(() => {
                    if (tryScan() || ++attempts >= 20) clearInterval(t);
                }, 30);
            }

            input.addEventListener('input', startPoll);
            input.addEventListener('focus', startPoll);
        }

        // Attach to the search field now, and re-attach after SPA navigations
        function attachToSearchInput() {
            wireSearchInput(document.querySelector(
                '#search-input__text-field, .search-input__text-field'
            ));
        }

        attachToSearchInput();
        // Re-wire whenever the DOM mutates (SPA page changes swap the input out)
        watchDomSettled(attachToSearchInput);

        window.addEventListener('resize', () => { if (portaled) positionPortal(portaled); }, { passive: true });
    })();

    // ── Tracklist stats in detail header ─────────────────────────────────────────
    // Lifts the release date and "N songs, X minutes" from Apple's tracklist footer
    // into the headings grid area (after the subtitle), so they sit next to the
    // title instead of below the whole tracklist. Only those two lines move: the
    // ℗/© label line and the "Also available in the iTunes Store" link stay in the
    // footer where Apple renders them. Appending inside headings keeps Apple's
    // native two-column desktop layout intact (no grid-template-areas override).
    //
    // Apple's description <p> is Svelte-owned, so it is hidden rather than edited
    // (editing its text would fight Svelte re-renders and corrupt the next read);
    // the lines that stay are rendered into a sibling <p> with the same classes.
    (function initTracklistStatsInHeader() {
        let statsEl = null;
        let restEl = null;
        let lastText = null;

        // A line moves up when it is the release date or the track count/duration.
        // Anything unrecognised (labels, other locales' wording) stays in the
        // footer — the safe default is Apple's original placement.
        const COPYRIGHT = /^[℗©]/;
        const DATE = /\b(19|20)\d{2}\b/;
        const COUNT = /\d+\s*(songs?|videos?|episodes?|items?|tracks?)\b|\b\d+\s*(minutes?|mins?|hours?|hrs?|hr)\b/i;
        function splitLines(text) {
            const up = [], stay = [];
            for (const raw of text.split('\n')) {
                const line = raw.trim();
                if (!line) continue;
                if (!COPYRIGHT.test(line) && (COUNT.test(line) || DATE.test(line))) up.push(line);
                else stay.push(line);
            }
            return { up, stay };
        }

        function sync() {
            const header = document.querySelector('[class*="container-detail-header"]:not([class*="wrapper"])');

            if (!header) {
                if (statsEl) { statsEl.remove(); statsEl = null; }
                if (restEl) { restEl.remove(); restEl = null; }
                lastText = null;
                return;
            }

            // Target: the headings grid cell (contains title + subtitle)
            const headings = header.querySelector('[class*="headings"]:not([class*="primary"]):not([class*="secondary"])');
            if (!headings) return;

            const src = document.querySelector('[data-testid="tracklist-footer-description"]')
                || document.querySelector('[class*="tracklist-footer"] p[class*="description"]');
            const text = src?.textContent ?? '';
            const { up, stay } = splitLines(text);

            if (!statsEl || !headings.contains(statsEl)) {
                statsEl?.remove();
                statsEl = document.createElement('p');
                statsEl.id = 'adam-tracklist-stats';
                headings.appendChild(statsEl);
                lastText = null;
            }
            if (src && (!restEl || restEl.previousElementSibling !== src)) {
                restEl?.remove();
                restEl = document.createElement('p');
                restEl.id = 'adam-tracklist-footer-rest';
                src.after(restEl);
                lastText = null;
            }

            if (text !== lastText) {
                statsEl.textContent = up.join('\n');
                statsEl.style.display = up.length ? '' : 'none';
                if (restEl) {
                    restEl.className = src.className; // inherit Apple's footer typography
                    restEl.textContent = stay.join('\n');
                    restEl.style.display = stay.length ? '' : 'none';
                }
                lastText = text;
            }

            if (src) {
                src.style.display = 'none';
                // Earlier builds hid the whole footer body; undo that so the label
                // line and the iTunes Store link stay visible.
                if (src.parentElement?.style.display === 'none') src.parentElement.style.display = '';
            }
        }

        watchDomSettled(sync);
    })();

    // ── Album-art page theming ────────────────────────────────────────────────────
    // Themes album/playlist pages from their artwork using a real palette (see
    // engine/artpalette.js): page background with two colour glows, sidebar, hover
    // and selected tracklist rows, Play/Shuffle/Add buttons and accent each get a
    // distinct colour role, instead of one colour washing over everything.
    //
    // Apple's own full-page background artwork (a huge portrait artwork-component
    // tinted with its single --artwork-bg-color) is hidden in both states: when the
    // toggle is on our palette layer replaces it; when off the normal theme shows.
    //
    // Theme vars are set on <body>, which beats main.mjs's values on <html> for all
    // descendants; removing them restores the user's accent theme untouched.
    // Toggle: Adam Settings → Theme → "Album art theming" (pref artTheme, default on).
    // Keep --adam-nav-w on <html> equal to the sidebar's width (the accent theme clips the wallpaper to it).
    (function trackNavWidth() {
        let nav = null, ro = null;
        const apply = () => { if (nav) document.documentElement.style.setProperty('--adam-nav-w', nav.getBoundingClientRect().width + 'px'); };
        const find = () => {
            const n = document.querySelector('nav.navigation');
            if (n === nav) return;
            nav = n; ro?.disconnect();
            if (nav) { ro = new ResizeObserver(apply); ro.observe(nav); apply(); }
        };
        find();
        new MutationObserver(find).observe(document.documentElement, { childList: true, subtree: true });
    })();

    (function initArtTheme() {
        const BODY_VARS = ['--adam-nav-bg', '--adam-nav-border', '--adam-accent', '--adam-accent-active', '--keyColor',
            '--adam-art-page-bg', '--adam-art-glow-a', '--adam-art-glow-b', '--adam-art-raised', '--adam-art-on-accent',
            '--adam-art-src'];
        const BG_LAYER_IDS = ['_adamBlurBg', '_adamAccentBg', '_adamCustomBg', '_adamArtBlur', '_adamArtBg'];
        let enabled = true;
        let lastSrc = null;
        let token = 0;

        const style = document.createElement('style');
        style.id = 'adam-art-theme-style';
        style.textContent = `
        /* ── hide Apple's full-page artwork wash ── */
        [data-adam-page-art] { visibility: hidden !important; }

        /* ── blurred artwork backdrop ── */
        /* Sits below the gradient glow layer. ::before = blurred artwork fill;
           ::after = palette-tinted dark overlay so content stays legible. */
        #_adamArtBlur {
            position: fixed; inset: 0; z-index: 0; pointer-events: none;
            opacity: 0; transition: opacity .8s ease;
            overflow: hidden;
        }
        #_adamArtBlur::before {
            content: ''; position: absolute; inset: -8%;
            background-image: var(--adam-art-src, none);
            background-size: cover; background-position: center;
            filter: blur(80px) saturate(1.6);
        }
        #_adamArtBlur::after {
            content: ''; position: absolute; inset: 0;
            background: var(--adam-nav-bg, rgba(0,0,0,0.35));
            opacity: 0.55;
        }
        body[data-adam-art-theme] #_adamArtBlur { opacity: 1; }

        /* ── Mode isolation: hide wallpaper blur layers in non-blur modes ── */
        /* main.mjs injects #_adamBlurBg + #_adamBlurTint for blur mode but
           never removes them. When the user switches to accent or custom CSS the layers
           must disappear so they don't bleed through as ghost colours. */
        body[data-adam-mode="accent"] #_adamBlurBg,
        body[data-adam-mode="accent"] #_adamBlurTint,
        body[data-adam-mode="custom"] #_adamBlurBg,
        body[data-adam-mode="custom"] #_adamBlurTint { opacity: 0 !important; transition: opacity .4s ease !important; }

        /* ── gradient glow layer (sits above the blur) ── */
        /* pageBg removed — the blur layer's tint overlay provides the dark base. */
        #_adamArtBg {
            position: fixed; inset: 0; z-index: 0; pointer-events: none;
            opacity: 0; transition: opacity .6s ease;
            background:
                radial-gradient(60% 55% at 12% 8%, var(--adam-art-glow-a, transparent), transparent 70%),
                radial-gradient(55% 50% at 92% 88%, var(--adam-art-glow-b, transparent), transparent 70%);
        }
        body[data-adam-art-theme] #_adamArtBg { opacity: 1; }

        /* ── page body: hue-tinted dark base ── */
        body[data-adam-art-theme] { background: var(--adam-art-page-bg) !important; }
        body[data-adam-art-theme] .body-container,
        body[data-adam-art-theme] .app-container,
        body[data-adam-art-theme] main,
        body[data-adam-art-theme] .content-container,
        body[data-adam-art-theme] [data-main-content],
        body[data-adam-art-theme] .scrollable-page,
        body[data-adam-art-theme] .album-container,
        body[data-adam-art-theme] .section,
        body[data-adam-art-theme] .section-content,
        body[data-adam-art-theme] .container-detail-header,
        body[data-adam-art-theme] .container-detail-header-wrapper { background: transparent !important; }
        /* Remove section dividers that show as black lines */
        body[data-adam-art-theme] .section,
        body[data-adam-art-theme] .album-container,
        body[data-adam-art-theme] .container-detail-header { border-color: var(--adam-nav-border) !important; }

        /* ── navigation sidebar ── */
        body[data-adam-art-theme] nav.navigation {
            background: var(--adam-nav-bg) !important;
            border-right-color: var(--adam-nav-border) !important;
        }
        body[data-adam-art-theme] .navigation-item__link:hover { background: var(--adam-art-raised) !important; }
        body[data-adam-art-theme] .navigation-item--selected .navigation-item__link { background: var(--adam-accent-active) !important; }
        body[data-adam-art-theme] .navigation-item--selected .navigation-item__label,
        body[data-adam-art-theme] .navigation-item--selected .navigation-item__icon { color: var(--adam-accent) !important; }

        /* ── footer player bar ── */
        /* Leave Apple's player bar completely unstyled. The --keyColor override on
           body[data-adam-art-theme] (see keyColor propagation below) already swaps
           the accent colour (play button, scrubber fill, etc.) from pink to the
           art-derived accent. No background, blur or clip-path changes needed. */
        /* Light text on nav sidebar, side panel and context menus */
        body[data-adam-art-theme] nav.navigation,
        body[data-adam-art-theme] .side-panel,
        body[data-adam-art-theme] .contextual-menu { color: rgb(var(--adam-ink,255 255 255) / 0.85) !important; }
        body[data-adam-art-theme] .navigation-items__header { color: rgb(var(--adam-ink,255 255 255) / 0.5) !important; }
        body[data-adam-art-theme] .search-input__text-field { color: rgb(var(--adam-ink,255 255 255) / 0.85) !important; }

        /* ── tracklist rows ── */
        body[data-adam-art-theme] .songs-list-row { border-color: var(--adam-nav-border) !important; }
        body[data-adam-art-theme] .songs-list-row:hover,
        body[data-adam-art-theme] .library-track:not(.library-track--header):hover { background: var(--adam-art-raised) !important; }
        body[data-adam-art-theme] .songs-list-row.songs-list-row--selected,
        body[data-adam-art-theme] .library-track.is-playing { background: var(--adam-accent-active) !important; }
        body[data-adam-art-theme] .songs-list__header,
        body[data-adam-art-theme] .library-track--header { background: transparent !important; }

        /* ── primary actions (Play / Shuffle / Add) ── */
        body[data-adam-art-theme] .primary-actions__button--play button {
            background: var(--adam-accent) !important; color: var(--adam-art-on-accent) !important;
        }
        body[data-adam-art-theme] .primary-actions__button--play button svg,
        body[data-adam-art-theme] .primary-actions__button--play button svg path { fill: var(--adam-art-on-accent) !important; }
        body[data-adam-art-theme] .primary-actions__button--shuffle button,
        body[data-adam-art-theme] .primary-actions__button--add-to-library button { background: var(--adam-art-raised) !important; }

        /* ── context menus ── */
        body[data-adam-art-theme] .contextual-menu {
            background: var(--adam-nav-bg) !important;
            border: 1px solid var(--adam-nav-border) !important;
            backdrop-filter: blur(20px) !important;
            -webkit-backdrop-filter: blur(20px) !important;
        }
        body[data-adam-art-theme] .contextual-menu-item > button:hover,
        body[data-adam-art-theme] .contextual-menu-item > a:hover { background: var(--adam-art-raised) !important; }

        /* ── search ── */
        body[data-adam-art-theme] .search-input__text-field,
        body[data-adam-art-theme] .search-input-wrapper { background: var(--adam-art-raised) !important; }
        body[data-adam-art-theme] .search-scope-bar__pill-option--selected {
            background: var(--adam-accent) !important; color: var(--adam-art-on-accent) !important;
        }

        /* ── side panel / Up Next ── */
        body[data-adam-art-theme] .side-panel {
            background: var(--adam-nav-bg) !important;
            border-left-color: var(--adam-nav-border) !important;
            backdrop-filter: blur(20px) !important;
            -webkit-backdrop-filter: blur(20px) !important;
        }
        body[data-adam-art-theme] .up-next-item:hover { background: var(--adam-art-raised) !important; }

        /* ── shelf / grid ── */
        body[data-adam-art-theme] .shelf,
        body[data-adam-art-theme] section.shelf-grid,
        body[data-adam-art-theme] .shelf-grid__body { background: transparent !important; }

        /* ── keyColor propagation for amp-* web components ── */
        body[data-adam-art-theme] { --keyColor: var(--adam-accent); }
    `;
        (document.head || document.documentElement).appendChild(style);

        // Apple's page-background artwork: an artwork-component covering most of
        // the viewport that is not a card, shelf, header cover or player art.
        function markPageArt() {
            const vw = innerWidth, vh = innerHeight;
            // Runs on every frame the page changes; a grid page has hundreds of artworks. Ones
            // inside a lockup, shelf, nav or player never qualify, so mark them once and skip them.
            for (const el of document.querySelectorAll('.artwork-component:not([data-adam-page-art]):not([data-adam-art-skip])')) {
                if (el.closest('[class*="lockup"], [class*="shelf"], nav, [class*="player"], [class*="lcd"], [class*="artwork__main"], [class*="artist-header"]')) {
                    el.setAttribute('data-adam-art-skip', '');
                    continue;
                }
                const r = el.getBoundingClientRect();
                if (r.width >= vw * 0.6 && r.height >= vh * 0.6) el.setAttribute('data-adam-page-art', '');
            }
        }

        function ensureBgLayers() {
            // DOM order: _adamArtBlur (blur backdrop) → _adamArtBg (gradient glows).
            // Both sit above main.mjs's own background layers and below page content.
            let ref = document.body.firstElementChild;
            while (ref && BG_LAYER_IDS.includes(ref.id)) ref = ref.nextElementSibling;

            if (!document.getElementById('_adamArtBg')) {
                const l = document.createElement('div'); l.id = '_adamArtBg';
                document.body.insertBefore(l, ref);
            }
            if (!document.getElementById('_adamArtBlur')) {
                const l = document.createElement('div'); l.id = '_adamArtBlur';
                document.body.insertBefore(l, document.getElementById('_adamArtBg'));
            }
        }

        function apply(roles, artSrc) {
            const b = document.body.style;
            b.setProperty('--adam-nav-bg', navColorWithAlphaVar(roles.navBg)); // alpha comes from --adam-nav-alpha (Sidebar opacity)
            b.setProperty('--adam-nav-border', roles.border);
            b.setProperty('--adam-accent', roles.accent);
            b.setProperty('--adam-accent-active', roles.accentActive);
            b.setProperty('--keyColor', roles.accent);
            b.setProperty('--adam-art-page-bg', roles.pageBg);
            b.setProperty('--adam-art-glow-a', roles.glowA);
            b.setProperty('--adam-art-glow-b', roles.glowB);
            b.setProperty('--adam-art-raised', roles.raised);
            b.setProperty('--adam-art-on-accent', roles.onAccent);
            // --adam-art-src drives the blurred artwork backdrop (url(...) or none).
            b.setProperty('--adam-art-src', artSrc ? `url("${artSrc.replace(/"/g, '%22')}")` : 'none');
            ensureBgLayers();
            document.body.setAttribute('data-adam-art-theme', '');
        }

        function clear() {
            if (!document.body) return;
            for (const v of BODY_VARS) document.body.style.removeProperty(v);
            document.body.removeAttribute('data-adam-art-theme');
        }

        // Palette from the artwork pixels; falls back to Apple's --artwork-bg-color
        // (one colour, neighbours synthesised by paletteRoles) if the image can't
        // be read (e.g. a CORS-tainted canvas).
        async function computeRoles(src, headerArt) {
            try {
                const im = new Image();
                im.crossOrigin = 'anonymous';
                im.src = src;
                await im.decode();
                const cv = document.createElement('canvas');
                cv.width = cv.height = 40;
                const cx = cv.getContext('2d', { willReadFrequently: true });
                cx.drawImage(im, 0, 0, 40, 40);
                const roles = _paletteRoles(_extractPalette(cx.getImageData(0, 0, 40, 40).data));
                if (roles) return roles;
            } catch (_) {}
            const hex = headerArt?.style.getPropertyValue('--artwork-bg-color').trim() ?? '';
            const m = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex);
            if (!m) return null;
            const [h, s, l] = _rgbToHsl(parseInt(m[1], 16), parseInt(m[2], 16), parseInt(m[3], 16));
            return _paletteRoles([{ h, s, l, weight: 1 }]);
        }

        async function sync() {
            if (!document.body) return;
            markPageArt();
            if (!enabled) {
                if (lastSrc !== null || document.body.hasAttribute('data-adam-art-theme')) { clear(); lastSrc = null; token++; }
                return;
            }

            // Priority 1: album/playlist detail page artwork (context-specific).
            const img = document.querySelector('.container-detail-header .artwork__main img');
            let src = img ? (img.currentSrc || '') : null;
            if (img && (!src || /1x1\.gif$/.test(src))) {
                // Lazy <picture> not resolved yet; no DOM mutation fires when it loads.
                img.addEventListener('load', sync, { once: true });
                return;
            }

            if (!src) {
                if (lastSrc !== null) { clear(); lastSrc = null; token++; }
                return;
            }
            if (src === lastSrc) return;
            lastSrc = src;
            const my = ++token;
            const roles = await computeRoles(src, img?.closest('.artwork-component'));
            if (my !== token || !enabled) return;
            if (roles) apply(roles, src); else clear();
        }

        window.addEventListener('adam:art-theme', (e) => {
            enabled = !!e.detail;
            lastSrc = null;
            sync();
        });
        window.adamBridge?.getPrefs?.().then(p => {
            if (!document.body) return; // body may not be available during early init
            enabled = p?.artTheme !== false;
            // Stamp data-adam-mode from prefs so CSS mode-isolation (ghost blur layer
            // suppression) is correct from first paint, before settings are ever opened.
            // "Accented Blur" was removed; a saved artThemeMode is a leftover from it.
            if (p?.artThemeMode) window.adamBridge.setTweak('artThemeMode', null);
            // Signed-out pages always use the plain blur look (see _authStateSetup).
            const startupMode = p?.signedIn ? (p?.themeMode || 'accent') : 'blur';
            document.body.setAttribute('data-adam-mode', startupMode);
            sync();
        }).catch(() => {});
        watchDomSettled(sync);
        window.addEventListener('resize', markPageArt, { passive: true });

        // Re-sync whenever the playing track changes or playback starts/stops so the
        // theme updates immediately on any page, not just detail pages.
        (function hookMusicKit() {
            const mk = window.MusicKit?.getInstance?.();
            if (mk) {
                mk.addEventListener('nowPlayingItemDidChange', sync);
                mk.addEventListener('playbackStateDidChange', sync);
                return;
            }
            // MusicKit loads asynchronously; retry until it's available.
            document.addEventListener('musickitloaded', hookMusicKit, { once: true });
            const t = setInterval(() => {
                if (window.MusicKit?.getInstance?.()) { hookMusicKit(); clearInterval(t); }
            }, 500);
            setTimeout(() => clearInterval(t), 20000);
        })();
    })();

    // MusicKit's PlayActivity analytics throws "play() method was called without a
    // previous stop() or pause() call" as an unhandled promise rejection whenever
    // our VLC mode resumes playback — its state machine expects a real audio src.
    // This is cosmetic noise; suppress it so the console stays readable.
    window.addEventListener('unhandledrejection', (e) => {
        const msg = e.reason?.message ?? '';
        if (msg.includes('play() method was called without a previous') ||
            msg.includes('lyrics are not being displayed') ||
            msg.includes('lyrics are already being displayed')) {
            e.preventDefault();
        }
    });
}
