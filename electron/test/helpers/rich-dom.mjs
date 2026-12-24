// Extends helpers/dom-stub.mjs for the DOM-heavy modules: combinator selectors, a few more Node methods, a
// controllable MutationObserver, and loading a browser script (not a module) so that coverage counts it.
import { readFileSync } from 'node:fs';
import { fileURLToPath, pathToFileURL } from 'node:url';
import vm from 'node:vm';
import { El, createDom, tick } from './dom-stub.mjs';

export { El, createDom, tick };

function parseCompound(s) {
    const parts = { tag: null, classes: [], id: null, attrs: [], nots: [], has: false };
    s = s.replace(/:not\(([^)]*)\)/g, (_, inner) => { parts.nots.push(parseCompound(inner)); return ''; });
    s = s.replace(/\[([\w-]+)(?:([*^$]?=)["']?([^\]"']*)["']?)?\]/g, (_, name, op, val) => { parts.attrs.push([name, op, val]); return ''; });
    for (const m of s.match(/[.#]?[\w-]+/g) ?? []) {
        if (m[0] === '.') parts.classes.push(m.slice(1));
        else if (m[0] === '#') parts.id = m.slice(1);
        else parts.tag = m.toUpperCase();
    }
    return parts;
}
const camel = (s) => s.replace(/-([a-z])/g, (_, c) => c.toUpperCase());
function attrOf(el, name) {
    if (name === 'class') return el.className || null;
    if (name.startsWith('data-') && el.dataset[camel(name.slice(5))] !== undefined) return el.dataset[camel(name.slice(5))];
    return el.getAttribute(name) ?? (typeof el[name] === 'string' && el[name] !== '' ? el[name] : null);
}
function compound(el, p) {
    if (p.tag && el.tagName !== p.tag) return false;
    if (p.id && el.id !== p.id) return false;
    if (p.classes.some((c) => !el.classList.contains(c))) return false;
    for (const [name, op, want] of p.attrs) {
        const v = attrOf(el, name);
        if (v === null) return false;
        if (op === '=' && v !== want) return false;
        if (op === '*=' && !v.includes(want)) return false;
        if (op === '^=' && !v.startsWith(want)) return false;
    }
    return p.nots.every((n) => !compound(el, n));
}
function matchesComplex(el, selector) {
    const tokens = selector.trim().replace(/\s*>\s*/g, ' > ').split(/\s+(?![^[]*\])/);
    const walk = (node, i) => {
        if (!node || node.nodeType !== 1 || !compound(node, parseCompound(tokens[i]))) return false;
        if (i === 0) return true;
        if (tokens[i - 1] === '>') return walk(node.parentNode, i - 2);
        for (let n = node.parentNode; n; n = n.parentNode) if (walk(n, i - 1)) return true;
        return false;
    };
    return walk(el, tokens.length - 1);
}

El.prototype.matches = function (sel) { return sel.split(',').some((s) => matchesComplex(this, s)); };
El.prototype.replaceChildren = function (...n) { this._detachAll(); this._text = ''; this.append(...n); };
El.prototype.contains = function (n) { for (; n; n = n.parentNode) if (n === this) return true; return false; };
El.prototype.after = function (n) { const p = this.parentNode; p.insertBefore(n, p.children[p.children.indexOf(this) + 1] ?? null); };
El.prototype.insertAdjacentHTML = function (_, html) { this._html += html; };
El.prototype.getBoundingClientRect = function () { return this.rect ?? { top: 0, left: 0, width: 0, height: 0, right: 0, bottom: 0 }; };
for (const [name, get] of [
    ['parentElement', function () { return this.parentNode; }],
    ['firstElementChild', function () { return this.children.find((c) => c.nodeType === 1) ?? null; }],
]) Object.defineProperty(El.prototype, name, { get, configurable: true });

/** style.setProperty / removeProperty on any element's style object. */
function styleApi() {
    const proto = Object.getPrototypeOf(createDom().body.style);
    if (!proto.setProperty) {
        Object.defineProperties(proto, {
            setProperty: { value(k, v) { this[camel(k)] = String(v); }, configurable: true, writable: true },
            removeProperty: { value(k) { delete this[camel(k)]; }, configurable: true, writable: true },
        });
    }
}
styleApi();

/** A MutationObserver the test fires by hand. */
export function fakeObservers() {
    const all = [];
    class Observer {
        constructor(cb) { this.cb = cb; this.targets = []; this.connected = false; all.push(this); }
        observe(target, options) { this.targets.push({ target, options }); this.connected = true; }
        disconnect() { this.connected = false; this.targets = []; }
        fire(records = []) { this.cb(records, this); }
    }
    Observer.all = all;
    Observer.on = (target) => all.filter((o) => o.connected && o.targets.some((t) => t.target === target));
    return Observer;
}

/** Sets globals (including read-only ones such as navigator) for the life of the test process. */
export function setGlobals(values) {
    for (const [k, v] of Object.entries(values)) Object.defineProperty(globalThis, k, { value: v, writable: true, configurable: true });
}

/** Runs a classic browser script in a fresh context; `rel` is relative to the electron directory. */
export function runScript(rel, globals) {
    const file = fileURLToPath(new URL(`../../${rel}`, import.meta.url));
    const context = vm.createContext(globals);
    vm.runInContext(readFileSync(file, 'utf8'), context, { filename: pathToFileURL(file).href });
    return context;
}

// As in a real DOM, appending to an element that was given textContent keeps that text in front.
const insertBefore = El.prototype.insertBefore;
El.prototype.insertBefore = function (n, ref) {
    if (this._text && !this.children.length) {
        const t = this.ownerDocument.createTextNode(this._text);
        t.parentNode = this;
        this.children.push(t);
    }
    return insertBefore.call(this, n, ref);
};

if (!El.prototype.hasAttribute) El.prototype.hasAttribute = function (name) { return this.getAttribute(name) != null; };
