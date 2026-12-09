// Runs `fn` once, for the first message on `channel` whose sender passes `allowed(event, channel)`.
// A message from any other sender is reported through `onRefused` and ignored, and does not use up the one shot.
// ipcMain.once cannot do this: it fires for whichever sender comes first.
export function onceFromSender(emitter, channel, allowed, fn, onRefused = () => {}) {
    const handler = (event, ...args) => {
        if (!allowed(event, channel)) { onRefused(event); return; }
        emitter.removeListener(channel, handler);
        fn(event, ...args);
    };
    emitter.addListener(channel, handler);
    return () => emitter.removeListener(channel, handler);
}
