import { test } from 'node:test';
import assert from 'node:assert/strict';
import { sanitize, SanitizeError, MAX_LINE_BYTES, MAX_TOTAL_BYTES } from '../sanitize.mjs';

const ident = { homeDir: '/home/daksh', userName: 'daksh' };
const clean = (s, o = ident) => sanitize(s, o).text;

// Secrets that must not survive, one case per past or plausible leak.
const MUST_REDACT = [
    ['bearer header', 'Authorization: Bearer abc123def456ghi', 'abc123def456ghi'],
    ['bearer bare', 'sent Bearer abc123def456ghi to api', 'abc123def456ghi'],
    ['cookie', 'Cookie: sid=SECRETSID; other=SECRETOTHER', 'SECRETSID'],
    ['set-cookie', 'Set-Cookie: sid=SECRETSID; Path=/', 'SECRETSID'],
    ['media-user-token query', 'GET /v1/me?media-user-token=AbCdEf123456&l=en', 'AbCdEf123456'],
    ['MUSIC_TOKEN', 'MUSIC_TOKEN=tok_9f8e7d6c5b4a', 'tok_9f8e7d6c5b4a'],
    ['idmsAuthToken', 'idmsAuthToken: 0123abcdSECRET', '0123abcdSECRET'],
    ['x-apple header', 'X-Apple-I-MD-M: ZmFrZW1kbQ+value/with spaces', 'ZmFrZW1kbQ'],
    ['api_key', 'api_key=KEY-9999-aaaa', 'KEY-9999-aaaa'],
    ['sk=', 'url?sk=live_abcdef123', 'live_abcdef123'],
    ['password', 'password: hunter2hunter2', 'hunter2hunter2'],
    ['json nested', '{"idmsAuthToken":"NESTEDSECRET","a":1}', 'NESTEDSECRET'],
    ['json escaped', '{"body":"{\\"MUSIC_TOKEN\\":\\"ESCAPEDSECRET\\"}"}', 'ESCAPEDSECRET'],
    ['percent encoded', 'Authorization%3A%20Bearer%20PCTSECRET123', 'PCTSECRET123'],
    ['percent kv', 'q=media-user-token%3DPCTKV99999', 'PCTKV99999'],
    ['jwt', 'tok eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ4In0.sigsigsig', 'eyJhbGciOiJIUzI1NiJ9'],
    ['jwt after split bearer', 'er eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ4In0.sig', 'eyJhbGciOiJIUzI1NiJ9'],
    ['long mixed token', 'got AbCdEfGhIjKlMnOp1234567890XyZ back', 'AbCdEfGhIjKlMnOp1234567890XyZ'],
    ['email', 'user jane.doe+tag@example.co.uk logged in', 'jane.doe'],
    ['url credentials', 'https://alice:s3cret@host.example/x', 's3cret'],
    ['ipv4', 'peer 203.0.113.9 connected', '203.0.113.9'],
    ['private ipv4', 'peer 192.168.1.20', '192.168.1.20'],
    ['ipv6', 'peer 2001:db8::8a2e:370:7334', '8a2e:370'],
    ['ipv6 full', 'peer 2001:0db8:0000:0000:0000:ff00:0042:8329', 'ff00:0042'],
    ['ipv4-mapped', 'peer ::ffff:10.1.2.3', '10.1.2.3'],
    ['mac', 'wlan aa:bb:cc:dd:ee:01', 'aa:bb:cc:dd:ee:01'],
    ['labelled device id', 'android_id=0123456789abcdef', '0123456789abcdef'],
    ['labelled guid', 'guid: 123e4567-e89b-12d3-a456-426614174000', '123e4567'],
    ['home path', 'open /home/daksh/.config/adam/x', 'daksh'],
    ['other home path', 'open /home/bob/x', 'bob'],
    ['mac home', 'open /Users/carol/Library', 'carol'],
    ['windows path', 'C:\\Users\\Jöhn Smith\\AppData\\Roaming', 'Jöhn'],
    ['windows json path', '{"p":"C:\\\\Users\\\\日本語\\\\x"}', '日本語'],
    ['windows forward', 'C:/Users/dave/x', 'dave'],
    ['unc', '\\\\fileserver\\share\\docs\\a.txt', 'fileserver'],
    ['user name bare', 'logged in as daksh on tty', 'daksh'],
    ['private key', '-----BEGIN RSA PRIVATE KEY-----', 'PRIVATE KEY'],
    ['last.fm session key', 'lastfm_sk=0123456789abcdef', '0123456789abcdef'],
];

for (const [name, input, secret] of MUST_REDACT) {
    test(`redacts: ${name}`, () => {
        const out = clean(input);
        assert.ok(!out.includes(secret), `leaked ${JSON.stringify(secret)} in ${JSON.stringify(out)}`);
    });
}

// Harmless text that must survive unchanged.
const MUST_KEEP = [
    '16-hex job id 0123456789abcdef',
    'loopback 127.0.0.1 and ::1 and 0.0.0.0',
    'version 6.5.2.1586 build 7',
    'time 12:34:56 and 2026-11-13T12:34:56.789Z',
    'token len=12 tokenLen=5 token: null',
    'path /usr/lib/AbCdEfGhIjKlMnOpQrStUvWx12345678/x',
    'sha 3f786850e387550fdab836ed7e6dc881de23001b',
    'engine listening on 127.0.0.1:20025',
    '[engine] playback started id=abc',
    'std::string and Cache::add',
    'skip: natural track end',
    'skipped:\nnext line stays',
];
for (const input of MUST_KEEP) {
    test(`keeps: ${input}`, () => assert.equal(clean(input), input));
}

test('regression: the redaction keeps the surrounding structure', () => {
    assert.equal(clean('GET /x?media-user-token=SEC&l=en'), 'GET /x?media-user-token=[REDACTED:secret]&l=en');
    assert.equal(clean('open /home/daksh/a'), 'open ~/a');
});

test('counts redactions per kind', () => {
    const r = sanitize('a@b.com c@d.org Bearer abcdef123456', ident);
    assert.equal(r.counts.email, 2);
    assert.equal(r.counts.bearer, 1);
    assert.equal(r.redactions, 3);
});

test('ANSI colours and control characters are stripped, CRLF normalised', () => {
    assert.equal(clean('\x1b[31mred\x1b[0m\x00x\r\ny'), 'redx\ny');
});

test('idempotent over the whole corpus', () => {
    const corpus = MUST_REDACT.map((c) => c[1]).concat(MUST_KEEP).join('\n');
    const once = clean(corpus);
    assert.equal(clean(once), once);
    assert.equal(sanitize(once, ident).redactions, 0);
});

test('credential split across console arguments (joined by util.format) is caught', () => {
    assert.ok(!clean('Authorization: Bearer ' + 'SPLITSECRET12345').includes('SPLITSECRET12345'));
    assert.ok(!clean('Bearer SPLITSECRET12345').includes('SPLITSECRET12345'));
});

test('multiline: the value on the line after the name is redacted', () => {
    const out = clean('Authorization:\n   Bearer VALUEONNEXTLINE\npassword:\nhunter2');
    assert.ok(!out.includes('VALUEONNEXTLINE') && !out.includes('hunter2'), out);
});

test('multiline: header continuation lines are redacted', () => {
    const out = clean('Cookie: a=1;\n  b=CONTSECRET;\n  c=CONTSECRET2\nnext line');
    assert.ok(!out.includes('CONTSECRET'), out);
    assert.ok(out.endsWith('next line'));
});

test('documented limit: a credential split across two records is only caught by shape rules', () => {
    // Two independent records cannot be reassembled: the keyword is in one, the value in the other.
    const a = clean('Authorization: Bearer'), b = clean('plainwordvalue1234');
    assert.equal(b, 'plainwordvalue1234'); // no shape, no keyword: survives, by design
    assert.equal(a, 'Authorization: [REDACTED:header]');
    // A token with a recognisable shape is caught on its own.
    assert.ok(!clean('AbCdEfGhIjKlMnOp1234567890XyZ').includes('AbCdEfGhIjKlMnOp'));
    assert.ok(!clean('eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ4In0.sig').includes('eyJhbGci'));
});

test('a line over the per-line cap is dropped whole, never cut', () => {
    const big = 'token=' + 'A'.repeat(MAX_LINE_BYTES + 10);
    const out = clean(`before\n${big}\nafter`);
    assert.match(out, /^before\n\[line dropped, \d+ bytes\]\nafter$/);
});

test('total cap keeps the newest complete lines and marks the omission', () => {
    const line = 'x'.repeat(1000);
    const input = Array.from({ length: 2000 }, (_, i) => `${i} ${line}`).join('\n');
    const out = clean(input);
    assert.ok(Buffer.byteLength(out) <= MAX_TOTAL_BYTES);
    assert.match(out, /^\[\d+ earlier lines omitted\]\n/);
    assert.ok(out.endsWith(`1999 ${line}`));
    assert.equal(clean(out), out);
});

test('fails closed: non-string input and internal failures throw SanitizeError', () => {
    assert.throws(() => sanitize(null), SanitizeError);
    assert.throws(() => sanitize({}), SanitizeError);
    assert.throws(() => sanitize('x', { homeDir: { toLowerCase() { throw new Error('boom'); } } }), SanitizeError);
});

// Pathological input must finish within a fixed budget: this is the linear-time guarantee.
const BUDGET_MS = 3000;
const PATHOLOGICAL = {
    'long run of one char': 'a'.repeat(60000),
    'equals': '='.repeat(60000),
    'repeated token=': 'token='.repeat(10000),
    'repeated separators': ':='.repeat(30000),
    'colons': ':'.repeat(60000),
    'hex groups': 'a:'.repeat(30000),
    'ipv4-ish': '1.'.repeat(30000),
    'at signs': '@'.repeat(60000),
    'local parts': 'a.'.repeat(30000) + '@',
    'backslashes': '\\'.repeat(60000),
    'unc-ish': '\\\\a'.repeat(15000),
    'path-ish': '/home/'.repeat(10000),
    'jwt prefix': 'eyJ'.repeat(20000),
    'percent': '%3A%20'.repeat(10000),
    'spaces': ' '.repeat(60000),
    'dash run': '-'.repeat(60000),
    'cookie x-apple': 'x-apple-'.repeat(7000),
    'pem': '-----BEGIN '.repeat(5000),
};
for (const [name, input] of Object.entries(PATHOLOGICAL)) {
    test(`bounded execution: ${name}`, () => {
        const t0 = performance.now();
        sanitize(input, ident);
        const ms = performance.now() - t0;
        assert.ok(ms < BUDGET_MS, `${ms.toFixed(0)} ms`);
    });
}

test('bounded execution: a full 1 MB of mixed lines', () => {
    const lines = Object.values(PATHOLOGICAL).map((l) => l.slice(0, 8000));
    const input = Array.from({ length: 40 }, () => lines.join('\n')).join('\n');
    const t0 = performance.now();
    sanitize(input, ident);
    assert.ok(performance.now() - t0 < BUDGET_MS * 3);
});
