// Pause/resume transport, seek state and poll state of the VLC player.
import { createTransportController } from '../engine/transport.js';
import { ENGINE } from './boot.js';
import { shared } from './shared.js';

export let _vlcTransport;

export function _requestVLCTransport(paused) {
    shared._vlcPaused = paused;
    shared._syncVLCControls();
    const command = _vlcTransport.request(paused);
    const revision = _vlcTransport.revision;
    return command.catch(error => {
        console.warn('[Adam VLC] transport:', error.message);
        // Permit retry after a failed command rather than deduplicating it forever.
        if (_vlcTransport.revision === revision) _vlcTransport.reset();
    });
}

function _resetVLCSeekState() {
    shared._vlcSeekRevision++;
    clearTimeout(shared._vlcSeekTimer); shared._vlcSeekTimer = null;
    shared._vlcSeekFrozen = false; shared._vlcSeekOffsetMs = 0;
    shared._seekBurstLog = 0; shared._vlcSeekTargetMs = 0; shared._vlcPostSeek = false;
}

// Load-time statements, run by engine-playback.js in their original order.
export function initVlcTransport() {
    // Transport intent is serialised so a command for an old track never reaches its replacement (PR #1).
    shared._syncVLCControls = () => {};

    _vlcTransport = createTransportController({
        scope: () => shared._sessionId,
        send: async paused => {
            const response = await fetch(`${ENGINE}/api/v1/vlc/${paused ? 'pause' : 'resume'}`, {
                method: 'POST', signal: AbortSignal.timeout(4000),
            });
            if (!response.ok) throw new Error(`VLC transport: HTTP ${response.status}`);
        },
    });
}
