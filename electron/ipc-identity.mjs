// File dialogs for exporting and importing a device identity. The engine never receives a path: this module shows
// the native save/open dialog, reads or writes the file here, and only the bytes cross to and from the engine.
// An export is an encrypted zip, but it is still a secret, so it is written private (0600).
import { ipcMain, dialog, app } from 'electron/main';
import path from 'path';
import { open, writeFile } from 'fs/promises';

export const MAX_BUNDLE_BYTES = 256 * 1024; // keep equal to MaxBundleBytes in engine/core/drm/identity_bundle.go
const MIN_BUNDLE_BYTES = 26;

/** A file name made from a label: letters, digits and a few marks only; never a path. */
export function exportFileName(label) {
    const base = String(label ?? '').normalize('NFKD').replace(/[^A-Za-z0-9 ._-]+/g, '').replace(/\s+/g, ' ').replace(/^[ .]+/, '').trim().slice(0, 40);
    return `${base && base !== '.' && base !== '..' ? base : 'identity'}.adamid.zip`;
}

const looksLikeZip = (b) => b.length >= MIN_BUNDLE_BYTES && b[0] === 0x50 && b[1] === 0x4b;

const asBytes = (v) => {
    if (v instanceof Uint8Array) return v;
    if (v instanceof ArrayBuffer) return new Uint8Array(v);
    return null;
};

export function registerIdentityIpc({
    getWin = () => null,
    showSave = (w, o) => (w ? dialog.showSaveDialog(w, o) : dialog.showSaveDialog(o)),
    showOpen = (w, o) => (w ? dialog.showOpenDialog(w, o) : dialog.showOpenDialog(o)),
    downloadsDir = () => app.getPath('downloads'),
    write = (p, data) => writeFile(p, data, { mode: 0o600, flag: 'w' }),
    openFile = open,
} = {}) {
    const win = () => { const w = getWin(); return w && !w.isDestroyed?.() ? w : null; };

    ipcMain.handle('identity:save-file', async (_e, label, data) => {
        const bytes = asBytes(data);
        if (!bytes || bytes.length > MAX_BUNDLE_BYTES || !looksLikeZip(bytes)) return { ok: false, error: 'invalid' };
        const res = await showSave(win(), {
            title: 'Export device identity',
            defaultPath: path.join(downloadsDir(), exportFileName(label)),
            filters: [{ name: 'Adam identity (zip)', extensions: ['zip'] }],
            buttonLabel: 'Export',
        });
        if (res.canceled || !res.filePath) return { ok: false, canceled: true };
        try {
            await write(res.filePath, Buffer.from(bytes));
        } catch {
            return { ok: false, error: 'write' };
        }
        return { ok: true, name: path.basename(res.filePath) };
    });

    ipcMain.handle('identity:open-file', async () => {
        const res = await showOpen(win(), {
            title: 'Import device identity',
            properties: ['openFile'],
            filters: [{ name: 'Adam identity (zip)', extensions: ['zip'] }],
            buttonLabel: 'Import',
        });
        if (res.canceled || !res.filePaths?.[0]) return { ok: false, canceled: true };
        let handle;
        try {
            handle = await openFile(res.filePaths[0], 'r');
            const info = await handle.stat();
            if (!info.isFile() || info.size > MAX_BUNDLE_BYTES) return { ok: false, error: 'too-large' };
            // One byte more than the size is read, so a file that grew after the check shows up as a mismatch.
            const buf = Buffer.alloc(info.size + 1);
            const { bytesRead } = await handle.read(buf, 0, buf.length, 0);
            if (bytesRead !== info.size) return { ok: false, error: 'changed' };
            const bytes = new Uint8Array(buf.subarray(0, bytesRead));
            if (!looksLikeZip(bytes)) return { ok: false, error: 'invalid' };
            return { ok: true, bytes };
        } catch {
            return { ok: false, error: 'read' };
        } finally {
            await handle?.close().catch(() => {});
        }
    });
}
