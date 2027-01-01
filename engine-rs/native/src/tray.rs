//! The system tray icon, with the Electron app's menu: show or hide the window, maximise, playback, the mini player,
//! restart and exit. A click on the icon shows or hides the window; a middle click plays or pauses.
//!
//! Linux speaks the StatusNotifierItem protocol with `com.canonical.dbusmenu` for the menu (KDE, waybar, the GNOME AppIndicator
//! extension, and every other shell with a tray host). Windows uses `Shell_NotifyIconW` on a hidden message window.
//! Where there is no tray host the icon is simply absent: [`Tray::start`] returns None and the app behaves as before
//! (closing the window then closes the app, because a hidden window with no way back would be a lost player).



/// What the tray asks the app to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayCmd {
    /// Show the window, or hide it when it is showing.
    Toggle,
    Maximise,
    PlayPause,
    Next,
    Previous,
    Mini,
    Restart,
    Quit,
    /// "Check for updates", or "Restart to update" once one is downloaded.
    Update,
    /// Put off the restart that is counting down.
    NotNow,
    /// A notice was clicked: show the window.
    #[cfg_attr(not(windows), allow(dead_code))]
    Open,
}

/// What the tray says about updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TrayUpdate {
    #[default]
    Check,
    Ready,
    CountingDown,
}

/// What the tray's menu and tooltip say. The app's state is the app's to report.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TrayState {
    /// The mini player, or a popped-out video, is showing.
    pub mini: bool,
    /// "Title — Artist" of the song now playing, for the tooltip.
    pub tooltip: String,
    pub update: TrayUpdate,
}

/// The menu: id, label (None for a separator).
pub fn menu_items(s: &TrayState) -> Vec<(i32, Option<&'static str>)> {
    let mut items = vec![
        (1, Some("Show/Hide Window")),
        (2, Some("Maximise/Restore")),
        (3, None),
        (4, Some("Play/Pause")),
        (5, Some("Next")),
        (6, Some("Previous")),
        (7, None),
        (8, Some(if s.mini { "Hide Mini Player" } else { "Mini Player" })),
        (9, None),
        (10, Some("Restart App")),
        (11, Some("Exit")),
    ];
    // Above "Restart App".
    let at = items.len() - 2;
    items.insert(at, (12, Some(if s.update == TrayUpdate::Check { "Check for updates" } else { "Restart to update" })));
    if s.update == TrayUpdate::CountingDown {
        items.insert(at + 1, (13, Some("Not now")));
    }
    items
}

pub fn cmd_of_item(id: i32) -> Option<TrayCmd> {
    Some(match id {
        1 => TrayCmd::Toggle,
        2 => TrayCmd::Maximise,
        4 => TrayCmd::PlayPause,
        5 => TrayCmd::Next,
        6 => TrayCmd::Previous,
        8 => TrayCmd::Mini,
        10 => TrayCmd::Restart,
        11 => TrayCmd::Quit,
        12 => TrayCmd::Update,
        13 => TrayCmd::NotNow,
        _ => return None,
    })
}

/// The app's icon as straight RGBA at `size` x `size`.
fn icon_rgba(size: u32) -> Option<Vec<u8>> {
    static PNG: &[u8] = include_bytes!("../assets/tray-icon.png");
    let img = image::load_from_memory_with_format(PNG, image::ImageFormat::Png).ok()?;
    let img = img.resize_exact(size, size, image::imageops::FilterType::Lanczos3);
    Some(img.to_rgba8().into_raw())
}

#[cfg(target_os = "linux")]
pub use sni::Tray;
#[cfg(windows)]
pub use win::Tray;

/// Shows `title` and `body` as a notification from the tray icon.
#[cfg(windows)]
pub fn notice(title: &str, body: &str) {
    win::notice(title, body);
}

/// Takes the icon away as the app closes: Windows otherwise leaves it until the pointer crosses it.
pub fn remove_icon() {
    #[cfg(windows)]
    win::remove_icon();
}

/// Off Linux and Windows there is no tray.
#[cfg(not(any(target_os = "linux", windows)))]
pub struct Tray;

#[cfg(not(any(target_os = "linux", windows)))]
impl Tray {
    pub fn start() -> Option<(Tray, std::sync::mpsc::Receiver<TrayCmd>)> {
        None
    }

    pub fn set_state(&self, _s: TrayState) {}
}

#[cfg(target_os = "linux")]
mod sni {
    use std::collections::HashMap;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};

    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::{ObjectPath, OwnedValue, StructureBuilder, Value};
    use zbus::{Connection, interface};

    use super::{TrayCmd, TrayState, cmd_of_item, icon_rgba, menu_items};

    const ITEM_PATH: &str = "/StatusNotifierItem";
    const MENU_PATH: &str = "/MenuBar";
    type Pixmap = Vec<(i32, i32, Vec<u8>)>;

    /// Straight RGBA to what StatusNotifierItem wants: ARGB32 in network byte order.
    pub(super) fn argb(rgba: &[u8]) -> Vec<u8> {
        rgba.chunks_exact(4).flat_map(|p| [p[3], p[0], p[1], p[2]]).collect()
    }

    fn pixmaps() -> Pixmap {
        [22u32, 32, 48]
            .into_iter()
            .filter_map(|s| icon_rgba(s).map(|p| (s as i32, s as i32, argb(&p))))
            .collect()
    }

    struct Item {
        tx: Sender<TrayCmd>,
        state: Arc<Mutex<TrayState>>,
    }

    #[interface(name = "org.kde.StatusNotifierItem")]
    impl Item {
        fn activate(&self, _x: i32, _y: i32) {
            let _ = self.tx.send(TrayCmd::Toggle);
        }

        fn secondary_activate(&self, _x: i32, _y: i32) {
            let _ = self.tx.send(TrayCmd::PlayPause);
        }

        /// The host draws the menu itself from `Menu`; this is only for hosts that ask the app to.
        fn context_menu(&self, _x: i32, _y: i32) {}

        fn scroll(&self, _delta: i32, _orientation: &str) {}

        #[zbus(property)]
        fn category(&self) -> String {
            "ApplicationStatus".into()
        }

        #[zbus(property)]
        fn id(&self) -> String {
            "adam-native".into()
        }

        #[zbus(property)]
        fn title(&self) -> String {
            "Adam".into()
        }

        #[zbus(property)]
        fn status(&self) -> String {
            "Active".into()
        }

        #[zbus(property)]
        fn window_id(&self) -> u32 {
            0
        }

        #[zbus(property)]
        fn icon_name(&self) -> String {
            String::new()
        }

        #[zbus(property)]
        fn icon_pixmap(&self) -> Pixmap {
            pixmaps()
        }

        #[zbus(property)]
        fn overlay_icon_name(&self) -> String {
            String::new()
        }

        #[zbus(property)]
        fn attention_icon_name(&self) -> String {
            String::new()
        }

        #[zbus(property)]
        fn tool_tip(&self) -> (String, Pixmap, String, String) {
            let tip = self.state.lock().map(|s| s.tooltip.clone()).unwrap_or_default();
            (String::new(), Vec::new(), "Adam".into(), tip)
        }

        #[zbus(property)]
        fn item_is_menu(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn menu(&self) -> ObjectPath<'static> {
            ObjectPath::from_static_str_unchecked(MENU_PATH)
        }
    }

    struct Menu {
        tx: Sender<TrayCmd>,
        state: Arc<Mutex<TrayState>>,
    }

    type Props = HashMap<String, OwnedValue>;

    fn props(label: Option<&str>) -> Props {
        let mut p = Props::new();
        let mut put = |k: &str, v: Value<'_>| {
            if let Ok(v) = OwnedValue::try_from(v) {
                p.insert(k.to_owned(), v);
            }
        };
        match label {
            Some(l) => {
                put("label", Value::from(crate::i18n::tr(l)));
                put("enabled", Value::from(true));
                put("visible", Value::from(true));
            }
            None => put("type", Value::from("separator")),
        }
        p
    }

    /// One menu entry as the `(ia{sv}av)` variant the layout nests.
    fn entry(id: i32, label: Option<&str>) -> Option<OwnedValue> {
        let s = StructureBuilder::new()
            .add_field(id)
            .append_field(Value::from(props(label)))
            .append_field(Value::from(Vec::<OwnedValue>::new()))
            .build()
            .ok()?;
        OwnedValue::try_from(Value::Structure(s)).ok()
    }

    impl Menu {
        fn items(&self) -> Vec<(i32, Option<&'static str>)> {
            menu_items(&self.state.lock().map(|s| s.clone()).unwrap_or_default())
        }
    }

    #[interface(name = "com.canonical.dbusmenu")]
    impl Menu {
        /// The whole menu: the root (id 0) and its items.
        fn get_layout(&self, _parent: i32, _depth: i32, _names: Vec<String>) -> (u32, (i32, Props, Vec<OwnedValue>)) {
            let children = self.items().into_iter().filter_map(|(id, l)| entry(id, l)).collect();
            let mut root = Props::new();
            if let Ok(v) = OwnedValue::try_from(Value::from("submenu")) {
                root.insert("children-display".into(), v);
            }
            (1, (0, root, children))
        }

        fn get_group_properties(&self, ids: Vec<i32>, _names: Vec<String>) -> Vec<(i32, Props)> {
            self.items()
                .into_iter()
                .filter(|(id, _)| ids.is_empty() || ids.contains(id))
                .map(|(id, l)| (id, props(l)))
                .collect()
        }

        fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
            let item = self.items().into_iter().find(|(i, _)| *i == id);
            item.and_then(|(_, l)| props(l).remove(&name))
                .ok_or_else(|| zbus::fdo::Error::InvalidArgs("no such property".into()))
        }

        fn event(&self, id: i32, event_id: String, _data: Value<'_>, _timestamp: u32) {
            if event_id == "clicked" {
                if let Some(c) = cmd_of_item(id) {
                    let _ = self.tx.send(c);
                }
            }
        }

        fn event_group(&self, events: Vec<(i32, String, Value<'_>, u32)>) -> Vec<i32> {
            for (id, kind, _, _) in events {
                if kind == "clicked" {
                    if let Some(c) = cmd_of_item(id) {
                        let _ = self.tx.send(c);
                    }
                }
            }
            Vec::new()
        }

        /// Nothing needs refreshing when the menu opens: the labels are kept current by `set_state`.
        fn about_to_show(&self, _id: i32) -> bool {
            false
        }

        fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
            (Vec::new(), Vec::new())
        }

        #[zbus(property)]
        fn version(&self) -> u32 {
            3
        }

        #[zbus(property)]
        fn text_direction(&self) -> String {
            "ltr".into()
        }

        #[zbus(property)]
        fn status(&self) -> String {
            "normal".into()
        }

        #[zbus(property)]
        fn icon_theme_path(&self) -> Vec<String> {
            Vec::new()
        }

        #[zbus(signal)]
        async fn layout_updated(emitter: &SignalEmitter<'_>, revision: u32, parent: i32) -> zbus::Result<()>;
    }

    /// The handle the app keeps.
    pub struct Tray {
        tx: Sender<TrayState>,
    }

    impl Tray {
        /// Claims a StatusNotifierItem name, serves the item and its menu, and registers with the watcher. None when there
        /// is no session bus or no tray host (nothing is watching).
        pub fn start() -> Option<(Tray, Receiver<TrayCmd>)> {
            let (cmd_tx, cmd_rx) = channel();
            let (state_tx, state_rx) = channel::<TrayState>();
            let shared = Arc::new(Mutex::new(TrayState::default()));
            let (ready_tx, ready_rx) = channel::<bool>();
            let worker_shared = shared.clone();
            std::thread::Builder::new()
                .name("tray".into())
                .spawn(move || match zbus::block_on(serve(cmd_tx, worker_shared.clone())) {
                    Ok(conn) => {
                        let _ = ready_tx.send(true);
                        zbus::block_on(update_loop(conn, worker_shared, state_rx));
                    }
                    Err(e) => {
                        log::warn!("tray unavailable: {e}");
                        let _ = ready_tx.send(false);
                    }
                })
                .ok()?;
            ready_rx.recv().ok().filter(|ok| *ok)?;
            Some((Tray { tx: state_tx }, cmd_rx))
        }

        pub fn set_state(&self, s: TrayState) {
            let _ = self.tx.send(s);
        }
    }

    async fn serve(tx: Sender<TrayCmd>, shared: Arc<Mutex<TrayState>>) -> zbus::Result<Connection> {
        let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        let conn = zbus::connection::Builder::session()?
            .name(name.clone())?
            .serve_at(ITEM_PATH, Item { tx: tx.clone(), state: shared.clone() })?
            .serve_at(MENU_PATH, Menu { tx, state: shared })?
            .build()
            .await?;
        // The watcher is the tray host's registry: without one there is nothing to show the icon.
        conn.call_method(
            Some("org.kde.StatusNotifierWatcher"),
            "/StatusNotifierWatcher",
            Some("org.kde.StatusNotifierWatcher"),
            "RegisterStatusNotifierItem",
            &(name,),
        )
        .await?;
        Ok(conn)
    }

    async fn update_loop(conn: Connection, shared: Arc<Mutex<TrayState>>, rx: Receiver<TrayState>) {
        let Ok(menu_emitter) = SignalEmitter::new(&conn, MENU_PATH) else { return };
        let Ok(item_emitter) = SignalEmitter::new(&conn, ITEM_PATH) else { return };
        let mut revision = 1u32;
        while let Ok(mut next) = rx.recv() {
            while let Ok(n) = rx.try_recv() {
                next = n;
            }
            let old = match shared.lock() {
                Ok(mut s) => std::mem::replace(&mut *s, next.clone()),
                Err(_) => continue,
            };
            if menu_items(&old) != menu_items(&next) {
                revision += 1;
                let _ = Menu::layout_updated(&menu_emitter, revision, 0).await;
            }
            if old.tooltip != next.tooltip {
                let iface = conn.object_server().interface::<_, Item>(ITEM_PATH).await;
                if let Ok(iface) = iface {
                    let _ = iface.get().await.tool_tip_changed(&item_emitter).await;
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn pixels_are_reordered_to_argb() {
            assert_eq!(argb(&[1, 2, 3, 4, 5, 6, 7, 8]), vec![4, 1, 2, 3, 8, 5, 6, 7]);
        }

        #[test]
        fn the_icon_decodes_at_every_size() {
            for s in [22u32, 32, 48] {
                assert_eq!(icon_rgba(s).map(|p| p.len()), Some((s * s * 4) as usize));
            }
            assert_eq!(pixmaps().len(), 3);
        }

        fn rig() -> (Item, Menu, Receiver<TrayCmd>, Arc<Mutex<TrayState>>) {
            let (tx, rx) = channel();
            let st = Arc::new(Mutex::new(TrayState::default()));
            (
                Item { tx: tx.clone(), state: st.clone() },
                Menu { tx, state: st.clone() },
                rx,
                st,
            )
        }

        #[test]
        fn the_icon_answers_clicks_and_describes_itself() {
            let (item, _, rx, st) = rig();
            item.activate(0, 0);
            item.secondary_activate(0, 0);
            item.context_menu(0, 0);
            item.scroll(1, "vertical");
            assert_eq!(rx.try_recv(), Ok(TrayCmd::Toggle));
            assert_eq!(rx.try_recv(), Ok(TrayCmd::PlayPause));
            assert_eq!(item.category(), "ApplicationStatus");
            assert_eq!(item.id(), "adam-native");
            assert_eq!(item.title(), "Adam");
            assert_eq!(item.status(), "Active");
            assert_eq!(item.window_id(), 0);
            assert!(item.icon_name().is_empty() && item.overlay_icon_name().is_empty() && item.attention_icon_name().is_empty());
            assert_eq!(item.icon_pixmap().len(), 3);
            assert!(!item.item_is_menu());
            assert_eq!(item.menu().as_str(), MENU_PATH);
            st.lock().unwrap().tooltip = "Song \u{2014} Artist".into();
            assert_eq!(item.tool_tip().3, "Song \u{2014} Artist");
        }

        #[test]
        fn the_menu_lists_answers_and_sends_commands() {
            let (_, menu, rx, st) = rig();
            let (rev, (root, rootprops, kids)) = menu.get_layout(0, -1, vec![]);
            assert_eq!((rev, root, kids.len()), (1, 0, 12));
            assert!(rootprops.contains_key("children-display"));
            assert_eq!(menu.get_group_properties(vec![], vec![]).len(), 12);
            assert_eq!(menu.get_group_properties(vec![1, 7], vec![]).len(), 2);
            assert!(menu.get_property(1, "label".into()).is_ok());
            assert!(menu.get_property(3, "type".into()).is_ok());
            assert!(menu.get_property(1, "nope".into()).is_err());
            assert!(menu.get_property(99, "label".into()).is_err());
            menu.event(5, "clicked".into(), Value::from(0i32), 0);
            menu.event(5, "hovered".into(), Value::from(0i32), 0);
            menu.event(3, "clicked".into(), Value::from(0i32), 0);
            assert_eq!(rx.try_recv(), Ok(TrayCmd::Next));
            assert!(rx.try_recv().is_err());
            let out = menu.event_group(vec![
                (6, "clicked".into(), Value::from(0i32), 0),
                (11, "clicked".into(), Value::from(0i32), 0),
                (1, "opened".into(), Value::from(0i32), 0),
            ]);
            assert!(out.is_empty());
            assert_eq!(rx.try_recv(), Ok(TrayCmd::Previous));
            assert_eq!(rx.try_recv(), Ok(TrayCmd::Quit));
            assert!(!menu.about_to_show(0));
            assert_eq!(menu.about_to_show_group(vec![1]), (vec![], vec![]));
            assert_eq!((menu.version(), menu.text_direction().as_str(), menu.status().as_str()), (3, "ltr", "normal"));
            assert!(menu.icon_theme_path().is_empty());
            st.lock().unwrap().mini = true;
            assert_eq!(menu.items()[7].1, Some("Hide Mini Player"));
        }

        #[test]
        fn menu_entries_serialise_as_layout_children() {
            assert!(entry(1, Some("Play")).is_some());
            assert!(entry(4, None).is_some());
            let p = props(None);
            assert_eq!(p.len(), 1);
        }
    }
}

#[cfg(windows)]
mod win {
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Mutex, OnceLock};

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
        GetCursorPos, GetMessageW, HICON, HMENU, HWND_MESSAGE, ICONINFO, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
        RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
        TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_LBUTTONUP, WM_MBUTTONUP, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
    };
    use windows::core::{PCWSTR, w};

    use super::{TrayCmd, TrayState, cmd_of_item, icon_rgba, menu_items};

    const WM_TRAY: u32 = WM_APP + 1;
    const ICON_ID: u32 = 1;

    static SENDER: OnceLock<Mutex<Sender<TrayCmd>>> = OnceLock::new();
    static STATE: Mutex<TrayState> = Mutex::new(TrayState { mini: false, tooltip: String::new(), update: super::TrayUpdate::Check });
    static WINDOW: Mutex<isize> = Mutex::new(0);
    static ICON: Mutex<isize> = Mutex::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn send(c: TrayCmd) {
        if let Some(Ok(tx)) = SENDER.get().map(|m| m.lock()) {
            let _ = tx.send(c);
        }
    }

    /// The icon as an HICON: a 32-bit colour bitmap with alpha, and an empty mask.
    fn make_icon(size: u32) -> Option<HICON> {
        let rgba = icon_rgba(size)?;
        let bgra: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
        let mask = vec![0u8; (size * size / 8) as usize];
        // SAFETY: both pixel buffers are the sizes `CreateBitmap` is told; the bitmaps are freed once the icon owns copies.
        unsafe {
            let colour = CreateBitmap(size as i32, size as i32, 1, 32, Some(bgra.as_ptr().cast()));
            let masks = CreateBitmap(size as i32, size as i32, 1, 1, Some(mask.as_ptr().cast()));
            let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: masks, hbmColor: colour };
            let icon = CreateIconIndirect(&info).ok();
            let _ = DeleteObject(colour.into());
            let _ = DeleteObject(masks.into());
            icon
        }
    }

    fn tip_text() -> Vec<u16> {
        let tip = STATE.lock().map(|s| s.tooltip.clone()).unwrap_or_default();
        let mut text = if tip.is_empty() { "Adam".to_owned() } else { format!("Adam: {tip}") };
        // The tip field holds 127 UTF-16 units and the end mark; some characters take two.
        let mut units = 0;
        let end = text.char_indices().find(|(_, c)| { units += c.len_utf16(); units > 127 }).map(|(i, _)| i);
        text.truncate(end.unwrap_or(text.len()));
        wide(&text)
    }

    /// A balloon from the icon, which Windows shows as a notification.
    pub fn notice(title: &str, body: &str) {
        let hwnd = WINDOW.lock().map(|w| *w).unwrap_or(0);
        if hwnd == 0 {
            return;
        }
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(hwnd as *mut _),
            uID: ICON_ID,
            uFlags: NIF_INFO,
            ..Default::default()
        };
        // One short of the fields, so each keeps its end mark.
        for (d, s) in data.szInfoTitle.iter_mut().zip(title.encode_utf16().take(63)) {
            *d = s;
        }
        for (d, s) in data.szInfo.iter_mut().zip(body.encode_utf16().take(255)) {
            *d = s;
        }
        // SAFETY: `data` is a fully initialised NOTIFYICONDATAW for this process's icon.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }

    pub fn remove_icon() {
        let hwnd = WINDOW.lock().map(|mut w| std::mem::take(&mut *w)).unwrap_or(0);
        if hwnd != 0 {
            notify(HWND(hwnd as *mut _), windows::Win32::UI::Shell::NIM_DELETE);
        }
    }

    fn notify(hwnd: HWND, message: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE) {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: HICON(ICON.lock().map(|i| *i).unwrap_or(0) as *mut _),
            ..Default::default()
        };
        for (d, s) in data.szTip.iter_mut().zip(tip_text()) {
            *d = s;
        }
        // SAFETY: `data` is a fully initialised NOTIFYICONDATAW for a window of this process.
        unsafe {
            let _ = Shell_NotifyIconW(message, &data);
        }
    }

    fn show_menu(hwnd: HWND) {
        let state = STATE.lock().map(|s| s.clone()).unwrap_or_default();
        // SAFETY: a popup menu built, shown and destroyed on the thread that owns the window.
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            for (id, label) in menu_items(&state) {
                match label {
                    Some(l) => {
                        let text = wide(&crate::i18n::tr(l));
                        let _ = AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(text.as_ptr()));
                    }
                    None => {
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    }
                }
            }
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            // The menu closes when the user clicks elsewhere only if its window is in front.
            let _ = SetForegroundWindow(hwnd);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, Some(0), hwnd, None);
            let _ = PostMessageW(Some(hwnd), 0, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            if let Some(c) = cmd_of_item(chosen.0) {
                send(c);
            }
        }
    }

    static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_TRAY {
            match lparam.0 as u32 {
                WM_LBUTTONUP => send(TrayCmd::Toggle),
                WM_MBUTTONUP => send(TrayCmd::PlayPause),
                WM_RBUTTONUP => show_menu(hwnd),
                // NIN_BALLOONUSERCLICK.
                0x405 => send(TrayCmd::Open),
                _ => {}
            }
            return LRESULT(0);
        }
        // Explorer restarted: its tray is empty again.
        if TASKBAR_CREATED.get().is_some_and(|m| *m == msg) {
            notify(hwnd, NIM_ADD);
            return LRESULT(0);
        }
        // SAFETY: the default handling of a message this window does not take.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub struct Tray {
        _keep: (),
    }

    impl Tray {
        pub fn start() -> Option<(Tray, Receiver<TrayCmd>)> {
            let (tx, rx) = channel();
            if SENDER.set(Mutex::new(tx)).is_err() {
                return None;
            }
            let (ready_tx, ready_rx) = channel::<bool>();
            std::thread::Builder::new()
                .name("tray".into())
                .spawn(move || {
                    // SAFETY: a window class and a message-only window created and pumped on this one thread.
                    unsafe {
                        let Ok(instance) = GetModuleHandleW(None) else {
                            let _ = ready_tx.send(false);
                            return;
                        };
                        let class = w!("AdamTrayWindow");
                        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance.into(), lpszClassName: class, ..Default::default() };
                        RegisterClassW(&wc);
                        let _ = TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
                        let hwnd = CreateWindowExW(
                            WINDOW_EX_STYLE(0),
                            class,
                            w!("Adam"),
                            WS_OVERLAPPED,
                            0,
                            0,
                            0,
                            0,
                            Some(HWND_MESSAGE),
                            None::<HMENU>,
                            Some(instance.into()),
                            None,
                        );
                        let Ok(hwnd) = hwnd else {
                            let _ = ready_tx.send(false);
                            return;
                        };
                        if let Some(icon) = make_icon(32) {
                            if let Ok(mut i) = ICON.lock() {
                                *i = icon.0 as isize;
                            }
                        }
                        if let Ok(mut w) = WINDOW.lock() {
                            *w = hwnd.0 as isize;
                        }
                        notify(hwnd, NIM_ADD);
                        let _ = ready_tx.send(true);
                        let mut msg = MSG::default();
                        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        notify(hwnd, NIM_DELETE);
                    }
                })
                .ok()?;
            ready_rx.recv().ok().filter(|ok| *ok)?;
            Some((Tray { _keep: () }, rx))
        }

        pub fn set_state(&self, s: TrayState) {
            let changed = STATE.lock().map(|mut cur| std::mem::replace(&mut *cur, s.clone()) != s).unwrap_or(false);
            let hwnd = WINDOW.lock().map(|w| *w).unwrap_or(0);
            if changed && hwnd != 0 {
                notify(HWND(hwnd as *mut _), NIM_MODIFY);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_follows_the_player_and_the_window() {
        let mut s = TrayState::default();
        let labels = |s: &TrayState| menu_items(s).into_iter().filter_map(|(_, l)| l).collect::<Vec<_>>();
        // The Electron app's menu, in its order.
        let mut all = ["Show/Hide Window", "Maximise/Restore", "Play/Pause", "Next", "Previous", "Mini Player", "Check for updates", "Restart App", "Exit"];
        assert_eq!(labels(&s), all);
        s.mini = true;
        all[5] = "Hide Mini Player";
        assert_eq!(labels(&s), all);
        s.update = TrayUpdate::Ready;
        assert!(labels(&s).contains(&"Restart to update") && !labels(&s).contains(&"Not now"));
        s.update = TrayUpdate::CountingDown;
        assert!(labels(&s).contains(&"Not now"));
        assert_eq!((cmd_of_item(12), cmd_of_item(13)), (Some(TrayCmd::Update), Some(TrayCmd::NotNow)));
    }

    #[test]
    fn every_entry_maps_to_a_command_and_separators_to_none() {
        for (id, label) in menu_items(&TrayState::default()) {
            assert_eq!(cmd_of_item(id).is_some(), label.is_some(), "{id}");
        }
        assert_eq!(cmd_of_item(11), Some(TrayCmd::Quit));
        assert_eq!(cmd_of_item(99), None);
    }

    #[test]
    fn the_icon_is_square_rgba() {
        assert_eq!(icon_rgba(16).map(|p| p.len()), Some(16 * 16 * 4));
    }
}
