//! Reading Apple's webplayback reply the way `json.Unmarshal` into the provider's two small structs does: a syntax
//! error is an error, a field of the wrong type is an error (the first one met, in document order, named by its
//! path as the document spells it), a missing field is empty.

use bad_apple_core::jsontree::{self, Json};

/// The Go type text of the anonymous structs.
const MASTER_ELEM: &str = "struct { HlsPlaylistUrl string \"json:\\\"hls-playlist-url\\\"\" }";
const ASSET: &str = "struct { Flavor string \"json:\\\"flavor\\\"\"; URL string \"json:\\\"URL\\\"\" }";
const ASSET_ELEM: &str = "struct { Assets []struct { Flavor string \"json:\\\"flavor\\\"\"; URL string \"json:\\\"URL\\\"\" } \"json:\\\"assets\\\"\" }";

fn kind(v: &Json) -> &'static str {
    match v {
        Json::Null => "null",
        Json::Bool(_) => "bool",
        Json::Number(_) => "number",
        Json::Str(_) => "string",
        Json::Arr(_) => "array",
        Json::Obj(_) => "object",
    }
}

/// Collects the first type error.
#[derive(Default)]
struct Dec {
    first: Option<String>,
}

impl Dec {
    fn set(&mut self, msg: String) {
        self.first.get_or_insert(msg);
    }

    /// A struct field of the wrong type.
    fn field(&mut self, v: &Json, path: &str, ty: &str) {
        self.set(format!(
            "json: cannot unmarshal {} into Go struct field {path} of type {ty}",
            kind(v)
        ));
    }

    /// An array element of the wrong type.
    fn elem(&mut self, v: &Json, path: &str, ty: &str) {
        self.set(format!("json: cannot unmarshal {} into {path} of type {ty}", kind(v)));
    }

    /// A string field: the last member that is a string; a `null` is skipped; any other type is an error.
    fn string(&mut self, obj: &[(String, Json)], name: &str, path: &str) -> String {
        let mut out = String::new();
        for (k, v) in obj {
            if jsontree::key_is(k, name) {
                match v {
                    Json::Str(s) => out = s.clone(),
                    Json::Null => {}
                    other => self.field(other, &format!("{path}.{k}"), "string"),
                }
            }
        }
        out
    }
}

/// Reads `{"songList":[...]}`: each matching member's array replaces the list (a `null` clears it), each element is
/// handed to `entry` with its path.
fn song_list<T: Default>(
    doc: &Json,
    elem_ty: &str,
    top_ty: &str,
    d: &mut Dec,
    mut entry: impl FnMut(&mut Dec, &[(String, Json)], &str) -> T,
) -> Option<Vec<T>> {
    let mut list: Option<Vec<T>> = None;
    match doc {
        Json::Null => {}
        Json::Obj(m) => {
            for (k, v) in m {
                if !jsontree::key_is(k, "songList") {
                    continue;
                }
                let path = format!(".{k}");
                match v {
                    Json::Arr(items) => {
                        let mut out = Vec::new();
                        for (i, item) in items.iter().enumerate() {
                            let ipath = format!("{path}.{i}");
                            out.push(match item {
                                Json::Obj(o) => entry(d, o, &ipath),
                                Json::Null => T::default(),
                                other => {
                                    d.elem(other, &ipath, elem_ty);
                                    T::default()
                                }
                            });
                        }
                        list = Some(out);
                    }
                    Json::Null => list = None,
                    other => d.field(other, &path, &format!("[]{elem_ty}")),
                }
            }
        }
        other => d.set(format!(
            "json: cannot unmarshal {} into Go value of type {top_ty}",
            kind(other)
        )),
    }
    list
}

/// `{"songList":[{"hls-playlist-url": ...}]}`: the first entry's playlist URL, or `None` when there is no entry.
/// The error is the text after "parse webplayback response: ".
pub fn master_url(raw: &[u8]) -> Result<Option<String>, String> {
    let doc = jsontree::parse(raw).map_err(|e| e.0)?;
    let mut d = Dec::default();
    let top = format!("struct {{ SongList []{MASTER_ELEM} \"json:\\\"songList\\\"\" }}");
    let list = song_list(&doc, MASTER_ELEM, &top, &mut d, |d, o, path| {
        d.string(o, "hls-playlist-url", path)
    });
    match d.first {
        Some(e) => Err(e),
        None => Ok(list.and_then(|l| l.into_iter().next())),
    }
}

/// The first `songList` entry's assets as (flavor, URL) pairs; `None` when the list is empty.
pub fn assets(raw: &[u8]) -> Result<Option<Vec<(String, String)>>, String> {
    let doc = jsontree::parse(raw).map_err(|e| e.0)?;
    let mut d = Dec::default();
    let top = format!("struct {{ SongList []{ASSET_ELEM} \"json:\\\"songList\\\"\" }}");
    let list = song_list(&doc, ASSET_ELEM, &top, &mut d, |d, o, path| {
        let mut assets: Vec<(String, String)> = Vec::new();
        for (k, v) in o {
            if !jsontree::key_is(k, "assets") {
                continue;
            }
            let apath = format!("{path}.{k}");
            match v {
                Json::Arr(items) => {
                    assets.clear();
                    for (i, item) in items.iter().enumerate() {
                        let ipath = format!("{apath}.{i}");
                        assets.push(match item {
                            Json::Obj(a) => (d.string(a, "flavor", &ipath), d.string(a, "URL", &ipath)),
                            Json::Null => Default::default(),
                            other => {
                                d.elem(other, &ipath, ASSET);
                                Default::default()
                            }
                        });
                    }
                }
                Json::Null => assets.clear(),
                other => d.field(other, &apath, &format!("[]{ASSET}")),
            }
        }
        assets
    });
    match d.first {
        Some(e) => Err(e),
        None => Ok(list.and_then(|l| l.into_iter().next())),
    }
}
