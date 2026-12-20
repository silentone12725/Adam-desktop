// Builds (once) and returns the floating quality-detail popup shown when the quality badge is
// clicked. Pure DOM construction — content is filled in by the caller, which owns the badge state.
export function _buildQualityPopup() {
    let pop = document.getElementById('adam-quality-popup');
    if (!pop) {
        pop = document.createElement('div');
        pop.id = 'adam-quality-popup';
        Object.assign(pop.style, {
            position: 'fixed', zIndex: '1000002',
            background: 'rgb(var(--adam-surface,30 30 32) / 0.92)',
            backdropFilter: 'blur(60px) saturate(200%)',
            WebkitBackdropFilter: 'blur(60px) saturate(200%)',
            border: '0.5px solid rgb(var(--adam-ink,255 255 255) / 0.11)',
            borderRadius: '12px',
            padding: '9px 13px 10px',
            color: '#fff',
            fontFamily: '-apple-system,BlinkMacSystemFont,"SF Pro Text",sans-serif',
            fontSize: '13px', lineHeight: '1.38',
            display: 'none', pointerEvents: 'none',
            boxShadow: '0 4px 24px rgba(0,0,0,0.55), 0 1px 3px rgba(0,0,0,0.4)',
            whiteSpace: 'nowrap',
        });
        document.body.appendChild(pop);
    }
    return pop;
}
