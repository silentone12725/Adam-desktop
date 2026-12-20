// The built-in theme. Palettes are fixed colour sets, never derived from an accent colour (neither
// the system's nor a picked one): derived palettes tinted the whole interface.
export const DEFAULT_PRESET = 'Apple Music';

export const BUILTIN_PRESETS = {
    'Apple Music': () => ({
        accent:       '#fc3c44',
        // Where Apple's page uses its blue (sidebar icons, links): the pink of the app icon.
        tint:         '#fb5c74',
        appearance:   'dark',
        bgColor:      '#000000',
        navBg:        '#303030',
        navBorder:    '#3b3b3b',
        accentActive: 'hsla(358, 87%, 60%, 0.28)',
    }),
    // The blue the current Apple Music web UI tints its sidebar icons with (its --keyAccentColor, #5ac8f5).
    'New Blue': () => ({
        accent:       '#5ac8f5',
        appearance:   'dark',
        bgColor:      '#000000',
        navBg:        '#303030',
        navBorder:    '#3b3b3b',
        accentActive: 'hsla(198, 89%, 65%, 0.28)',
    }),
};

// The neutral colours of each appearance: page, sidebar and sidebar edge. A palette keeps its own accent and tint when the
// appearance changes; only these follow the appearance.
export const APPEARANCE_BASE = {
    dark:  { bgColor: '#000000', navBg: '#303030', navBorder: '#3b3b3b', accentActive: 'hsla(358, 87%, 60%, 0.28)' },
    light: { bgColor: '#f5f5f7', navBg: '#e9e9ed', navBorder: '#d2d2d7', accentActive: 'hsla(358, 87%, 55%, 0.16)' },
};

BUILTIN_PRESETS['Apple Music Light'] = () => ({
    accent:     '#fc3c44',
    tint:       '#fa243c',
    appearance: 'light',
    ...APPEARANCE_BASE.light,
});

export const defaultPalette = () => BUILTIN_PRESETS[DEFAULT_PRESET]();

// The saved choice ('system' | 'light' | 'dark', or none) and the system's dark/light setting give the appearance in use;
// with no choice the palette decides, as before.
export function resolveAppearance(pref, systemDark, palette) {
    if (pref === 'light' || pref === 'dark') return pref;
    if (pref === 'system') return systemDark ? 'dark' : 'light';
    // No saved choice: a palette that sets its own appearance keeps it, otherwise follow the system.
    if (palette?.appearance === 'light' || palette?.appearance === 'dark') return palette.appearance;
    return systemDark === false ? 'light' : 'dark';
}

// The palette as it should look in `appearance`: unchanged when it already is that appearance, otherwise with the neutral
// colours of that appearance and its own accent and tint.
export function paletteForAppearance(palette, appearance) {
    const own = palette?.appearance === 'light' ? 'light' : 'dark';
    if (own === appearance) return { ...palette, appearance };
    return { ...palette, ...APPEARANCE_BASE[appearance], appearance };
}

// Bump when saved theme data needs a one-time reset.
export const THEME_VERSION = 2;

// Earlier versions generated a palette from an accent colour on first run and saved it, so
// every existing profile holds one. Drop it once (user presets and the chosen mode are kept):
// the default Apple Music palette applies instead. Returns true when prefs changed.
export function migrateThemePrefs(prefs) {
    if (prefs.themeVersion === THEME_VERSION) return false;
    delete prefs.themePalette;
    delete prefs.themeAppearance;
    prefs.themeVersion = THEME_VERSION;
    return true;
}

const PALETTE_COLOR_KEYS = ['accent', 'tint', 'bgColor', 'navBg', 'navBorder', 'accentActive'];
// Colour syntax only: no quotes, semicolons, braces or backslashes, and only colour functions. url(),
// image-set(), element(), expression() and the like can make the window fetch or run something, so any
// function not in the list is refused. The theme:set-palette handler uses the same check.
const SAFE_COLOR = /^[#\w\s().,%/+-]{1,100}$/;
const COLOR_FUNCTIONS = new Set(['rgb', 'rgba', 'hsl', 'hsla', 'hwb', 'lab', 'lch', 'oklab', 'oklch', 'color', 'color-mix', 'calc']);
export function isSafeColor(v) {
    if (typeof v !== 'string' || !SAFE_COLOR.test(v) || !v.trim()) return false;
    for (const m of v.matchAll(/([a-zA-Z][\w-]*)\s*\(/g)) if (!COLOR_FUNCTIONS.has(m[1].toLowerCase())) return false;
    return true;
}

// Reduce an untrusted palette (imported file, old prefs) to known keys with string colour
// values. Anything else is dropped, so a hostile or corrupt preset cannot throw during
// theme application at startup or smuggle extra CSS. Returns null if nothing usable remains.
export function sanitizePalette(raw) {
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
    const out = {};
    for (const k of PALETTE_COLOR_KEYS) {
        const v = raw[k];
        if (isSafeColor(v)) out[k] = v.trim();
    }
    if (raw.appearance === 'light' || raw.appearance === 'dark') out.appearance = raw.appearance;
    return Object.keys(out).length ? out : null;
}

// Validate an imported preset file's contents. Returns { name, palette } or null.
export function sanitizePreset(raw) {
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
    const name = typeof raw.name === 'string' ? raw.name.trim() : '';
    if (!name || name.length > 64 || Object.hasOwn(BUILTIN_PRESETS, name)) return null;
    const palette = sanitizePalette(raw.palette);
    return palette ? { name, palette } : null;
}
