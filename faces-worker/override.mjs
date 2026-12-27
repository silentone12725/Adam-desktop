// The operator's override of an artist's face coordinates: a page on this machine where you draw the boxes yourself.
// It writes to the `overrides` table through your own Cloudflare login (`wrangler d1 execute`); the worker has no
// route that can. Run `node override.mjs` (add `--local` to try it on the local database), then open the address.
import { createServer } from 'node:http';
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { applePicture, clean } from './worker.js';

const run = promisify(execFile);
const HERE = dirname(fileURLToPath(import.meta.url));
const WHERE = process.argv.includes('--local') ? '--local' : '--remote';
const PORT = Number(process.env.PORT ?? 8790);

const quoted = (text) => `'${String(text).replaceAll("'", "''")}'`;
const keyOf = (url) => createHash('sha256').update(url).digest('hex');

async function sql(command) {
  const [cmd, first] = process.env.WRANGLER ? [process.env.WRANGLER, []] : ['npx', ['wrangler']];
  const { stdout } = await run(cmd, [...first, 'd1', 'execute', 'adam-faces', WHERE, '--yes', '--json', '--command', command],
    { cwd: HERE, maxBuffer: 1 << 22, env: { ...process.env, WRANGLER_SEND_METRICS: 'false' } });
  return JSON.parse(stdout.slice(stdout.indexOf('[')))[0].results;
}

// Apple's catalogue as its web player reads it, with the player's own public token.
let token;
async function catalogue(path) {
  const get = async (url, headers = {}) => {
    const r = await fetch(url, { headers: { 'user-agent': 'Mozilla/5.0', ...headers } });
    if (!r.ok) throw new Error(`Apple answered ${r.status}`);
    return r.text();
  };
  if (!token) {
    const page = await get('https://music.apple.com');
    const script = await get('https://music.apple.com' + /\/assets\/index~[^/"]+\.js/.exec(page)[0]);
    token = /eyJ[\w=-]+\.[\w=-]+\.[\w=-]+/.exec(script)[0];
  }
  return JSON.parse(await get('https://amp-api.music.apple.com' + path, { authorization: `Bearer ${token}`, origin: 'https://music.apple.com' }));
}

// The header picture at the address the app asks for it (`artist_page` and `art_url` in the native client).
async function artist(text) {
  const id = /(\d{3,})(?!.*\d{3})/.exec(text)?.[1];
  if (!id) throw new Error('Give an artist link or number');
  const store = /music\.apple\.com\/([a-z]{2})\//.exec(text)?.[1] ?? 'us';
  const a = (await catalogue(`/v1/catalog/${store}/artists/${id}?extend=editorialArtwork`)).data[0].attributes;
  const art = a.editorialArtwork?.centeredFullscreenBackground ?? a.editorialArtwork?.bannerUber ?? a.artwork;
  if (!art?.url) throw new Error(`${a.name} has no picture`);
  const url = art.url.replace('{w}x{h}', art.width > art.height ? '2880x1440' : '1920x1920').replace('{c}', 'bb').replace('{f}', 'jpg');
  const [row] = await sql(`SELECT payload, 1 AS own FROM overrides WHERE key = '${keyOf(url)}' UNION ALL SELECT payload, 0 FROM entries WHERE key = '${keyOf(url)}' LIMIT 1`);
  return { name: a.name, url, faces: row ? JSON.parse(row.payload).faces : null, own: Boolean(row?.own) };
}

const PAGE = `<!doctype html><meta charset="utf-8"><title>Face overrides</title>
<style>
  body { font: 14px system-ui; background: #111; color: #eee; margin: 24px }
  input { width: 420px } input, button { font: inherit; padding: 6px 10px }
  #stage { position: relative; display: inline-block; margin-top: 12px; user-select: none; cursor: crosshair }
  #stage img { max-width: 90vw; max-height: 75vh; display: block; pointer-events: none }
  .box { position: absolute; border: 2px solid #fc3c44; box-sizing: border-box }
</style>
<form id="find"><input id="q" placeholder="Artist link from music.apple.com" autofocus> <button>Open</button></form>
<p id="say">Drag to draw a box on each face. Click a box to remove it. Saving with no boxes means “no faces”.</p>
<button id="save" disabled>Save override</button> <button id="drop" disabled>Remove override</button><br>
<div id="stage"><img id="pic"></div>
<script>
const $ = (id) => document.getElementById(id);
let shown, faces = [], from;
const say = (text) => { $('say').textContent = text; };
async function api(path, body) {
  const r = await fetch(path, body ? { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) } : {});
  const out = await r.json();
  if (!r.ok) throw new Error(out.error);
  return out;
}
function draw(extra) {
  for (const old of [...document.querySelectorAll('.box')]) old.remove();
  const k = $('pic').clientWidth / $('pic').naturalWidth;
  [...faces, ...(extra ? [extra] : [])].forEach(([x, y, w, h], i) => {
    const box = document.createElement('div');
    box.className = 'box';
    Object.assign(box.style, { left: x * k + 'px', top: y * k + 'px', width: w * k + 'px', height: h * k + 'px' });
    box.onmousedown = (e) => { e.stopPropagation(); faces.splice(i, 1); draw(); };
    $('stage').append(box);
  });
}
const at = (e) => {
  const r = $('pic').getBoundingClientRect(), k = $('pic').naturalWidth / r.width;
  return [Math.min(Math.max(e.clientX - r.left, 0), r.width) * k, Math.min(Math.max(e.clientY - r.top, 0), r.height) * k];
};
const span = (a, b) => [Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.abs(a[0] - b[0]), Math.abs(a[1] - b[1])].map(Math.round);
$('stage').onmousedown = (e) => { if (shown) { e.preventDefault(); from = at(e); } };
onmousemove = (e) => { if (from) draw(span(from, at(e))); };
onmouseup = (e) => {
  if (!from) return;
  const box = span(from, at(e));
  from = null;
  if (box[2] > 8 && box[3] > 8) faces.push(box);
  draw();
};
$('find').onsubmit = async (e) => {
  e.preventDefault();
  say('Looking…');
  shown = null;
  $('save').disabled = $('drop').disabled = true;
  try {
    const got = await api('/api/artist?q=' + encodeURIComponent($('q').value));
    $('pic').onload = () => {
      shown = got; faces = got.faces ?? []; draw();
      $('save').disabled = false; $('drop').disabled = !got.own;
      say(got.name + ': ' + (got.own ? 'your override' : got.faces ? 'sent by the app' : 'nothing stored') + ', ' + faces.length + ' box(es).');
    };
    $('pic').src = got.url;
  } catch (err) { say(err.message); }
};
$('save').onclick = async () => {
  try {
    await api('/api/save', { url: shown.url, width: $('pic').naturalWidth, height: $('pic').naturalHeight, faces });
    $('drop').disabled = false; say('Saved. The app uses it the next time it is started and shows this artist.');
  } catch (err) { say(err.message); }
};
$('drop').onclick = async () => {
  try { await api('/api/drop', { url: shown.url }); $('drop').disabled = true; say('Override removed.'); } catch (err) { say(err.message); }
};
</script>`;

createServer(async (req, res) => {
  const send = (status, body, type = 'application/json') => {
    res.writeHead(status, { 'content-type': type, 'cache-control': 'no-store' });
    res.end(typeof body === 'string' ? body : JSON.stringify(body));
  };
  try {
    // Only this machine, by its own name (no rebinding), and writes only from this page.
    const own = [`127.0.0.1:${PORT}`, `localhost:${PORT}`];
    if (!own.includes(req.headers.host)) return send(403, { error: 'wrong host' });
    const url = new URL(req.url, `http://${req.headers.host}`);
    if (req.method === 'GET' && url.pathname === '/') return send(200, PAGE, 'text/html; charset=utf-8');
    if (req.method === 'GET' && url.pathname === '/api/artist') return send(200, await artist(url.searchParams.get('q') ?? ''));
    if (req.method !== 'POST') return send(404, { error: 'not found' });
    if (req.headers.origin !== `http://${req.headers.host}` || req.headers['content-type'] !== 'application/json') return send(403, { error: 'refused' });
    let text = '';
    for await (const chunk of req) {
      text += chunk;
      if (text.length > 8192) return send(413, { error: 'too large' });
    }
    const body = JSON.parse(text);
    if (!applePicture(body.url)) return send(400, { error: 'not an Apple picture' });
    if (url.pathname === '/api/drop') {
      await sql(`DELETE FROM overrides WHERE key = '${keyOf(body.url)}'`);
      return send(200, { ok: true });
    }
    const entry = url.pathname === '/api/save' ? clean(body) : null;
    if (!entry) return send(400, { error: 'bad coordinates' });
    await sql(`INSERT INTO overrides (key, url, payload) VALUES ('${keyOf(body.url)}', ${quoted(body.url)}, ${quoted(JSON.stringify(entry))}) ON CONFLICT(key) DO UPDATE SET payload = excluded.payload`);
    return send(200, { ok: true });
  } catch (e) {
    send(500, { error: e.message.split('\n')[0] });
  }
}).listen(PORT, '127.0.0.1', () => console.log(`Face overrides (${WHERE.slice(2)} database): http://127.0.0.1:${PORT}`));
