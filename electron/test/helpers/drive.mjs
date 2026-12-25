// Operates every control under an element the way a user would: pointer, value changes and keys. Handlers run
// synchronously in the stand-in DOM, so a throwing handler is collected and returned rather than lost.
import { sleep } from './app-page.mjs';

const walk = (el, out = []) => { for (const c of el.children ?? []) if (c.nodeType === 1) { out.push(c); walk(c, out); } return out; };
export const elements = walk;
export const byText = (root, re) => walk(root).find((e) => re.test(e.textContent ?? '') && (e.onclick || e._listeners?.click));

export async function operate(root, { skip = () => false, values = ['0', '50', '100', 'x', ''], pause = 1 } = {}) {
    const errors = [];
    const fire = (el, type, ev) => { try { const r = el.dispatch(type, ev); void r; } catch (e) { errors.push(`${el.tagName}#${el.id} ${type}: ${e.message}`); } };
    for (const el of walk(root)) {
        if (skip(el)) continue;
        for (const t of ['mouseenter', 'mouseover', 'focus', 'pointerdown', 'pointerup', 'mousedown', 'mouseup', 'mouseleave', 'mouseout']) fire(el, t, { clientX: 1, clientY: 1, button: 0, pointerId: 1 });
        if ('checked' in el || el.type === 'checkbox') { el.checked = !el.checked; fire(el, 'change'); el.checked = !el.checked; fire(el, 'change'); }
        if (/^(INPUT|SELECT|TEXTAREA)$/.test(el.tagName) && el.type !== 'checkbox' && el.type !== 'file') {
            const options = el.tagName === 'SELECT' ? [...walk(el).map((o) => o.value), el.value] : values;
            for (const v of options) { el.value = v; fire(el, 'input'); fire(el, 'change'); }
        }
        fire(el, 'click', { clientX: 1, clientY: 1 });
        for (const key of ['ArrowRight', 'ArrowDown', 'ArrowLeft', 'Enter', ' ', 'Escape']) fire(el, 'keydown', { key, code: key });
        fire(el, 'keyup', { key: 'Enter' });
        fire(el, 'blur');
        fire(el, 'wheel', { deltaY: 1 });
        if (pause) await sleep(pause);
    }
    return errors;
}
