/**
 * engine-playback.js — Routes all music playback through the local engine API.
 *
 * Architecture:
 *  1. Block Apple CDN src at HTMLMediaElement.prototype (runs before any element
 *     exists, so MK can never set a CDN URL on any audio element).
 *  2. On nowPlayingItemDidChange: POST → engine session → inject MSE stream
 *     directly into MusicKit's <audio> element.
 *  3. First time handleTrackChange runs, install an instance-level play() proxy
 *     on the audio element.  MK calls audio.play() before our MSE has data;
 *     the proxy returns a deferred Promise that resolves the moment 'playing'
 *     fires — which happens when our canplay handler calls _nativePlay().
 *     MK's state machine then transitions to "playing" on its own.
 *  4. We never touch mk.play() / mk.pause() at the API level.  MK's state
 *     machine follows DOM events (play, playing, pause, timeupdate) naturally.
 */

// Extracted modules (esbuild inlines these into engine-bundle.js at build time).
import './engine/mp4parse.js';
import './engine/mp4base.js';
import './engine/sidebar-glass.js';
import './engine/catalog.js';
import './engine/artpalette.js';
import './engine/album-queue.js';
import './engine/menu-action.js';
import './engine/transport-skip.js';
import './engine/i18n.js';
import './engine/auth.js';
import './engine/transport.js';
import './engine/transport-controls.js';
import './engine/handoff.js';
import './engine/playstate.js';
import './engine/vlc-end.js';
import './engine/silent-playback.js';
import './engine/av-sync.js';
import './engine/track-end.js';
import './engine/account-sheet.js';
import './engine/sign-out.js';
import './engine/mpris-status.js';
import './engine/mk-dom.js';
import './engine/mse-buffer.js';
import './engine/quality-popup.js';
import './engine/lyrics-style.js';
import './engine/queue-history-view.js';
import './engine/soundcheck-mp4.js';
import './engine/hotkeys-util.js';
import './engine/mv-container.js';
import './engine/deep-link-actions.js';
import './engine/auth-wiring.js';
import './engine/crossfade-eligibility.js';
import './engine/atmos-settings.js';
import './engine/gapless-prewarm.js';
import './engine/settings-ui-primitives.js';
import './engine/settings-templates.js';
import './engine/settings-acrylic-palette.js';
// Downloads: context menu injection + panel + export API — side-effect imports (each module's
// own top level does the setup the old `initAMLDownloads` IIFE used to do here).
import './engine/downloads-panel.js';
import './engine/downloads-menu.js';
import './engine/telemetry-ui.js';
import './engine/settings-data.js';
import './engine/identity-settings.js';
import './engine/settings-tabs.js';
import './engine/backup-settings.js';
import './engine/themed-select.js';
import './engine/eq-settings.js';
import './engine/dolby-badge.js';
import './engine/direct-output.js';

import { initBoot } from './playback/boot.js';
import { initPower } from './playback/power.js';
import { initDomWatch } from './playback/dom-watch.js';
import { initCapture } from './playback/capture.js';
import { initNativeHandles } from './playback/native-handles.js';
import { initVlcState } from './playback/vlc-state.js';
import { initVlcTransport } from './playback/vlc-transport.js';
import { initPrewarmState } from './playback/prewarm-state.js';
import { initMkSession } from './playback/mk-session.js';
import { initQualityBadge } from './playback/quality-badge.js';
import { initVlcPoll } from './playback/vlc-poll.js';
import { initCorePlayback } from './playback/core-playback.js';
import { initSoundCheck } from './playback/sound-check.js';
import { initHotkeys } from './playback/hotkeys.js';
import { initSetup } from './playback/setup.js';
import { initPageExtras } from './playback/page-extras.js';
import { initDebugHooks } from './playback/debug-hooks.js';
import { initSettingsPanel } from './playback/settings-panel.js';

// The order below is the order the statements had when they were one file.
initBoot();
initPower();
initDomWatch();
initCapture();
initNativeHandles();
initVlcState();
initVlcTransport();
initPrewarmState();
initMkSession();
initQualityBadge();
initVlcPoll();
initCorePlayback();
initSoundCheck();
initHotkeys();
initSetup();
initPageExtras();
initDebugHooks();
initSettingsPanel();
