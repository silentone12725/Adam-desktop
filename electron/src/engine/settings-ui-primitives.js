// Pure DOM-builder primitives shared by the Settings dialog section builders.
// No dependency on engine-playback.js state: every function here only reads its
// own arguments and the shared FF font-family string.

export const FF = 'font-family:-apple-system,SF Pro Text,system-ui,sans-serif;';

export function dot(ok) {
    const d = document.createElement('span');
    d.style.cssText = `display:inline-block;width:8px;height:8px;border-radius:50%;` +
        `flex-shrink:0;background:${ok ? '#34c759' : '#ff3b30'};`;
    return d;
}

export function makeSection(title) {
    const wrap = document.createElement('div');
    wrap.style.cssText = 'margin-top:28px;';
    const h = document.createElement('h2');
    h.textContent = title;
    h.style.cssText = FF + 'font-size:11px;font-weight:600;text-transform:uppercase;' +
        'letter-spacing:0.07em;color:rgb(var(--adam-ink,255 255 255) / 0.38);margin:0 0 7px;padding-left:2px;';
    const body = document.createElement('div');
    body.style.cssText = 'background:rgb(var(--adam-ink,255 255 255) / 0.07);border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.1);' +
        'border-radius:12px;padding:0 14px;';
    wrap.appendChild(h);
    wrap.appendChild(body);
    return { wrap, body };
}

export function makeRow(label, val, subtitle, isLast) {
    const r = document.createElement('div');
    r.style.cssText = 'display:flex;align-items:center;padding:12px 0;' +
        (isLast ? '' : 'border-bottom:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.07);');
    const lbl = document.createElement('div');
    lbl.style.cssText = 'flex:1;';
    const m = document.createElement('div');
    m.style.cssText = FF + 'font-size:13px;color:rgb(var(--adam-ink,255 255 255) / 0.88);line-height:1.3;';
    m.textContent = label;
    lbl.appendChild(m);
    if (subtitle) {
        const s = document.createElement('div');
        s.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.36);margin-top:2px;line-height:1.4;';
        s.textContent = subtitle;
        lbl.appendChild(s);
    }
    r.appendChild(lbl);
    r.appendChild(val);
    return r;
}

export function statusVal(text, ok) {
    const v = document.createElement('div');
    v.style.cssText = FF + 'display:flex;align-items:center;gap:6px;font-size:13px;color:rgb(var(--adam-ink,255 255 255) / 0.5);';
    if (ok !== undefined) v.appendChild(dot(ok));
    v.appendChild(document.createTextNode(text));
    return v;
}

export function makeBtn(text) {
    const b = document.createElement('button');
    b.textContent = text;
    b.style.cssText = FF + 'padding:6px 14px;border-radius:8px;border:none;font-size:13px;' +
        'cursor:pointer;background:rgb(var(--adam-ink,255 255 255) / 0.12);color:rgb(var(--adam-ink,255 255 255) / 0.88);white-space:nowrap;' +
        'transition:background 0.15s;';
    b.onmouseenter = () => { b.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.2)'; };
    b.onmouseleave = () => { b.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.12)'; };
    return b;
}

export function makeInput(type, placeholder) {
    const inp = document.createElement('input');
    inp.type = type; inp.placeholder = placeholder;
    inp.style.cssText = FF + 'width:100%;box-sizing:border-box;padding:8px 10px;margin-top:8px;' +
        'border-radius:6px;border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.2);' +
        'background:rgb(var(--adam-ink,255 255 255) / 0.07);color:rgb(var(--adam-ink,255 255 255) / 0.85);font-size:13px;outline:none;';
    return inp;
}

export function _adamMiniBtn(onClick, svgReset) {
    const b = document.createElement('button');
    b.innerHTML = svgReset;
    b.title = 'Reset to default';
    b.style.cssText = FF + 'width:22px;height:22px;padding:0;display:inline-flex;align-items:center;justify-content:center;flex-shrink:0;' +
        'background:rgb(var(--adam-ink,255 255 255) / 0.06);border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.12);border-radius:5px;' +
        'color:rgb(var(--adam-ink,255 255 255) / 0.35);cursor:pointer;transition:all 0.15s;';
    b.onmouseenter = () => { b.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.12)'; b.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.7)'; };
    b.onmouseleave = () => { b.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.06)'; b.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.35)'; };
    b.onclick = onClick;
    return b;
}

export function _adamIOSToggle(on, onChange) {
    let _on = !!on;
    const track = document.createElement('div');
    track.style.cssText = 'position:relative;width:34px;height:20px;border-radius:10px;' +
        'background:' + (_on ? '#fc3c44' : 'rgb(var(--adam-ink,255 255 255) / 0.2)') + ';' +
        'cursor:pointer;flex-shrink:0;transition:background 0.2s;box-sizing:border-box;';
    const thumb = document.createElement('div');
    thumb.style.cssText = 'position:absolute;top:2px;left:' + (_on ? '16px' : '2px') + ';' +
        'width:16px;height:16px;border-radius:50%;background:#fff;' +
        'box-shadow:0 1px 3px rgba(0,0,0,0.4);' +
        'transition:left 0.22s cubic-bezier(0.34,1.4,0.64,1);';
    track.appendChild(thumb);
    track.addEventListener('click', () => {
        _on = !_on;
        track.style.background = _on ? '#fc3c44' : 'rgb(var(--adam-ink,255 255 255) / 0.2)';
        thumb.style.left = _on ? '16px' : '2px';
        onChange(_on);
    });
    // Expose _cb shim so callers can read/set checked state.
    track._cb = {
        get checked() { return _on; },
        set checked(v) {
            _on = !!v;
            track.style.background = _on ? '#fc3c44' : 'rgb(var(--adam-ink,255 255 255) / 0.2)';
            thumb.style.left = _on ? '16px' : '2px';
        },
    };
    return track;
}

export function _adamCssColorToHex(str) {
    if (/^#[0-9a-fA-F]{6}$/.test(str)) return str;
    const m = str.match(/hsla?\((\d+),\s*([\d.]+)%,\s*([\d.]+)%/);
    if (!m) return '#336699';
    const h=+m[1]/360, s=+m[2]/100, l=+m[3]/100, a=s*Math.min(l,1-l);
    const f=n=>{const k=(n+h*12)%12;return l-a*Math.max(-1,Math.min(k-3,9-k,1));};
    return '#'+[f(0),f(8),f(4)].map(x=>Math.round(x*255).toString(16).padStart(2,'0')).join('');
}
