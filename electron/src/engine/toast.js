// ── Toast (transient bottom-centre pill) ──────────────────────────────────────
let _adamToastTimer = null;

export function _adamToast(text) {
    let el = document.getElementById('adam-toast');
    if (!el) {
        el = document.createElement('div');
        el.id = 'adam-toast';
        el.style.cssText = 'position:fixed;left:50%;bottom:96px;transform:translateX(-50%) translateY(10px);' +
            'z-index:99999;padding:9px 18px;border-radius:20px;background:rgb(var(--adam-surface,30 30 32) / 0.92);' +
            'border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.14);color:rgb(var(--adam-ink,255 255 255));font-size:13px;font-weight:500;' +
            'font-family:-apple-system,SF Pro Text,system-ui,sans-serif;pointer-events:none;opacity:0;' +
            'box-shadow:0 8px 30px rgba(0,0,0,0.5);backdrop-filter:blur(24px) saturate(1.8);' +
            '-webkit-backdrop-filter:blur(24px) saturate(1.8);transition:opacity 0.2s,transform 0.2s;';
        document.body.appendChild(el);
    }
    el.textContent = text;
    requestAnimationFrame(() => { el.style.opacity = '1'; el.style.transform = 'translateX(-50%) translateY(0)'; });
    clearTimeout(_adamToastTimer);
    _adamToastTimer = setTimeout(() => {
        el.style.opacity = '0'; el.style.transform = 'translateX(-50%) translateY(10px)';
    }, 1600);
}
