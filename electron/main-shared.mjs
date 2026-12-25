// Page state that more than one module reassigns (an imported `let` cannot be assigned).
export const shared = {
    _storeDirty: false,
    _storeFlushTimer: null,
    win: null,
    tray: null,
    winIntegration: null, // Windows only: SMTC, taskbar buttons, jump list, login item
    _startHidden: undefined, // cleared once the window is shown on purpose (tray, second launch, link)
    isQuitting: false,
    _reloadEngineOnPause: false,
    // KDE X11 gets native compositor blur via _KDE_NET_WM_BLUR_BEHIND_REGION atom.
    // KDE Wayland: forcing ozone-platform=x11 crashes the GPU process (Mesa Wayland
    // drivers don't support GLX over XWayland). Use CSS dark-tint fallback instead.

    // ── Software compositing blur fallback ───────────────────────────────────────
    // Used on X11 or Wayland compositors that don't support blur-behind (GNOME/Sway).
    // Captures a desktop screenshot, sends it to the renderer as a blurred CSS background.
    // KDE is excluded: we use the native _KDE_NET_WM_BLUR_BEHIND_REGION atom instead.
    _useSoftBlur: undefined,
    _bgTimer: null,
    _signedIn: undefined,
    // ── MPRIS2 media integration ─────────────────────────────────────────────────
    // Exposes Now Playing info to the system (taskbars, media keys, GNOME shell,
    // KDE Connect, etc.) via the org.mpris.MediaPlayer2 D-Bus interface.
    mprisPlayer: null,
    _mprisRetryTimer: null,
};
