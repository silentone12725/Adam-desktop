//! Files from the user's disk in the queue: which files are sound, what one opening queues, and what a file says of itself.
//!
//! A local song is an [`Item`] of kind `localfile` whose id is `local:` and its path. It is never sent to Apple.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use bad_apple_ampapi::pages::{Item, Page, Section, SectionKind};
use serde_json::Value;

use crate::load::Loaded;

pub const KIND: &str = "localfile";
const PREFIX: &str = "local:";

const AUDIO: [&str; 17] = [
    "flac", "mp3", "m4a", "m4b", "aac", "ogg", "oga", "opus", "wav", "aif", "aiff", "caf", "wma", "wv", "ape", "tta", "ac3",
];
const VIDEO: [&str; 12] =
    ["mp4", "m4v", "mkv", "webm", "mov", "avi", "wmv", "mpg", "mpeg", "ts", "m2ts", "ogv"];

pub fn path_of(id: &str) -> Option<&Path> {
    id.strip_prefix(PREFIX).map(Path::new)
}

fn has_extension(path: &Path, of: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| of.iter().any(|a| a.eq_ignore_ascii_case(e)))
}

/// A path given on the command line or by the system: a plain path or a `file:` address, of a sound or video file.
pub fn file_argument(arg: &str) -> Option<PathBuf> {
    let path = if arg.starts_with("file:") {
        url::Url::parse(arg).ok()?.to_file_path().ok()?
    } else {
        std::path::absolute(arg).ok()?
    };
    ((has_extension(&path, &AUDIO) || has_extension(&path, &VIDEO)) && path.is_file()).then_some(path)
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
        kind: KIND.to_owned(),
        name: path.file_stem()?.to_string_lossy().into_owned(),
        ..Item::default()
    })
}

/// The queue for what was opened, the place to start in it, and whether anything was left out. One file brings its folder's
/// sound files along, in name order; several are queued as given.
pub fn queue_for(paths: &[PathBuf]) -> (Vec<Item>, usize, bool) {
    let sound = |p: &&PathBuf| has_extension(p, &AUDIO);
    let chosen: Vec<&PathBuf> = paths.iter().filter(sound).collect();
    let left_out = chosen.len() < paths.len();
    let mut files: Vec<PathBuf> = chosen.into_iter().cloned().collect();
    let mut start = 0;
    if let [one] = paths
        && !left_out
        && let Some(folder) = one.parent()
    {
        let mut beside: BTreeSet<(Vec<(u128, String)>, PathBuf)> = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| has_extension(p, &AUDIO) && p.is_file())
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
const PICTURE: [&str; 9] = ["jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff", "heic"];

/// Files listed under one folder.
pub const LISTED: usize = 5000;

/// The saved list of folders the Local Files page looks in.
const FOLDERS: &str = "local_folders";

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

/// What the page does with a file, and the only kinds it lists.
pub fn listed_kind(path: &Path) -> Option<&'static str> {
    if has_extension(path, &AUDIO) {
        Some(KIND)
    } else if has_extension(path, &VIDEO) {
        Some("localvideo")
    } else if has_extension(path, &PICTURE) {
        Some("localpicture")
    } else {
        None
    }
}

/// Adds the folder's section (its own files) and then its subfolders' to `out`, depth first in name order. A folder with
/// nothing to show under it is left out, except a chosen one. Links to folders are not followed (they can loop).
fn scan(folder: &Path, depth: u32, left: &mut usize, out: &mut Vec<Section>) {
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
            inner.push(path);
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
    if depth < 8 {
        for sub in inner {
            scan(&sub, depth + 1, left, out);
        }
    }
    if depth > 0 && out.len() == at + 1 && out[at].items.is_empty() {
        out.pop();
    }
}

/// The Local Files page: a section for every folder with something in it, parents before children.
pub fn page() -> Loaded {
    let mut sections = Vec::new();
    for f in folders() {
        scan(&f, 0, &mut LISTED.clone(), &mut sections);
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
    let tag = |k: &str| info.tags.get(k).filter(|v| !v.trim().is_empty()).cloned();
    let (artist, album) = (tag("artist").or_else(|| tag("album_artist")), tag("album"));
    let subtitle = match (&artist, &album) {
        (Some(a), Some(b)) => Some(format!("{a} — {b}")),
        (a, b) => a.clone().or_else(|| b.clone()),
    };
    let mut d = Details {
        name: tag("title"),
        artist,
        subtitle,
        album,
        genre: tag("genre"),
        year: tag("date").or_else(|| tag("year")).map(|d| d.chars().take(4).collect()),
        duration_ms: info.duration_us / 1000,
        art: match listed_kind(path) {
            // A tenth of the way in, past the black a video often starts with, but not far into a long one.
            Some("localvideo") => cached(path, |to| {
                bad_apple_localmedia::save_frame(path, (info.duration_us / 10).min(10_000_000), to).is_ok()
            }),
            Some("localpicture") => cached(path, |to| bad_apple_localmedia::save_frame(path, 0, to).is_ok()),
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
    (to.is_file() || make(&to)).then_some(to)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        scan(&d, 0, &mut LISTED.clone(), &mut got);
        let tree: Vec<(&str, Vec<&str>)> = got
            .iter()
            .map(|s| (s.subtitle.as_deref().unwrap(), s.items.iter().map(|i| i.name.as_str()).collect()))
            .collect();
        assert_eq!(
            tree,
            [("0", vec!["a.flac", "p.PNG", "v.mp4"]), ("1", vec![]), ("2", vec!["1.mp3", "2.mp3"])]
        );
        let mut few = Vec::new();
        scan(&d, 0, &mut 2, &mut few);
        assert_eq!(few.iter().map(|s| s.items.len()).sum::<usize>(), 2);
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
    fn one_file_queues_its_folder_in_natural_order() {
        let d = std::env::temp_dir().join(format!("adam-local-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for n in ["10 b.mp3", "2 a.flac", "1.mp3", "clip.mkv", "notes.txt"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let (items, at, left_out) = queue_for(&[d.join("2 a.flac")]);
        assert_eq!(items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["1", "2 a", "10 b"]);
        assert_eq!((at, left_out), (1, false));
        // Several: as given, the video left out.
        let (items, at, left_out) = queue_for(&[d.join("10 b.mp3"), d.join("clip.mkv"), d.join("1.mp3")]);
        assert_eq!(items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["10 b", "1"]);
        assert_eq!((at, left_out), (0, true));
        assert_eq!(path_of(&items[0].id), Some(d.join("10 b.mp3").as_path()));
        assert_eq!(file_argument(&format!("file://{}/10%20b.mp3", d.display())), Some(d.join("10 b.mp3")));
        assert_eq!(file_argument(d.join("notes.txt").to_str().unwrap()), None);
        std::fs::remove_dir_all(d).unwrap();
    }
}
