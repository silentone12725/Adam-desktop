// App-level IPC: restart, sign-in state (drives theme mode) and opening a vetted external link.
//
// main.mjs registers all three after it installs its sender-origin guard around ipcMain.handle/on, so
// only the Apple Music window can send them.
import { app, ipcMain, shell } from 'electron/main';

export function registerAppRestartIpc() {
    ipcMain.on('app:restart', () => { app.relaunch(); app.quit(); });
}

export function registerAppAuthStateIpc(deps) {
    const { loadPrefs, savePrefs, applyThemeMode, getSignedIn, setSignedIn } = deps;
    ipcMain.on('app:auth-state', (_e, signedIn) => {
        const on = signedIn === true;
        if (on === getSignedIn()) return;
        setSignedIn(on);
        const p = loadPrefs();
        p.signedIn = on;
        savePrefs(p);
        applyThemeMode();
    });
}

export function registerAppOpenExternalIpc() {
    // Open a vetted external link (settings help links) in the system browser.
    // At most one a second: a page must not be able to flood the browser with tabs.
    let last = -Infinity;
    ipcMain.on('app:open-external', (_, url) => {
        if (typeof url !== 'string' || url.length > 2048 || !/^https:\/\//.test(url)) return;
        let u;
        try { u = new URL(url); } catch { return; }
        if (u.username || u.password || performance.now() - last < 1000) return;
        last = performance.now();
        shell.openExternal(url);
    });
}
