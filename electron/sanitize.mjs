// Redacts credentials, account details and local identity from log text. Pure: text in, text and counts out.
//
// This is the backstop, not the primary defence (log statements print lengths, never values; see
// test/no-secret-logging.test.mjs). It runs at write time on every complete record and again, independently,
// over the whole window when a report is built. It fails closed: anything unexpected throws SanitizeError and
// the caller must refuse to write or export.
//
// Bounded execution. Every pattern is linear: no nested quantifiers, no backreferences, only one-character
// lookbehinds, bounded repetition wherever a prefix is optional. Lines over MAX_LINE_BYTES are dropped whole
// (never cut, so no token fragment survives), and input over MAX_TOTAL_BYTES keeps its newest complete lines.
//
// Idempotent: every placeholder starts with "[REDACTED" and every rule leaves such a value alone; sanitize also
// repeats until the text stops changing and throws if it does not settle.

export const MAX_LINE_BYTES = 64 * 1024;
export const MAX_TOTAL_BYTES = 1024 * 1024;
const MAX_PASSES = 4;

export class SanitizeError extends Error {
    constructor(message, cause) {
        super(message);
        this.name = 'SanitizeError';
        if (cause) this.cause = cause;
    }
}

const PLACEHOLDER = '[REDACTED';
const red = (kind) => `${PLACEHOLDER}:${kind}]`;
const isRedacted = (s) => s.startsWith(PLACEHOLDER);

// Separator between a name and its value, in plain, JSON ("k":"v"), JSON-escaped (\"k\":\"v\") and
// percent-encoded (k%3Dv, Authorization%3A%20Bearer) forms.
const SEP = String.raw`\\*["']?\s*(?:=>|[:=]|%3[AaDd])(?:\s|%20|\+)*\\*["']?`;

// Values that carry no secret.
const HARMLESS = /^(?:null|undefined|true|false|none|nil|empty|present|absent|missing|ok|set|unset|n\/a)$/i;
// Keys that report a property of a secret (a length, a flag), not the secret.
const PROPERTY_KEY = /(?:len|length|count|size|bytes|present|set|ok|type|status|state|expires\w*|ttl|age)$/i;

// 1. Whole-header rules: the value runs to the end of the line.
const HEADER = new RegExp(String.raw`(?<![\w-])(set-cookie|cookie|proxy-authorization|authorization|x-apple-[\w-]+)(${SEP})(\S[^\n]*)`, 'gi');
// A header whose value starts on the next line, or that ends the line with a separator.
const HEADER_EOL = new RegExp(String.raw`(?<![\w-])(?:set-cookie|cookie|proxy-authorization|authorization|x-apple-[\w-]+)${SEP}\s*$`, 'i');

// 2. name=value, for names that hold secrets.
const KV = new RegExp(String.raw`(?<![\w-])((?:[\w-]{0,24}?(?:token|secret|passw(?:or)?d|api[_-]?key|credentials?|session[_-]?id)|(?:[\w-]{0,24}?[_-])?sk(?![a-z])|idms[\w]*)[\w-]{0,24})(${SEP})([^\s"'\\,;&}\])]+)`, 'gi');
const KV_EOL = new RegExp(String.raw`(?<![\w-])(?:[\w-]{0,24}?(?:token|secret|passw(?:or)?d|api[_-]?key|credentials?|session[_-]?id)|(?:[\w-]{0,24}?[_-])?sk(?![a-z])|idms[\w]*)[\w-]{0,24}${SEP}\s*$`, 'i');

// 3. Device identifiers are only secret when labelled: bare 16-hex job and track IDs are kept.
const LABELLED_ID = new RegExp(String.raw`(?<![\w-])((?:android|device|adi|guid|udid)[\w-]{0,20})(${SEP})([0-9a-fA-F-]{16,})(?![\w])`, 'gi');

// 4. Token shapes: these do not depend on a keyword being in the same record.
const BEARER = /\bBearer\s+([A-Za-z0-9._~+/=-]{6,})/gi;
const JWT = /eyJ[A-Za-z0-9_-]{8,}(?:\.[A-Za-z0-9_-]+){0,2}/g;
const LONG_RUN = /(?<![A-Za-z0-9_+=-])[A-Za-z0-9_+=-]{24,}/g;
const URL_CREDS = /(:\/\/)[^/\s:@]+:[^/\s@]+@/g;
const PEM = /-----BEGIN [A-Z ]{0,30}PRIVATE KEY-----/g;

// 5. Paths. Names may contain spaces and any Unicode letters.
const WIN_USER = /([A-Za-z]:[\\/]+Users[\\/]+)[^\\/\r\n"'<>|?*:]{1,64}/gi;
const POSIX_USER = /(\/(?:home|Users)\/)[^/\s<>"'`:]{1,64}/g;
const UNC = /(?<![\\\w])\\{2,4}(?!\?)[A-Za-z0-9.$_-]{1,255}\\{1,2}[^\s"'<>|]{1,255}/g;

// 6. Network identifiers.
const MAC = /(?<![\w:-])(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}(?![\w:-])/g;
const H = '[0-9A-Fa-f]{1,4}';
const IPV6_FULL = new RegExp(String.raw`(?<![\w:.])(?:${H}:){7}${H}(?![\w:.])`, 'g');
const IPV6_GAP = new RegExp(String.raw`(?<![\w:.])(?:(?:${H}:){1,7}:(?:${H}(?::${H}){0,6})?|:(?::${H}){1,7})(?![\w:.])`, 'g');
const IPV4 = /(?<![\w.])(?:\d{1,3}\.){3}\d{1,3}(?!\.?\w)/g;

const ANSI = /\x1b\[[0-9;?]*[ -/]*[@-~]/g; // eslint-disable-line no-control-regex
const CONTROL = /[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/g; // eslint-disable-line no-control-regex

function isLoopbackV4(ip) {
    const p = ip.split('.').map(Number);
    if (p.some((n) => n > 255)) return true; // a version number, not an address
    return p[0] === 127 || (p[0] === 0 && p[1] === 0 && p[2] === 0 && p[3] === 0);
}

function longRunIsSecret(run, before, after) {
    if (before === '/' || before === '\\' || after === '/' || after === '\\') return false; // path segment
    let classes = 0;
    if (/[a-z]/.test(run)) classes++;
    if (/[A-Z]/.test(run)) classes++;
    if (/\d/.test(run)) classes++;
    if (/[_+=-]/.test(run)) classes++;
    return classes >= 3;
}

// Replaces literal occurrences, ignoring case. Linear: one indexOf walk.
function replaceLiteral(line, needle, replacement) {
    if (!needle || needle.length < 3) return [line, 0];
    const lower = line.toLowerCase();
    const n = needle.toLowerCase();
    let at = lower.indexOf(n);
    if (at < 0) return [line, 0];
    let out = '', last = 0, count = 0;
    while (at >= 0) {
        // A user name only counts as a whole word; a home directory is matched wherever it starts.
        out += line.slice(last, at) + replacement;
        last = at + n.length;
        count++;
        at = lower.indexOf(n, last);
    }
    return [out + line.slice(last), count];
}

const isWordChar = (c) => c !== undefined && /[\p{L}\p{N}_]/u.test(c);

function replaceUserName(line, name, replacement) {
    if (!name || name.length < 3) return [line, 0];
    const lower = line.toLowerCase();
    const n = name.toLowerCase();
    let at = lower.indexOf(n);
    if (at < 0) return [line, 0];
    let out = '', last = 0, count = 0;
    while (at >= 0) {
        const end = at + n.length;
        if (!isWordChar(line[at - 1]) && !isWordChar(line[end])) {
            out += line.slice(last, at) + replacement;
            last = end;
            count++;
        }
        at = lower.indexOf(n, end);
    }
    return [out + line.slice(last), count];
}

// Email addresses without a regex that could rescan a long run of local-part characters.
const LOCAL = /[A-Za-z0-9._%+-]/;
const DOMAIN = /[A-Za-z0-9.-]/;
function redactEmails(line, bump) {
    let at = line.indexOf('@');
    if (at < 0) return line;
    let out = '', last = 0;
    while (at >= 0) {
        let s = at;
        while (s > last && at - s < 64 && LOCAL.test(line[s - 1])) s--;
        let e = at + 1;
        while (e < line.length && e - at < 256 && DOMAIN.test(line[e])) e++;
        let domain = line.slice(at + 1, e).replace(/[.-]+$/, '');
        if (s < at && /^[A-Za-z0-9.-]+\.[A-Za-z]{2,}$/.test(domain) && !domain.includes('..')) {
            out += line.slice(last, s) + red('email');
            last = at + 1 + domain.length;
            bump('email');
            at = line.indexOf('@', last);
        } else {
            at = line.indexOf('@', at + 1);
        }
    }
    return out + line.slice(last);
}

function sanitizeLines(lines, ident, bump) {
    const out = [];
    let pending = false; // the previous line ended with "name:" and the value is on this one
    let inHeader = false; // the previous line was a secret header; indented lines continue it
    for (let line of lines) {
        if (pending && line.trim() !== '') {
            pending = false;
            out.push(line.startsWith(PLACEHOLDER) ? line : red('secret'));
            bump('secret');
            continue;
        }
        if (inHeader && /^[ \t]+\S/.test(line)) {
            out.push(isRedacted(line.trim()) ? line : red('header'));
            bump('header');
            continue;
        }
        inHeader = false;

        line = line.replace(HEADER, (m, name, sep, value) => {
            if (isRedacted(value)) { inHeader = true; return m; }
            inHeader = true;
            bump('header');
            return `${name}${sep}${red('header')}`;
        });
        if (HEADER_EOL.test(line) || KV_EOL.test(line)) pending = true;

        line = line.replace(KV, (m, key, sep, value) => {
            if (isRedacted(value) || HARMLESS.test(value) || PROPERTY_KEY.test(key)) return m;
            bump('secret');
            return `${key}${sep}${red('secret')}`;
        });
        line = line.replace(LABELLED_ID, (m, key, sep) => { bump('device-id'); return `${key}${sep}${red('device-id')}`; });
        line = line.replace(URL_CREDS, (m, scheme) => { if (m.startsWith(`${scheme}${PLACEHOLDER}`)) return m; bump('url-credentials'); return `${scheme}${red('credentials')}@`; });
        line = line.replace(PEM, () => { bump('private-key'); return red('private-key'); });
        line = line.replace(BEARER, () => { bump('bearer'); return `Bearer ${red('bearer')}`; });
        line = line.replace(JWT, () => { bump('jwt'); return red('jwt'); });
        line = line.replace(LONG_RUN, (m, offset, str) => {
            if (!longRunIsSecret(m, str[offset - 1], str[offset + m.length])) return m;
            bump('token');
            return red('token');
        });

        // Local identity: the exact home directory first, then the generic shapes, then the bare user name.
        let n;
        [line, n] = replaceLiteral(line, ident.homeDir, '~'); if (n) bump('path', n);
        line = line.replace(WIN_USER, (m, pre) => { bump('path'); return `${pre}<user>`; });
        line = line.replace(POSIX_USER, (m, pre) => { bump('path'); return `${pre}<user>`; });
        line = line.replace(UNC, () => { bump('path'); return '\\\\<unc>'; });
        [line, n] = replaceUserName(line, ident.userName, '<user>'); if (n) bump('path', n);

        line = redactEmails(line, bump);
        line = line.replace(MAC, () => { bump('mac'); return red('mac'); });
        line = line.replace(IPV6_FULL, () => { bump('ip'); return red('ip'); });
        line = line.replace(IPV6_GAP, (m) => {
            if (m === '::1' || m === '::') return m;
            bump('ip');
            return red('ip');
        });
        line = line.replace(IPV4, (m) => {
            if (isLoopbackV4(m)) return m;
            bump('ip');
            return red('ip');
        });
        out.push(line);
    }
    return out;
}

const byteLength = (s) => Buffer.byteLength(s, 'utf8');

// Keeps the newest complete lines whose total stays within maxBytes, with a marker line for what was dropped.
function capTotal(lines, maxBytes) {
    let total = 0;
    for (const l of lines) total += byteLength(l) + 1;
    if (total <= maxBytes) return lines;
    let keep = 0, used = 64; // room for the marker
    for (let i = lines.length - 1; i >= 0; i--) {
        const b = byteLength(lines[i]) + 1;
        if (used + b > maxBytes) break;
        used += b;
        keep++;
    }
    const omitted = lines.length - keep;
    return [`[${omitted} earlier lines omitted]`, ...lines.slice(lines.length - keep)];
}

function onePass(text, opts, counts) {
    const bump = (kind, n = 1) => { counts[kind] = (counts[kind] || 0) + n; };
    let lines = text.replace(/\r\n?/g, '\n').replace(ANSI, '').replace(CONTROL, '').split('\n');
    lines = capTotal(lines, opts.maxTotalBytes);
    lines = lines.map((l) => {
        if (l.length > MAX_LINE_BYTES / 3 && byteLength(l) > opts.maxLineBytes) {
            counts.droppedLines = (counts.droppedLines || 0) + 1;
            return `[line dropped, ${byteLength(l)} bytes]`;
        }
        return l;
    });
    const sanitized = sanitizeLines(lines, opts.ident, bump).join('\n');
    return capTotal(sanitized.split('\n'), opts.maxTotalBytes).join('\n');
}

/**
 * @param {string} input
 * @param {{homeDir?: string, userName?: string, maxLineBytes?: number, maxTotalBytes?: number}} [options]
 * @returns {{text: string, redactions: number, counts: Record<string, number>}}
 * @throws {SanitizeError} on non-string input, an internal failure, or output that does not settle.
 */
export function sanitize(input, options = {}) {
    if (typeof input !== 'string') throw new SanitizeError('sanitize expects a string');
    const opts = {
        ident: { homeDir: options.homeDir || '', userName: options.userName || '' },
        maxLineBytes: options.maxLineBytes ?? MAX_LINE_BYTES,
        maxTotalBytes: options.maxTotalBytes ?? MAX_TOTAL_BYTES,
    };
    try {
        const counts = {};
        let text = onePass(input, opts, counts);
        for (let i = 1; ; i++) {
            const next = onePass(text, opts, {});
            if (next === text) break;
            if (i >= MAX_PASSES) throw new SanitizeError('sanitizer output did not settle');
            text = next;
        }
        const { droppedLines: _d, ...kinds } = counts;
        let redactions = 0;
        for (const n of Object.values(kinds)) redactions += n;
        return { text, redactions, counts };
    } catch (e) {
        if (e instanceof SanitizeError) throw e;
        throw new SanitizeError('sanitizer failed', e);
    }
}
