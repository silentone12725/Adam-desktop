// Context-menu "Download" injection + track resolution + posting a download job to the engine.
// Extracted verbatim from engine-playback.js's `initAMLDownloads` IIFE — this module's own
// top-level scope replaces that IIFE, so it still runs its setup exactly once, the moment the
// bundle loads.
import { ENGINE } from '../playback/boot.js';
import { _adamToast } from './toast.js';
import { extractItemId, extractItemType, isVideoType } from './catalog.js';
import { shared } from '../playback/shared.js';
import { downloadQuality as _downloadQuality } from './auth.js';
import { menuAction as _menuAction } from './menu-action.js';
import { t as _t } from './i18n.js';
import { openDownloadsPanel } from './downloads-panel.js';

// ── SVG icon injection — direct DOM + per-container observer ─────────────
// Never mutate button title/text (breaks Glimmer's VDOM reconciliation).
// Instead: inject our <svg> as a sibling inside the icon container, hide
// Apple's native svg via inline style, and re-inject immediately if Glimmer
// blows our node away.  CSS handles the "Copy Embed Code → Download" rename
// via ::before so the real title attribute stays untouched.

const PIN_PATH   = 'M12.219,22.208C12.281,22.208 12.361,22.137 12.46,21.994C12.558,21.851 12.658,21.664 12.758,21.432C12.859,21.199 12.943,20.945 13.012,20.668C13.08,20.391 13.115,20.119 13.115,19.853L13.115,15.075L11.32,15.075L11.32,19.853C11.32,20.119 11.353,20.391 11.421,20.668C11.489,20.945 11.573,21.199 11.674,21.432C11.776,21.664 11.876,21.851 11.975,21.994C12.073,22.137 12.155,22.208 12.219,22.208ZM6.926,15.874L17.506,15.874C17.919,15.874 18.249,15.753 18.496,15.512C18.744,15.271 18.868,14.951 18.868,14.553C18.868,13.91 18.7,13.287 18.364,12.684C18.028,12.082 17.558,11.543 16.953,11.067C16.349,10.59 15.644,10.211 14.838,9.93C14.032,9.649 13.159,9.508 12.219,9.508C11.278,9.508 10.405,9.649 9.597,9.93C8.789,10.211 8.084,10.59 7.481,11.067C6.878,11.543 6.408,12.082 6.07,12.684C5.733,13.287 5.564,13.91 5.564,14.553C5.564,14.951 5.689,15.271 5.938,15.512C6.187,15.753 6.517,15.874 6.926,15.874ZM7.35,14.334C7.202,14.334 7.141,14.248 7.167,14.078C7.22,13.709 7.379,13.342 7.644,12.978C7.909,12.613 8.264,12.282 8.709,11.985C9.153,11.687 9.671,11.449 10.264,11.27C10.856,11.091 11.508,11.001 12.219,11.001C12.926,11.001 13.576,11.091 14.169,11.27C14.762,11.449 15.281,11.687 15.724,11.985C16.168,12.282 16.523,12.613 16.789,12.978C17.055,13.342 17.214,13.709 17.267,14.078C17.293,14.248 17.231,14.334 17.082,14.334L7.35,14.334ZM6.621,3.2C6.621,3.503 6.737,3.802 6.97,4.097C7.109,4.28 7.304,4.483 7.556,4.707C7.808,4.93 8.096,5.163 8.418,5.406C8.741,5.648 9.082,5.89 9.441,6.131L9.129,10.756L10.749,10.756L11.064,5.425C11.071,5.278 11.021,5.176 10.912,5.118C10.66,4.985 10.424,4.852 10.202,4.718C9.981,4.583 9.783,4.456 9.607,4.335C9.431,4.215 9.284,4.107 9.166,4.013C9.048,3.918 8.965,3.847 8.919,3.799C8.884,3.754 8.875,3.716 8.893,3.684C8.911,3.651 8.941,3.635 8.984,3.635L15.45,3.635C15.491,3.635 15.52,3.651 15.538,3.684C15.556,3.716 15.549,3.754 15.515,3.799C15.467,3.847 15.385,3.918 15.269,4.013C15.152,4.107 15.006,4.215 14.83,4.335C14.654,4.456 14.456,4.583 14.233,4.718C14.011,4.852 13.773,4.985 13.519,5.118C13.413,5.176 13.365,5.278 13.376,5.425L13.683,10.756L15.305,10.756L14.99,6.131C15.351,5.89 15.694,5.648 16.019,5.406C16.343,5.163 16.63,4.93 16.88,4.707C17.129,4.483 17.323,4.28 17.461,4.097C17.698,3.802 17.817,3.503 17.817,3.2C17.817,2.907 17.714,2.665 17.507,2.474C17.301,2.282 17.036,2.186 16.711,2.186L7.726,2.186C7.398,2.186 7.131,2.282 6.927,2.474C6.723,2.665 6.621,2.907 6.621,3.2Z';
const TRASH_PATH = 'M16.4187,22.4626C17.571,22.4626 18.2679,21.8214 18.3144,20.6691L18.9091,7.0924L20.303,7.0924C20.684,7.0924 21,6.7672 21,6.3862C21,6.0052 20.684,5.6892 20.303,5.6892L16.1585,5.6892L16.1585,4.2674C16.1585,2.8642 15.2385,2 13.7517,2L10.2297,2C8.7429,2 7.8229,2.8642 7.8229,4.2674L7.8229,5.6892L3.697,5.6892C3.3252,5.6892 3,6.0052 3,6.3862C3,6.7765 3.3252,7.0924 3.697,7.0924L5.1002,7.0924L5.6949,20.6691C5.7414,21.8214 6.4383,22.4626 7.5813,22.4626L16.4187,22.4626ZM14.4858,5.6892L9.5049,5.6892L9.5049,4.3604C9.5049,3.8957 9.8301,3.5798 10.332,3.5798L13.6588,3.5798C14.1606,3.5798 14.4858,3.8957 14.4858,4.3604L14.4858,5.6892ZM9.0589,19.8049C8.7243,19.8049 8.492,19.5911 8.4827,19.2566L8.1946,9.1368C8.1853,8.8116 8.4177,8.5885 8.7801,8.5885C9.1053,8.5885 9.3469,8.8023 9.3562,9.1275L9.635,19.2566C9.6443,19.5818 9.412,19.8049 9.0589,19.8049ZM12.0046,19.8049C11.6515,19.8049 11.4006,19.5818 11.4006,19.2566L11.4006,9.1368C11.4006,8.8116 11.6515,8.5885 12.0046,8.5885C12.3578,8.5885 12.5994,8.8116 12.5994,9.1368L12.5994,19.2566C12.5994,19.5818 12.3578,19.8049 12.0046,19.8049ZM14.9411,19.8049C14.588,19.8049 14.3557,19.5818 14.365,19.2566L14.6438,9.1368C14.6531,8.8023 14.8947,8.5885 15.2199,8.5885C15.5731,8.5885 15.8147,8.8116 15.8054,9.1368L15.5173,19.2566C15.508,19.5911 15.2757,19.8049 14.9411,19.8049Z';
const DL_PATH    = 'M11.9952,21.1159C12.3277,21.1159 12.6697,20.9829 12.8977,20.7359L19.12,14.5136C19.3765,14.2571 19.5,13.9531 19.5,13.6396C19.5,12.9462 19.006,12.4522 18.341,12.4522C17.9801,12.4522 17.6856,12.6042 17.4671,12.8322L15.3011,14.9791L13.1352,17.4395L13.2112,15.3781L13.2112,4.254C13.2112,3.5035 12.7172,3 11.9952,3C11.2733,3 10.7793,3.5035 10.7793,4.254L10.7793,15.3781L10.8648,17.4395L8.6894,14.9791L6.5329,12.8322C6.3049,12.6042 6.0199,12.4522 5.659,12.4522C4.994,12.4522 4.5,12.9462 4.5,13.6396C4.5,13.9531 4.6235,14.2571 4.88,14.5136L11.0928,20.7359C11.3303,20.9829 11.6628,21.1159 11.9952,21.1159Z';

// Build inline SVG strings (no URL-encoding needed — straight DOM injection).
const mkSvg = (path, transform) => {
    const inner = transform ? `<g transform="${transform}"><path d="${path}"/></g>` : `<path d="${path}"/>`;
    return `<svg viewBox="0 0 24 24" fill="white" xmlns="http://www.w3.org/2000/svg" width="16" height="16" style="display:block;flex-shrink:0">${inner}</svg>`;
};
const _PIN  = mkSvg(PIN_PATH,   'rotate(-45 12 12)');
const _TRASH = mkSvg(TRASH_PATH, '');
const ICON_SVG = {
    'Pin Album':             _PIN,
    'Unpin Album':           _PIN,
    'Pin Music Video':       _PIN,
    'Unpin Music Video':     _PIN,
    'Pin Song':              _PIN,
    'Unpin Song':            _PIN,
    'Pin Playlist':          _PIN,
    'Unpin Playlist':        _PIN,
    'Delete from Library':   _TRASH,
    'Remove from Library':   _TRASH,
    'Copy Embed Code':       mkSvg(DL_PATH, ''),
};

// What each recognised action draws, whatever language its title is in.
const ACTION_ICON = { 'embed': ICON_SVG['Copy Embed Code'], 'pin': _PIN, 'unpin': _PIN, 'delete-from-library': _TRASH };
const ACTION_MARKED = ['embed', 'pin', 'unpin', 'delete-from-library'];

// One-time CSS: hides Apple's native SVGs and renames "Copy Embed Code".
// All hiding is CSS-only so we never touch Glimmer-managed element styles
// (inline style mutations on Glimmer nodes trigger its reconciler and can
// drop orphan <li> nodes into the menu list).
;(function injectContextMenuCSS() {
    if (document.getElementById('adam-ctx-icons')) return;
    // Build FULL selectors (including descendant) inside the map — joining
    // comma-separated parent-only selectors then appending a descendant
    // suffix only attaches it to the last item, making earlier items match
    // the bare li and get the rule applied to the entire row.
    const li = t => `li.contextual-menu-item:has(button[title='${t}'])`;
    const con = sel => `${sel} .contextual-menu-item__icon-container`;
    const svg = sel => `${con(sel)} > svg`;

    const PIN_TITLES   = ['Pin Album','Unpin Album','Pin Music Video','Unpin Music Video','Pin Song','Unpin Song','Pin Playlist','Unpin Playlist'];
    const TRASH_TITLES = ['Delete from Library','Remove from Library'];
    const EMBED_TITLE  = 'Copy Embed Code';
    // Apple titles its items in the page language, so the embed item is also found through the
    // marker on the icon span we inject into it (see injectMenuIcons), never through its title.
    const EMBED_BY_ACTION = `li.contextual-menu-item:has([data-adam-action="embed"])`;

    // Pin, unpin and delete are found the same way, through the marker on the span we inject.
    const MARKED = ACTION_MARKED.map(a => `li.contextual-menu-item:has([data-adam-action="${a}"])`);
    const SELECTORS = [...PIN_TITLES, ...TRASH_TITLES, EMBED_TITLE].map(li).concat(MARKED);
    const ALL_CON = SELECTORS.map(con).join(',\n');
    const ALL_SVG = SELECTORS.map(svg).join(',\n');
    const EMBED_LIS = [li(EMBED_TITLE), EMBED_BY_ACTION];
    // One rule per selector: appending the descendant to a joined list only reaches the last one.
    const embedRules = label => EMBED_LIS.map(sel => `
${sel} .contextual-menu-item__option-text { font-size:0 !important; }
${sel} .contextual-menu-item__option-text::before { content:${JSON.stringify(label)}; font-size:13px !important; }`).join('');

    const s = document.createElement('style');
    s.id = 'adam-ctx-icons';
    // The label follows the page language, which can change without a reload (storefront switch).
    const render = () => {
        s.textContent = `
/* position:relative so our absolute span is clipped to the container */
${ALL_CON} { position:relative !important; }

/* hide Apple's SVG via CSS — never touch inline styles on Glimmer elements */
${ALL_SVG} { opacity:0 !important; }

/* rename Apple's "Copy Embed Code" item to "Download", in the page language, purely via CSS */${embedRules(_t('download'))}`;
    };
    render();
    document.head.appendChild(s);
    new MutationObserver(render).observe(document.documentElement, { attributes: true, attributeFilter: ['lang'] });
})();

// Inject our SVG into one icon container and set up a guard observer that
// re-injects the moment Glimmer replaces the container's children.
// We NEVER mutate Apple's existing elements — CSS handles hiding the native SVG.
// What a menu item does, from its icon rather than its title (Apple titles items in the page
// language). Apple's own glyph is the direct <svg> child of the icon container; ours sits in a span.
function _itemAction(li) {
    const glyph = li.querySelector('.contextual-menu-item__icon-container > svg path')?.getAttribute('d') ?? '';
    const btn = li.querySelector('button');
    const title = btn?.title || btn?.querySelector('.contextual-menu-item__option-text')?.textContent?.trim() || '';
    return _menuAction(glyph, title);
}

// `still` says whether the item in this container is still the one the icon was chosen for:
// Apple's renderer may reuse the element for a different menu item, which must not keep our icon.
function _armContainer(container, svgHtml, action = null, still = () => true) {
    if (container._adamArmed) return;
    container._adamArmed = true;

    const inject = () => {
        if (!still()) { container.querySelector('[data-adam]')?.remove(); return; }
        if (container.querySelector('[data-adam]')) return;
        const span = document.createElement('span');
        span.setAttribute('data-adam', '1');
        // Marks the item for the stylesheet (see injectContextMenuCSS) without touching Apple's elements.
        if (action) span.setAttribute('data-adam-action', action);
        span.style.cssText = 'position:absolute;inset:0;display:flex;align-items:center;justify-content:center;pointer-events:none;';
        span.innerHTML = svgHtml;
        container.appendChild(span);
    };

    inject();

    // Re-inject after every Glimmer reconciliation pass on this container.
    const obs = new MutationObserver(() => {
        obs.disconnect();
        inject();
        obs.observe(container, { childList: true, subtree: true });
    });
    obs.observe(container, { childList: true, subtree: true });
}

// Walk every button in `menu` and arm matching icon containers.
function injectMenuIcons(menu) {
    if (!menu) return;
    menu.querySelectorAll('button').forEach(btn => {
        const title = btn.title
            || btn.querySelector('.contextual-menu-item__option-text')?.textContent?.trim()
            || '';
        const li = btn.closest('li');
        const action = li ? _itemAction(li) : null;
        // Embed is found by its glyph; pin, unpin and delete by their title in any of Apple's languages.
        const svgHtml = ACTION_ICON[action] ?? ICON_SVG[title];
        if (!svgHtml) return;
        // Container may be inside the button OR elsewhere in the same li.
        const container = btn.querySelector('.contextual-menu-item__icon-container')
            || li?.querySelector('.contextual-menu-item__icon-container');
        if (container) _armContainer(container, svgHtml, ACTION_ICON[action] ? action : null, () => {
            const a = li ? _itemAction(li) : null;
            return (ACTION_ICON[a] ?? ICON_SVG[btn.title || btn.querySelector('.contextual-menu-item__option-text')?.textContent?.trim() || '']) === svgHtml;
        });
    });
}

// ── Capture contextmenu target for track resolution ────────────────────
// mousedown captures ⋯ button clicks (no contextmenu event); contextmenu
// covers right-click. Both update _ctxTarget before the menu opens.
// Guard: don't overwrite _ctxTarget when the click is inside amp-contextual-menu
// itself — that would replace the song element with the Download button.
let _ctxTarget = null;
document.addEventListener('mousedown', e => {
    if (!e.target.closest('amp-contextual-menu')) _ctxTarget = e.target;
}, true);
document.addEventListener('contextmenu', e => { _ctxTarget = e.target; }, true);

function _parseAMHref(href) {
    if (!href || !href.includes('music.apple.com')) return null;
    const sfM = href.match(/\/([a-z]{2,3})\//);
    const sf  = sfM?.[1] || 'us';
    // Song in album: ?i=catalogId
    const songM = href.match(/[?&]i=(\d+)/);
    if (songM) return { type: 'song', id: songM[1], storefront: sf };
    // Direct song page: /song/name/id
    const songD = href.match(/\/song\/[^/?#]+\/(\d+)/);
    if (songD) return { type: 'song', id: songD[1], storefront: sf };
    // Music video: /music-video/name/id
    const mvM = href.match(/\/music-video\/[^/?#]+\/(\d+)/);
    if (mvM) return { type: 'video', id: mvM[1], storefront: sf };
    // Playlist: /playlist/name/pl.xxx
    const plM = href.match(/\/playlist\/[^/?#]+(\/pl\.[a-f0-9]+)/i);
    if (plM) return { type: 'playlist', id: plM[1].slice(1), storefront: sf };
    // Library playlist: /library/playlists/p.xxx  (user's personal playlists)
    const libPlM = href.match(/\/library\/playlists\/(p\.[A-Za-z0-9]+)/);
    if (libPlM) return { type: 'playlist', id: libPlM[1], storefront: sf, isLibrary: true };
    // Album: /album/name/id
    const albumM = href.match(/\/album\/[^/?#]+\/(\d+)/);
    if (albumM) return { type: 'album', id: albumM[1], storefront: sf };
    return null;
}

// Ask the open amp-contextual-menu for the authoritative URL by intercepting
// its "Copy Link" action before the clipboard write completes.
// Returns the URL string, or null if "Copy Link" isn't present or times out.
// This is more reliable than DOM walking because Apple's code already knows
// exactly which item was right-clicked, regardless of whether the row has an <a> tag.
function _resolveViaMenuLink(menuNode) {
    return new Promise(resolve => {
        const copyBtn = Array.from(menuNode.querySelectorAll('li.contextual-menu-item'))
            .find(li => _itemAction(li) === 'copy-link')?.querySelector('button');
        if (!copyBtn) return resolve(null);

        const orig = navigator.clipboard.writeText.bind(navigator.clipboard);
        const timer = setTimeout(() => {
            navigator.clipboard.writeText = orig;
            resolve(null);
        }, 1000);

        navigator.clipboard.writeText = async text => {
            clearTimeout(timer);
            navigator.clipboard.writeText = orig;
            resolve(text);
            // Do NOT write to clipboard — this is an internal URL extraction,
            // not a user-initiated copy. Reject so Apple's copied UI doesn't fire.
            return Promise.reject(new DOMException('', 'NotAllowedError'));
        };

        copyBtn.click();
    });
}

function resolveTrackInfo(target) {
    // The ⋯ button and its catalog <a> are siblings, not ancestor/descendant.
    // Walk up parent chain; at each level also search children for catalog links.
    let el = target;
    for (let i = 0; i < 25 && el && el !== document.body; i++) {
        // Check the element itself
        const directHref = el.href || el.getAttribute?.('href') || '';
        if (directHref) {
            const info = _parseAMHref(directHref);
            if (info) return info;
        }
        // Search within this ancestor for any catalog link (catches sibling <a>)
        const childLink = el.querySelector?.('a[href*="music.apple.com"]');
        if (childLink) {
            const info = _parseAMHref(childLink.href);
            if (info) return info;
        }
        el = el.parentElement;
    }
    // Fallback: page URL (works when on an album/song detail page)
    return _parseAMHref(location.href);
}

// Try to find metadata for an ID in the MusicKit queue/nowPlaying (synchronous).
function _mkMetaForId(id) {
    try {
        const mk = window.MusicKit?.getInstance?.();
        const candidates = [mk?.nowPlayingItem, ...(mk?.queue?.items || [])].filter(Boolean);
        for (const item of candidates) {
            const pid = String(item.id || item.attributes?.playParams?.id || '');
            if (pid === String(id)) {
                return {
                    title:   item.attributes?.name        || '',
                    artist:  item.attributes?.artistName  || '',
                    artwork: item.attributes?.artwork?.url || '',
                };
            }
        }
    } catch (_) {}
    return null;
}

async function prefetchHintMeta(info) {
    const mkMeta = _mkMetaForId(info.id);
    if (mkMeta && mkMeta.title)
        return { title: mkMeta.title, artist: mkMeta.artist, artwork: mkMeta.artwork };
    try {
        const sf = encodeURIComponent(info.storefront || 'us');
        const meta = await fetch(`${ENGINE}/api/v1/metadata/${info.id}?sf=${sf}`, {
            signal: AbortSignal.timeout(6000),
        }).then(r => r.ok ? r.json() : null).catch(() => null);
        if (meta)
            return { title: meta.title || '', artist: meta.artistName || '', artwork: meta.artworkUrl || '' };
    } catch (_) {}
    return { title: '', artist: '', artwork: '' };
}

// The Downloads section of Settings saves its choices under dl-* names; the older names stay as a fallback for
// profiles that saved them. Reading only the old names left every Downloads setting without effect.
const _dlPref = (prefs, key, legacyKey) => prefs[key] ?? (legacyKey ? prefs[legacyKey] : undefined);
const _MV_RES_HEIGHT = { best: 0, '4k': 2160, '1080p': 1080, '720p': 720, '480p': 480 };

function buildDownloadOptions(prefs) {
    return {
        EmbedArtwork:   _dlPref(prefs, 'dl-embed-art', 'embed-artwork') !== false,
        ArtworkSize:    parseInt(_dlPref(prefs, 'dl-artwork-size', 'artwork-size') || '1200', 10),
        EmbedLyrics:    _dlPref(prefs, 'dl-lyrics', 'embed-lyrics') !== false,
        LrcType:        prefs['lyrics-type']     || 'lyrics',
        LrcFormat:      prefs['lyrics-format']   || 'lrc',
        SaveLrcSidecar: !!(prefs['save-lrc-sidecar']),
        OverwritePolicy: prefs['download-overwrite'] || 'skip',
        ConvertToFLAC:  !!_dlPref(prefs, 'dl-ffmpeg-enabled', 'convert-to-flac'),
        FFmpegPath:     prefs['ffmpeg-path'] || '',
        KeepOriginal:   !!(prefs['keep-original']),
        ExplicitChoice: prefs['explicit-enabled'] !== false ? (prefs['explicit-marker'] || '[E]') : '',
        CleanChoice:    prefs['clean-enabled']              ? (prefs['clean-marker']    || '[C]') : '',
        MasterChoice:   prefs['adm-enabled']    !== false   ? (prefs['adm-marker']      || '[M]') : '',
    };
}

// ── Post a download job to the engine ─────────────────────────────────
async function startDownload(info) {
    if (!info) { console.warn('[Adam] startDownload: no track info'); return; }
    const mk = window.MusicKit?.getInstance?.();
    const prefs = await window.adamBridge?.getPrefs().catch(() => ({})) || {};
    // The Downloads quality setting, held to the global Lossless toggle and to what FairPlay allows right now.
    const { lossless: isLossless, hiRes: isHiRes } = _downloadQuality({
        prefs, fallback: shared._downloadsQuality, ready: shared._engineCaps.lossless,
    });
    const hint = await prefetchHintMeta(info);

    const _af = _dlPref(prefs, 'dl-dirname-album', 'download-album-folder') || '{album_artist}/{year} - {album}';
    const _sf = _dlPref(prefs, 'dl-filename-track', 'download-song-file')   || '{track_number:02d} - {title}';

    const body = {
        AssetID:          info.id,
        Storefront:       info.storefront,
        Token:            mk?.developerToken || '',
        MUT:              mk?.musicUserToken  || '',
        Language:         navigator.language || 'en-US',
        Capabilities: {
            Lossless:        isLossless,
            HiRes:           isHiRes,
            Atmos:           false,
            Video:           info.type === 'video',
            Playlist:        info.type === 'playlist',
            LibraryPlaylist: !!(info.isLibrary),
        },
        MVMaxHeight:      _MV_RES_HEIGHT[prefs['dl-mv-quality']] ?? (parseInt(prefs['mv-max-height'] ?? '0', 10) || 0),
        OutputDir:        prefs['download-dir'] || '',
        FilenameTemplate: `${_af}/${_sf}`,
        Options:          buildDownloadOptions(prefs),
        HintTitle:        hint.title,
        HintArtist:       hint.artist,
        HintArtwork:      hint.artwork,
    };

    try {
        const res = await fetch(`${ENGINE}/api/v1/export`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify(body),
        });
        if (!res.ok) throw new Error(`engine ${res.status}`);
        const job = await res.json();
        openDownloadsPanel();
        return job;
    } catch (e) {
        console.error('[Adam] download error:', e);
    }
}

// ── Context menu injection ─────────────────────────────────────────────
// Icons: CSS pseudo-elements in #adam-ctx-icons (Glimmer-proof, no DOM writes).
// Download: rename text+title on every render; click handled by delegation on
// the amp-contextual-menu node so Glimmer button replacement can't remove it.

// Apple sometimes renders only Credits, Copy Link and Embed for a song (#31).
// Only the player bar can safely use nowPlayingItem. A song row can refer
// to a different track, so ask its own Copy Link action for the catalog ID.
async function createStation(menu, target) {
    try {
        const mk = window.MusicKit.getInstance();
        const player = target?.closest('.player-lcd, .web-chrome-playback-lcd, [data-testid="lcd-metadata"]');
        const item = player && mk.nowPlayingItem;
        let id = item && !isVideoType(extractItemType(item)) && extractItemId(item);
        if (!/^\d+$/.test(id)) {
            const song = _parseAMHref(await _resolveViaMenuLink(menu));
            id = song?.type === 'song' ? song.id : null;
        }
        if (menu.isConnected) document.body.click();
        if (!id) throw new Error('No catalog song in menu');
        // Same catalog station identifier as station_source in the native app.
        await mk.setQueue({ station: 'ra.' + id });
        await mk.play();
    } catch (err) {
        console.warn('[Adam Station] Could not start station:', err.message);
        _adamToast(_t('playbackFailed'));
    }
}

function syncStationItem(menu, target) {
    const own = menu.querySelector('.adam-create-station');
    const items = new Map();
    for (const li of menu.querySelectorAll('li.contextual-menu-item')) {
        if (li !== own && !li.closest('.contextual-menu--nested, .contextual-menu--in-submenu')) {
            items.set(_itemAction(li), li);
        }
    }
    const credits = items.get('credits');
    // Glimmer can finish populating the native menu after the first render.
    if (!credits || !items.has('copy-link') || items.has('create-station')) {
        own?.remove();
        return;
    }
    if (own) return;

    const li = document.createElement('li');
    li.className = 'contextual-menu-item adam-create-station';
    const wrapper = document.createElement('span');
    wrapper.className = 'contextual-menu-item__option-wrapper';
    const button = document.createElement('button');
    button.type = 'button';
    button.setAttribute('role', 'menuitem');
    button.style.cssText = 'background:none;border:0;color:inherit;font:inherit;padding:0;display:flex;align-items:center;justify-content:space-between;width:100%';
    button.title = _t('createStation');
    const label = document.createElement('span');
    label.className = 'contextual-menu-item__option-text';
    label.textContent = button.title;
    const icon = document.createElement('span');
    icon.className = 'contextual-menu-item__icon-container';
    icon.innerHTML = '<svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">' +
        '<circle cx="12" cy="12" r="2"/><path d="M8 8a6 6 0 0 0 0 8M16 8a6 6 0 0 1 0 8M5 5a10 10 0 0 0 0 14M19 5a10 10 0 0 1 0 14"/></svg>';
    button.append(label, icon);
    button.addEventListener('click', e => {
        e.stopPropagation();
        button.disabled = true;
        createStation(menu, target).finally(() => { button.disabled = false; });
    });
    wrapper.appendChild(button);
    li.appendChild(wrapper);
    credits.parentNode.insertBefore(li, credits);
}

// Clamp any open submenu lists to stop just above the player bar (72 px from bottom).
// Targets ul.contextual-menu__list so the container div keeps its border/shadow intact.
function clampSubmenus(root) {
    const PLAYER_BAR_H = 72;
    const maxBottom = window.innerHeight - PLAYER_BAR_H;
    root.querySelectorAll(
        'div.contextual-menu.contextual-menu--nested, div.contextual-menu.contextual-menu--in-submenu'
    ).forEach(sub => {
        const list = sub.querySelector('ul.contextual-menu__list');
        if (!list) return;
        const top = sub.getBoundingClientRect().top;
        if (top <= 0) return; // not yet positioned — skip
        const available = maxBottom - top - 10; // 10 px breathing room above bar
        if (available > 0) {
            list.style.setProperty('max-height', `${available}px`, 'important');
            list.style.setProperty('overflow-y', 'auto', 'important');
        }
    });
}

// Hide playlist submenu by default; show it only while hovering "Add to Playlist".
function setupSubmenuHover(menuRoot) {
    if (!menuRoot || menuRoot._adamSubmenuWired) return;
    // The item that opens the playlist submenu, found by its icon, not by its translated title.
    const li = [...menuRoot.querySelectorAll('li.contextual-menu-item')].find(l => _itemAction(l) === 'add-to-playlist');
    if (!li) return;
    const subs = () => Array.from(menuRoot.querySelectorAll(
        'div.contextual-menu.contextual-menu--nested, div.contextual-menu.contextual-menu--in-submenu'
    ));
    const hide = () => subs().forEach(s => {
        s.style.setProperty('opacity', '0', 'important');
        s.style.setProperty('pointer-events', 'none', 'important');
        s.style.setProperty('visibility', 'hidden', 'important');
    });
    const show = () => subs().forEach(s => {
        s.style.removeProperty('opacity');
        s.style.removeProperty('pointer-events');
        s.style.removeProperty('visibility');
    });
    hide();
    menuRoot._adamSubmenuWired = true;
    li.addEventListener('mouseenter', show);
    li.addEventListener('mouseleave', e => {
        // Stay visible if moving into the submenu itself
        if (subs().some(s => s.contains(e.relatedTarget) || s === e.relatedTarget)) return;
        hide();
    });
    subs().forEach(s => s.addEventListener('mouseleave', e => {
        if (li.contains(e.relatedTarget) || e.relatedTarget === li) return;
        hide();
    }));
}

// Watch body (childList only, no subtree) for amp-contextual-menu insertion.
// Apple creates it fresh per open (both ⋯ click and right-click) as a direct body child.
const _menuObservers = new Map();

new MutationObserver(muts => {
    for (const m of muts) {
        for (const node of m.addedNodes) {
            if (node.nodeType !== 1 || node.tagName !== 'AMP-CONTEXTUAL-MENU') continue;

            // Event delegation: one listener on the stable amp-contextual-menu node.
            // Survives all Glimmer button replacements. Title stays 'Copy Embed Code'
            // (we never mutate it), so check for both names for robustness.
            node.addEventListener('click', async e => {
                const btn = e.target.closest('button');
                if (!btn) return;
                const li = btn.closest('li.contextual-menu-item');
                if (!li || _itemAction(li) !== 'embed') return;
                e.stopPropagation();
                e.preventDefault();

                // Get authoritative URL from Apple's "Copy Link" action in the same menu.
                // This bypasses DOM walking and handles artist-page top songs, library items,
                // and any context where the row has no direct <a href> to the song.
                let trackInfo = null;
                try {
                    const clipUrl = await _resolveViaMenuLink(node);
                    if (clipUrl) trackInfo = _parseAMHref(clipUrl);
                } catch (_) {}

                // Fallback: DOM walk (works on album/song detail pages with direct links).
                if (!trackInfo) trackInfo = resolveTrackInfo(_ctxTarget);

                document.body.click(); // close menu (may already be closed by Copy Link click)
                if (trackInfo) startDownload(trackInfo);
            }, true);

            const target = _ctxTarget;
            const inner = new MutationObserver(() => {
                injectMenuIcons(node.querySelector('.contextual-menu'));
                clampSubmenus(node);
                setupSubmenuHover(node);
                syncStationItem(node, target);
            });
            inner.observe(node, { childList: true, subtree: true });
            _menuObservers.set(node, inner);
            // Initial injection — buttons may not be in DOM yet; retry once after paint.
            setTimeout(() => {
                injectMenuIcons(node.querySelector('.contextual-menu'));
                setupSubmenuHover(node);
                syncStationItem(node, target);
            }, 80);
        }
        for (const node of m.removedNodes) {
            if (node.nodeType !== 1 || node.tagName !== 'AMP-CONTEXTUAL-MENU') continue;
            const obs = _menuObservers.get(node);
            if (obs) { obs.disconnect(); _menuObservers.delete(node); }
        }
    }
}).observe(document.body, { childList: true });
