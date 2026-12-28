// A secret made at every start and given only to the engine, so another program that reaches its loopback port cannot
// drive it. The page never sees it: the header is added to its requests here, in the main process.
import { randomBytes } from 'crypto';

export const ENGINE_TOKEN = process.env.ADAM_API_TOKEN || randomBytes(32).toString('hex');
export const engineAuthHeaders = () => ({ Authorization: `Bearer ${ENGINE_TOKEN}` });

const PAGE_ORIGIN = 'https://music.apple.com';

// Whether a request from the player's session may carry the secret: it must come from Apple's page. CORS requests say
// so in Origin; media elements send none, so for them it is the player window's own frame.
export function mayAuthorize(details, mainWebContentsId, mainUrl) {
    const headers = details.requestHeaders || {};
    const origin = headers.Origin ?? headers.origin;
    if (origin !== undefined) return origin === PAGE_ORIGIN;
    if (mainWebContentsId === undefined || details.webContentsId !== mainWebContentsId) return false;
    try { return new URL(details.frame?.url || mainUrl).origin === PAGE_ORIGIN; } catch { return false; }
}
