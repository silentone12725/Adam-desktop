// Adam settings panel and the buttons beside the account row.
import { GLASS, cleanBlur, sidebarOpacityControl } from '../engine/sidebar-glass.js';
import { accountSignedIn, losslessReady as _losslessReady } from '../engine/auth.js';
import { signOutFlow } from '../engine/sign-out.js';
import { _hotkeyKeyLabel } from '../engine/hotkeys-util.js';
import { canEnableAtOnce, showAtmosPopup } from '../engine/atmos-settings.js';
import {
    FF, dot, makeSection, makeRow, statusVal, makeBtn, makeInput, _adamMiniBtn, _adamIOSToggle,
} from '../engine/settings-ui-primitives.js';
import { _dlSubhead, _dlDropdown, _dlRenderTemplate, _adamMakeTemplateRow } from '../engine/settings-templates.js';
import { _adamRenderAcrylicControls, _adamRenderPaletteEditor } from '../engine/settings-acrylic-palette.js';
import { buildTelemetrySection } from '../engine/telemetry-ui.js';
import { buildDataSection } from '../engine/settings-data.js';
import { buildIdentitySection } from '../engine/identity-settings.js';
import { arrangeSections, mountTabs } from '../engine/settings-tabs.js';
import { buildBackupSection } from '../engine/backup-settings.js';
import { ensureDropdownStyles, makeThemedSelect } from '../engine/themed-select.js';
import { buildEqSection, buildDevicesSection, buildLayoutRow, eqEditor } from '../engine/eq-settings.js';
import { buildDirectOutputRow } from '../engine/direct-output.js';
import { _accountSheet } from './account.js';
import { ENGINE } from './boot.js';
import { LASTFM_API_KEY, LASTFM_API_SECRET } from './power.js';
import { watchDomSettled } from './dom-watch.js';
import { _atmosRefresh, _syncQualityFlags } from './prewarm-state.js';
import { _svgClose, _svgReset } from './quality-badge.js';
import { _histClear } from './history-panel.js';
import { _resumeClear } from './resume.js';
import { _discordUpdateNow } from './integrations.js';
import { _scSetEnabled } from './sound-check.js';
import { _xfSetMode, _xfSetManualSec } from './crossfade.js';
import { _HOTKEY_ACTIONS, _hotkeyBindings, _hotkeySaveBindings, _histInject } from './hotkeys.js';
import { shared } from './shared.js';

// Load-time statements, run by engine-playback.js in their original order.
export function initSettingsPanel() {
    // ── Engine Settings Panel ──────────────────────────────────────────────────
    // Adds "Engine Settings" to the account context menu.
    // Opens as a native <dialog> (macOS-sheet style).
    // All engine state comes from /api/v1/drm/status — no wrapper IPC.
    (function setupEngineSettings() {
        if (!window.adamBridge) return;

        async function fetchDRM() {
            const r = await fetch(`${ENGINE}/api/v1/drm/status`);
            return r.json();
        }

        // ── Engine Account section (self-contained, mutates its own body) ─────
        function buildAccountSection(drm, onRefresh) {
            const { wrap, body } = makeSection('Engine Account');
            const drmState = drm?.state ?? drm ?? {};
            const managerOk = drmState?.manager === 'ready';
            const processOk = drmState?.process === 'running';
            // "Signed in" means the user completed the engine login (email+password) and
            // FairPlay/ALAC is ready. A web-session MUT alone gives AAC but is not an
            // explicit engine login — don't show "Signed in" for that.
            const isSignedIn = _losslessReady(drm);

            function renderState() {
                body.innerHTML = '';
                const row = document.createElement('div');
                row.style.cssText = 'display:flex;align-items:center;gap:10px;padding:11px 0;';
                row.appendChild(dot(isSignedIn));
                const text = document.createElement('div');
                text.style.cssText = 'flex:1;';
                const main = document.createElement('div');
                main.style.cssText = FF + 'font-size:13px;color:rgb(var(--adam-ink,255 255 255) / 0.85);';
                main.textContent = isSignedIn ? 'Signed in' : 'Not signed in';
                if (isSignedIn) {
                    // Which account: the email saved when Apple accepted the sign-in.
                    window.adamBridge?.drmSavedEmail?.().then(e => { if (e) main.textContent = `Signed in as ${e}`; }).catch(() => {});
                }
                text.appendChild(main);
                if (!isSignedIn) {
                    const sub = document.createElement('div');
                    sub.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.38);margin-top:2px;';
                    if (!managerOk) {
                        sub.textContent = 'DRM engine not ready. Check engine logs.';
                    } else if (!processOk) {
                        sub.textContent = 'DRM backend not loaded. Restart the app.';
                    } else {
                        sub.textContent = 'Sign in to enable lossless and hi-res playback';
                    }
                    text.appendChild(sub);
                }
                if (isSignedIn) {
                    const sub = document.createElement('div');
                    sub.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.38);margin-top:2px;';
                    sub.textContent = 'Signing out removes your account from this computer. Signing in again here normally needs no code.';
                    text.appendChild(sub);
                }
                row.appendChild(text);
                const btn = makeBtn(isSignedIn ? 'Sign Out' : 'Sign In…');
                btn.onclick = isSignedIn ? () => runSignOut('account', btn, 'Signing out…')
                    : () => _accountSheet().openSignIn();
                row.appendChild(btn);
                body.appendChild(row);

                // Forget This Device: like Windows' "Deauthorize This Computer". Two clicks,
                // because the next sign-in then needs a verification code again.
                const forgetRow = document.createElement('div');
                forgetRow.style.cssText = 'display:flex;align-items:center;gap:10px;padding:0 0 11px 18px;';
                const forgetText = document.createElement('div');
                forgetText.style.cssText = FF + 'flex:1;font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.38);';
                forgetText.textContent = 'Forget this device: Apple will treat this computer as new.';
                const forget = makeBtn('Forget This Device…');
                forget.style.fontSize = '12px';
                forget.style.padding = '4px 10px';
                let armed = false;
                forget.onclick = () => {
                    if (!armed) {
                        armed = true;
                        forget.textContent = 'Forget Device';
                        forget.style.background = '#fc3c44';
                        forget.onmouseenter = forget.onmouseleave = null;
                        forgetText.textContent = 'The next sign-in will ask for a verification code. Click again to confirm.';
                        return;
                    }
                    runSignOut('device', forget, 'Forgetting…');
                };
                forgetRow.append(forgetText, forget);
                body.appendChild(forgetRow);

                if (shared._accountNote) {
                    const note = document.createElement('div');
                    note.style.cssText = FF + 'font-size:11px;padding:0 0 11px 18px;color:' +
                        (shared._accountNote.error ? '#ff6961' : 'rgb(var(--adam-ink,255 255 255) / 0.45)') + ';';
                    note.textContent = shared._accountNote.text;
                    body.appendChild(note);
                    shared._accountNote = null;
                }
            }

            async function runSignOut(scope, button, busyText) {
                button.disabled = true; button.textContent = busyText;
                let res;
                try {
                    res = await signOutFlow({
                        engine: ENGINE, scope,
                        clearCredentials: window.adamBridge?.drmClearCredentials,
                    });
                } catch (e) {
                    res = { message: `Could not sign out: ${e?.message || e}` };
                }
                if (res.message) shared._accountNote = { text: res.message, error: true };
                else if (res.note) shared._accountNote = { text: res.note, error: false };
                refreshIfOpen();
            }

            // A sign-out or sign-in can finish after Settings was closed, or be started outside it: never pop it open.
            function refreshIfOpen() {
                if (document.getElementById('adam-settings-dialog')?.open) onRefresh();
            }
            shared._onAccountSignedIn = refreshIfOpen;
            renderState();
            return wrap;
        }

        // ── Dialog (created once, reused) ─────────────────────────────────────
        function getDialog() {
            let dlg = document.getElementById('adam-settings-dialog');
            if (dlg) return dlg;
            dlg = document.createElement('dialog');
            dlg.id = 'adam-settings-dialog';
            const st = document.createElement('style');
            st.textContent = `
            #adam-settings-dialog {
                position:fixed; inset:0; margin:auto;
                width:clamp(min(660px,calc(100vw - 48px)),52vw,1040px);
                max-height:clamp(min(760px,90vh),86vh,1240px); overflow-y:auto;
                border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.14); border-radius:16px;
                background:rgb(var(--adam-surface,18 18 20) / 0.78);
                backdrop-filter:blur(48px) saturate(1.9);
                -webkit-backdrop-filter:blur(48px) saturate(1.9);
                box-shadow:0 32px 80px rgba(0,0,0,0.8),0 0 0 0.5px rgb(var(--adam-ink,255 255 255) / 0.07);
                padding:0 32px 32px; color:rgb(var(--adam-ink,255 255 255) / 0.9);
                font-family:-apple-system,SF Pro Text,system-ui,sans-serif;
                --adam-settings-accent:#fc3c44;
            }
            #adam-settings-dialog :where(input,button,select,textarea):focus-visible {
                outline:1.5px solid rgb(var(--adam-ink,255 255 255) / 0.45) !important;
                outline-offset:1px;
            }
            #adam-settings-dialog :where(input[type="range"],input[type="checkbox"],input[type="radio"]) {
                accent-color:var(--adam-settings-accent) !important;
            }
            #adam-settings-close {
                position:sticky; top:18px; float:right; z-index:10;
                margin-left:auto; flex-shrink:0;
            }
            #adam-settings-dialog::backdrop {
                background:rgba(0,0,0,0.35);
                backdrop-filter:blur(20px) saturate(1.4);
                -webkit-backdrop-filter:blur(20px) saturate(1.4);
            }
            #adam-settings-dialog::-webkit-scrollbar { width:4px; }
            #adam-settings-dialog::-webkit-scrollbar-thumb { background:rgb(var(--adam-ink,255 255 255) / 0.18);border-radius:2px; }
            @keyframes _adam-pop-in  { from{opacity:0;transform:scale(0.94) translateY(10px)} to{opacity:1;transform:scale(1) translateY(0)} }
            @keyframes _adam-pop-out { from{opacity:1;transform:scale(1) translateY(0)}       to{opacity:0;transform:scale(0.96) translateY(5px)} }
            @keyframes _adam-bd-in   { from{opacity:0} to{opacity:1} }
            @keyframes _adam-bd-out  { from{opacity:1} to{opacity:0} }
            @keyframes _adam-spin    { to{transform:rotate(360deg)} }
            ._adam-spinner { display:inline-block;width:10px;height:10px;border:1.5px solid rgb(var(--adam-ink,255 255 255) / 0.18);border-top-color:rgb(var(--adam-ink,255 255 255) / 0.6);border-radius:50%;animation:_adam-spin .7s linear infinite;flex-shrink:0; }
            #adam-settings-dialog.adam-opening { animation:_adam-pop-in  .32s cubic-bezier(.34,1.4,.64,1) forwards; }
            #adam-settings-dialog.adam-closing { animation:_adam-pop-out .2s  cubic-bezier(.32,0,.67,0) forwards; }
            #adam-settings-dialog.adam-opening::backdrop { animation:_adam-bd-in  .28s ease forwards; }
            #adam-settings-dialog.adam-closing::backdrop { animation:_adam-bd-out .18s ease-in forwards; }
        `;
            document.head.appendChild(st);
            document.body.appendChild(dlg);
            // Single capture-phase listener closes all dropdowns and handles backdrop click.
            // Wired once here so dlDropdown/makeQualityDropdown don't each add their own.
            dlg.addEventListener('click', e => {
                // A dropdown's own button toggles its menu; closing it here first would only reopen it.
                const own = e.target.closest?.('.adam-qdrop-btn')?.parentNode;
                document.querySelectorAll('.adam-qdrop-menu').forEach(m => { if (m.parentNode !== own) m.style.display = 'none'; });
                if (e.target === dlg) closeSettings();
            }, true);
            return dlg;
        }

        function closeSettings() {
            shared._hotkeyCapture = null; // cancel any pending key-reassignment capture
            const dlg = document.getElementById('adam-settings-dialog');
            if (!dlg?.open) return;
            dlg.classList.replace('adam-opening', 'adam-closing') || dlg.classList.add('adam-closing');
            // 'animationend' can be missed (the page hidden mid-animation, the animation cancelled), which left the dialog
            // open and stuck in its closing state: a timer closes it regardless, once.
            let closed = false;
            const finish = () => {
                if (closed) return;
                closed = true;
                clearTimeout(fallback);
                dlg.removeEventListener('animationend', onEnd);
                dlg.classList.remove('adam-closing');
                if (dlg.open) dlg.close();
            };
            // The event also bubbles up from animated children: only the dialog's own closing animation counts.
            const onEnd = (e) => { if (e.target === dlg) finish(); };
            const fallback = setTimeout(finish, 400);
            dlg.addEventListener('animationend', onEnd);
        }

        // ── Shared helpers lifted to IIFE level (used by section builders) ───────

        function _adamMakeQualityDropdown(prefKey, prefs, qualityOpts, onChange) {
            const saved = prefs[prefKey] ?? 'lossless';
            let current = saved;
            const wrap = document.createElement('div');
            wrap.style.cssText = 'position:relative;display:inline-block;';
            const btn = document.createElement('div');
            btn.className = 'adam-qdrop-btn';
            const btnLabel = document.createElement('span');
            btnLabel.style.cssText = 'flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;';
            const chevron = document.createElement('span');
            chevron.className = 'adam-qdrop-chevron';
            chevron.innerHTML = '&#9660;';
            btn.append(btnLabel, chevron);
            const menu = document.createElement('div');
            menu.className = 'adam-qdrop-menu';
            menu.style.cssText += 'display:none;position:absolute;top:calc(100% + 4px);right:0;left:auto;z-index:10;';
            function setOption(value, save) {
                current = value;
                const opt = qualityOpts.find(o => o.value === value);
                btnLabel.textContent = opt ? opt.label : value;
                const sv = String(value);
                menu.querySelectorAll('.adam-qdrop-item').forEach(el => {
                    el.classList.toggle('selected', el.dataset.value === sv);
                });
                if (save) {
                    // AAC overwrites the streaming tier: keep it, so turning Lossless back on restores it.
                    if (prefKey === 'streaming-quality' && value === 'high-quality' && prefs[prefKey] !== 'high-quality') {
                        prefs['lossless-tier'] = prefs[prefKey] ?? 'lossless';
                        window.adamBridge?.setTweak('lossless-tier', prefs['lossless-tier']);
                    }
                    prefs[prefKey] = value;
                    window.adamBridge?.setTweak(prefKey, value);
                    if (prefKey === 'streaming-quality') { shared._streamingQuality = value; _syncQualityFlags(); }
                    if (prefKey === 'dl-quality') shared._downloadsQuality = value;
                    onChange?.(value);
                }
            }
            qualityOpts.forEach(({ value, label }) => {
                const item = document.createElement('div');
                item.className = 'adam-qdrop-item';
                item.dataset.value = value;
                const accent = document.createElement('div');
                accent.className = 'adam-qdrop-accent';
                const lbl = document.createElement('div');
                lbl.className = 'adam-qdrop-item-label';
                lbl.textContent = label;
                item.append(accent, lbl);
                item.addEventListener('mousedown', (e) => {
                    e.preventDefault();
                    setOption(value, true);
                    menu.style.display = 'none';
                });
                menu.appendChild(item);
            });
            setOption(current, false);
            wrap.append(btn, menu);
            btn.addEventListener('click', (e) => {
                e.stopPropagation();
                const open = menu.style.display !== 'none';
                document.querySelectorAll('.adam-qdrop-menu').forEach(m => { m.style.display = 'none'; });
                if (!open) {
                    menu.style.display = 'block';
                    const sel = menu.querySelector('.selected');
                    if (sel) sel.scrollIntoView({ block: 'nearest' });
                }
            });
            return { wrap, setValue: v => setOption(v, false) };
        }

        // ── Section builders ────────────────────────────────────────────────────

        function _buildEngineStatusSection(drm) {
            const { wrap, body: stBody } = makeSection('Engine Status');
            function spinner() {
                const s = document.createElement('span');
                s.className = '_adam-spinner';
                return s;
            }
            function renderStatusRows(d) {
                const st = d.state ?? {};
                const proc = st.process ?? 'unknown';
                const procOk = proc === 'running';
                const procLoading = proc === 'starting';
                const fp = st.fairplay ?? 'unknown';
                const fpOk = fp === 'ready';
                const fpLoading = fp === 'unknown' && procLoading;
                const cbcs = d?.capabilities?.cbcs === true;
                // Session is only "valid" (green) when backed by a real engine login —
                // i.e. FairPlay is ready or CBCS capability is present. A web-session MUT
                // alone sets session=valid in the engine for AAC, but that is not an
                // explicit engine login: show "none" (red) until FairPlay is ready.
                const sessOk = cbcs || fpOk;
                const sessText = cbcs ? 'active (cbcs)' : fpOk ? 'valid' : 'none';
                const sessLoading = !sessOk && (procLoading || proc === 'running');
                return [
                    { label: 'DRM process', ok: procOk, loading: procLoading, text: proc },
                    { label: 'FairPlay',    ok: fpOk,   loading: fpLoading,   text: fp.replace(/_/g, ' ') },
                    { label: 'Session',     ok: sessOk, loading: sessLoading, text: sessText,
                      subtitle: 'Authentication lease with Apple servers' },
                    { label: 'Backend',     text: (n => n ? n[0].toUpperCase() + n.slice(1) : 'Unknown')(d.backend?.selected), noDot: true },
                ];
            }
            function applyStatusRow(v, { ok, loading, text, noDot }) {
                v.innerHTML = '';
                if (!noDot) v.appendChild(loading ? spinner() : dot(ok));
                v.appendChild(document.createTextNode(text));
            }
            const valEls = [];
            renderStatusRows(drm).forEach((row, i, arr) => {
                const isLast = i === arr.length - 1;
                const v = statusVal('', row.noDot ? undefined : row.ok);
                applyStatusRow(v, row);
                valEls.push({ el: v, noDot: !!row.noDot });
                stBody.appendChild(makeRow(row.label, v, row.subtitle, isLast));
            });
            const refreshRow = document.createElement('div');
            refreshRow.style.cssText = 'padding:10px 0;border-top:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.07);margin-top:2px;';
            const refreshBtn = makeBtn('Refresh');
            refreshBtn.onclick = () => openSettings();
            refreshRow.appendChild(refreshBtn);
            stBody.appendChild(refreshRow);
            const isResolved = d => {
                const st = d.state ?? {};
                return (st.process === 'running') && (st.fairplay === 'ready') &&
                       (st.session === 'valid' || d?.capabilities?.cbcs === true);
            };
            if (!isResolved(drm)) {
                const gen = _settingsGen;
                const poll = setInterval(async () => {
                    // Stops with this opening of the dialog; waits while another tab is shown.
                    if (gen !== _settingsGen || !document.getElementById('adam-settings-dialog')?.open) { clearInterval(poll); return; }
                    if (!wrap.isConnected) return;
                    const d = await fetchDRM().catch(() => null);
                    if (!d) return;
                    renderStatusRows(d).forEach((row, i) => applyStatusRow(valEls[i].el, row));
                    if (accountSignedIn(d) !== accountSignedIn(drm) || _losslessReady(d) !== _losslessReady(drm)) { clearInterval(poll); openSettings(); return; }
                    if (isResolved(d)) clearInterval(poll);
                }, 2000);
            }
            return wrap;
        }

        function _buildDisplaySection(prefs) {
            const { wrap, body: dBody } = makeSection('Display');
            const RST = FF+'border:none;background:rgb(var(--adam-ink,255 255 255) / 0.08);color:rgb(var(--adam-ink,255 255 255) / 0.45);border-radius:4px;padding:2px 6px;font-size:11px;cursor:pointer;margin-left:6px;flex-shrink:0;';
            function makeResetBtn(label, onClick) {
                const b = document.createElement('button'); b.title = `Reset ${label}`; b.innerHTML = _svgReset; b.style.cssText = RST;
                b.onmouseenter = () => b.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.8)';
                b.onmouseleave = () => b.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.45)';
                b.onclick = onClick; return b;
            }
            const blurVal = document.createElement('span');
            blurVal.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.5);width:38px;text-align:right;';
            blurVal.textContent = `${cleanBlur(prefs.glassBlur)}px`;
            const blurSl = document.createElement('input');
            blurSl.type = 'range'; blurSl.min = GLASS.blur.min; blurSl.max = GLASS.blur.max; blurSl.step = 4; blurSl.value = cleanBlur(prefs.glassBlur);
            blurSl.style.cssText = 'flex:1;accent-color:#fc3c44;margin:0 10px;';
            blurSl.oninput = () => { blurVal.textContent = `${blurSl.value}px`; window.adamBridge.setGlassBlur(+blurSl.value); };
            const blurR = document.createElement('div');
            blurR.style.cssText = 'display:flex;align-items:center;flex:1;';
            blurR.appendChild(blurSl); blurR.appendChild(blurVal);
            blurR.appendChild(makeResetBtn('glass blur', () => { blurSl.value = GLASS.blur.def; blurVal.textContent = `${GLASS.blur.def}px`; window.adamBridge.setGlassBlur(GLASS.blur.def); }));
            dBody.appendChild(makeRow('Glass blur', blurR, 'Blur of the artwork that scrolls under the sidebar', false));
            const bgBlurVal = document.createElement('span');
            bgBlurVal.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.5);width:38px;text-align:right;';
            bgBlurVal.textContent = `${prefs.bgBlur ?? 18}px`;
            const bgBlurSl = document.createElement('input');
            bgBlurSl.type = 'range'; bgBlurSl.min = 0; bgBlurSl.max = 60; bgBlurSl.step = 2; bgBlurSl.value = prefs.bgBlur ?? 18;
            bgBlurSl.style.cssText = 'flex:1;accent-color:#fc3c44;margin:0 10px;';
            bgBlurSl.oninput = () => { bgBlurVal.textContent = `${bgBlurSl.value}px`; window.adamBridge.setBgBlur(+bgBlurSl.value); };
            const bgBlurR = document.createElement('div');
            bgBlurR.style.cssText = 'display:flex;align-items:center;flex:1;';
            bgBlurR.appendChild(bgBlurSl); bgBlurR.appendChild(bgBlurVal);
            bgBlurR.appendChild(makeResetBtn('background blur', () => { bgBlurSl.value = 18; bgBlurVal.textContent = '18px'; window.adamBridge.setBgBlur(18); }));
            // Windows blurs with the acrylic window (Theme settings), not a wallpaper image.
            // Windows blurs with the acrylic window (Theme settings); Hyprland blurs in the compositor, which this app
            // cannot adjust. In both the row would do nothing, so it is not shown.
            const bgBlurRow = makeRow('Background blur', bgBlurR, 'Wallpaper blur (requires a wallpaper to be set)', false);
            if (window.adamBridge.platform !== 'win32') dBody.appendChild(bgBlurRow);
            window.adamBridge.getThemeInfo().then(info => { if (info?.compositorBlur) bgBlurRow.remove(); }).catch(() => {});
            // Sidebar opacity edits a different stored value in each theme (engine/sidebar-glass.js): the accent
            // theme's sidebar colour, or the blur theme's veil. The slider follows the theme, so its range, value,
            // default and hint change with it; main.mjs applies the same rule when the value arrives.
            const navOpVal = document.createElement('span');
            navOpVal.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.5);width:38px;text-align:right;';
            const navOpSl = document.createElement('input');
            navOpSl.type = 'range'; navOpSl.step = 0.01;
            navOpSl.style.cssText = 'flex:1;accent-color:#fc3c44;margin:0 10px;';
            const navVals = { themeNavBgAlpha: prefs.themeNavBgAlpha, glassOpacity: prefs.glassOpacity };
            let navMode = document.body.getAttribute('data-adam-mode') || 'blur';
            const navOpR = document.createElement('div');
            navOpR.style.cssText = 'display:flex;align-items:center;flex:1;';
            const navOpRow = makeRow('Sidebar opacity', navOpR, sidebarOpacityControl(navMode).hint, false);
            const navOpHint = navOpRow.firstChild.children[1];
            function showNavOpacity() {
                const c = sidebarOpacityControl(navMode);
                navOpSl.min = c.min; navOpSl.max = c.max;
                const v = c.clean(navVals[c.pref]);
                navOpSl.value = v;
                navOpVal.textContent = Math.round(v * 100) + '%';
                navOpHint.textContent = c.hint;
            }
            function setNavOpacity(v) {
                const c = sidebarOpacityControl(navMode);
                navVals[c.pref] = c.clean(v);
                showNavOpacity();
                window.adamBridge.setNavOpacity(navVals[c.pref]);
            }
            navOpSl.oninput = () => setNavOpacity(navOpSl.value);
            navOpR.appendChild(navOpSl); navOpR.appendChild(navOpVal);
            navOpR.appendChild(makeResetBtn('sidebar opacity', () => setNavOpacity(sidebarOpacityControl(navMode).def)));
            showNavOpacity();
            // The Theme section announces a mode change; the resolved mode (which also depends on the desktop) comes from main.
            const onThemeMode = (e) => {
                if (!navOpSl.isConnected) { window.removeEventListener('adam:theme-mode', onThemeMode); return; }
                navMode = e.detail; showNavOpacity();
            };
            window.addEventListener('adam:theme-mode', onThemeMode);
            window.adamBridge.getThemeInfo().then(info => { if (info?.themeMode) { navMode = info.themeMode; showNavOpacity(); } }).catch(() => {});
            dBody.appendChild(navOpRow);
            const zoomVal = document.createElement('span');
            zoomVal.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.5);width:38px;text-align:right;';
            zoomVal.textContent = `${Math.round((prefs.zoomFactor ?? 1) * 100)}%`;
            const zoomSl = document.createElement('input');
            zoomSl.type = 'range'; zoomSl.min = 75; zoomSl.max = 150; zoomSl.step = 25; zoomSl.value = Math.round((prefs.zoomFactor ?? 1) * 100);
            zoomSl.style.cssText = 'flex:1;accent-color:#fc3c44;margin:0 10px;';
            zoomSl.oninput = () => { zoomVal.textContent = `${zoomSl.value}%`; window.adamBridge.setZoom(+zoomSl.value / 100); };
            const zoomR = document.createElement('div');
            zoomR.style.cssText = 'display:flex;align-items:center;flex:1;';
            zoomR.appendChild(zoomSl); zoomR.appendChild(zoomVal);
            zoomR.appendChild(makeResetBtn('zoom', () => { zoomSl.value = 100; zoomVal.textContent = '100%'; window.adamBridge.setZoom(1); }));
            dBody.appendChild(makeRow('Zoom', zoomR, null, false));
            const motionToggle = _adamIOSToggle(prefs.reduceMotion === true,
                v => window.adamBridge.setTweak('reduceMotion', v));
            dBody.appendChild(makeRow('Reduce animations', motionToggle,
                'Use still artwork and fewer transitions. Restart required.', false));
            const toggle = _adamIOSToggle(prefs.hideUpsell !== false,
                v => window.adamBridge.setTweak('hideUpsell', v));
            dBody.appendChild(makeRow('Hide upsell banners', toggle, null, false));
            const radioToggle = _adamIOSToggle(!!prefs.hideRadio,
                v => window.adamBridge.setTweak('hideRadio', v));
            dBody.appendChild(makeRow('Hide Radio', radioToggle, 'Remove Radio from the sidebar', true));
            return wrap;
        }

        async function _buildThemeSection(prefs) {
            const { wrap, body: thBody } = makeSection('Theme');
            const thInfo = await window.adamBridge.getThemeInfo().catch(() => ({ blurAvailable: true, themeMode: 'accent', themePalette: null, defaultPalette: null, themePresets: [], customCssPath: null }));
            const blurAvail = !!thInfo.blurAvailable;
            const st = {
                curMode: thInfo.themeMode || (blurAvail ? 'blur' : 'accent'),
                curPalette: thInfo.themePalette,
                thPresets: thInfo.themePresets || [],
            };
            // Stamp the active mode onto body so CSS mode-isolation rules apply
            // immediately — ensures blur ghost layers are hidden if we're in accent/custom.
            document.body.setAttribute('data-adam-mode', st.curMode);
            function renderCustomCss(container) {
                container.innerHTML = '';
                const pathDiv = document.createElement('div');
                pathDiv.style.cssText = FF+'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.5);padding:10px 0;word-break:break-all;min-height:32px;';
                pathDiv.textContent = thInfo.customCssPath || 'No file selected';
                container.appendChild(pathDiv);
                const btnsRow = document.createElement('div');
                btnsRow.style.cssText = 'display:flex;gap:6px;padding-bottom:10px;';
                const browseBtn = makeBtn('Browse & Import CSS');
                browseBtn.onclick = async () => {
                    const fp = await window.adamBridge.importThemeCss();
                    if (fp) { pathDiv.textContent = fp; thInfo.customCssPath = fp; }
                };
                const clearBtn = makeBtn('Clear');
                clearBtn.onclick = () => {
                    window.adamBridge.setThemeMode('custom');
                    pathDiv.textContent = 'No file selected';
                    thInfo.customCssPath = null;
                };
                const hint = document.createElement('div');
                hint.style.cssText = FF+'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.28);padding-top:4px;';
                hint.textContent = 'See adam-custom.example.css in the project root for the template.';
                btnsRow.appendChild(browseBtn); btnsRow.appendChild(clearBtn);
                container.appendChild(btnsRow);
                container.appendChild(hint);
            }
            const thContentArea = document.createElement('div');
            function renderThemeContent(mode) {
                thContentArea.innerHTML = '';
                if (mode === 'blur' && thInfo.acrylic) {
                    _adamRenderAcrylicControls(thContentArea, thInfo.acrylic);
                } else if (mode === 'blur') {
                    const info = document.createElement('div');
                    info.style.cssText = FF+'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.4);padding:12px 0;';
                    info.textContent = 'Your wallpaper is blurred and shown behind the app. Adjust intensity with the Background blur slider above.';
                    thContentArea.appendChild(info);
                            } else if (mode === 'accent') {
                    if (!st.curPalette) st.curPalette = thInfo.defaultPalette || {};
                    _adamRenderPaletteEditor(thContentArea, thInfo, st, _svgClose);
                } else {
                    renderCustomCss(thContentArea);
                }
            }
            const modeRow = document.createElement('div');
            modeRow.style.cssText = 'padding:12px 0;border-bottom:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.07);';
            const modeSeg = document.createElement('div');
            modeSeg.style.cssText = 'display:flex;background:rgb(var(--adam-ink,255 255 255) / 0.06);border-radius:8px;padding:2px;gap:2px;';
            const thModes = [
                { label: 'Blur', value: 'blur', disabled: false, tip: '' },
                { label: 'Accent', value: 'accent', disabled: false, tip: '' },
                { label: 'Custom CSS', value: 'custom', disabled: false, tip: '' },
            ];
            thModes.forEach(({ label, value, disabled, tip }) => {
                const btn = document.createElement('button');
                btn.textContent = label;
                btn.disabled = disabled;
                if (tip) btn.title = tip;
                const isActive = value === st.curMode;
                btn.style.cssText = `flex:1;padding:5px 0;border:none;border-radius:6px;${FF}font-size:12px;` +
                    `cursor:${disabled?'not-allowed':'pointer'};transition:background .15s,color .15s;` +
                    (isActive ? 'background:rgb(var(--adam-ink,255 255 255) / 0.18);color:rgb(var(--adam-ink,255 255 255) / 0.88);font-weight:500;' : 'background:transparent;color:rgb(var(--adam-ink,255 255 255) / 0.38);') +
                    (disabled ? 'opacity:0.3;' : '');
                btn.onclick = () => {
                    if (disabled) return;
                    st.curMode = value;
                    modeSeg.querySelectorAll('button').forEach((b, i) => {
                        const a = thModes[i].value === st.curMode;
                        b.style.background = a ? 'rgb(var(--adam-ink,255 255 255) / 0.18)' : 'transparent';
                        b.style.color = a ? 'rgb(var(--adam-ink,255 255 255) / 0.88)' : 'rgb(var(--adam-ink,255 255 255) / 0.38)';
                        b.style.fontWeight = a ? '500' : '';
                    });
                    // Each mode is fully isolated: set data-adam-mode first so the CSS isolation
                    // rules (ghost blur layers) fire immediately, then update the backend.
                    document.body.setAttribute('data-adam-mode', value);
                    window.adamBridge.setThemeMode(value);
                    window.dispatchEvent(new CustomEvent('adam:theme-mode', { detail: value }));
                    renderThemeContent(value);
                };
                modeSeg.appendChild(btn);
            });
            modeRow.appendChild(modeSeg);
            const artToggle = _adamIOSToggle(prefs.artTheme !== false, v => {
                window.adamBridge.setTweak('artTheme', v);
                window.dispatchEvent(new CustomEvent('adam:art-theme', { detail: v }));
            });
            // Light or dark: the system's setting, or fixed. The built-in colours follow it; the accent stays the theme's own.
            const appearanceSel = makeThemedSelect(document, { compact: true, minWidth: 120 });
            for (const [v, l] of [['dark', 'Dark'], ['light', 'Light'], ['system', 'Match system']]) appearanceSel.addOption(v, l);
            appearanceSel.value = thInfo.themeAppearance || 'system';
            appearanceSel.onchange = () => window.adamBridge.setThemeAppearance(appearanceSel.value);
            thBody.appendChild(makeRow('Appearance', appearanceSel.el || appearanceSel.wrap || appearanceSel, 'Light, dark, or follow the system', false));
            thBody.appendChild(makeRow('Album art theming', artToggle, 'Colour album and playlist pages with a palette from their artwork', false));
            const miniArtToggle = _adamIOSToggle(prefs.miniArtTheme !== false,
                v => window.adamBridge.setTweak('miniArtTheme', v));
            thBody.appendChild(makeRow('Mini player album art theming', miniArtToggle,
                'Tint the mini player with the colours of the current album art', false));
            thBody.appendChild(modeRow);
            thBody.appendChild(thContentArea);
            renderThemeContent(st.curMode);
            return wrap;
        }

        function _buildAudioSection(prefs, drmSignedIn, drmAvailable = true) {
            const { wrap, body: aqBody } = makeSection('Audio Quality');

            ensureDropdownStyles(document);
            // The toggle only records the preference. Lossless needs the DRM layer and a signed-in account; without
            // either, the toggle and the quality dropdown are shown as AAC / High Quality, greyed out, and the saved
            // preference is left alone so it comes back after signing in.
            const losslessUsable = drmAvailable && drmSignedIn;
            const losslessOn = prefs['lossless-enabled'] !== false && prefs['streaming-quality'] !== 'high-quality' && losslessUsable;
            // Always build the full option set — the greyed row prevents interaction when lossless is off,
            // and toggling on restores the saved choice.
            const qualityOpts = [
                { value: 'high-quality',    label: 'High Quality (AAC 256 kbps)' },
                { value: 'lossless',        label: 'Lossless (ALAC up to 24-bit / 48 kHz)' },
                { value: 'hi-res-lossless', label: 'Hi-Res Lossless (ALAC up to 24-bit / 192 kHz)' },
            ];
            const { wrap: sqWrap, setValue: setSQ } = _adamMakeQualityDropdown('streaming-quality', prefs, qualityOpts, value => {
                if (value === 'high-quality' && losslessToggle._cb.checked) losslessToggle.click();
            });
            // Clamp display to 'high-quality' when lossless is disabled — saved pref may be lossless/hi-res.
            if (!losslessOn) setSQ('high-quality');
            // Reset button lives outside the greyed row so it stays clickable even when
            // lossless is disabled — clicking it re-enables lossless and restores quality.
            const sqResetBtn = _adamMiniBtn(() => {
                // Re-enable lossless toggle if it was off.
                if (!losslessToggle._cb.checked) losslessToggle.click(); // runs the toggle's own handler
                setSQ('lossless');
                prefs['streaming-quality'] = 'lossless';
                window.adamBridge?.setTweak('streaming-quality', 'lossless');
                shared._streamingQuality = 'lossless';
                _syncQualityFlags();
            }, _svgReset);
            if (!losslessUsable) { sqResetBtn.style.opacity = '0.38'; sqResetBtn.style.pointerEvents = 'none'; }
            // Wrap: greyed dropdown + always-active reset side by side.
            const sqInner = document.createElement('div');
            sqInner.style.cssText = 'flex:1;display:flex;align-items:center;gap:8px;';
            const sqQualityWrap = document.createElement('div');
            sqQualityWrap.style.cssText = 'flex:1;display:flex;align-items:center;gap:8px;';
            sqQualityWrap.append(sqWrap);
            sqInner.append(sqQualityWrap, sqResetBtn);
            // Grey only the dropdown half, not the reset button, while lossless is off.
            function _applyLosslessRowState(on) {
                sqQualityWrap.style.opacity = on ? '1' : '0.38';
                sqQualityWrap.style.pointerEvents = on ? '' : 'none';
            }
            _applyLosslessRowState(losslessOn);
            const sqRow = makeRow('Streaming', sqInner,
                !drmAvailable ? 'AAC only: this build has no DRM layer'
                    : drmSignedIn ? null : 'Sign in to Apple Music to stream lossless; AAC plays until then',
                true);

            let _onLosslessChange = null;
            const losslessToggle = _adamIOSToggle(losslessOn, v => {
                prefs['lossless-enabled'] = v;
                window.adamBridge?.setTweak('lossless-enabled', v);
                _applyLosslessRowState(v);
                if (!v) {
                    setSQ('high-quality');
                    shared._streamingQuality = 'high-quality';
                } else {
                    const sq = prefs['streaming-quality'];
                    const tier = sq === 'high-quality' ? prefs['lossless-tier'] : sq;
                    const savedSQ = tier === 'hi-res-lossless' ? 'hi-res-lossless' : 'lossless';
                    prefs['streaming-quality'] = savedSQ;
                    window.adamBridge?.setTweak('streaming-quality', savedSQ);
                    setSQ(savedSQ);
                    shared._streamingQuality = savedSQ;
                }
                _syncQualityFlags(); // what the pre-warm reads must follow the toggle
                _onLosslessChange?.(v);
            });
            if (!losslessUsable) {
                losslessToggle.style.opacity = '0.4';
                losslessToggle.style.pointerEvents = 'none';
                losslessToggle.title = drmAvailable ? 'Sign in to Apple Music to use lossless'
                    : 'Lossless needs the DRM layer, which this build does not include';
            }
            aqBody.appendChild(makeRow('Lossless Audio', losslessToggle,
                !drmAvailable ? 'Not available: this build has no DRM layer, so AAC plays'
                    : drmSignedIn ? 'Stream lossless audio (ALAC) when available'
                                  : 'Sign in to Apple Music to enable; AAC plays until then',
                false));
            aqBody.appendChild(sqRow);
            // Direct audio output: off by default; the engine says whether this platform has it.
            aqBody.appendChild(buildDirectOutputRow({ engine: ENGINE, bridge: window.adamBridge, prefs }));

            // Spatial Audio (Dolby Atmos through Cavern). The first switch-on shows Cavern's licence and offers the download; once
            // accepted and installed, the toggle just switches.
            const atmosToggle = _adamIOSToggle(!!prefs['atmos-enabled'], async v => {
                if (!v) {
                    window.adamBridge?.setTweak('atmos-enabled', false);
                    await _atmosRefresh();
                    return;
                }
                const status = await fetch(`${ENGINE}/api/v1/cavern`).then(r => (r.ok ? r.json() : null)).catch(() => null);
                const cur = await window.adamBridge?.getPrefs() ?? {};
                let ok = canEnableAtOnce(status, cur);
                if (!ok) {
                    ok = await showAtmosPopup({ ENGINE, status, openUrl: u => window.adamBridge?.openExternal?.(u) });
                    if (ok) window.adamBridge?.setTweak('atmos-cavern-ok', true);
                }
                atmosToggle._cb.checked = ok;
                window.adamBridge?.setTweak('atmos-enabled', ok);
                await _atmosRefresh();
            });
            aqBody.appendChild(makeRow('Spatial Audio (Atmos)', atmosToggle,
                'Render Dolby Atmos tracks with Cavern. The first time, you are asked to accept its licence and download it', false));
            aqBody.appendChild(buildLayoutRow({ ENGINE, makeRow }));

            return { wrap, onLosslessChange: fn => { _onLosslessChange = fn; } };
        }

        async function _buildCacheSection() {
            const { wrap, body: cBody } = makeSection('Playback Cache');
            const cacheStats = await fetch(`${ENGINE}/api/v1/cache/stats`).then(r => r.json()).catch(() => null);
            const mvCacheInfo = await fetch(`${ENGINE}/api/v1/cache/mv`).then(r => r.json()).catch(() => null);
            const persist = cacheStats?.persistent;
            if (persist?.available !== false) {
                const usedMB   = Math.round((persist?.sizeBytes ?? 0) / (1024 * 1024));
                const limitMB  = Math.round((persist?.limitBytes ?? 500 * 1024 * 1024) / (1024 * 1024));
                const ttlDays  = persist?.ttlDays ?? 5;
                const songsSubhead = document.createElement('div');
                songsSubhead.style.cssText = FF + 'font-size:10px;font-weight:600;letter-spacing:0.06em;color:rgb(var(--adam-ink,255 255 255) / 0.35);padding:12px 0 4px;text-transform:uppercase;';
                songsSubhead.textContent = 'Songs';
                cBody.appendChild(songsSubhead);
                const pct = limitMB > 0 ? Math.min(100, Math.round(usedMB / limitMB * 100)) : 0;
                const barWrap = document.createElement('div');
                barWrap.style.cssText = 'flex:1;';
                const barBg = document.createElement('div');
                barBg.style.cssText = 'height:4px;background:rgb(var(--adam-ink,255 255 255) / 0.12);border-radius:2px;overflow:hidden;margin-bottom:4px;';
                const barFill = document.createElement('div');
                barFill.style.cssText = `height:100%;width:${pct}%;background:#fc3c44;border-radius:2px;`;
                barBg.appendChild(barFill);
                const barLabel = document.createElement('div');
                barLabel.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.4);';
                barLabel.textContent = `${usedMB} MB / ${limitMB} MB`;
                barWrap.appendChild(barBg); barWrap.appendChild(barLabel);
                cBody.appendChild(makeRow('Song cache used', barWrap, 'Frequently played songs cached to disk', false));
                const szVal = document.createElement('span');
                szVal.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.5);min-width:62px;text-align:right;white-space:nowrap;flex-shrink:0;';
                szVal.textContent = `${limitMB} MB`;
                const szSl = document.createElement('input');
                szSl.type = 'range'; szSl.min = 100; szSl.max = 10000; szSl.step = 100; szSl.value = limitMB;
                szSl.style.cssText = 'flex:1;accent-color:#fc3c44;';
                szSl.oninput = () => { szVal.textContent = `${szSl.value} MB`; };
                szSl.onchange = () => {
                    const v = +szSl.value;
                    window.adamBridge?.setPref('persistLimitMB', v);
                    fetch(`${ENGINE}/api/v1/cache/config`, { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ persistLimitMB: v }) }).catch(() => {});
                };
                const szResetBtn = _adamMiniBtn(() => {
                    szSl.value = 500; szVal.textContent = '500 MB';
                    window.adamBridge?.setPref('persistLimitMB', 500);
                    fetch(`${ENGINE}/api/v1/cache/config`, { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ persistLimitMB: 500 }) }).catch(() => {});
                }, _svgReset);
                const szRow = document.createElement('div');
                szRow.style.cssText = 'display:flex;align-items:center;flex:1;gap:8px;';
                szRow.append(szSl, szVal, szResetBtn);
                cBody.appendChild(makeRow('Cache size limit', szRow, null, false));
                const ttlInp = document.createElement('input');
                ttlInp.type = 'number'; ttlInp.min = 1; ttlInp.max = 365; ttlInp.value = ttlDays;
                ttlInp.style.cssText = FF + 'width:60px;padding:4px 8px;border-radius:6px;border:none;font-size:13px;background:rgb(var(--adam-ink,255 255 255) / 0.12);color:rgb(var(--adam-ink,255 255 255) / 0.85);text-align:center;';
                ttlInp.onchange = () => {
                    const v = Math.min(365, Math.max(1, Math.round(+ttlInp.value) || 5));
                    ttlInp.value = v;
                    window.adamBridge?.setPref('persistTTLDays', v);
                    fetch(`${ENGINE}/api/v1/cache/config`, { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ persistTTLDays: v }) }).catch(() => {});
                };
                const ttlWrap = document.createElement('div');
                ttlWrap.style.cssText = 'display:flex;align-items:center;gap:6px;';
                ttlWrap.appendChild(ttlInp);
                const ttlUnit = document.createElement('span');
                ttlUnit.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.5);';
                ttlUnit.textContent = 'days';
                ttlWrap.appendChild(ttlUnit);
                const ttlResetBtn = _adamMiniBtn(() => {
                    ttlInp.value = 5;
                    window.adamBridge?.setPref('persistTTLDays', 5);
                    fetch(`${ENGINE}/api/v1/cache/config`, { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ persistTTLDays: 5 }) }).catch(() => {});
                }, _svgReset);
                ttlWrap.appendChild(ttlResetBtn);
                cBody.appendChild(makeRow('Expiry', ttlWrap, 'Songs unused longer than this are removed', false));
                const clearRow = document.createElement('div');
                clearRow.style.cssText = 'padding:10px 0;display:flex;gap:6px;';
                const clearSongsBtn = makeBtn('Clear Songs');
                clearSongsBtn.onclick = () => {
                    fetch(`${ENGINE}/api/v1/cache/playback?what=persistent`, { method: 'DELETE' }).then(() => openSettings()).catch(() => {});
                };
                const clearAudioSegBtn = makeBtn('Clear Audio Cache');
                clearAudioSegBtn.title = 'Clears cached AAC audio HLS segments (~/.cache/adam/engine/segments/)';
                clearAudioSegBtn.onclick = () => {
                    fetch(`${ENGINE}/api/v1/cache/playback?what=segments`, { method: 'DELETE' }).then(() => openSettings()).catch(() => {});
                };
                clearRow.appendChild(clearSongsBtn);
                clearRow.appendChild(clearAudioSegBtn);
                cBody.appendChild(clearRow);
            }

            // ── MV cache — inlined inside Playback Cache card ──────────────────────
            const mvSubhead = document.createElement('div');
            mvSubhead.style.cssText = FF + 'font-size:10px;font-weight:600;letter-spacing:0.06em;color:rgb(var(--adam-ink,255 255 255) / 0.35);padding:14px 0 4px;text-transform:uppercase;border-top:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.1);margin-top:2px;';
            mvSubhead.textContent = 'Music Video';
            cBody.appendChild(mvSubhead);

            const mvEnabled = mvCacheInfo?.enabled ?? true;
            const mvMaxBytes = mvCacheInfo?.maxBytes ?? (2 * 1024 * 1024 * 1024);
            const mvSizeBytes = mvCacheInfo?.sizeBytes ?? 0;
            const mvMaxGB = +(mvMaxBytes / (1024 * 1024 * 1024)).toFixed(1);
            const mvUsedMB = Math.round(mvSizeBytes / (1024 * 1024));
            const mvMaxMBLabel = Math.round(mvMaxBytes / (1024 * 1024));
            const mvPct = mvMaxBytes > 0 ? Math.min(100, Math.round(mvSizeBytes / mvMaxBytes * 100)) : 0;

            // MV cache used bar
            const mvBarWrap = document.createElement('div');
            mvBarWrap.style.cssText = 'flex:1;';
            const mvBarBg = document.createElement('div');
            mvBarBg.style.cssText = 'height:4px;background:rgb(var(--adam-ink,255 255 255) / 0.12);border-radius:2px;overflow:hidden;margin-bottom:4px;';
            const mvBarFill = document.createElement('div');
            mvBarFill.style.cssText = `height:100%;width:${mvPct}%;background:#fc3c44;border-radius:2px;`;
            mvBarBg.appendChild(mvBarFill);
            const mvBarLabel = document.createElement('div');
            mvBarLabel.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.4);';
            const mvQuality = mvCacheInfo?.quality;
            mvBarLabel.textContent = mvQuality
                ? `${mvUsedMB} MB / ${mvMaxMBLabel} MB · ${mvQuality}`
                : `${mvUsedMB} MB / ${mvMaxMBLabel} MB`;
            mvBarWrap.appendChild(mvBarBg); mvBarWrap.appendChild(mvBarLabel);
            cBody.appendChild(makeRow('Cache used', mvBarWrap, null, false));

            const mvToggle = _adamIOSToggle(mvEnabled, v => {
                mvCapSl.disabled = !v;
                fetch(`${ENGINE}/api/v1/cache/mv`, {
                    method: 'PUT',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({ enabled: v }),
                }).catch(() => {});
            });
            cBody.appendChild(makeRow('Cache MV segments', mvToggle, 'Stores downloaded video segments so replays start instantly', false));

            const mvMaxMB = Math.round(mvMaxGB * 1024);
            const mvCapVal = document.createElement('span');
            mvCapVal.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.5);min-width:62px;text-align:right;white-space:nowrap;flex-shrink:0;';
            mvCapVal.textContent = `${mvMaxMB} MB`;
            const mvCapSl = document.createElement('input');
            mvCapSl.type = 'range'; mvCapSl.min = 512; mvCapSl.max = 20480; mvCapSl.step = 512;
            mvCapSl.value = mvMaxMB;
            mvCapSl.style.cssText = 'flex:1;accent-color:#fc3c44;';
            mvCapSl.disabled = !mvEnabled;
            mvCapSl.oninput = () => { mvCapVal.textContent = `${mvCapSl.value} MB`; };
            mvCapSl.onchange = () => {
                fetch(`${ENGINE}/api/v1/cache/mv`, {
                    method: 'PUT',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({ maxBytes: Math.round(+mvCapSl.value * 1024 * 1024) }),
                }).catch(() => {});
            };
            const mvCapResetBtn = _adamMiniBtn(() => {
                mvCapSl.value = 2048; mvCapVal.textContent = '2048 MB';
                fetch(`${ENGINE}/api/v1/cache/mv`, { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ maxBytes: 2 * 1024 * 1024 * 1024 }) }).catch(() => {});
            }, _svgReset);
            const mvCapRow = document.createElement('div');
            mvCapRow.style.cssText = 'display:flex;align-items:center;flex:1;gap:8px;';
            mvCapRow.append(mvCapSl, mvCapVal, mvCapResetBtn);
            cBody.appendChild(makeRow('Capacity limit', mvCapRow, 'LRU eviction — oldest segments removed when limit is reached', false));

            const mvClearRow = document.createElement('div');
            mvClearRow.style.cssText = 'padding:10px 0;display:flex;gap:6px;';
            const mvClearBtn = makeBtn('Clear MV Cache');
            mvClearBtn.onclick = () => {
                fetch(`${ENGINE}/api/v1/cache/mv`, { method: 'DELETE' }).then(() => openSettings()).catch(() => {});
            };
            mvClearRow.appendChild(mvClearBtn);
            cBody.appendChild(mvClearRow);

            return wrap;
        }

        function _buildContentMarkersRows(dlBody, prefs, makeRow, makeIOSToggle, makeMiniBtn) {
            dlBody.appendChild(_dlSubhead('Content Markers'));
            function makeMarkerInput(prefKey, defaultVal) {
                const inp = document.createElement('input');
                inp.type = 'text'; inp.value = prefs[prefKey] || defaultVal; inp.maxLength = 8;
                inp.style.cssText = FF + 'width:60px;padding:4px 8px;border-radius:7px;text-align:center;background:rgb(var(--adam-ink,255 255 255) / 0.08);border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.15);color:rgb(var(--adam-ink,255 255 255) / 0.88);font-size:12.5px;font-family:ui-monospace,monospace;outline:none;transition:border-color 0.15s;';
                inp.onfocus = () => { inp.style.borderColor = 'rgba(252,60,68,0.5)'; };
                inp.onblur  = () => { inp.style.borderColor = 'rgb(var(--adam-ink,255 255 255) / 0.15)'; };
                inp.oninput = () => window.adamBridge?.setTweak(prefKey, inp.value);
                return inp;
            }
            function makeMarkerControl(prefKey, defaultVal) {
                const inp = makeMarkerInput(prefKey, defaultVal);
                const resetBtn = makeMiniBtn('', () => { inp.value = defaultVal; window.adamBridge?.setTweak(prefKey, defaultVal); });
                const w = document.createElement('div'); w.style.cssText = 'display:flex;align-items:center;gap:6px;';
                w.append(inp, resetBtn); return w;
            }
            function makeDependentRow(label, control) {
                const w = document.createElement('div');
                w.style.cssText = 'display:flex;align-items:center;padding:9px 0 9px 14px;border-bottom:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.07);';
                const lbl = document.createElement('div'); lbl.style.cssText = FF + 'flex:1;font-size:13px;color:rgb(var(--adam-ink,255 255 255) / 0.45);'; lbl.textContent = label;
                if (control.style) control.style.marginLeft = 'auto';
                w.append(lbl, control); return w;
            }
            function makeMarkerRow(label, prefKey, marker, hint, isLast) {
                const on = prefKey === 'explicit-enabled' ? prefs[prefKey] !== false : !!(prefs[prefKey]);
                const inpRow = makeDependentRow('Marker text', makeMarkerControl(prefKey.replace('-enabled', '-marker'), marker));
                inpRow.style.display = on ? '' : 'none';
                dlBody.appendChild(makeRow(label,
                    makeIOSToggle(on, v => { window.adamBridge?.setTweak(prefKey, v); inpRow.style.display = v ? '' : 'none'; }),
                    hint, isLast));
                dlBody.appendChild(inpRow);
            }
            makeMarkerRow('Explicit content',      'explicit-enabled', '[E]', 'Add [E] to filenames of explicit tracks', false);
            makeMarkerRow('Clean content',         'clean-enabled',    '[C]', 'Add [C] to filenames of clean/censored tracks', false);
            makeMarkerRow('Apple Digital Masters', 'adm-enabled',      '[M]', 'Add [M] to filenames of tracks mastered for Apple Music', true);
        }

        function _buildDownloadsSection(prefs, tools, drmSignedIn, drmAvailable = true) {
            const { wrap, body: dlBody } = makeSection('Downloads');
            function makeIOSToggle(on, onChange) { return _adamIOSToggle(on, onChange); }
            function makeMiniBtn(_, onClick) { return _adamMiniBtn(onClick, _svgReset); }
            // Lossless and hi-res options require DRM AND lossless pref enabled.
            const losslessAllowed = drmSignedIn && prefs['lossless-enabled'] !== false;
            let previewEl = null;
            function updatePreview() {
                if (!previewEl) return;
                const trackTmpl = prefs['dl-filename-track'] || '{track_number:02d} - {title}';
                const albumTmpl = prefs['dl-dirname-album'] || '{album_artist}/{year} - {album}';
                previewEl.textContent = _dlRenderTemplate(albumTmpl) + '/' + _dlRenderTemplate(trackTmpl) + '.m4a';
            }
            function makeTemplateRow(label, presets, savedValue, prefKey, suffix) {
                return _adamMakeTemplateRow(label, presets, savedValue, prefKey, suffix, prefs, updatePreview);
            }

            // ── Filename ──
            dlBody.appendChild(_dlSubhead('Filename'));
            const TRACK_PRESETS = [
                { value: '{track_number:02d} - {title}', label: 'Track# - Title' },
                { value: '{title}',                       label: 'Title only' },
                { value: '{artist} - {title}',            label: 'Artist - Title' },
            ];
            const ALBUM_PRESETS = [
                { value: '{album_artist}/{year} - {album}', label: 'Artist/Year - Album' },
                { value: '{album_artist}/{album}',           label: 'Artist/Album' },
                { value: '{album}',                          label: 'Album only' },
            ];
            dlBody.appendChild(makeRow('Track filename',
                makeTemplateRow('Track filename', TRACK_PRESETS, prefs['dl-filename-track'] || TRACK_PRESETS[0].value, 'dl-filename-track', '.m4a'),
                null, false));
            dlBody.appendChild(makeRow('Album folder',
                makeTemplateRow('Album folder', ALBUM_PRESETS, prefs['dl-dirname-album'] || ALBUM_PRESETS[0].value, 'dl-dirname-album', '/'),
                null, false));
            const previewWrap = document.createElement('div');
            previewWrap.style.cssText = FF + 'font-size:10.5px;color:rgb(var(--adam-ink,255 255 255) / 0.3);font-family:ui-monospace,monospace;padding:4px 0 10px;word-break:break-all;';
            previewEl = previewWrap;
            dlBody.appendChild(previewWrap);
            updatePreview();

            // ── Format ──
            dlBody.appendChild(_dlSubhead('Format'));
            // Always build full option set so the dropdown menu stays complete after re-enabling lossless.
            // The same list as the streaming dropdown; signed out it shows High Quality and is greyed out.
            const fullQualityOpts = [
                { value: 'high-quality',    label: 'High Quality (AAC 256 kbps)' },
                { value: 'lossless',        label: 'Lossless (ALAC up to 24-bit / 48 kHz)' },
                { value: 'hi-res-lossless', label: 'Hi-Res Lossless (ALAC up to 24-bit / 192 kHz)' },
            ];
            const { wrap: dlQWrap, setValue: setDlQ } = _adamMakeQualityDropdown('dl-quality', prefs, fullQualityOpts);
            // Clamp display to 'high-quality' when lossless is unavailable.
            if (!losslessAllowed) setDlQ('high-quality');
            const dlQReset = makeMiniBtn('', () => {
                if (!_dlLosslessOn) return;
                setDlQ('lossless');
                window.adamBridge?.setTweak('dl-quality', 'lossless');
            });
            const dlQInner = document.createElement('div');
            dlQInner.style.cssText = 'flex:1;display:flex;align-items:center;gap:8px;';
            const dlQDropWrap = document.createElement('div');
            dlQDropWrap.style.cssText = 'flex:1;display:flex;align-items:center;gap:8px;';
            dlQDropWrap.appendChild(dlQWrap);
            dlQInner.append(dlQDropWrap, dlQReset);
            let _dlLosslessOn = losslessAllowed;
            function applyDlLossless(on) {
                _dlLosslessOn = on;
                dlQDropWrap.style.opacity = on ? '1' : '0.38';
                dlQDropWrap.style.pointerEvents = on ? '' : 'none';
                dlQReset.style.opacity = on ? '1' : '0.38';
                if (!on) {
                    setDlQ('high-quality');
                } else {
                    setDlQ(prefs['dl-quality'] || 'lossless');
                }
            }
            applyDlLossless(losslessAllowed);
            dlBody.appendChild(makeRow('Quality', dlQInner,
                !drmSignedIn ? (drmAvailable ? 'Sign in to Apple Music to download lossless'
                                             : 'Lossless downloads need the DRM layer, which this build does not include') : null,
                true));

            // ── FFmpeg indicator — right-aligned status control in a makeRow ──
            // The engine runs ffmpeg and reports what it found: whether it works, its version and encoders. The row
            // checks again each time Settings opens and whenever the custom path changes.
            const ffmpegIndCtrl = document.createElement('div');
            ffmpegIndCtrl.style.cssText = 'display:flex;align-items:center;gap:6px;';
            const ffmpegDot = document.createElement('span');
            const ffmpegLabel = document.createElement('span');
            ffmpegLabel.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.7);';
            ffmpegIndCtrl.append(ffmpegDot, ffmpegLabel);
            const ffmpegRow = makeRow('FFmpeg', ffmpegIndCtrl, 'Checking…', false);
            dlBody.appendChild(ffmpegRow);
            const ffmpegSub = ffmpegRow.firstChild.children[1];

            const ffmpegToggle = makeIOSToggle(!!(prefs['dl-ffmpeg-enabled']), v => window.adamBridge?.setTweak('dl-ffmpeg-enabled', v));
            dlBody.appendChild(makeRow('Convert with FFmpeg', ffmpegToggle, 'Re-encode downloaded files with FFmpeg', false));

            function applyFfmpeg(info) {
                const found = info?.available === true;
                const enc = info?.encoders; // an older engine sends no encoder list
                const canEncode = !enc || enc.aac === true || enc.flac === true;
                const usable = found && canEncode;
                ffmpegDot.style.cssText = `display:inline-block;width:8px;height:8px;border-radius:50%;flex-shrink:0;background:${usable ? '#34c759' : found ? '#ff9f0a' : '#ff3b30'};`;
                const missing = !found && (!info?.error || info.error === 'not found');
                ffmpegLabel.textContent = found ? (info.version || 'Available') : missing ? 'Not found' : 'Not working';
                ffmpegSub.textContent = !found ? (missing ? 'Install FFmpeg or set a custom path below' : info.error)
                    : !canEncode ? 'This FFmpeg has no AAC or FLAC encoder, so it cannot re-encode downloads'
                    : enc ? `Available for re-encoding (${[enc.aac && 'AAC', enc.flac && 'FLAC'].filter(Boolean).join(', ')})`
                    : 'Available for re-encoding';
                ffmpegToggle.style.opacity = usable ? '' : '0.4';
                ffmpegToggle.style.pointerEvents = usable ? '' : 'none';
                ffmpegToggle.title = usable ? '' : 'FFmpeg is not available';
                if (!usable) ffmpegToggle._cb.checked = false; // shown off; the saved preference is left alone
            }
            applyFfmpeg(tools?.ffmpeg);
            let ffmpegCheck = 0;
            function recheckFfmpeg(customPath) {
                const mine = ++ffmpegCheck; // a slow answer must not overwrite a newer one
                fetch(`${ENGINE}/api/v1/tools?ffmpegPath=${encodeURIComponent(customPath || '')}`)
                    .then(r => r.json())
                    .then(t => { if (mine === ffmpegCheck) applyFfmpeg(t?.ffmpeg); })
                    .catch(() => {});
            }
            recheckFfmpeg(prefs['ffmpeg-path']);

            // FFmpeg custom path — lets users point to a non-PATH ffmpeg binary.
            const ffmpegPathInp = document.createElement('input');
            ffmpegPathInp.type = 'text';
            ffmpegPathInp.placeholder = 'Default (from PATH)';
            ffmpegPathInp.value = prefs['ffmpeg-path'] || '';
            ffmpegPathInp.style.cssText = FF + 'flex:1;min-width:0;padding:5px 9px;border-radius:7px;background:rgb(var(--adam-ink,255 255 255) / 0.07);border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.14);color:rgb(var(--adam-ink,255 255 255) / 0.85);font-size:11.5px;font-family:ui-monospace,monospace;outline:none;transition:border-color 0.15s;';
            ffmpegPathInp.onfocus = () => { ffmpegPathInp.style.borderColor = 'rgba(252,60,68,0.5)'; };
            ffmpegPathInp.onblur  = () => { ffmpegPathInp.style.borderColor = 'rgb(var(--adam-ink,255 255 255) / 0.14)'; const v = ffmpegPathInp.value.trim(); window.adamBridge?.setTweak('ffmpeg-path', v); recheckFfmpeg(v); };
            const ffmpegPathRow = document.createElement('div');
            ffmpegPathRow.style.cssText = 'display:flex;align-items:center;gap:6px;flex:1;';
            ffmpegPathRow.appendChild(ffmpegPathInp);
            dlBody.appendChild(makeRow('FFmpeg path', ffmpegPathRow, 'Leave blank to use system PATH', false));

            const embedArtToggle = makeIOSToggle(prefs['dl-embed-art'] !== false, v => window.adamBridge?.setTweak('dl-embed-art', v));
            dlBody.appendChild(makeRow('Embed artwork', embedArtToggle, null, false));

            // ── MV format ──
            dlBody.appendChild(_dlSubhead('Music Video'));
            const MV_RES_OPTS = [
                { value: 'best',  label: 'Best Available' },
                { value: '4k',    label: '4K (2160p)' },
                { value: '1080p', label: '1080p' },
                { value: '720p',  label: '720p' },
                { value: '480p',  label: '480p' },
            ];
            const { wrap: mvResDd } = _dlDropdown(MV_RES_OPTS, prefs['dl-mv-quality'] || 'best', v => {
                if (!drmSignedIn) return;
                window.adamBridge?.setTweak('dl-mv-quality', v);
            });
            if (!drmSignedIn) { mvResDd.style.opacity = '0.38'; mvResDd.style.pointerEvents = 'none'; }
            dlBody.appendChild(makeRow('Resolution', mvResDd,
                drmSignedIn ? null : 'Music video downloads are available once the DRM session is ready',
                false));

            const ART_OPTS = [
                { value: '600',  label: '600 × 600' },
                { value: '1200', label: '1200 × 1200' },
                { value: '3000', label: '3000 × 3000' },
            ];
            const { wrap: artDd } = _dlDropdown(ART_OPTS, prefs['dl-artwork-size'] || '1200', v => window.adamBridge?.setTweak('dl-artwork-size', v));
            dlBody.appendChild(makeRow('Artwork size', artDd, null, false));

            // ── Lyrics ──
            dlBody.appendChild(_dlSubhead('Lyrics'));
            const lyricsToggle = makeIOSToggle(prefs['dl-lyrics'] !== false, v => window.adamBridge?.setTweak('dl-lyrics', v));
            dlBody.appendChild(makeRow('Embed lyrics', lyricsToggle, null, false));

            // ── Content markers ──
            _buildContentMarkersRows(dlBody, prefs, makeRow, makeIOSToggle, makeMiniBtn);

            // ── Queue ──
            dlBody.appendChild(_dlSubhead('Queue'));
            dlBody.appendChild(makeRow('Retry on fail',
                makeIOSToggle(prefs['retry-on-fail'] !== false, v => window.adamBridge?.setTweak('retry-on-fail', v)),
                'Automatically retry a failed download', false));
            const RETRY_TIMEOUT_OPTS = [
                { value: 15,  label: '15 seconds' },
                { value: 30,  label: '30 seconds' },
                { value: 60,  label: '1 minute' },
                { value: 300, label: '5 minutes' },
            ];
            const { wrap: retryToDd } = _dlDropdown(RETRY_TIMEOUT_OPTS, parseInt(prefs['retry-timeout'] ?? '30', 10),
                v => window.adamBridge?.setTweak('retry-timeout', parseInt(v, 10)));
            dlBody.appendChild(makeRow('Retry after', retryToDd, null, false));
            return { wrap, applyLossless: applyDlLossless };
        }

        async function _buildPlaybackSection(prefs) {
            const { wrap, body } = makeSection('Playback');

            // Resume playback on launch
            const resumeRaw = await window.adamBridge?.storeRead('resumeEnabled').catch(() => null);
            const resumeOn  = resumeRaw !== 'false' && resumeRaw !== false;
            const resumeToggle = _adamIOSToggle(resumeOn, async (v) => {
                shared._resumeEnabled = v;
                await window.adamBridge?.storeWrite('resumeEnabled', String(v)).catch(() => {});
                if (!v) _resumeClear();
            });
            body.appendChild(makeRow('Resume on launch', resumeToggle,
                'Offer to restore your last queue and position on launch', false));

            // Sound Check (loudness normalization) — experimental
            const scRaw = await window.adamBridge?.storeRead('soundCheckEnabled').catch(() => null);
            const scOn  = scRaw === 'true' || scRaw === true;
            const scToggle = _adamIOSToggle(scOn, async (v) => {
                await window.adamBridge?.storeWrite('soundCheckEnabled', String(v)).catch(() => {});
                _scSetEnabled(v);
            });
            body.appendChild(makeRow('Loudness Normalisation', scToggle,
                'Normalize track loudness to a consistent level (experimental)', false));

            // ── Crossfade (AAC only) ──────────────────────────────────────────────
            // Mode selector: Off / Automatic / Manual. Automatic uses Apple's default
            // length with the dynamic skip logic; Manual exposes a 1–12s slider.
            const _xfModes = ['off', 'auto', 'adaptive', 'manual'];
            const xfModeInit = _xfModes.includes(prefs?.['crossfade-mode'])
                ? prefs['crossfade-mode']
                : ((Number(prefs?.['crossfade-sec']) || 0) > 0 ? 'manual' : 'off');
            const xfManualInit = Math.min(12, Math.max(1, Number(prefs?.['crossfade-sec']) || 6));

            // Manual seconds slider (its own row; shown only in Manual mode).
            const xfVal = document.createElement('span');
            xfVal.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.5);width:38px;text-align:right;';
            xfVal.textContent = `${xfManualInit}s`;
            const xfSl = document.createElement('input');
            xfSl.type = 'range'; xfSl.min = 1; xfSl.max = 12; xfSl.step = 1; xfSl.value = xfManualInit;
            xfSl.style.cssText = 'flex:1;accent-color:#fc3c44;margin:0 10px;';
            xfSl.oninput = () => { const v = +xfSl.value; xfVal.textContent = `${v}s`; _xfSetManualSec(v); };
            const xfSecInner = document.createElement('div');
            xfSecInner.style.cssText = 'display:flex;align-items:center;flex:1;';
            xfSecInner.append(xfSl, xfVal);
            const xfSecRow = makeRow('Duration', xfSecInner, null, false);
            xfSecRow.style.paddingLeft = '14px';

            // Sub-option rows.
            const gaplessOn = prefs?.['xf-preserve-gapless'] !== false;
            const gaplessToggle = _adamIOSToggle(gaplessOn, (v) => {
                shared._xfPreserveGapless = v;
                window.adamBridge?.setTweak('xf-preserve-gapless', v);
            });
            const gaplessRow = makeRow('Keep albums gapless', gaplessToggle,
                'Skip crossfade between consecutive tracks of the same album', false);
            gaplessRow.style.paddingLeft = '14px';

            const stationOn = prefs?.['xf-station'] !== false;
            const stationToggle = _adamIOSToggle(stationOn, (v) => {
                shared._xfStationEnabled = v;
                window.adamBridge?.setTweak('xf-station', v);
            });
            const stationRow = makeRow('Crossfade autoplay & stations', stationToggle,
                'Wait for the next recommended track so it fades in consistently', false);
            stationRow.style.paddingLeft = '14px';

            // Show/hide dependent rows for the current mode.
            const xfApplyMode = (mode) => {
                xfSecRow.style.display  = mode === 'manual' ? '' : 'none';
                const on = mode !== 'off';
                gaplessRow.style.display = on ? '' : 'none';
                stationRow.style.display = on ? '' : 'none';
            };
            const { wrap: xfModeWrap } = _adamMakeQualityDropdown('crossfade-mode', { 'crossfade-mode': xfModeInit }, [
                { value: 'off',      label: 'Off' },
                { value: 'auto',     label: 'Automatic (Smart)' },
                { value: 'adaptive', label: 'Automatic (Adaptive)' },
                { value: 'manual',   label: 'Manual' },
            ], (mode) => { _xfSetMode(mode); xfApplyMode(mode); });
            body.appendChild(makeRow('Crossfade', xfModeWrap,
                'Off · Smart (fixed) · Adaptive (per-track) · Manual — AAC only', false));
            body.appendChild(xfSecRow);
            body.appendChild(gaplessRow);
            body.appendChild(stationRow);
            xfApplyMode(xfModeInit);

            // Discord Rich Presence
            const discordRaw = await window.adamBridge?.storeRead('discordEnabled').catch(() => null);
            const discordOn  = discordRaw === 'true' || discordRaw === true;
            const discordToggle = _adamIOSToggle(discordOn, async (v) => {
                shared._discordEnabled = v;
                await window.adamBridge?.storeWrite('discordEnabled', String(v)).catch(() => {});
                if (v) _discordUpdateNow();
                else window.adamBridge?.discordDisable?.();
            });
            // Its own section: it lives on the Account tab, not with the playback options.
            const { wrap: discordWrap, body: discordBody } = makeSection('Discord');
            discordBody.appendChild(makeRow('Discord Rich Presence', discordToggle,
                'Show the current track on your Discord profile (requires a client ID in main.mjs)', true));

            return { wrap, discordWrap };
        }

        // Settings → Links: which URL schemes Adam claims as the system handler (the list and the
        // choices live in the main process; adam:// is always on).
        function _buildLinksSection() {
            const { wrap, body } = makeSection('Links');
            const intro = document.createElement('div');
            intro.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.42);line-height:1.5;padding:2px 0 10px;';
            intro.textContent = 'Choose which links open in Adam. adam:// links always work. Turning a scheme on makes Adam the app your system uses for it, replacing Apple\'s Music app or another player for those links. Plain https://music.apple.com links open in your browser; turn on music:// and use the "Open in Music" button on the website to send them here.';
            body.appendChild(intro);
            const rows = document.createElement('div');
            body.appendChild(rows);
            const render = (list) => {
                rows.textContent = '';
                let group = null;
                for (const s of list) {
                    if (s.group !== group) {
                        group = s.group;
                        const h = document.createElement('div');
                        h.textContent = s.groupTitle;
                        h.style.cssText = FF + 'font-size:10px;font-weight:600;letter-spacing:0.06em;text-transform:uppercase;color:rgb(var(--adam-ink,255 255 255) / 0.5);padding:12px 0 2px;';
                        rows.appendChild(h);
                    }
                    const toggle = _adamIOSToggle(s.enabled, async (v) => {
                        try { render(await window.adamBridge.linksSet(s.scheme, v)); }
                        catch (e) { console.warn('[Adam Links] could not change', s.scheme, e?.message || e); }
                    });
                    const status = !s.enabled ? '' : (s.active ? ' · active' : ' · not active yet: check your system default apps');
                    rows.appendChild(makeRow(s.scheme + '://', toggle, s.note + status, false));
                }
            };
            window.adamBridge?.linksGet?.().then(render).catch(() => {});
            return { wrap };
        }

        // Settings → Startup: launch at login and start minimised. Both are off by default. The main process reads the
        // real state from the system (the user can also remove the entry outside Adam), so every change re-renders from it.
        function _buildStartupSection() {
            const { wrap, body } = makeSection('Startup');
            const note = document.createElement('div');
            note.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.42);line-height:1.5;padding:2px 0 8px;display:none;';
            body.appendChild(note);
            const rows = document.createElement('div');
            body.appendChild(rows);
            // How Adam starts in this session, and what to install when there is no tray (selectable, to copy the command).
            const info = document.createElement('div');
            info.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.42);line-height:1.5;padding:8px 0 2px;white-space:pre-wrap;user-select:text;display:none;';
            body.appendChild(info);
            const render = (st) => {
                rows.textContent = '';
                rows.style.opacity = st.supported ? '' : '0.45';
                rows.style.pointerEvents = st.supported ? '' : 'none';
                note.style.display = st.supported ? 'none' : '';
                note.textContent = st.reason || '';
                const change = async (key, on) => {
                    try { render(await window.adamBridge.startupSet(key, on)); }
                    catch (e) { console.warn('[Adam Startup] could not change', key, e?.message || e); refresh(); }
                };
                rows.appendChild(makeRow('Launch at login', _adamIOSToggle(st.launchAtLogin, (v) => change('launchAtLogin', v)),
                    'Start Adam when you sign in to your computer', false));
                rows.appendChild(makeRow('Start minimised', _adamIOSToggle(st.startMinimized, (v) => change('startMinimized', v)),
                    'Open in the system tray instead of showing the window. Applies when launching at login.', true));
                const hints = [];
                if (st.supported && st.note) hints.push(st.note);
                if (st.supported && st.tray && !st.tray.likely && st.tray.message) hints.push(st.tray.message + ' Until then, Start minimised puts the window in the taskbar instead.');
                info.textContent = hints.join('\n\n');
                info.style.display = hints.length ? '' : 'none';
            };
            const refresh = () => window.adamBridge?.startupGet?.().then(render).catch(() => {});
            refresh();
            return { wrap };
        }

        function _buildShortcutsSection() {
            const { wrap, body } = makeSection('Keyboard Shortcuts');

            // Master enable toggle.
            const enToggle = _adamIOSToggle(shared._hotkeysEnabled, async (v) => {
                shared._hotkeysEnabled = v;
                await window.adamBridge?.storeWrite('hotkeysEnabled', String(v)).catch(() => {});
            });
            body.appendChild(makeRow('In-app shortcuts', enToggle,
                'Control playback with the keyboard when the window is focused', false));

            // One reassignable row per action.
            const keyBtns = {};
            for (const act of _HOTKEY_ACTIONS) {
                const btn = makeBtn(_hotkeyKeyLabel(_hotkeyBindings[act.id]));
                btn.style.minWidth = '58px';
                keyBtns[act.id] = btn;
                btn.onclick = () => {
                    shared._hotkeyCapture?.(null); // another button still waiting for a key gets its label back
                    btn.textContent = 'Press a key…';
                    shared._hotkeyCapture = (key) => {
                        if (key) { _hotkeyBindings[act.id] = key; _hotkeySaveBindings(); }
                        btn.textContent = _hotkeyKeyLabel(_hotkeyBindings[act.id]);
                    };
                };
                body.appendChild(makeRow(act.label, btn, null, false));
            }

            // Reset to defaults.
            const resetRow = document.createElement('div');
            resetRow.style.cssText = 'padding:10px 0;display:flex;gap:6px;';
            const resetBtn = makeBtn('Reset to defaults');
            resetBtn.onclick = () => {
                for (const act of _HOTKEY_ACTIONS) {
                    _hotkeyBindings[act.id] = act.def;
                    if (keyBtns[act.id]) keyBtns[act.id].textContent = _hotkeyKeyLabel(act.def);
                }
                _hotkeySaveBindings();
            };
            resetRow.appendChild(resetBtn);
            body.appendChild(resetRow);

            return { wrap };
        }

        // Small helper: a labelled note line linking to a setup page (opens externally).
        function _scrobbleNote(html) {
            const n = document.createElement('div');
            n.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.42);line-height:1.5;padding:2px 0 10px;';
            n.innerHTML = html;
            n.querySelectorAll('a').forEach(a => {
                a.style.cssText = 'color:#fc3c44;text-decoration:none;';
                a.onclick = (e) => { e.preventDefault(); window.adamBridge?.openExternal?.(a.getAttribute('href')) ?? window.open(a.getAttribute('href')); };
            });
            return n;
        }

        async function _buildScrobbleSection() {
            const { wrap, body } = makeSection('Scrobbling');

            // ── Last.fm ──────────────────────────────────────────────────────────
            body.appendChild(_scrobbleSubhead('Last.fm'));
            const lf = await window.adamBridge?.lastfmStatus().catch(() => null) ?? {};

            // Auto-seed hardcoded credentials if not yet stored.
            if (LASTFM_API_KEY && (!lf.apiKey || !lf.secretSet)) {
                await window.adamBridge?.lastfmSetCredentials({ apiKey: LASTFM_API_KEY, secret: LASTFM_API_SECRET }).catch(() => {});
                Object.assign(lf, { apiKey: LASTFM_API_KEY, secretSet: true, configured: true });
            }

            const lfVal = document.createElement('div');
            lfVal.style.cssText = 'display:flex;align-items:center;gap:8px;';
            const lfConnected = () => {
                lfVal.innerHTML = '';
                lfVal.appendChild(statusVal(lf.username || 'connected', true));
                const disc = makeBtn('Disconnect');
                disc.onclick = async () => { await window.adamBridge?.lastfmDisconnect(); shared._lastfmConnected = false; openSettings(); };
                lfVal.appendChild(disc);
            };
            const lfDisconnected = () => {
                lfVal.innerHTML = '';
                const connect = makeBtn('Connect');
                connect.onclick = async () => {
                    const r = await window.adamBridge?.lastfmAuth();
                    if (r?.error) { connect.textContent = 'Error — retry'; return; }
                    connect.textContent = 'Finish connecting';
                    connect.onclick = async () => {
                        const s = await window.adamBridge?.lastfmSession(r.token);
                        if (s?.username) { shared._lastfmConnected = true; lf.username = s.username; lfConnected(); }
                        else { connect.textContent = 'Approve in the window, then retry'; }
                    };
                };
                lfVal.appendChild(connect);
            };
            (lf.connected ? lfConnected : lfDisconnected)();
            body.appendChild(makeRow('Account', lfVal, 'Log in and authorize Adam in the in-app Last.fm window', false));

            // ── ListenBrainz ─────────────────────────────────────────────────────
            body.appendChild(_scrobbleSubhead('ListenBrainz'));
            const lb = await window.adamBridge?.lbStatus().catch(() => null) ?? {};
            const lbCard = document.createElement('div');
            lbCard.style.cssText = FF +
                'display:flex;flex-direction:column;margin:4px 0 8px;' +
                'border-radius:8px;border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.12);overflow:hidden;';
            const lbInner = document.createElement('div');
            lbInner.style.cssText = 'display:flex;align-items:center;justify-content:space-between;' +
                'padding:8px 12px;background:rgb(var(--adam-ink,255 255 255) / 0.04);';
            const lbLabel = document.createElement('span');
            lbLabel.style.cssText = FF + 'font-size:12px;color:rgb(var(--adam-ink,255 255 255) / 0.5);flex:0 0 auto;margin-right:10px;';
            lbLabel.textContent = 'Account';
            const lbRight = document.createElement('div');
            lbRight.style.cssText = 'display:flex;align-items:center;gap:8px;flex:1;';
            lbInner.append(lbLabel, lbRight);
            lbCard.appendChild(lbInner);
            body.appendChild(lbCard);
            body.appendChild(_scrobbleNote(
                'Paste your token from <a href="https://listenbrainz.org/settings/">listenbrainz.org/settings</a> ' +
                '(the "User token" field). No app registration needed.'));

            const lbRenderConnected = () => {
                lbRight.innerHTML = '';
                lbRight.appendChild(statusVal(lb.username || 'connected', true));
                const disc = makeBtn('Disconnect');
                disc.onclick = async () => { await window.adamBridge?.lbDisconnect(); shared._lbConnected = false; openSettings(); };
                lbRight.appendChild(disc);
            };
            const lbRenderInput = () => {
                lbRight.innerHTML = '';
                const lbTokenInput = makeInput('password', 'User token');
                lbTokenInput.style.cssText = FF +
                    'flex:1;background:transparent;border:none;outline:none;padding:4px 0;' +
                    'font-size:13px;color:rgb(var(--adam-ink,255 255 255) / 0.85);';
                lbTokenInput.style.removeProperty('width');
                const lbConnBtn = makeBtn('Connect');
                lbConnBtn.onclick = async () => {
                    const tok = lbTokenInput.value.trim();
                    if (!tok) return;
                    lbConnBtn.textContent = '…';
                    lbConnBtn.disabled = true;
                    await window.adamBridge?.lbSetToken(tok);
                    const s = await window.adamBridge?.lbStatus();
                    if (s?.connected) { shared._lbConnected = true; lb.username = s.username; lb.connected = true; lbRenderConnected(); }
                    else { lbConnBtn.textContent = 'Invalid'; lbConnBtn.disabled = false; }
                };
                lbRight.append(lbTokenInput, lbConnBtn);
            };
            if (lb.connected) lbRenderConnected(); else lbRenderInput();

            return { wrap };
        }

        // Subheading divider inside a section body.
        function _scrobbleSubhead(text) {
            const h = document.createElement('div');
            h.style.cssText = FF + 'font-size:10px;font-weight:600;letter-spacing:0.06em;color:rgb(var(--adam-ink,255 255 255) / 0.35);' +
                'padding:14px 0 4px;text-transform:uppercase;';
            h.textContent = text;
            return h;
        }

        async function _buildHistorySection() {
            const { wrap, body: histBody } = makeSection('History');
            const histEnabledRaw = await window.adamBridge?.storeRead('historyEnabled').catch(() => null);
            const histIsEnabled = histEnabledRaw !== 'false' && histEnabledRaw !== false;
            const histToggle = _adamIOSToggle(histIsEnabled, async (v) => {
                shared._histEnabled = v;
                await window.adamBridge?.storeWrite('historyEnabled', String(v)).catch(() => {});
                _histInject();
            });
            histBody.appendChild(makeRow('Show in Up Next panel', histToggle, 'Display recently played tracks above the queue', false));
            const histClearRow = document.createElement('div');
            histClearRow.style.cssText = 'padding:10px 0;display:flex;gap:6px;';
            const histClearBtn = makeBtn('Clear History');
            histClearBtn.onclick = () => { _histClear(); openSettings(); };
            histClearRow.appendChild(histClearBtn);
            histBody.appendChild(histClearRow);
            return wrap;
        }

        async function _buildLibrarySection() {
            const { wrap, body: libBody } = makeSection('Library');
            const libStatus = await fetch(`${ENGINE}/api/v1/library/status`).then(r => r.json()).catch(() => ({}));
            const libSongs = libStatus.songs ?? 0;
            const libPl    = libStatus.playlists ?? 0;
            const libAt    = libStatus.syncedAt ? new Date(libStatus.syncedAt) : null;
            const libAtStr = libAt && libAt.getFullYear() > 2000
                ? libAt.toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' })
                : 'Never';
            const libStatEl = document.createElement('span');
            libStatEl.style.cssText = FF + 'color:rgb(var(--adam-ink,255 255 255) / 0.45);font-size:11px;';
            libStatEl.textContent = libSongs > 0 ? `${libSongs} songs · ${libPl} playlists · synced ${libAtStr}` : 'Not synced';
            libBody.appendChild(makeRow('Local library cache', libStatEl, 'Syncs your songs and playlists for instant queue-building', false));
            const libSyncRow = document.createElement('div');
            libSyncRow.style.cssText = 'padding:10px 0;border-top:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.07);display:flex;align-items:center;gap:8px;flex-wrap:wrap;';
            const libSyncBtn = makeBtn('Sync Now');
            const libSyncMsg = document.createElement('span');
            libSyncMsg.style.cssText = FF + 'font-size:11px;color:rgb(var(--adam-ink,255 255 255) / 0.4);flex:1;';
            libSyncBtn.onclick = async () => {
                libSyncBtn.disabled = true;
                libSyncBtn.textContent = 'Syncing…';
                libSyncMsg.textContent = 'Fetching songs…';
                try {
                    const result = await window._syncLibraryViaJS((count, phase) => {
                        if (typeof phase === 'string' && phase.startsWith('tracks:')) {
                            libSyncMsg.textContent = `Playlist tracks: ${phase.slice(7)}`;
                        } else if (phase === 'playlists') {
                            libSyncMsg.textContent = `Songs done (${count}). Fetching playlists…`;
                        } else {
                            libSyncMsg.textContent = `Songs: ${count}…`;
                        }
                    });
                    libSyncMsg.textContent = `Done — ${result.songs} songs, ${result.playlists} playlists`;
                    libStatEl.textContent = `${result.songs} songs · ${result.playlists} playlists · synced just now`;
                    libSyncBtn.textContent = 'Sync Now';
                    libSyncBtn.disabled = false;
                } catch (e) {
                    libSyncMsg.textContent = 'Error: ' + (e.message || String(e));
                    libSyncBtn.textContent = 'Sync Now';
                    libSyncBtn.disabled = false;
                }
            };
            libSyncRow.append(libSyncBtn, libSyncMsg);
            libBody.appendChild(libSyncRow);
            return wrap;
        }

        // ── Settings data pre-loader ───────────────────────────────────────────
        // Fetches DRM, tools and prefs in the background so they are ready before
        // the user clicks the cog.  openSettings() consumes the cached promise
        // (resolves immediately if data already arrived) then kicks off the next
        // warm cycle so reopens are equally fast.
        let _settingsPreload = null;
        function _warmSettingsCache() {
            _settingsPreload = Promise.all([
                fetchDRM().catch(() => ({ state: {}, capabilities: {}, backend: {} })),
                fetch(`${ENGINE}/api/v1/tools`).then(r => r.json()).catch(() => ({})),
                window.adamBridge.getPrefs().catch(() => ({})),
                fetch(`${ENGINE}/api/v1/capabilities`).then(r => r.json()).catch(() => ({})),
            ]);
            return _settingsPreload;
        }
        // Start warming shortly after page load so it doesn't race with critical
        // startup work, but is ready well before anyone can click the cog.
        setTimeout(_warmSettingsCache, 600);

        // ── Open settings — anchored to the account button ─────────────────────
        // Generation counter: each openSettings() call gets a unique ID.
        // After each await, stale callers (whose ID was superseded by a newer call)
        // bail out — preventing concurrent renders from appending duplicate sections.
        let _settingsGen = 0;
        let _settingsTab = 'account'; // the page that was open last, so a reopen (after sign-in, say) returns to it
        async function openSettings(tab) {
            if (typeof tab === 'string') _settingsTab = tab;
            const myGen = ++_settingsGen;
            const dlg = getDialog();
            dlg.innerHTML = '';
            eqEditor.subs.clear(); // the sections of the last opening are gone

            const closeBtn = document.createElement('button');
            closeBtn.id = 'adam-settings-close';
            closeBtn.textContent = '✕';
            closeBtn.style.cssText = FF +
                'background:rgb(var(--adam-surface,30 30 32) / 0.85);border:0.5px solid rgb(var(--adam-ink,255 255 255) / 0.13);border-radius:50%;' +
                'width:26px;height:26px;cursor:pointer;color:rgb(var(--adam-ink,255 255 255) / 0.6);font-size:12px;' +
                'display:flex;align-items:center;justify-content:center;margin-top:16px;' +
                'backdrop-filter:blur(8px);-webkit-backdrop-filter:blur(8px);transition:background 0.15s,color 0.15s;';
            closeBtn.onmouseenter = () => { closeBtn.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.14)'; closeBtn.style.color = '#fff'; };
            closeBtn.onmouseleave = () => { closeBtn.style.background = 'rgb(var(--adam-surface,30 30 32) / 0.85)'; closeBtn.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.6)'; };
            closeBtn.onclick = closeSettings;
            dlg.appendChild(closeBtn);

            const titleBar = document.createElement('div');
            titleBar.style.cssText = 'display:flex;align-items:center;gap:10px;padding:4px 0 4px;margin-top:-26px;';
            const title = document.createElement('h1');
            title.textContent = 'Adam Settings';
            title.style.cssText = FF + 'font-size:17px;font-weight:700;letter-spacing:-0.3px;margin:0;color:rgb(var(--adam-ink,255 255 255) / 0.95);';
            const savedBadge = document.createElement('span');
            savedBadge.style.cssText = FF + 'font-size:10px;color:#30d158;opacity:0;transition:opacity 0.3s;flex-shrink:0;';
            savedBadge.textContent = '✓ Saved';
            let _savedTimer = null;
            titleBar.append(title, savedBadge);
            dlg.appendChild(titleBar);

            const _bridge = window.adamBridge;
            if (_bridge._settingsRestore) _bridge._settingsRestore();
            const _realSetTweak = _bridge.setTweak.bind(_bridge);
            const _restoreProxy = () => { _bridge.setTweak = _realSetTweak; _bridge._settingsRestore = null; };
            _bridge._settingsRestore = _restoreProxy;
            _bridge.setTweak = (k, v) => {
                _realSetTweak(k, v);
                savedBadge.style.opacity = '1';
                clearTimeout(_savedTimer);
                _savedTimer = setTimeout(() => { savedBadge.style.opacity = '0'; }, 1400);
            };
            dlg.addEventListener('close', () => {
                _restoreProxy();
                // Re-warm for the next open now that prefs may have changed.
                _warmSettingsCache();
            }, { once: true });

            // Show the dialog immediately — sections populate as data arrives.
            if (!dlg.open) {
                dlg.classList.remove('adam-closing');
                dlg.classList.add('adam-opening');
                dlg.showModal();
                dlg.addEventListener('animationend', () => dlg.classList.remove('adam-opening'), { once: true });
            }

            // Consume the pre-loaded cache (resolves instantly if already warm)
            // then immediately start re-warming for the next open.
            // Account state must be current: a warmed snapshot can precede a login or a session restore.
            // Tools may come from the cache; authorization never does, and neither do preferences: a warmed copy
            // predates everything saved since, so the sliders showed old values on reopening (a local IPC call is cheap).
            const [drm, [, tools], prefs] = await Promise.all([
                fetchDRM().catch(() => ({ state: {}, capabilities: {}, backend: {} })),
                _settingsPreload ?? _warmSettingsCache(),
                window.adamBridge.getPrefs().catch(() => ({})),
            ]);
            _warmSettingsCache(); // refresh in background while sections render
            if (myGen !== _settingsGen) { _restoreProxy(); return; }

            // Lossless and hi-res are offered only while FairPlay is live. A saved account that has not (yet) brought
            // FairPlay up counts as signed in for the account row's poll below, but not for any lossless control.
            const drmSignedIn = _losslessReady(drm);
            // False for a build with no DRM layer: the session can never become ready, so lossless is not merely "later".
            // An older engine does not say, and counts as available.
            const drmAvailable = drm?.available !== false;

            // Build all async sections in parallel now that we have prefs.
            const [themeWrap, cacheWrap, { wrap: playbackWrap, discordWrap }, scrobbleWrap, historyWrap, libraryWrap, identityWrap] = await Promise.all([
                _buildThemeSection(prefs),
                _buildCacheSection(),
                _buildPlaybackSection(prefs),
                _buildScrobbleSection().then(r => r.wrap),
                _buildHistorySection(),
                _buildLibrarySection(),
                buildIdentitySection({ engine: ENGINE, bridge: window.adamBridge }),
            ]);
            if (myGen !== _settingsGen) { _restoreProxy(); return; }

            // Each section is built once, then sorted onto its tab: the dialog shows one page at a time.
            const { wrap: audioWrap, onLosslessChange } = _buildAudioSection(prefs, drmSignedIn, drmAvailable);
            const { wrap: dlWrap, applyLossless: applyDlLossless } = _buildDownloadsSection(prefs, tools, drmSignedIn, drmAvailable);
            // Wire lossless toggle → downloads quality row.
            onLosslessChange(applyDlLossless);
            const privacyWrap = await buildTelemetrySection();
            if (myGen !== _settingsGen) { _restoreProxy(); return; }
            const sections = {
                account: buildAccountSection(drm, openSettings),
                identity: identityWrap,
                audio: audioWrap,
                eq: buildEqSection({ ENGINE, onChange: () => window._adamEqSync?.() }),
                outputs: buildDevicesSection({ ENGINE }),
                playback: playbackWrap,
                discord: discordWrap,
                display: _buildDisplaySection(prefs),
                theme: themeWrap,
                library: libraryWrap,
                downloads: dlWrap,
                cache: cacheWrap,
                history: historyWrap,
                scrobble: scrobbleWrap,
                // Windows hands out link types through Settings → Apps → Default apps (the installer lists them), so only the
                // other desktops claim schemes from here.
                links: window.adamBridge.platform !== 'win32' ? _buildLinksSection().wrap : null,
                engine: _buildEngineStatusSection(drm),
                startup: _buildStartupSection().wrap,
                shortcuts: _buildShortcutsSection().wrap,
                privacy: privacyWrap,
                backup: buildBackupSection(),
                data: buildDataSection(),
            };
            mountTabs(document, dlg, arrangeSections(sections), {
                initial: _settingsTab,
                onSelect: id => { _settingsTab = id; dlg.scrollTop = 0; },
            });
        }

        // ── Settings cog + downloads button next to account row ───────────────
        // Apple SF Symbols–style gearshape.fill — 8-tooth gear with circular centre hole
        const COG_SVG = `<svg viewBox="0 0 24 24" fill="currentColor" width="100%" height="100%" style="display:block;padding:17%"><path d="M19.14 12.94c.04-.3.06-.61.06-.94 0-.32-.02-.64-.07-.94l2.03-1.58c.18-.14.23-.41.12-.61l-1.92-3.32c-.12-.22-.37-.29-.59-.22l-2.39.96c-.5-.38-1.03-.7-1.62-.94l-.36-2.54c-.05-.24-.24-.41-.48-.41h-3.84c-.24 0-.43.17-.47.41l-.36 2.54c-.59.24-1.13.56-1.62.94l-2.39-.96c-.22-.08-.47 0-.59.22L2.74 8.87c-.12.21-.08.47.12.61l2.03 1.58c-.05.3-.07.63-.07.94s.02.64.07.94l-2.03 1.58c-.18.14-.23.41-.12.61l1.92 3.32c.12.22.37.29.59.22l2.39-.96c.5.38 1.03.7 1.62.94l.36 2.54c.04.24.24.41.48.41h3.84c.24 0 .44-.17.47-.41l.36-2.54c.59-.24 1.13-.56 1.62-.94l2.39.96c.22.08.47 0 .59-.22l1.92-3.32c.12-.22.07-.47-.12-.61l-2.03-1.58zM12 15.6c-1.98 0-3.6-1.62-3.6-3.6s1.62-3.6 3.6-3.6 3.6 1.62 3.6 3.6-1.62 3.6-3.6 3.6z"/></svg>`;
        // Apple Music Android ic_swipe_download — bold solid downward arrow
        const DOWNLOAD_SVG = `<svg viewBox="0 0 24 24" fill="currentColor" width="100%" height="100%" style="display:block;padding:19%"><path d="M11.9952,21.1159C12.3277,21.1159 12.6697,20.9829 12.8977,20.7359L19.12,14.5136C19.3765,14.2571 19.5,13.9531 19.5,13.6396C19.5,12.9462 19.006,12.4522 18.341,12.4522C17.9801,12.4522 17.6856,12.6042 17.4671,12.8322L15.3011,14.9791L13.1352,17.4395L13.2112,15.3781L13.2112,4.254C13.2112,3.5035 12.7172,3 11.9952,3C11.2733,3 10.7793,3.5035 10.7793,4.254L10.7793,15.3781L10.8648,17.4395L8.6894,14.9791L6.5329,12.8322C6.3049,12.6042 6.0199,12.4522 5.659,12.4522C4.994,12.4522 4.5,12.9462 4.5,13.6396C4.5,13.9531 4.6235,14.2571 4.88,14.5136L11.0928,20.7359C11.3303,20.9829 11.6628,21.1159 11.9952,21.1159Z"/></svg>`;
        // Mini-player / PiP glyph — window with an inset panel bottom-right.
        const MINI_SVG = `<svg viewBox="0 0 14 11" fill="none" stroke="currentColor" width="100%" height="100%" style="display:block;padding:25% 22%;box-sizing:border-box"><rect x="0.75" y="0.75" width="12.5" height="9.5" rx="1.75" style="stroke-width:1;fill:none"/><rect x="7" y="5.5" width="6" height="4" rx="1" style="fill:currentColor;stroke:none"/></svg>`;
        function findAccountRow() {
            // account-menu is confirmed via vision-glass.js selectors.
            const nav = document.querySelector('nav.navigation') || document.querySelector('nav');
            if (!nav) return null;
            return (
                nav.querySelector('[data-testid="account-menu"]') ||
                nav.querySelector('[class*="account-menu"]') ||
                nav.querySelector('[class*="account"]') ||
                nav.querySelector('[class*="Account"]') ||
                nav.querySelector('[aria-haspopup="true"]') ||
                nav.querySelector('[aria-haspopup="menu"]') ||
                // Last-resort: bottom-most li containing an img (profile photo)
                [...nav.querySelectorAll('li')].reverse().find(li => li.querySelector('img')) ||
                null
            );
        }

        // Buttons live in nav.navigation directly (same as vision-glass #adam-nav-buttons)
        // so they're never clipped by account-menu's own overflow/stacking context.
        const _szN = 28;
        let _cogResizeObs = null;
        let _cogRow = null; // account row the cog buttons were last placed against

        function mountSettingsCog() {
            const accountRow = findAccountRow();
            const nav = document.querySelector('nav.navigation') || document.querySelector('nav');
            if (!accountRow || !nav) return;

            let cog = document.getElementById('adam-settings-cog');
            let dlBtn = document.getElementById('adam-downloads-btn');
            let miniBtn = document.getElementById('adam-miniplayer-btn');

            if (!cog) {
                cog = document.createElement('button');
                cog.id = 'adam-settings-cog';
                cog.title = 'Adam Settings';
                cog.innerHTML = COG_SVG;
                _styleNavBtn(cog);
                cog.onclick = (e) => { e.stopPropagation(); openSettings(); };
                nav.appendChild(cog);
            }
            if (!dlBtn) {
                dlBtn = document.createElement('button');
                dlBtn.id = 'adam-downloads-btn';
                dlBtn.title = 'Downloads';
                dlBtn.innerHTML = DOWNLOAD_SVG;
                _styleNavBtn(dlBtn);
                dlBtn.onclick = (e) => { e.stopPropagation(); window.__adamToggleDownloads?.(); };
                nav.appendChild(dlBtn);
            }
            if (!miniBtn) {
                miniBtn = document.createElement('button');
                miniBtn.id = 'adam-miniplayer-btn';
                miniBtn.title = 'Mini Player';
                miniBtn.setAttribute('aria-label', 'Mini Player');
                miniBtn.innerHTML = MINI_SVG;
                _styleNavBtn(miniBtn);
                miniBtn.onclick = (e) => { e.stopPropagation(); window.adamBridge?.toggleMiniPlayer?.(); };
                nav.appendChild(miniBtn);
            }
            _positionCogButtons(nav, accountRow, cog, dlBtn, miniBtn);
            _cogRow = accountRow;

            if (!_cogResizeObs) {
                _cogResizeObs = new ResizeObserver(() => {
                    const row = findAccountRow();
                    const n   = document.querySelector('nav.navigation') || document.querySelector('nav');
                    const c   = document.getElementById('adam-settings-cog');
                    const d   = document.getElementById('adam-downloads-btn');
                    const m   = document.getElementById('adam-miniplayer-btn');
                    if (row && n && c && d && m) _positionCogButtons(n, row, c, d, m);
                });
            }
            // Observing an element twice is a no-op; a re-mounted sidebar brings new elements.
            _cogResizeObs.observe(nav);
            _cogResizeObs.observe(accountRow);
        }

        function _styleNavBtn(btn) {
            const sz = _szN + 'px';
            btn.style.cssText = [
                'position:absolute',
                `width:${sz}`,
                `height:${sz}`,
                'border-radius:50%',
                'border:none',
                'background:rgb(var(--adam-ink,255 255 255) / 0.10)',
                'color:rgb(var(--adam-ink,255 255 255) / 0.55)',
                'cursor:pointer',
                'display:flex',
                'align-items:center',
                'justify-content:center',
                'transition:background 0.15s,color 0.15s',
                '-webkit-app-region:no-drag',
                'flex-shrink:0',
                'box-sizing:border-box',
                'z-index:200',
            ].join(';');
            btn.onmouseenter = () => { btn.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.20)'; btn.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.9)'; };
            btn.onmouseleave = () => { btn.style.background = 'rgb(var(--adam-ink,255 255 255) / 0.10)'; btn.style.color = 'rgb(var(--adam-ink,255 255 255) / 0.55)'; };
        }

        function _positionCogButtons(nav, accountRow, cog, dlBtn, miniBtn) {
            const navRect = nav.getBoundingClientRect();
            const rowRect = accountRow.getBoundingClientRect();
            if (!navRect.height || !rowRect.height) return;
            const top = rowRect.top - navRect.top + (rowRect.height - _szN) / 2;
            const gap = 8;
            cog.style.top   = `${top}px`;
            cog.style.right = '10px';
            dlBtn.style.top   = `${top}px`;
            dlBtn.style.right = `${10 + _szN + gap}px`;
            miniBtn.style.top   = `${top}px`;
            miniBtn.style.right = `${10 + 2 * (_szN + gap)}px`;
        }

        // Watch the entire document so the cog re-mounts after SPA navigation
        // replaces the sidebar (observing only parent misses parent-level removals).
        // Runs on every frame the page changes, so stay cheap while the buttons are in place:
        // remounting re-runs the account-row search and two forced layouts (getBoundingClientRect).
        // The ResizeObserver above repositions them when the sidebar or the row changes size.
        watchDomSettled(() => {
            if (_cogRow?.isConnected &&
                document.getElementById('adam-settings-cog')?.isConnected &&
                document.getElementById('adam-downloads-btn')?.isConnected &&
                document.getElementById('adam-miniplayer-btn')?.isConnected) return;
            if (findAccountRow()) mountSettingsCog();
        });

        window.__adamOpenEngineSettings = openSettings;

        // Kill gradient/vignette overlay elements that CSS selectors miss
    })();
}
