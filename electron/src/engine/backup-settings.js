// Settings → System → Back up and restore: one JSON file with preferences, the manual EQ and the output presets.
import { FF, makeSection, makeRow, makeBtn } from './settings-ui-primitives.js';

export function buildBackupSection(bridge = window.adamBridge) {
    const { wrap, body } = makeSection('Backup');
    const msg = document.createElement('div');
    msg.style.cssText = FF + 'font-size:11px;min-height:15px;padding:8px 0 4px;color:rgb(var(--adam-ink,255 255 255) / 0.45);';
    const say = (t, bad) => { msg.textContent = t; msg.style.color = bad ? '#ff6b6b' : 'rgb(var(--adam-ink,255 255 255) / 0.45)'; };

    const save = makeBtn('Back up…');
    save.onclick = async () => {
        try {
            const text = await bridge.settingsBackup();
            const a = document.createElement('a');
            a.href = URL.createObjectURL(new Blob([text], { type: 'application/json' }));
            a.download = `adam-settings-${new Date().toISOString().slice(0, 10)}.json`;
            document.body.appendChild(a); a.click(); a.remove();
            setTimeout(() => URL.revokeObjectURL(a.href), 4000);
            say('Backup saved. It holds no sign-in or tokens.');
        } catch (e) { say('Backup failed: ' + (e?.message || e), true); }
    };
    const file = document.createElement('input');
    file.type = 'file'; file.accept = '.json,application/json'; file.style.display = 'none';
    const restore = makeBtn('Restore…');
    restore.onclick = () => file.click();
    file.onchange = async () => {
        const f = file.files?.[0];
        file.value = '';
        if (!f) return;
        try {
            const r = await bridge.settingsRestore(await f.text());
            say(r.ok ? 'Restored. Adam is restarting…' : r.error, !r.ok);
        } catch (e) { say('Restore failed: ' + (e?.message || e), true); }
    };
    const both = document.createElement('div');
    both.style.cssText = 'display:flex;gap:8px;';
    both.append(save, restore, file);
    body.appendChild(makeRow('Settings file', both, 'Preferences, theme, the manual equalizer and your output presets. Not your sign-in, tokens or caches', true));
    body.appendChild(msg);
    return wrap;
}
