// App-level IPC: restart, sign-in state (drives theme mode) and opening a vetted external link.
//
// app:restart and app:auth-state are registered before main.mjs installs its sender-origin guard
// around ipcMain.handle/on (so, like in main.mjs, they run unwrapped); app:open-external is
// registered after it (wrapped, restricted to the Apple Music window). Each is exported and called
// separately so main.mjs can preserve that exact boundary.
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
    ipcMain.on('app:open-external', (_, url) => {
        if (typeof url === 'string' && /^https:\/\//.test(url)) shell.openExternal(url);
    });
}
