// Wires MusicKit's own authorizationStatusDidChange to the main process (adamBridge.authState)
// and the page's theme-mode attribute. Takes mk as a parameter — no shared state of its own.
// (Distinct from engine/auth.js, which derives pure status/quality values from the DRM snapshot.)
export function _authStateSetup(mk) {
    const report = async () => {
        const signedIn = mk.authorizationStatus === 3;
        window.adamBridge?.authState?.(signedIn);
        // The body's mode stamp selects the mode-specific blur styling; keep it in step.
        let mode = 'blur';
        if (signedIn) {
            try { mode = (await window.adamBridge?.getPrefs?.())?.themeMode || 'accent'; } catch (_) { mode = 'accent'; }
        }
        document.body?.setAttribute('data-adam-mode', mode);
    };
    report();
    mk.addEventListener('authorizationStatusDidChange', report);
}
