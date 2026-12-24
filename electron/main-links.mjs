// Deep links and the single-instance lock.
import { default as path } from 'path';
import { parseLink, isLinkArg, playsOnOpen, intentPageUrl, storefrontOf, withStorefront } from './deeplink.mjs';
import { purgeTargets, purgeUserData } from './purge.mjs';
import { runCleanupThrottled, cleanupCache } from './config-cleanup.mjs';
import { app, dialog, CONFIG_DIR } from './main-env.mjs';
import { linkSchemes, startup } from './main-flags.mjs';
import { _navigationAllowed } from './main-ipc.mjs';
import { shared } from './main-shared.mjs';

// ── Deep link handling ────────────────────────────────────────────────────────
// Links arrive as adam://…, music://… and the other Apple Music schemes the user opted into
// (Settings → Links), or as music.apple.com URLs passed on the command line. deeplink.mjs
// turns them into either a play/open intent for the page or a music.apple.com page to load.
const _UNSUPPORTED_LINK_TEXT = {
    podcast: ['Podcast subscriptions are not supported', 'Adam is an Apple Music client and cannot subscribe to podcast feeds (itpc:// links).'],
    daap:    ['Shared iTunes libraries are not supported', 'Adam cannot connect to iTunes library shares (daap:// links).'],
};

export function _dispatchDeepLink(raw) {
    const link = parseLink(raw);
    if (!link) return;
    console.log('[Adam] deep link:', link);
    if (shared.win) {
        if (shared.win.isMinimized()) shared.win.restore();
        shared.win.show();
        shared.win.focus();
    }
    if (link.kind === 'intent') {
        // Playing needs a signed-in account and only adam://play and adam://<type>/<id> ask for it; any other link
        // opens the item's page.
        if (shared._signedIn && playsOnOpen(raw)) shared.win?.webContents.send('adam:open', link.intent);
        else if (shared.win) {
            const page = intentPageUrl(link.intent, storefrontOf(shared.win.webContents.getURL()));
            if (_navigationAllowed(page)) shared.win.loadURL(page);
        }
    } else if (link.kind === 'navigate') {
        // A link that named no country keeps the one the window is on, so Apple does not offer to switch country.
        const url = link.storefrontDefaulted && shared.win ? withStorefront(link.url, storefrontOf(shared.win.webContents.getURL())) : link.url;
        if (shared.win && _navigationAllowed(url)) shared.win.loadURL(url);
    } else if (link.kind === 'unsupported') {
        const [title, detail] = _UNSUPPORTED_LINK_TEXT[link.reason] || ['This link is not supported', `Adam cannot open ${link.scheme}:// links.`];
        dialog.showMessageBox(shared.win && !shared.win.isDestroyed() ? shared.win : undefined, { type: 'info', title: 'Adam', message: title, detail });
    }
}

export let _gotLock;

// Load-time statements, run by engine-playback.js in their original order.
export function initLinks() {
    // Register the custom adam:// URI scheme so `xdg-open adam://song/123` opens Adam. The optional Apple
    // Music schemes are registered separately, per the user's choices (linkSchemes below).
    if (process.defaultApp && process.argv[1]) app.setAsDefaultProtocolClient('adam', process.execPath, [path.resolve(process.argv[1])]);
    else app.setAsDefaultProtocolClient('adam');

    // `adam --purge-data`: switch off launch at login and the claimed link types, then delete every folder Adam keeps for
    // this user (purge.mjs). Refused while Adam is running, since its files are in use.
    if (process.argv.includes('--purge-data')) {
        if (!app.requestSingleInstanceLock()) {
            console.error('Adam is running. Close it, then run this again.');
            app.exit(1);
        } else {
            try { startup.set('launchAtLogin', false); } catch (e) { console.warn('[Adam] launch at login not switched off:', e.message); }
            try { for (const s of linkSchemes.selection()) linkSchemes.set(s, false); } catch (e) { console.warn('[Adam] link types not released:', e.message); }
            const removed = purgeUserData(purgeTargets());
            console.log(removed.length ? `Removed:\n${removed.map((d) => '  ' + d).join('\n')}` : 'Nothing to remove.');
            app.exit(0);
        }
    }

    // Single-instance lock: if a second instance opens (e.g. user clicked a link
    // while Adam is already running), forward the URL to the existing instance.
    _gotLock = app.requestSingleInstanceLock();

    if (!_gotLock) {
        // This is the second instance — it will exit immediately. The first instance
        // handles the URL via the second-instance event below.
        app.quit();
    }

    if (_gotLock) {
        // Housekeeping before Chromium opens its caches: remove what earlier versions left behind and keep
        // regenerable data inside its budget. Throttled to once a day; never fatal.
        try {
            const r = runCleanupThrottled(CONFIG_DIR, { log: (m) => console.log('[Adam cleanup]', m) });
            if (r) cleanupCache(path.join(app.getPath('cache'), 'adam'), { log: (m) => console.log('[Adam cleanup]', m) });
            if (r && r.removed) console.log(`[Adam cleanup] freed ${(r.bytes / 1048576).toFixed(1)} MB (${r.removed} items)`);
        } catch (e) { console.warn('[Adam cleanup] skipped:', e.message); }
    }

    app.on('second-instance', (_e, argv) => {
        if (shared.winIntegration?.handleArgv(argv)) return; // jump-list transport command
        // Another autostart launch (--hidden) is not a request to show the window, only a duplicate to ignore.
        if (argv.includes('--hidden') && !argv.some(isLinkArg)) return;
        // The clicked link is one of the arguments (xdg-open and the OS pass it on the command line).
        const url = argv.find(isLinkArg);
        if (url) _dispatchDeepLink(url);
        else if (shared.win) { if (shared.win.isMinimized()) shared.win.restore(); if (!shared.win.isVisible()) shared.win.show(); shared.win.focus(); } // show: it may have been started hidden
    });
}
