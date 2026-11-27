// Carries out an adam:// / Apple Music deep link once MusicKit is ready. Takes mk and the parsed
// intent as parameters — no shared state of its own.
export async function _deepLinkOpen(mk, intent) {
    const { type, id, sf } = intent;
    if (!id) return;
    console.log(`[Adam DeepLink] type=${type} id=${id} sf=${sf}`);

    // Honour the link's storefront if different from current
    if (sf && sf !== mk.storefrontId) {
        try { await mk.changeUserStorefront(sf); } catch (_) {}
    }

    try {
        switch (type) {
            case 'song':
                await mk.setQueue({ song: id });
                await mk.play();
                break;
            case 'album':
                await mk.setQueue({ album: id });
                await mk.play();
                break;
            case 'playlist':
                await mk.setQueue({ playlist: id });
                await mk.play();
                break;
            case 'music-video':
                await mk.setQueue({ musicVideo: id });
                await mk.play();
                break;
            case 'artist':
                // Artist pages aren't directly queueable; push to the web player's router.
                history.pushState({}, '', `/artist/${id}`);
                window.dispatchEvent(new PopStateEvent('popstate'));
                break;
            default:
                console.warn(`[Adam DeepLink] unknown type: ${type}`);
        }
    } catch (e) {
        console.error('[Adam DeepLink] navigation error:', e.message);
    }
}
