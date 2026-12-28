//! Files from the user's disk in the queue: which files are sound, what one opening queues, and what a file says of itself.
//!
//! A local song is an [`Item`] of kind `localfile` whose id is `local:` and its path. It is never sent to Apple.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use bad_apple_ampapi::pages::{Item, Page, Section, SectionKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::load::Loaded;

pub const KIND: &str = "localfile";
pub const VIDEO_KIND: &str = "localvideo";
const PREFIX: &str = "local:";

pub(crate) const AUDIO: [&str; 17] = [
    "flac", "mp3", "m4a", "m4b", "aac", "ogg", "oga", "opus", "wav", "aif", "aiff", "caf", "wma", "wv", "ape", "tta",
    "ac3",
];
pub(crate) const VIDEO: [&str; 12] = [
    "mp4", "m4v", "mkv", "webm", "mov", "avi", "wmv", "mpg", "mpeg", "ts", "m2ts", "ogv",
];

pub fn path_of(id: &str) -> Option<&Path> {
    id.strip_prefix(PREFIX).map(Path::new)
}

fn has_extension(path: &Path, of: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| of.iter().any(|a| a.eq_ignore_ascii_case(e)))
}

pub fn is_video(path: &Path) -> bool {
    has_extension(path, &VIDEO) && (!has_extension(path, &["ts"]) || transport_stream(path))
}

/// `.ts` is also what TypeScript sources end in: a video one starts with the transport stream's sync byte.
fn transport_stream(path: &Path) -> bool {
    use std::io::Read;
    // A packet is 188 bytes, each starting with the same byte.
    let mut head = [0u8; 189];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && head[0] == 0x47
        && head[188] == 0x47
}

/// A path given on the command line or by the system: a plain path or a `file:` address, of a sound or video file.
pub fn file_argument(arg: &str) -> Option<PathBuf> {
    let path = if arg.starts_with("file:") {
        url::Url::parse(arg).ok()?.to_file_path().ok()?
    } else {
        std::path::absolute(arg).ok()?
    };
    ((has_extension(&path, &AUDIO) || is_video(&path)) && path.is_file()).then_some(path)
}

/// Text with its digit runs as numbers, so that "2" comes before "10".
fn natural(name: &str) -> Vec<(u128, String)> {
    let mut parts = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let text_len = rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len());
        let (text, tail) = rest.split_at(text_len);
        let digits_len = tail.find(|c: char| !c.is_ascii_digit()).unwrap_or(tail.len());
        let (digits, tail) = tail.split_at(digits_len);
        parts.push((digits.parse().unwrap_or(0), text.to_lowercase()));
        rest = tail;
    }
    // Text first, then the number after it.
    let mut shifted = Vec::with_capacity(parts.len() + 1);
    let mut before = 0;
    for (number, text) in parts {
        shifted.push((before, text));
        before = number;
    }
    shifted.push((before, String::new()));
    shifted
}

fn item(path: &Path) -> Option<Item> {
    Some(Item {
        id: format!("{PREFIX}{}", path.to_str()?),
        kind: if is_video(path) { VIDEO_KIND } else { KIND }.to_owned(),
        name: path.file_stem()?.to_string_lossy().into_owned(),
        ..Item::default()
    })
}

/// The queue for what was opened, the place to start in it, and whether anything was left out. One file brings its folder's
/// files of the same kind (sound or video) along, in name order; several are queued as given.
pub fn queue_for(paths: &[PathBuf]) -> (Vec<Item>, usize, bool) {
    let playable = |p: &&PathBuf| has_extension(p, &AUDIO) || is_video(p);
    let chosen: Vec<&PathBuf> = paths.iter().filter(playable).collect();
    let left_out = chosen.len() < paths.len();
    let mut files: Vec<PathBuf> = chosen.into_iter().cloned().collect();
    let mut start = 0;
    if let [one] = paths
        && !left_out
        && let Some(folder) = one.parent()
    {
        let video = is_video(one);
        let mut beside: BTreeSet<(Vec<(u128, String)>, PathBuf)> = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| if video { is_video(p) } else { has_extension(p, &AUDIO) } && p.is_file())
            .map(|p| (natural(&p.file_name().unwrap_or_default().to_string_lossy()), p))
            .collect();
        beside.insert((natural(&one.file_name().unwrap_or_default().to_string_lossy()), one.clone()));
        files = beside.into_iter().map(|b| b.1).collect();
        start = files.iter().position(|p| p == one).unwrap_or(0);
    }
    let items: Vec<Item> = files.iter().filter_map(|p| item(p)).collect();
    let start = start.min(items.len().saturating_sub(1));
    (items, start, left_out)
}

/// Pictures the Local Files page lists; they open in the system's viewer.

/// Files listed under one folder.
pub const LISTED: usize = 5000;

/// The saved list of folders the Local Files page looks in.
const FOLDERS: &str = "local_folders";
const HIDDEN_FOLDERS: &str = "local_hidden_folders";

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// One of the user's standard folders: `$<key>`, else what the desktop says it is, else `name` in the home folder.
fn user_dir(key: &str, name: &str) -> Option<PathBuf> {
    if let Some(d) = std::env::var_os(key).filter(|d| !d.is_empty()) {
        return Some(d.into());
    }
    let home = home()?;
    let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let named = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|text| {
        let value = text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))?.trim_matches('"');
        let dir = match value.strip_prefix("$HOME/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(value),
        };
        // The desktop names the home folder itself when there is no such folder.
        (dir.is_absolute() && dir != home).then_some(dir)
    });
    Some(named.unwrap_or_else(|| home.join(name)))
}

/// The folders listed: the user's choice, or until one is made, Music and Videos.
pub fn folders() -> Vec<PathBuf> {
    match crate::prefs::get(FOLDERS).as_ref().and_then(Value::as_array) {
        Some(saved) => saved.iter().filter_map(Value::as_str).map(PathBuf::from).collect(),
        None => [("XDG_MUSIC_DIR", "Music"), ("XDG_VIDEOS_DIR", "Videos")]
            .into_iter()
            .filter_map(|(key, name)| user_dir(key, name))
            .collect(),
    }
}

fn save_folders(list: &[PathBuf]) {
    let list = list.iter().filter_map(|p| p.to_str()).collect::<Vec<_>>();
    crate::prefs::set(FOLDERS, serde_json::json!(list));
}

pub fn add_folders(more: Vec<PathBuf>) {
    let mut list = folders();
    for f in more {
        if f.is_dir() && !list.contains(&f) {
            list.push(f);
        }
    }
    save_folders(&list);
}

pub fn remove_folder(gone: &Path) {
    let mut list = folders();
    list.retain(|f| f != gone);
    save_folders(&list);
}

/// The folders chosen not to be listed, with what is inside them; the files themselves are left alone.
pub fn hidden_folders() -> Vec<PathBuf> {
    let saved = crate::prefs::get(HIDDEN_FOLDERS);
    saved.as_ref().and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).collect()
}

pub fn set_folder_hidden(folder: &Path, hide: bool) {
    let mut list = hidden_folders();
    list.retain(|f| f != folder);
    if hide {
        list.push(folder.to_owned());
    }
    let list: Vec<&str> = list.iter().filter_map(|p| p.to_str()).collect();
    crate::prefs::set(HIDDEN_FOLDERS, serde_json::json!(list));
}

/// What the page does with a file, and the only kinds it lists.
pub fn listed_kind(path: &Path) -> Option<&'static str> {
    if has_extension(path, &AUDIO) {
        Some(KIND)
    } else if is_video(path) {
        Some("localvideo")
    } else {
        None
    }
}

/// Adds the folder's section (its own files) and then its subfolders' to `out`, depth first in name order. A folder with
/// nothing to show under it is left out, except a chosen one. Links to folders are not followed (they can loop).
fn scan(folder: &Path, depth: u32, hidden: &[PathBuf], left: &mut usize, out: &mut Vec<Section>) {
    let mut entries: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !e.file_name().as_encoded_bytes().starts_with(b"."))
        .collect();
    entries.sort_by_key(|e| natural(&e.file_name().to_string_lossy()));
    let mut files = Vec::new();
    let mut inner = Vec::new();
    for e in entries {
        let path = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if !hidden.contains(&path) {
                inner.push(path);
            }
        } else if *left > 0
            && let Some(kind) = listed_kind(&path)
            && path.is_file()
            && let Some(full) = path.to_str()
        {
            *left -= 1;
            files.push(Item {
                id: format!("local:{full}"),
                kind: kind.into(),
                name: e.file_name().to_string_lossy().into_owned(),
                ..Item::default()
            });
        }
    }
    let Some(full) = folder.to_str() else { return };
    let at = out.len();
    out.push(Section {
        id: full.to_owned(),
        kind: SectionKind::List,
        title: folder.file_name().map(|n| n.to_string_lossy().into_owned()).or_else(|| Some(full.to_owned())),
        // How deep in the tree the folder is.
        subtitle: Some(depth.to_string()),
        display: None,
        role: None,
        items: files,
        has_more: false,
        next_offset: None,
    });
    for sub in inner {
        scan(&sub, depth + 1, hidden, left, out);
    }
    if depth > 0 && out.len() == at + 1 && out[at].items.is_empty() {
        out.pop();
    }
}

/// The Local Files page: a section for every folder with something in it, parents before children.
pub fn page() -> Loaded {
    let mut sections = Vec::new();
    let hidden = hidden_folders();
    for f in folders().iter().filter(|f| !hidden.contains(f)) {
        scan(f, 0, &hidden, &mut LISTED.clone(), &mut sections);
    }
    Loaded {
        page: std::sync::Arc::new(Page {
            kind: "local".into(),
            title: "Local Files".into(),
            sections,
            next_offset: None,
            total: None,
        }),
        art: Default::default(),
        loved: Default::default(),
    }
}

/// What a file says of itself, for the player.
#[derive(Debug, Default, Clone)]
pub struct Details {
    pub name: Option<String>,
    pub artist: Option<String>,
    /// Artist, and the album after a dash.
    pub subtitle: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    pub duration_ms: i64,
    /// The cover of a sound file, a frame of a video, or a small copy of a picture.
    pub art: Option<PathBuf>,
    /// The same picture blurred, for when it is to be hidden.
    pub blurred: Option<PathBuf>,
}

fn tags(info: &bad_apple_localmedia::probe::MediaInfo) -> Entry {
    let tag = |k: &str| info.tags.get(k).filter(|v| !v.trim().is_empty()).cloned();
    Entry {
        title: tag("title"),
        artist: tag("artist").or_else(|| tag("album_artist")),
        album: tag("album"),
        genre: tag("genre"),
        year: tag("date").or_else(|| tag("year")).map(|d| d.chars().take(4).collect()),
        duration_ms: info.duration_us / 1000,
        ..Entry::default()
    }
}

/// What the search index keeps of a file, and the size and time of change it was read at.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub size: u64,
    /// Nanoseconds since 1970.
    pub modified: u64,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    pub duration_ms: i64,
}

/// The tags of the listed files, by path.
pub type Index = HashMap<String, Entry>;

fn index_file() -> PathBuf {
    // Tests never touch the user's cache.
    if cfg!(test) {
        std::env::temp_dir().join(format!("adam-local-index-{}.json", std::process::id()))
    } else {
        bad_apple_appdir::cache().join("local-index.json")
    }
}

pub fn load_index() -> Index {
    std::fs::read(index_file())
        .ok()
        .and_then(|t| serde_json::from_slice(&t).ok())
        .unwrap_or_default()
}

pub fn save_index(index: &Index) {
    let to = index_file();
    let part = to.with_extension("part");
    let written = to.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok())
        && serde_json::to_vec(index).is_ok_and(|t| std::fs::write(&part, t).is_ok());
    if written {
        let _ = std::fs::rename(part, to);
    }
}

/// Drops the entries of files that are gone, and says whether any were. A file is gone when the chosen folder it is under
/// can be listed and the file is not there: an unreachable folder keeps its entries.
pub fn prune_index(index: &mut Index) -> bool {
    let reached: Vec<PathBuf> = folders().into_iter().filter(|f| std::fs::read_dir(f).is_ok()).collect();
    let before = index.len();
    index.retain(|path, _| {
        let path = Path::new(path);
        !reached.iter().any(|f| path.starts_with(f))
            || !path.metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    });
    index.len() != before
}

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let m = path.metadata().ok()?;
    let modified = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((m.len(), u64::try_from(modified.as_nanos()).ok()?))
}

/// Whether the file at `path` is new to the index, or has changed since it was read.
pub fn is_stale(index: &Index, path: &str) -> bool {
    stamp(Path::new(path)).is_some_and(|now| index.get(path).is_none_or(|e| (e.size, e.modified) != now))
}

/// The entry for a file; `None` when it cannot be read, so that it is tried again another time.
pub fn read_entry(path: &str) -> Option<Entry> {
    let (size, modified) = stamp(Path::new(path))?;
    let info = bad_apple_localmedia::probe::probe(Path::new(path)).ok()?;
    Some(Entry {
        size,
        modified,
        ..tags(&info)
    })
}

/// Whether the search for `q` (in lower case) finds the file: by its name, title, artist, album or genre.
pub fn matches(path: &Path, entry: Option<&Entry>, q: &str) -> bool {
    let has = |t: &str| t.to_lowercase().contains(q);
    path.file_name().is_some_and(|n| has(&n.to_string_lossy()))
        || entry.is_some_and(|e| {
            [&e.title, &e.artist, &e.album, &e.genre]
                .into_iter()
                .flatten()
                .any(|t| has(t))
        })
}

/// The saved choices to blur thumbnails: all of them, or those of the named folders.
const BLUR_ALL: &str = "local_blur";
const BLUR_FOLDERS: &str = "local_blur_folders";

pub fn blur_all() -> bool {
    crate::prefs::get_bool(BLUR_ALL, false)
}

pub fn set_blur_all(on: bool) {
    crate::prefs::set(BLUR_ALL, serde_json::json!(on));
}

fn blur_folders() -> Vec<PathBuf> {
    let saved = crate::prefs::get(BLUR_FOLDERS);
    saved.as_ref().and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).collect()
}

/// Whether what is at `path` is in a folder chosen to be blurred (or is one).
pub fn in_blurred_folder(path: &Path) -> bool {
    blur_folders().iter().any(|f| path.starts_with(f))
}

/// Blurs a folder and everything inside it, or stops blurring it.
pub fn toggle_blur_folder(folder: &Path) {
    let mut list = blur_folders();
    let before = list.len();
    list.retain(|f| f != folder);
    if list.len() == before {
        list.push(folder.to_owned());
    }
    let list: Vec<&str> = list.iter().filter_map(|p| p.to_str()).collect();
    crate::prefs::set(BLUR_FOLDERS, serde_json::json!(list));
}

/// The picture to show for the file at `path`. A hidden one with no blurred copy shows no picture, never the clear one.
pub fn shown_art(path: &Path, d: &Details) -> Option<PathBuf> {
    if blur_all() || in_blurred_folder(path) { d.blurred.clone() } else { d.art.clone() }
}

/// Reads tags and length with `ffprobe` and puts the cover or thumbnail in the cache. Without FFmpeg only a picture beside the file.
pub fn details(path: &Path) -> Details {
    let info = bad_apple_localmedia::probe::probe(path).unwrap_or_default();
    let Entry {
        title,
        artist,
        album,
        genre,
        year,
        duration_ms,
        ..
    } = tags(&info);
    let subtitle = match (&artist, &album) {
        (Some(a), Some(b)) => Some(format!("{a} — {b}")),
        (a, b) => a.clone().or_else(|| b.clone()),
    };
    let mut d = Details {
        name: title,
        artist,
        subtitle,
        album,
        genre,
        year,
        duration_ms,
        art: match listed_kind(path) {
            // A tenth of the way in, past the black a video often starts with, but not far into a long one.
            Some("localvideo") => cached(path, |to| {
                bad_apple_localmedia::save_frame(path, (info.duration_us / 10).min(10_000_000), to).is_ok()
            }),
            _ => info
                .has_cover
                .then(|| cached(path, |to| bad_apple_localmedia::save_cover(path, to).is_ok()))
                .flatten()
                .or_else(|| folder_picture(path)),
        },
        blurred: None,
    };
    d.blurred = d
        .art
        .as_deref()
        .and_then(|art| cached(art, |to| bad_apple_localmedia::save_blurred(art, to).is_ok()));
    d
}

fn folder_picture(path: &Path) -> Option<PathBuf> {
    let folder = path.parent()?;
    ["cover", "folder", "front", "Cover", "Folder"]
        .iter()
        .flat_map(|n| ["jpg", "jpeg", "png"].iter().map(move |e| folder.join(format!("{n}.{e}"))))
        .find(|p| p.is_file())
}

/// A picture of the file in the app's cache, named for the file and when it was last changed; made when it is not there.
fn cached(path: &Path, make: impl FnOnce(&Path) -> bool) -> Option<PathBuf> {
    use sha2::{Digest, Sha256};
    let changed = path.metadata().ok()?.modified().ok()?;
    let mut h = Sha256::new();
    h.update(path.as_os_str().as_encoded_bytes());
    h.update(format!("{changed:?}"));
    let name: String = h.finalize()[..12].iter().map(|b| format!("{b:02x}")).collect();
    let dir = bad_apple_appdir::cache().join("local-covers");
    std::fs::create_dir_all(&dir).ok()?;
    let to = dir.join(format!("{name}.jpg"));
    (to.is_file() || whole(&to, make)).then_some(to)
}

/// Has `make` write under a name of its own, then puts the result at `to`: a picture cut short (the app closed, or the
/// same one being made twice) is never taken for a finished one.
fn whole(to: &Path, make: impl FnOnce(&Path) -> bool) -> bool {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Still a `.jpg`: FFmpeg takes the format from the name.
    let part = to.with_extension(format!("{}-{n}.part.jpg", std::process::id()));
    let done = make(&part) && std::fs::rename(&part, to).is_ok();
    if !done {
        let _ = std::fs::remove_file(&part);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_cut_short_is_not_left_as_a_finished_one() {
        let d = std::env::temp_dir().join(format!("adam-local-whole-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let to = d.join("a.jpg");
        assert!(!whole(&to, |p| std::fs::write(p, b"half").is_ok() && false));
        assert!(std::fs::read_dir(&d).unwrap().next().is_none());
        assert!(whole(&to, |p| p != to && std::fs::write(p, b"all").is_ok()));
        assert_eq!(std::fs::read(&to).unwrap(), b"all");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn folders_are_listed_as_a_tree_without_hidden_or_empty_ones() {
        let d = std::env::temp_dir().join(format!("adam-local-tree-{}", std::process::id()));
        for n in ["b/c", ".trash", "empty/deeper"] {
            std::fs::create_dir_all(d.join(n)).unwrap();
        }
        for n in ["b/c/2.mp3", "b/c/1.mp3", "a.flac", ".trash/x.mp3", "v.mp4", "p.PNG", "notes.txt"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let mut got = Vec::new();
        scan(&d, 0, &[], &mut LISTED.clone(), &mut got);
        let tree: Vec<(&str, Vec<&str>)> = got
            .iter()
            .map(|s| (s.subtitle.as_deref().unwrap(), s.items.iter().map(|i| i.name.as_str()).collect()))
            .collect();
        assert_eq!(
            tree,
            [("0", vec!["a.flac", "v.mp4"]), ("1", vec![]), ("2", vec!["1.mp3", "2.mp3"])]
        );
        // However far down a file is, it is listed, under every folder on the way.
        let deep = d.join("deep").join(["x"; 40].join("/"));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("far.mp3"), b"x").unwrap();
        let mut all = Vec::new();
        scan(&d.join("deep"), 0, &[], &mut LISTED.clone(), &mut all);
        assert_eq!(all.len(), 41);
        assert_eq!(all[40].subtitle.as_deref(), Some("40"));
        assert_eq!(all[40].items[0].name, "far.mp3");
        std::fs::remove_dir_all(d.join("deep")).unwrap();
        let mut few = Vec::new();
        scan(&d, 0, &[], &mut 2, &mut few);
        assert_eq!(few.iter().map(|s| s.items.len()).sum::<usize>(), 2);
        // A hidden folder is left out with all inside it, and so is a parent that had nothing else.
        let mut rest = Vec::new();
        scan(&d, 0, &[d.join("b/c")], &mut LISTED.clone(), &mut rest);
        assert_eq!(rest.len(), 1);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_blurred_folder_hides_what_is_inside_and_nothing_else() {
        let _prefs = crate::prefs::test_lock();
        let d = Details { art: Some("clear.jpg".into()), blurred: Some("soft.jpg".into()), ..Details::default() };
        let shown = |p: &str| shown_art(Path::new(p), &d).unwrap();
        toggle_blur_folder(Path::new("/a/private"));
        assert_eq!(shown("/a/private/deeper/x.mp4"), Path::new("soft.jpg"));
        assert_eq!(shown("/a/private-not/x.mp4"), Path::new("clear.jpg"));
        set_blur_all(true);
        assert_eq!(shown("/a/b.mp4"), Path::new("soft.jpg"));
        // No blurred copy: nothing, not the clear picture.
        let bare = Details { art: Some("clear.jpg".into()), ..Details::default() };
        assert_eq!(shown_art(Path::new("/a/b.mp4"), &bare), None);
        set_blur_all(false);
        toggle_blur_folder(Path::new("/a/private"));
        assert_eq!(shown("/a/private/x.mp4"), Path::new("clear.jpg"));
    }

    #[test]
    fn the_index_is_searched_saved_and_keeps_an_unreachable_folders_entries() {
        let _prefs = crate::prefs::test_lock();
        let d = std::env::temp_dir().join(format!("adam-local-index-test-{}", std::process::id()));
        std::fs::create_dir_all(d.join("here")).unwrap();
        for n in ["here/a.mp3"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        crate::prefs::set("local_folders", serde_json::json!([d.join("here"), d.join("away")]));
        let path = |n: &str| d.join(n).to_str().unwrap().to_owned();

        let mut index = Index::new();
        assert!(is_stale(&index, &path("here/a.mp3")));
        assert!(!is_stale(&index, &path("here/none.mp3")));
        let (size, modified) = stamp(&d.join("here/a.mp3")).unwrap();
        let entry = Entry {
            size,
            modified,
            title: Some("Blue Train".into()),
            genre: Some("Jazz".into()),
            ..Entry::default()
        };
        index.insert(path("here/a.mp3"), entry.clone());
        assert!(!is_stale(&index, &path("here/a.mp3")));
        std::fs::write(d.join("here/a.mp3"), b"longer").unwrap();
        assert!(is_stale(&index, &path("here/a.mp3")));

        for q in ["a.mp", "blue tr", "jazz"] {
            assert!(matches(&d.join("here/a.mp3"), Some(&entry), q), "{q}");
        }
        assert!(
            !matches(&d.join("here/a.mp3"), Some(&entry), "here"),
            "folder names are not searched"
        );
        assert!(!matches(&d.join("here/a.mp3"), None, "jazz"));

        index.insert(path("here/gone.mp3"), entry.clone());
        index.insert(path("away/b.mp3"), entry.clone());
        assert!(prune_index(&mut index));
        let mut left: Vec<&String> = index.keys().collect();
        left.sort();
        assert_eq!(left, [&path("away/b.mp3"), &path("here/a.mp3")]);
        save_index(&index);
        assert_eq!(load_index(), index);

        std::fs::remove_file(index_file()).unwrap();
        crate::prefs::remove("local_folders");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn one_file_queues_its_folder_in_natural_order() {
        let d = std::env::temp_dir().join(format!("adam-local-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for n in ["10 b.mp3", "2 a.flac", "1.mp3", "clip.mkv", "notes.txt"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let (items, at, left_out) = queue_for(&[d.join("2 a.flac")]);
        assert_eq!(items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["1", "2 a", "10 b"]);
        assert_eq!((at, left_out), (1, false));
        // Several: as given, mixed kinds too; what is neither sound nor video is left out.
        let (items, at, left_out) = queue_for(&[d.join("10 b.mp3"), d.join("clip.mkv"), d.join("notes.txt")]);
        assert_eq!(
            items
                .iter()
                .map(|i| (i.name.as_str(), i.kind.as_str()))
                .collect::<Vec<_>>(),
            [("10 b", KIND), ("clip", VIDEO_KIND)]
        );
        assert_eq!((at, left_out), (0, true));
        assert_eq!(path_of(&items[0].id), Some(d.join("10 b.mp3").as_path()));
        // A TypeScript source is not a video, whatever its name ends in.
        std::fs::write(d.join("index.ts"), "export const a = 1;\n".repeat(20)).unwrap();
        let mut packets = vec![0u8; 376];
        (packets[0], packets[188]) = (0x47, 0x47);
        std::fs::write(d.join("cam.ts"), packets).unwrap();
        assert!(!is_video(&d.join("index.ts")) && is_video(&d.join("cam.ts")));
        // A video brings its folder's videos, not its songs.
        let (items, _, _) = queue_for(&[d.join("clip.mkv")]);
        assert_eq!(
            items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
            ["cam", "clip"]
        );
        assert_eq!(
            file_argument(&format!("file://{}/10%20b.mp3", d.display())),
            Some(d.join("10 b.mp3"))
        );
        assert_eq!(file_argument(d.join("notes.txt").to_str().unwrap()), None);
        std::fs::remove_dir_all(d).unwrap();
    }
}
