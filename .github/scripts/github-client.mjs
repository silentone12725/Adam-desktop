// A small GitHub REST client over the `gh` CLI (authenticated by GH_TOKEN). It never passes untrusted text through a
// shell: every call is an argument vector. Pagination is explicit so that a failed page is reported, never ignored.
import { execFileSync } from 'node:child_process';

// A failure that says nothing about our request: the network, GitHub's own errors, a rate limit. Retrying may succeed, and when
// it does not, a person can do nothing about it (the 3-hourly run reconciles everything again), so it must not look like a bug.
export function isTransient(status, message = '') {
    if (status === 0) return /timed? ?out|ETIMEDOUT|ECONN|EAI_AGAIN|ENETUNREACH|network|socket|TLS|handshake|reset by peer|connection|unexpected EOF|temporar/i.test(message);
    if (status === 408 || status === 429 || (status >= 500 && status <= 599)) return true;
    return status === 403 && /rate limit|abuse|secondary|retry/i.test(message);
}

const sleepMs = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);

export function createClient({ repo, run = execFileSync, env = process.env, sleep = sleepMs, attempts = 3 } = {}) {
    // How the calls that finally failed split up: the CLIs exit 0 (with a warning) when every failure was transient.
    const stats = { transient: 0, permanent: 0 };

    function call(method, path, body) {
        const args = ['api', '-X', method, `repos/${repo}${path}`];
        let input;
        if (body !== undefined) { args.push('--input', '-'); input = JSON.stringify(body); }
        let last;
        for (let attempt = 1; attempt <= attempts; attempt++) {
            try {
                const out = run('gh', args, { encoding: 'utf8', input, env, maxBuffer: 128 * 1024 * 1024, stdio: ['pipe', 'pipe', 'pipe'] });
                return { ok: true, status: 200, data: out ? JSON.parse(out) : null };
            } catch (e) {
                const text = String(e.stderr ?? e.message);
                const m = /HTTP (\d{3})/.exec(text);
                const status = m ? Number(m[1]) : 0;
                last = { ok: false, status, error: text.trim().slice(0, 300), transient: isTransient(status, text) };
                if (!last.transient || attempt === attempts) break;
                sleep(attempt * 5000);
            }
        }
        stats[last.transient ? 'transient' : 'permanent']++;
        return last;
    }

    // -> { items, complete }. complete is false if any page failed; callers must then abort without mutating.
    function paginate(path) {
        const items = [];
        const sep = path.includes('?') ? '&' : '?';
        for (let page = 1; page <= 1000; page++) {
            const r = call('GET', `${path}${sep}per_page=100&page=${page}`);
            if (!r.ok) return { items, complete: false, error: `${path}: ${r.error || r.status}` };
            const list = Array.isArray(r.data) ? r.data : (r.data?.items ?? []);
            items.push(...list);
            if (list.length < 100) return { items, complete: true };
        }
        return { items, complete: false, error: `${path}: more than 1000 pages` };
    }

    return {
        repo,
        stats,
        // True when something failed and nothing but transient errors were behind it.
        onlyTransientFailures: () => stats.transient > 0 && stats.permanent === 0,
        get: (path) => call('GET', path),
        paginate,
        post: (path, body) => call('POST', path, body),
        patch: (path, body) => call('PATCH', path, body),
        delete: (path) => call('DELETE', path),
    };
}
