// A deliberately small DOM for tests: enough of createElement / append / style.cssText / classList /
// dataset / events / simple selectors for the renderer modules, nothing more. It is not a browser.

const camel = (s) => s.replace(/-([a-z])/g, (_, c) => c.toUpperCase());
const kebab = (s) => s.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());

class Style {
    set cssText(v) {
        for (const k of Object.keys(this)) delete this[k];
        for (const part of String(v ?? '').split(';')) {
            const i = part.indexOf(':');
            if (i < 0) continue;
            const name = part.slice(0, i).trim();
            if (name) this[camel(name)] = part.slice(i + 1).trim();
        }
    }
    get cssText() {
        return Object.entries(this).map(([k, v]) => `${kebab(k)}:${v}`).join(';');
    }
}

class TextNode {
    constructor(text) { this.nodeType = 3; this.textContent = String(text); this.parentNode = null; }
    remove() { this.parentNode?.removeChild(this); }
}

function matchOne(el, sel) {
    sel = sel.trim();
    const not = /:not\(([^)]*)\)/.exec(sel);
    if (not) return matchOne(el, sel.replace(not[0], '')) && !matchOne(el, not[1]);
    const m = /^([a-zA-Z][\w-]*)?((?:[.#][\w-]+)*)((?:\[[^\]]+\])*)$/.exec(sel);
    if (!m) return false;
    const [, tag, ids, attrs] = m;
    if (tag && el.tagName !== tag.toUpperCase()) return false;
    for (const part of ids.match(/[.#][\w-]+/g) ?? []) {
        if (part[0] === '#' ? el.id !== part.slice(1) : !el.classList.contains(part.slice(1))) return false;
    }
    for (const a of attrs.match(/\[[^\]]+\]/g) ?? []) {
        const am = /^\[([\w-]+)(?:=(?:"([^"]*)"|([^\]]*)))?\]$/.exec(a);
        if (!am) return false;
        const value = am[1].startsWith('data-') ? el.dataset[camel(am[1].slice(5))] : el.getAttribute(am[1]);
        if (value === undefined || value === null) return false;
        const want = am[2] ?? am[3];
        if (want !== undefined && String(value) !== want) return false;
    }
    return true;
}

export class El {
    constructor(tag, doc) {
        this.nodeType = 1;
        this.tagName = String(tag).toUpperCase();
        this.ownerDocument = doc;
        this.children = [];
        this.parentNode = null;
        this.style = new Style();
        this.dataset = {};
        this._attrs = {};
        this._listeners = {};
        this._text = '';
        this._html = '';
        this.id = '';
        this.className = '';
        this.disabled = false;
        this.value = '';
        const self = this;
        this.classList = {
            contains: (c) => self.className.split(/\s+/).includes(c),
            toggle: (c, on) => {
                const set = new Set(self.className.split(/\s+/).filter(Boolean));
                const want = on === undefined ? !set.has(c) : !!on;
                if (want) set.add(c); else set.delete(c);
                self.className = [...set].join(' ');
            },
            add: (c) => self.classList.toggle(c, true),
            replace: (a, b) => { if (!self.classList.contains(a)) return false; self.classList.remove(a); self.classList.add(b); return true; },
            remove: (c) => self.classList.toggle(c, false),
        };
    }
    get textContent() { return this.children.length ? this.children.map((c) => c.textContent).join('') : this._text; }
    set textContent(v) { this._detachAll(); this._text = String(v); this._html = ''; }
    get innerHTML() { return this._html; }
    set innerHTML(v) { this._detachAll(); this._text = ''; this._html = String(v); }
    get firstChild() { return this.children[0] ?? null; }
    get isConnected() { let n = this; while (n.parentNode) n = n.parentNode; return n === this.ownerDocument?.documentElement; }
    _detachAll() { for (const c of this.children) c.parentNode = null; this.children = []; }
    appendChild(n) { return this.insertBefore(n, null); }
    append(...nodes) { for (const n of nodes) this.appendChild(typeof n === 'string' ? new TextNode(n) : n); }
    prepend(n) { this.insertBefore(n, this.children[0] ?? null); }
    insertBefore(n, ref) {
        n.parentNode?.removeChild(n);
        const at = ref ? this.children.indexOf(ref) : -1;
        if (at < 0) this.children.push(n); else this.children.splice(at, 0, n);
        n.parentNode = this;
        this._text = '';
        return n;
    }
    removeChild(n) { const i = this.children.indexOf(n); if (i >= 0) this.children.splice(i, 1); n.parentNode = null; return n; }
    remove() { this.parentNode?.removeChild(this); }
    setAttribute(k, v) { this._attrs[k] = String(v); if (k === 'id') this.id = String(v); if (k === 'class') this.className = String(v); }
    getAttribute(k) { return k in this._attrs ? this._attrs[k] : null; }
    addEventListener(type, fn, opts) { (this._listeners[type] ??= []).push({ fn, once: !!(opts && opts.once) }); }
    removeEventListener(type, fn) { this._listeners[type] = (this._listeners[type] ?? []).filter((l) => l.fn !== fn); }
    dispatch(type, ev = {}) {
        const e = { type, target: this, defaultPrevented: false, preventDefault() { this.defaultPrevented = true; }, stopPropagation() {}, stopImmediatePropagation() {}, ...ev };
        for (const l of [...(this._listeners[type] ?? [])]) { if (l.once) this.removeEventListener(type, l.fn); l.fn.call(this, e); }
        const h = this['on' + type];
        if (typeof h === 'function') h.call(this, e);
        return e;
    }
    click() { if (!this.disabled) return this.dispatch('click'); }
    scrollIntoView() {}
    focus() { if (this.ownerDocument) this.ownerDocument.activeElement = this; }
    matches(sel) { return sel.split(',').some((s) => matchOne(this, s)); }
    closest(sel) { for (let n = this; n && n.nodeType === 1; n = n.parentNode) if (n.matches(sel)) return n; return null; }
    querySelectorAll(sel) {
        const out = [];
        const walk = (n) => { for (const c of n.children) { if (c.nodeType === 1) { if (c.matches(sel)) out.push(c); walk(c); } } };
        walk(this);
        return out;
    }
    querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
}

export function createDom() {
    const doc = {
        activeElement: null, cookie: '', visibilityState: 'visible', _listeners: {},
        createElement(tag) { return new El(tag, doc); },
        createTextNode(t) { return new TextNode(t); },
        getElementById(id) { return doc.documentElement.querySelectorAll('#' + id)[0] ?? null; },
        querySelector(sel) { return doc.documentElement.querySelector(sel); },
        querySelectorAll(sel) { return doc.documentElement.querySelectorAll(sel); },
        addEventListener(type, fn) { (doc._listeners[type] ??= []).push(fn); },
        removeEventListener(type, fn) { doc._listeners[type] = (doc._listeners[type] ?? []).filter((f) => f !== fn); },
        dispatch(type, ev = {}) { const e = { type, preventDefault() {}, ...ev }; for (const f of [...(doc._listeners[type] ?? [])]) f(e); return e; },
    };
    doc.documentElement = new El('html', doc);
    doc.head = new El('head', doc);
    doc.body = new El('body', doc);
    doc.documentElement.append(doc.head, doc.body);
    return doc;
}

/** Installs document/window on globalThis and returns { document, window, restore }. */
export function installDom(extraWindow = {}) {
    const saved = { document: globalThis.document, window: globalThis.window };
    const document = createDom();
    const window = { addEventListener() {}, removeEventListener() {}, ...extraWindow };
    globalThis.document = document;
    globalThis.window = window;
    return { document, window, restore() { globalThis.document = saved.document; globalThis.window = saved.window; } };
}

export const tick = () => new Promise((r) => setImmediate(r));
