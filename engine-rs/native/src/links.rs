//! Links the app is asked to open: its own `adam://` scheme and every Apple Music URL form (a link does the same thing
//! as in the earlier Bad Apple app), and registering the schemes with the operating system.
//!
//! [`resolve`] turns a link into what the window does with it; [`register`] makes the OS hand those links to this binary.

use crate::load::Source;

pub const OWN_SCHEME: &str = "adam";

/// The schemes Apple Music itself registers that this app can act on (`SCHEME_GROUPS` of deeplink.mjs, without the two it
/// can only refuse: `daap` and `itpc`). Claimed only when the user turns on "Open Apple Music links in Bad Apple", because
/// claiming a scheme takes the link away from every other app that handles it.
pub const APPLE_SCHEMES: [&str; 11] = [
    "music",
    "musics",
    "itms",
    "itmss",
    "itunes",
    "itals",
    "italss",
    "itvls",
    "itvlss",
    "itsradio",
    "itunesradio",
];

/// Every scheme Settings → Links has a switch for: the ones above, and two the app can only answer with a notice.
pub const LINK_SCHEMES: [&str; 13] = [
    "music", "musics", "itms", "itmss", "itunes", "itals", "italss", "itvls", "itvlss", "itsradio", "itunesradio", "daap",
    "itpc",
];

/// The schemes the user switched on (all of Apple's when the old single switch was on).
pub fn claimed() -> Vec<&'static str> {
    let all = crate::prefs::get_bool("links", false);
    LINK_SCHEMES
        .into_iter()
        .filter(|s| crate::prefs::get_bool(&format!("link_{s}"), all && APPLE_SCHEMES.contains(s)))
        .collect()
}

/// The schemes the system currently opens with this app (Linux; elsewhere the saved choice).
pub fn active() -> Vec<&'static str> {
    #[cfg(all(unix, not(test)))]
    {
        LINK_SCHEMES
            .into_iter()
            .filter(|s| {
                std::process::Command::new("xdg-mime")
                    .args(["query", "default", &format!("x-scheme-handler/{s}")])
                    .output()
                    .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "adam.desktop")
            })
            .collect()
    }
    #[cfg(not(all(unix, not(test))))]
    {
        claimed()
    }
}

/// Every host Apple serves Apple Music pages from; all are opened like music.apple.com.
const APPLE_HOSTS: [&str; 8] = [
    "music.apple.com",
    "beta.music.apple.com",
    "classical.music.apple.com",
    "embed.music.apple.com",
    "geo.music.apple.com",
    "itunes.apple.com",
    "geo.itunes.apple.com",
    "beta.itunes.apple.com",
];

/// What the window does with a link.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Show this page.
    Open(Source),
    /// Show the page of a song (the album it is on, found when it is needed).
    OpenSong(String),
    /// Start this song.
    PlaySong(String),
    /// Start this album, playlist, station or video (a page `Source`'s first track).
    Play(Source),
    /// A link Apple Music registers but this app cannot act on: say so.
    Refuse(&'static str),
}

/// A catalog resource named in a link.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Song,
    Album,
    Artist,
    Playlist,
    Station,
    Video,
}

impl Kind {
    fn from_path(word: &str) -> Option<Kind> {
        Some(match word {
            "song" => Kind::Song,
            "album" => Kind::Album,
            "artist" => Kind::Artist,
            "playlist" => Kind::Playlist,
            "station" => Kind::Station,
            "music-video" => Kind::Video,
            _ => return None,
        })
    }

    /// The short code of `adam://play/<code>/<id>`.
    fn from_short(code: &str) -> Option<Kind> {
        Some(match code.to_ascii_lowercase().as_str() {
            "s" => Kind::Song,
            "a" => Kind::Album,
            "p" => Kind::Playlist,
            "r" => Kind::Station,
            "v" => Kind::Video,
            "ar" => Kind::Artist,
            _ => return None,
        })
    }
}

fn numeric(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

fn dotted(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|rest| {
        !rest.is_empty() && rest.len() <= 80 && rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    })
}

fn valid_id(kind: Kind, id: &str) -> bool {
    match kind {
        Kind::Playlist => dotted(id, "pl."),
        Kind::Station => dotted(id, "ra.") || numeric(id),
        _ => numeric(id),
    }
}

fn is_storefront(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic())
}

/// A page of the resource, or its song/track to play.
fn target(kind: Kind, id: &str, play: bool) -> Action {
    let source = match kind {
        Kind::Song => return if play { Action::PlaySong(id.into()) } else { Action::OpenSong(id.into()) },
        Kind::Album => Source::Album(id.into()),
        Kind::Artist => Source::Artist(id.into()),
        Kind::Playlist => Source::Playlist(id.into(), String::new()),
        Kind::Station => Source::Station(id.into(), String::new()),
        Kind::Video => Source::MusicVideo(id.into(), String::new()),
    };
    // An artist has no first track: its page opens either way.
    if play && kind != Kind::Artist { Action::Play(source) } else { Action::Open(source) }
}

/// The action of a path on an Apple Music host: `/<storefront>/<type>/[<name>/]<id>`, `/radio`, `/search?term=`...
fn from_apple_url(u: &url::Url) -> Option<Action> {
    // Old iTunes store routes have no Apple Music page.
    if u.path().to_ascii_lowercase().contains("webobjects") {
        return None;
    }
    let parts: Vec<&str> = u.path_segments().map(|p| p.filter(|s| !s.is_empty()).collect()).unwrap_or_default();
    let skip = usize::from(parts.first().is_some_and(|p| is_storefront(p)));
    let rest = &parts[skip.min(parts.len())..];
    if let Some(kind) = rest.first().and_then(|t| Kind::from_path(t)) {
        if rest.len() >= 2 {
            let id = rest[rest.len() - 1];
            let id = id.strip_prefix("id").filter(|r| r.bytes().next().is_some_and(|b| b.is_ascii_digit())).unwrap_or(id);
            // An album link with ?i=<id> points at one song on that album.
            let track = u.query_pairs().find(|(k, _)| k == "i").map(|(_, v)| v.into_owned());
            if kind == Kind::Album {
                if let Some(t) = track.filter(|t| numeric(t)) {
                    return Some(target(Kind::Song, &t, false));
                }
            }
            if valid_id(kind, id) {
                return Some(target(kind, id, false));
            }
        }
    }
    Some(Action::Open(page_of(rest, u)))
}

/// The page a path without a catalog id stands for; anything unknown is Home.
fn page_of(rest: &[&str], u: &url::Url) -> Source {
    match rest.first().copied() {
        Some("radio") => Source::Radio,
        Some("new" | "browse") => Source::New,
        Some("search") => {
            let term = u.query_pairs().find(|(k, _)| k == "term").map(|(_, v)| v.into_owned()).unwrap_or_default();
            if term.is_empty() { Source::Home } else { Source::Search(term) }
        }
        Some("library") => Source::LibraryHome,
        _ => Source::Home,
    }
}

/// `adam://...`: Apple hosts under adam://, `play/<code>/<id>`, `open/<code>/<id>`, and `<type>/<id>`.
fn from_own_url(u: &url::Url) -> Option<Action> {
    let host = u.host_str()?.to_ascii_lowercase();
    if APPLE_HOSTS.contains(&host.as_str()) {
        return from_apple_url(u);
    }
    let parts: Vec<&str> = u.path_segments().map(|p| p.filter(|s| !s.is_empty()).collect()).unwrap_or_default();
    if host == "play" || host == "open" {
        let kind = Kind::from_short(parts.first()?)?;
        let id = *parts.get(1)?;
        if !valid_id(kind, id) {
            return None;
        }
        // Playing a station opens its page, where Play is one tap: the web client does the same.
        return Some(target(kind, id, host == "play" && kind != Kind::Station));
    }
    // adam://<type>/<id> plays.
    let kind = Kind::from_path(&host)?;
    let id = *parts.first()?;
    valid_id(kind, id).then(|| target(kind, id, true))
}

/// What to do with `raw`, or None when it is not a link this app handles.
pub fn resolve(raw: &str) -> Option<Action> {
    let text = raw.trim();
    if text.is_empty() || text.len() > 2048 {
        return None;
    }
    let u = url::Url::parse(text).ok()?;
    let scheme = u.scheme().to_ascii_lowercase();
    let host = u.host_str().map(str::to_ascii_lowercase).unwrap_or_default();
    if scheme == OWN_SCHEME {
        return from_own_url(&u);
    }
    if scheme == "https" || scheme == "http" {
        return APPLE_HOSTS.contains(&host.as_str()).then(|| from_apple_url(&u)).flatten();
    }
    // The Windows aliases of Apple's schemes: itunes.assocprotocol.itms and the like.
    let base = scheme.strip_prefix("itunes.assocprotocol.").unwrap_or(&scheme);
    match base {
        "daap" => return Some(Action::Refuse("Shared iTunes libraries cannot be opened here")),
        "itpc" => return Some(Action::Refuse("Podcast subscriptions cannot be opened here")),
        _ => {}
    }
    let radio = matches!(base, "itsradio" | "itunesradio");
    if !radio && !APPLE_SCHEMES.contains(&base) && !matches!(base, "itls" | "itlss") {
        return None;
    }
    if APPLE_HOSTS.contains(&host.as_str()) {
        return from_apple_url(&u);
    }
    radio.then_some(Action::Open(Source::Radio))
}

/// True for a command-line argument that is a link.
pub fn is_link(arg: &str) -> bool {
    resolve(arg).is_some()
}

// ---- Opening a web page ----------------------------------------------------------------------------------------------------

/// The program and arguments that show `url` in the default browser; None for anything that is not a web address.
fn browser_command(url: &str) -> Option<(&'static str, Vec<&str>)> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return None;
    }
    Some(if cfg!(windows) {
        // Not through `cmd /c start`: it would read the `&` of a query as a second command.
        ("rundll32", vec!["url.dll,FileProtocolHandler", url])
    } else if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else {
        ("xdg-open", vec![url])
    })
}

/// Opens `url` in the default browser. (A test opens nothing.)
pub fn open_web(url: &str) -> std::io::Result<()> {
    let Some((program, args)) = browser_command(url) else {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a web address"));
    };
    if cfg!(test) {
        return Ok(());
    }
    std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

// ---- Registering the schemes with the operating system ----------------------------------------------------------------------

/// The `.desktop` entry that claims the schemes and offers Bad Apple for media files. `%U` receives the links and files.
#[cfg_attr(windows, allow(dead_code))]
pub fn desktop_file(exe: &std::path::Path, claimed: &[&str]) -> String {
    let mut mime = vec![format!("x-scheme-handler/{OWN_SCHEME};")];
    mime.extend(claimed.iter().map(|s| format!("x-scheme-handler/{s};")));
    mime.extend(crate::media_types::mime_types().into_iter().map(|m| format!("{m};")));
    format!(
        "[Desktop Entry]\nType=Application\nName=Adam\nComment=Apple Music\nExec=\"{}\" %U\nIcon=adam\nTerminal=false\nCategories=AudioVideo;Audio;Video;Music;Player;\nMimeType={}\nStartupWMClass=adam-native\n",
        exe.display(),
        mime.concat()
    )
}

/// The `reg add` arguments that make `scheme://` open `exe "%1"` for the current user.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn windows_reg_commands(scheme: &str, exe: &std::path::Path) -> Vec<Vec<String>> {
    let key = format!("HKCU\\Software\\Classes\\{scheme}");
    let command = format!("\"{}\" \"%1\"", exe.display());
    let add = |sub: &str, name: Option<&str>, data: &str| -> Vec<String> {
        let mut v = vec!["add".to_owned(), format!("{key}{sub}")];
        match name {
            Some(n) => v.extend(["/v".to_owned(), n.to_owned()]),
            None => v.push("/ve".to_owned()),
        }
        v.extend(["/d".to_owned(), data.to_owned(), "/f".to_owned()]);
        v
    };
    vec![
        add("", None, &format!("URL:{scheme}")),
        add("", Some("URL Protocol"), ""),
        add("\\shell\\open\\command", None, &command),
    ]
}

#[cfg(unix)]
fn applications_dir() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")))?;
    Some(base.join("applications"))
}

/// Makes the OS send `adam://` links (and, with `apple`, Apple Music's own schemes) to this binary; with `apple` false
/// the Apple schemes are given up again. Returns a line saying what was done.
/// Hands `adam://` and the `claimed` schemes to this binary; a scheme not in the list is given up.
pub fn register(claimed: &[&str]) -> Result<String, String> {
    let exe = crate::bundled::launcher().ok_or("the program's own path is not known")?;
    #[cfg(unix)]
    {
        use std::process::Command;
        let dir = applications_dir().ok_or("no home folder")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("adam.desktop"), desktop_file(&exe, claimed)).map_err(|e| e.to_string())?;
        let _ = Command::new("update-desktop-database").arg(&dir).status();
        let schemes = std::iter::once(OWN_SCHEME).chain(claimed.iter().copied());
        for s in schemes {
            let _ = Command::new("xdg-mime")
                .args(["default", "adam.desktop", &format!("x-scheme-handler/{s}")])
                .status();
        }
        Ok(format!("registered adam:// and {} other link types", claimed.len()))
    }
    #[cfg(windows)]
    {
        let reg = |args: &[String]| {
            bad_apple_appdir::command("reg")
                .args(args)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        let ours = std::iter::once(OWN_SCHEME).chain(claimed.iter().copied());
        for s in ours {
            for c in windows_reg_commands(s, &exe) {
                if !reg(&c) {
                    return Err(format!("could not register {s}://"));
                }
            }
        }
        for s in LINK_SCHEMES.iter().filter(|s| !claimed.contains(s)) {
            let key = format!("HKCU\\Software\\Classes\\{s}\\shell\\open\\command");
            let out = bad_apple_appdir::command("reg").args(["query", &key, "/ve"]).output().ok();
            let ours = out.is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains(&*exe.display().to_string()));
            if ours {
                reg(&["delete".to_owned(), format!("HKCU\\Software\\Classes\\{s}"), "/f".to_owned()]);
            }
        }
        Ok(format!("registered adam:// and {} other link types", claimed.len()))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (exe, claimed);
        Err("link registration is not supported here".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(s: Source) -> Option<Action> {
        Some(Action::Open(s))
    }

    #[test]
    fn only_web_addresses_are_handed_to_the_browser() {
        let url = "https://www.last.fm/api/auth/?api_key=k&token=t";
        assert_eq!(browser_command(url).and_then(|(_, a)| a.last().copied()), Some(url));
        assert!(browser_command("file:///etc/passwd").is_none() && browser_command("-x").is_none());
    }

    #[test]
    fn apple_music_urls_open_their_pages() {
        assert_eq!(resolve("https://music.apple.com/us/album/some-name/1440857781"), open(Source::Album("1440857781".into())));
        assert_eq!(resolve("https://music.apple.com/in/artist/x/5468295"), open(Source::Artist("5468295".into())));
        assert_eq!(
            resolve("https://music.apple.com/us/playlist/today/pl.f4d106fed2bd41149aaacabb233eb5eb"),
            open(Source::Playlist("pl.f4d106fed2bd41149aaacabb233eb5eb".into(), String::new()))
        );
        assert_eq!(
            resolve("https://beta.music.apple.com/us/station/apple-music-1/ra.978194965"),
            open(Source::Station("ra.978194965".into(), String::new()))
        );
        assert_eq!(resolve("https://music.apple.com/us/music-video/x/1234"), open(Source::MusicVideo("1234".into(), String::new())));
        assert_eq!(resolve("https://music.apple.com/us/radio"), open(Source::Radio));
        assert_eq!(resolve("https://music.apple.com/us/search?term=daft%20punk"), open(Source::Search("daft punk".into())));
        assert_eq!(resolve("https://music.apple.com/"), open(Source::Home));
    }

    #[test]
    fn an_album_link_with_a_track_is_that_song() {
        assert_eq!(resolve("https://music.apple.com/us/album/x/100?i=200"), Some(Action::OpenSong("200".into())));
        assert_eq!(resolve("https://music.apple.com/us/song/x/id300"), Some(Action::OpenSong("300".into())));
    }

    #[test]
    fn only_adam_play_links_start_playback() {
        assert_eq!(resolve("adam://play/s/42"), Some(Action::PlaySong("42".into())));
        assert_eq!(resolve("adam://play/a/42"), Some(Action::Play(Source::Album("42".into()))));
        assert_eq!(resolve("adam://song/42"), Some(Action::PlaySong("42".into())));
        assert_eq!(resolve("adam://open/a/42"), open(Source::Album("42".into())));
        assert_eq!(resolve("adam://play/ar/7"), open(Source::Artist("7".into())));
        // A station opens its page; the Apple URL under adam:// only opens.
        assert_eq!(resolve("adam://play/r/ra.5"), open(Source::Station("ra.5".into(), String::new())));
        assert_eq!(resolve("adam://music.apple.com/us/album/x/9"), open(Source::Album("9".into())));
    }

    #[test]
    fn apple_schemes_and_windows_aliases_are_links() {
        assert_eq!(resolve("music://music.apple.com/us/album/x/55"), open(Source::Album("55".into())));
        assert_eq!(resolve("itms://itunes.apple.com/us/album/x/55"), open(Source::Album("55".into())));
        assert_eq!(resolve("itunes.assocprotocol.itms://music.apple.com/us/album/x/55"), open(Source::Album("55".into())));
        assert_eq!(resolve("itsradio://"), open(Source::Radio));
        assert!(matches!(resolve("daap://host"), Some(Action::Refuse(_))));
        assert!(matches!(resolve("itpc://feed"), Some(Action::Refuse(_))));
    }

    #[test]
    fn everything_else_is_not_ours() {
        for s in [
            "",
            "https://example.com/us/album/x/1",
            "ftp://music.apple.com/",
            "adam://play/s/notanumber",
            "adam://play/x/1",
            "adam://play/s",
            "adam://playlist/123",
            "https://music.apple.com/WebObjects/MZStore.woa/wa/viewAlbum?id=1",
            "not a url",
        ] {
            assert_eq!(resolve(s), None, "{s}");
        }
        assert_eq!(resolve(&format!("adam://song/{}", "9".repeat(2100))), None);
    }

    #[test]
    fn the_desktop_entry_claims_exactly_the_wanted_schemes() {
        let exe = std::path::Path::new("/opt/adam/adam-native");
        let own = desktop_file(exe, &[]);
        assert!(own.contains("x-scheme-handler/adam;") && !own.contains("x-scheme-handler/music;"));
        assert!(own.contains("Exec=\"/opt/adam/adam-native\" %U"));
        let all = desktop_file(exe, &APPLE_SCHEMES);
        for s in APPLE_SCHEMES {
            assert!(all.contains(&format!("x-scheme-handler/{s};")), "{s}");
        }
    }

    #[test]
    fn windows_registration_sets_the_protocol_and_the_command() {
        let cmds = windows_reg_commands("adam", std::path::Path::new(r"C:\Adam\adam-native.exe"));
        assert_eq!(cmds.len(), 3);
        assert!(cmds[1].contains(&"URL Protocol".to_owned()));
        assert_eq!(cmds[2][1], r"HKCU\Software\Classes\adam\shell\open\command");
        assert!(cmds[2].contains(&r#""C:\Adam\adam-native.exe" "%1""#.to_owned()));
    }
}
