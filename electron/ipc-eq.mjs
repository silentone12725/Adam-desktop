// EQ file I/O: save/open dialogs for the EQ Studio's EqualizerAPO / JSON import-export.
import { ipcMain, dialog } from 'electron/main';
import { readFileSync, writeFileSync, statSync } from 'fs';
import path from 'path';

export function registerEqIpc(deps) {
    const { getWin, str, safeName } = deps;

    ipcMain.handle('eq:save-file', async (_, arg) => {
        const { filename, content } = arg || {};
        if (typeof content !== 'string' || content.length > 5 * 1024 * 1024) return false;
        const { canceled, filePath } = await dialog.showSaveDialog(getWin(), {
            defaultPath: safeName(path.basename(String(filename || 'eq.txt'))),
            filters: [
                { name: 'EqualizerAPO config', extensions: ['txt'] },
                { name: 'JSON', extensions: ['json'] },
                { name: 'All files', extensions: ['*'] },
            ],
        });
        if (canceled || !filePath) return false;
        try { writeFileSync(filePath, content, 'utf8'); } catch { return false; }
        return true;
    });

    ipcMain.handle('eq:open-file', async (_, arg) => {
        const { filters } = arg || {};
        const okFilters = Array.isArray(filters) && filters.length <= 8 && filters.every(f =>
            str(f?.name, 64) && Array.isArray(f.extensions) && f.extensions.length <= 16 &&
            f.extensions.every(e => typeof e === 'string' && /^[A-Za-z0-9*]{1,10}$/.test(e)));
        const { canceled, filePaths } = await dialog.showOpenDialog(getWin(), {
            properties: ['openFile'],
            filters: okFilters ? filters : [
                { name: 'EqualizerAPO / text / JSON', extensions: ['txt', 'json', 'csv'] },
                { name: 'All files', extensions: ['*'] },
            ],
        });
        if (canceled || !filePaths.length) return null;
        // A picked file is read whole into the main process and sent to the page: refuse anything larger than a preset file.
        try {
            if (statSync(filePaths[0]).size > 5 * 1024 * 1024) return null;
            return readFileSync(filePaths[0], 'utf8');
        } catch { return null; }
    });
}
