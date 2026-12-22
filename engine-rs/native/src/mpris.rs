//! MPRIS 2 (`org.mpris.MediaPlayer2`): what the desktop shows and controls for Bad Apple. Media keys, the shell's media
//! widget, KDE Connect, `playerctl` and similar read the state published here and send their commands back.
//!
//! The app hands over a [`Snapshot`] whenever it changes; a worker thread owns the bus connection, publishes the
//! changed properties (`PropertiesChanged`, and `Seeked` on a jump) and forwards what the desktop asks for as [`Cmd`]s.

#[cfg(not(target_os = "linux"))]
use std::sync::mpsc::Receiver;
use std::time::Instant;

const NO_TRACK: &str = "/org/mpris/MediaPlayer2/TrackList/NoTrack";

/// What the desktop asks the player to do.
#[derive(Debug, PartialEq)]
pub enum Cmd {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    /// Relative seek, in microseconds.
    SeekBy(i64),
    /// Absolute seek, in microseconds, for the track with this D-Bus object path.
    SetPosition(String, i64),
    /// 0.0 to 1.0.
    SetVolume(f64),
    SetShuffle(bool),
    /// `None`, `Track` or `Playlist`.
    SetLoop(String),
    Raise,
    Quit,
}

/// The player as the desktop sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// `Playing`, `Paused` or `Stopped`.
    pub status: &'static str,
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_url: Option<String>,
    /// A link to the song on music.apple.com, when it has a catalogue id.
    pub url: Option<String>,
    pub length_us: i64,
    pub pos_us: i64,
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub can_play: bool,
    pub can_seek: bool,
    pub volume: f64,
    pub shuffle: bool,
    /// `None`, `Track` or `Playlist`.
    pub loop_status: &'static str,
}

impl Default for Snapshot {
    fn default() -> Self {
        Snapshot {
            status: "Stopped",
            track_id: NO_TRACK.into(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            art_url: None,
            url: None,
            length_us: 0,
            pos_us: 0,
            can_go_next: false,
            can_go_previous: false,
            can_play: false,
            can_seek: false,
            volume: 1.0,
            shuffle: false,
            loop_status: "None",
        }
    }
}

/// A track id as a valid D-Bus object path: `/org/adam/Track/<id>`, with every other character made `_`.
pub fn track_path(id: &str) -> String {
    let mut clean: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if clean.is_empty() {
        clean.push('_');
    }
    format!("/org/adam/Track/{clean}")
}

fn live_position(s: &Snapshot, at: Instant) -> i64 {
    if s.status == "Playing" {
        let p = s.pos_us + at.elapsed().as_micros() as i64;
        if s.length_us > 0 { p.min(s.length_us) } else { p }
    } else {
        s.pos_us
    }
}

#[cfg(target_os = "linux")]
pub use bus::Mpris;

/// No MPRIS off Linux: Windows gets its media keys from the system transport controls instead.
#[cfg(not(target_os = "linux"))]
pub struct Mpris;

#[cfg(not(target_os = "linux"))]
impl Mpris {
    pub fn start() -> Option<(Mpris, Receiver<Cmd>)> {
        None
    }

    pub fn publish(&self, _: Snapshot) {}
}

#[cfg(target_os = "linux")]
mod bus {
    use std::collections::HashMap;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use zbus::fdo::Properties;
    use zbus::names::InterfaceName;
    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::{ObjectPath, OwnedValue, Value};
    use zbus::{Connection, interface};

    use super::{Cmd, NO_TRACK, Snapshot, live_position};

    const PATH: &str = "/org/mpris/MediaPlayer2";

    impl Snapshot {
        pub(super) fn metadata(&self) -> HashMap<String, OwnedValue> {
            let mut m: HashMap<String, OwnedValue> = HashMap::new();
            let mut put = |k: &str, v: Value<'_>| {
                if let Ok(v) = OwnedValue::try_from(v) {
                    m.insert(k.to_owned(), v);
                }
            };
            let id = ObjectPath::try_from(self.track_id.as_str())
                .unwrap_or_else(|_| ObjectPath::from_static_str_unchecked(NO_TRACK));
            put("mpris:trackid", Value::ObjectPath(id));
            if self.track_id != NO_TRACK {
                if self.length_us > 0 {
                    put("mpris:length", Value::I64(self.length_us));
                }
                if let Some(u) = &self.url {
                    put("xesam:url", Value::from(u.as_str()));
                }
                if let Some(a) = &self.art_url {
                    put("mpris:artUrl", Value::from(a.as_str()));
                }
                put("xesam:title", Value::from(self.title.as_str()));
                if !self.artist.is_empty() {
                    put("xesam:artist", Value::from(vec![self.artist.clone()]));
                }
                if !self.album.is_empty() {
                    put("xesam:album", Value::from(self.album.as_str()));
                }
            }
            m
        }
    }

    /// The published snapshot, plus when its position was taken (the position property is computed live).
    struct Shared {
        snap: Snapshot,
        at: Instant,
    }

    struct Root {
        tx: Sender<Cmd>,
    }

    #[interface(name = "org.mpris.MediaPlayer2")]
    impl Root {
        fn raise(&self) {
            let _ = self.tx.send(Cmd::Raise);
        }

        fn quit(&self) {
            let _ = self.tx.send(Cmd::Quit);
        }

        #[zbus(property)]
        fn can_quit(&self) -> bool {
            true
        }

        #[zbus(property)]
        fn can_raise(&self) -> bool {
            true
        }

        #[zbus(property)]
        fn has_track_list(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn identity(&self) -> String {
            "Adam".into()
        }

        #[zbus(property)]
        fn desktop_entry(&self) -> String {
            "adam".into()
        }

        #[zbus(property)]
        fn supported_uri_schemes(&self) -> Vec<String> {
            Vec::new()
        }

        #[zbus(property)]
        fn supported_mime_types(&self) -> Vec<String> {
            Vec::new()
        }
    }

    struct Player {
        tx: Sender<Cmd>,
        shared: Arc<Mutex<Shared>>,
    }

    impl Player {
        fn snap(&self) -> Snapshot {
            self.shared.lock().map(|s| s.snap.clone()).unwrap_or_default()
        }
    }

    #[interface(name = "org.mpris.MediaPlayer2.Player")]
    impl Player {
        fn next(&self) {
            let _ = self.tx.send(Cmd::Next);
        }

        fn previous(&self) {
            let _ = self.tx.send(Cmd::Previous);
        }

        fn pause(&self) {
            let _ = self.tx.send(Cmd::Pause);
        }

        fn play_pause(&self) {
            let _ = self.tx.send(Cmd::PlayPause);
        }

        fn stop(&self) {
            let _ = self.tx.send(Cmd::Stop);
        }

        fn play(&self) {
            let _ = self.tx.send(Cmd::Play);
        }

        fn seek(&self, offset: i64) {
            let _ = self.tx.send(Cmd::SeekBy(offset));
        }

        fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
            let _ = self.tx.send(Cmd::SetPosition(track_id.to_string(), position));
        }

        /// Bad Apple plays from the Apple Music catalogue, not from arbitrary URIs.
        fn open_uri(&self, _uri: String) {}

        #[zbus(signal)]
        async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

        #[zbus(property)]
        fn playback_status(&self) -> String {
            self.snap().status.into()
        }

        #[zbus(property)]
        fn loop_status(&self) -> String {
            self.snap().loop_status.into()
        }

        #[zbus(property)]
        fn set_loop_status(&mut self, v: String) {
            let _ = self.tx.send(Cmd::SetLoop(v));
        }

        #[zbus(property)]
        fn rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn set_rate(&mut self, _v: f64) {}

        #[zbus(property)]
        fn shuffle(&self) -> bool {
            self.snap().shuffle
        }

        #[zbus(property)]
        fn set_shuffle(&mut self, v: bool) {
            let _ = self.tx.send(Cmd::SetShuffle(v));
        }

        #[zbus(property)]
        pub(super) fn metadata(&self) -> HashMap<String, OwnedValue> {
            self.snap().metadata()
        }

        #[zbus(property)]
        fn volume(&self) -> f64 {
            self.snap().volume
        }

        #[zbus(property)]
        fn set_volume(&mut self, v: f64) {
            let _ = self.tx.send(Cmd::SetVolume(v.clamp(0., 1.)));
        }

        /// Read live: the playing position advances without a signal.
        #[zbus(property(emits_changed_signal = "false"))]
        fn position(&self) -> i64 {
            match self.shared.lock() {
                Ok(s) => live_position(&s.snap, s.at),
                Err(_) => 0,
            }
        }

        #[zbus(property)]
        fn minimum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn maximum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn can_go_next(&self) -> bool {
            self.snap().can_go_next
        }

        #[zbus(property)]
        fn can_go_previous(&self) -> bool {
            self.snap().can_go_previous
        }

        #[zbus(property)]
        fn can_play(&self) -> bool {
            self.snap().can_play
        }

        #[zbus(property)]
        fn can_pause(&self) -> bool {
            self.snap().can_play
        }

        #[zbus(property)]
        fn can_seek(&self) -> bool {
            self.snap().can_seek
        }

        #[zbus(property)]
        fn can_control(&self) -> bool {
            true
        }
    }

    /// The handle the app keeps: publish snapshots through it.
    pub struct Mpris {
        tx: Sender<Snapshot>,
    }

    impl Mpris {
        /// Connects to the session bus and claims `org.mpris.MediaPlayer2.adam` (or `.instance<pid>` when another Bad Apple
        /// holds it), returning the handle and the commands the desktop sends. None when there is no session bus.
        pub fn start() -> Option<(Mpris, Receiver<Cmd>)> {
            let (cmd_tx, cmd_rx) = channel();
            let (snap_tx, snap_rx) = channel::<Snapshot>();
            let shared = Arc::new(Mutex::new(Shared {
                snap: Snapshot::default(),
                at: Instant::now(),
            }));
            let (ready_tx, ready_rx) = channel::<bool>();
            let worker_shared = shared.clone();
            std::thread::Builder::new()
                .name("mpris".into())
                .spawn(move || match zbus::block_on(serve(cmd_tx, worker_shared.clone())) {
                    Ok(conn) => {
                        let _ = ready_tx.send(true);
                        zbus::block_on(publish_loop(conn, worker_shared, snap_rx));
                    }
                    Err(e) => {
                        log::warn!("MPRIS unavailable: {e}");
                        let _ = ready_tx.send(false);
                    }
                })
                .ok()?;
            ready_rx.recv().ok().filter(|ok| *ok)?;
            Some((Mpris { tx: snap_tx }, cmd_rx))
        }

        pub fn publish(&self, s: Snapshot) {
            let _ = self.tx.send(s);
        }
    }

    async fn serve(tx: Sender<Cmd>, shared: Arc<Mutex<Shared>>) -> zbus::Result<Connection> {
        let build = |name: String| {
            let root = Root { tx: tx.clone() };
            let player = Player {
                tx: tx.clone(),
                shared: shared.clone(),
            };
            async move {
                zbus::connection::Builder::session()?
                    .name(name)?
                    .serve_at(PATH, root)?
                    .serve_at(PATH, player)?
                    .build()
                    .await
            }
        };
        match build("org.mpris.MediaPlayer2.adam".into()).await {
            Ok(c) => Ok(c),
            // Another Bad Apple (the Electron one) owns the plain name: MPRIS asks for an instance suffix then.
            Err(_) => build(format!("org.mpris.MediaPlayer2.adam.instance{}", std::process::id())).await,
        }
    }

    async fn publish_loop(conn: Connection, shared: Arc<Mutex<Shared>>, rx: Receiver<Snapshot>) {
        let Ok(emitter) = SignalEmitter::new(&conn, PATH) else {
            return;
        };
        // The snapshots arrive on a std channel; wait for them on a thread of their own so the bus keeps being served.
        while let Ok(mut next) = rx.recv() {
            // Only the newest matters.
            while let Ok(n) = rx.try_recv() {
                next = n;
            }
            let (old, old_at) = match shared.lock() {
                Ok(s) => (s.snap.clone(), s.at),
                Err(_) => continue,
            };
            if old == next {
                continue;
            }
            let expected = live_position(&old, old_at);
            if let Ok(mut s) = shared.lock() {
                s.snap = next.clone();
                s.at = Instant::now();
            }
            let mut changed: HashMap<&str, Value<'_>> = HashMap::new();
            if old.status != next.status {
                changed.insert("PlaybackStatus", Value::from(next.status));
            }
            if old.loop_status != next.loop_status {
                changed.insert("LoopStatus", Value::from(next.loop_status));
            }
            if old.shuffle != next.shuffle {
                changed.insert("Shuffle", Value::from(next.shuffle));
            }
            if (old.volume - next.volume).abs() > 1e-6 {
                changed.insert("Volume", Value::from(next.volume));
            }
            if old.track_id != next.track_id
                || old.title != next.title
                || old.artist != next.artist
                || old.album != next.album
                || old.art_url != next.art_url
                || old.url != next.url
                || old.length_us != next.length_us
            {
                changed.insert("Metadata", Value::from(next.metadata()));
            }
            for (name, a, b) in [
                ("CanGoNext", old.can_go_next, next.can_go_next),
                ("CanGoPrevious", old.can_go_previous, next.can_go_previous),
                ("CanPlay", old.can_play, next.can_play),
                ("CanPause", old.can_play, next.can_play),
                ("CanSeek", old.can_seek, next.can_seek),
            ] {
                if a != b {
                    changed.insert(name, Value::from(b));
                }
            }
            if !changed.is_empty() {
                let _ = Properties::properties_changed(
                    &emitter,
                    InterfaceName::from_static_str_unchecked("org.mpris.MediaPlayer2.Player"),
                    changed,
                    std::borrow::Cow::Borrowed(&[]),
                )
                .await;
            }
            // A position that is not where the clock was heading is a seek: tell the clients to re-anchor.
            if old.track_id == next.track_id && (next.pos_us - expected).abs() > 1_500_000 {
                let _ = emit_seeked(&emitter, next.pos_us).await;
            }
        }
    }

    async fn emit_seeked(emitter: &SignalEmitter<'_>, pos: i64) -> zbus::Result<()> {
        Player::seeked(emitter, pos).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::ObjectPath;

    #[test]
    fn track_paths_are_valid_object_paths() {
        for id in ["1854466376", "i.eoD8JJ8TMkpkJ6k", "a-b c/d", ""] {
            let p = track_path(id);
            assert!(ObjectPath::try_from(p.as_str()).is_ok(), "{p}");
        }
    }

    #[test]
    fn metadata_has_the_standard_keys() {
        let s = Snapshot {
            status: "Playing",
            track_id: track_path("42"),
            title: "T".into(),
            artist: "A".into(),
            album: "B".into(),
            art_url: Some("file:///x.jpg".into()),
            url: Some("https://music.apple.com/song/42".into()),
            length_us: 5_000_000,
            ..Default::default()
        };
        let m = s.metadata();
        for k in [
            "mpris:trackid",
            "mpris:length",
            "mpris:artUrl",
            "xesam:title",
            "xesam:artist",
            "xesam:album",
            "xesam:url",
        ] {
            assert!(m.contains_key(k), "{k}");
        }
        assert!(Snapshot::default().metadata().contains_key("mpris:trackid"));
    }

    #[test]
    fn the_position_advances_only_while_playing() {
        let mut s = Snapshot {
            status: "Playing",
            pos_us: 1_000_000,
            length_us: 10_000_000,
            ..Default::default()
        };
        let then = Instant::now() - std::time::Duration::from_millis(500);
        assert!(live_position(&s, then) >= 1_450_000);
        s.status = "Paused";
        assert_eq!(live_position(&s, then), 1_000_000);
    }
}
