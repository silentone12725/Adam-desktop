//! Play history: the songs played, newest first, kept in the config folder. "Show in Up Next panel" lists the latest above the
//! queue, and "Clear history" empties it.

use bad_apple_ampapi::pages::Item;

/// The most songs kept.
const MAX: usize = 50;

fn file() -> std::path::PathBuf {
    // Tests keep their own file, never the listener's.
    #[cfg(test)]
    return std::env::temp_dir().join(format!("adam-history-test-{}", std::process::id())).join("history.json");
    #[cfg(not(test))]
    file_real()
}

#[cfg_attr(test, allow(dead_code))]
fn file_real() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(std::path::PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("adam-native").join("history.json")
}

pub fn load_from(path: &std::path::Path) -> Vec<Item> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Puts `item` first. A song already at the front stays one entry, and one played before moves up from where it was.
pub fn push(list: &mut Vec<Item>, item: &Item) {
    list.retain(|i| i.id != item.id);
    list.insert(0, item.clone());
    list.truncate(MAX);
}

fn save_to(path: &std::path::Path, list: &[Item]) {
    let Ok(text) = serde_json::to_string(list) else { return };
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = path.with_extension(format!("{:?}.tmp", std::thread::current().id()));
    if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Notes a song as played. Stations, videos and the like are not songs of a history.
pub fn record(item: &Item) {
    if !item.kind.contains("song") {
        return;
    }
    let path = file();
    let mut list = load_from(&path);
    push(&mut list, item);
    save_to(&path, &list);
}

/// Read again only when the file has changed: the Up Next panel asks at every frame.
pub fn recent() -> std::sync::Arc<Vec<Item>> {
    type Stamp = (std::path::PathBuf, Option<std::time::SystemTime>, u64);
    static KEPT: std::sync::Mutex<Option<(Stamp, std::sync::Arc<Vec<Item>>)>> = std::sync::Mutex::new(None);
    let path = file();
    let meta = std::fs::metadata(&path).ok();
    let stamp = (path.clone(), meta.as_ref().and_then(|m| m.modified().ok()), meta.map_or(0, |m| m.len()));
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((s, list)) = kept.as_ref()
        && *s == stamp
    {
        return list.clone();
    }
    let list = std::sync::Arc::new(load_from(&path));
    *kept = Some((stamp, list.clone()));
    list
}

pub fn clear() {
    let _ = std::fs::remove_file(file());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> Item {
        Item { id: id.into(), name: id.into(), kind: "songs".into(), ..Default::default() }
    }

    #[test]
    fn the_newest_song_is_first_and_a_repeat_moves_up() {
        let mut l = vec![];
        for id in ["a", "b", "c", "a"] {
            push(&mut l, &song(id));
        }
        assert_eq!(l.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["a", "c", "b"]);
    }

    #[test]
    fn the_list_is_capped() {
        let mut l = vec![];
        for n in 0..(MAX + 20) {
            push(&mut l, &song(&n.to_string()));
        }
        assert_eq!(l.len(), MAX);
        assert_eq!(l[0].id, (MAX + 19).to_string());
    }

    #[test]
    fn a_file_round_trips_and_a_bad_one_is_empty() {
        let d = std::env::temp_dir().join(format!("adam-history-{}", std::process::id()));
        let p = d.join("h.json");
        save_to(&p, &[song("x")]);
        assert_eq!(load_from(&p).len(), 1);
        std::fs::write(&p, "{").unwrap();
        assert!(load_from(&p).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
