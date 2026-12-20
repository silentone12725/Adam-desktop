// The "Dolby Atmos" label shown for a spatial session, drawn in the style of Apple's player: the double-D mark followed by
// "Dolby" (medium) and "Atmos" (light), in the current text colour. The mark is drawn here from two D shapes and the words
// are ordinary text, so it carries no artwork from Apple or Dolby and always sizes with the surrounding font (`px`).
export function dolbyAtmosLabel(px = 13) {
    const mark = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12.6 8.9" width="${Math.round(px * 1.1 * 10) / 10}" height="${Math.round(px * 0.78 * 10) / 10}" ` +
        `aria-hidden="true" style="display:block;flex-shrink:0" fill="currentColor">` +
        `<path d="M0 0h1.3a4.43 4.43 0 0 1 0 8.83H0z"/><path d="M12.58 0h-1.3a4.43 4.43 0 0 0 0 8.83h1.3z"/></svg>`;
    return `<span role="img" aria-label="Dolby Atmos" style="display:inline-flex;align-items:center;gap:${Math.round(px * 0.28 * 10) / 10}px;` +
        `font-size:${px}px;line-height:1;letter-spacing:-0.01em;white-space:nowrap;text-transform:none">${mark}` +
        `<span><span style="font-weight:600">Dolby</span><span style="font-weight:300"> Atmos</span></span></span>`;
}
