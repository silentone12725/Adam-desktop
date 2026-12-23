//! The MP4 tag writer against go-mp4tag: the fixtures in `testdata/compat/mp4tag` are what Go wrote (see
//! `engine/core/export/mp4tag_compat_test.go`), plus the format's own edges.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde::Deserialize;

use crate::mp4tag::*;

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct NPic {
    format: i8,
    data: String,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct NTags {
    album: String,
    album_artist: String,
    artist: String,
    bpm: i16,
    comment: String,
    composer: String,
    conductor: String,
    copyright: String,
    #[serde(deserialize_with = "bad_apple_core::gojson::null_default")]
    custom: BTreeMap<String, String>,
    custom_genre: String,
    date: String,
    description: String,
    disc_number: i16,
    disc_total: i16,
    genre: u8,
    advisory: u8,
    album_id: i32,
    artist_id: i32,
    lyrics: String,
    #[serde(deserialize_with = "bad_apple_core::gojson::null_default")]
    other_custom: BTreeMap<String, Vec<String>>,
    #[serde(deserialize_with = "bad_apple_core::gojson::null_default")]
    pictures: Vec<NPic>,
    publisher: String,
    title: String,
    track_number: i16,
    track_total: i16,
    year: i32,
}

fn b64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode(s).unwrap()
}

fn text(v: &str) -> Vec<u8> {
    v.as_bytes().to_vec()
}

impl NTags {
    fn to_tags(&self) -> Tags {
        Tags {
            album: text(&self.album),
            album_artist: text(&self.album_artist),
            artist: text(&self.artist),
            bpm: self.bpm,
            comment: text(&self.comment),
            composer: text(&self.composer),
            conductor: text(&self.conductor),
            copyright: text(&self.copyright),
            custom: self.custom.iter().map(|(k, v)| (k.clone(), text(v))).collect(),
            custom_genre: text(&self.custom_genre),
            date: text(&self.date),
            description: text(&self.description),
            disc_number: self.disc_number,
            disc_total: self.disc_total,
            genre: self.genre,
            itunes_advisory: self.advisory,
            itunes_album_id: self.album_id,
            itunes_artist_id: self.artist_id,
            lyrics: text(&self.lyrics),
            other_custom: self
                .other_custom
                .iter()
                .map(|(k, v)| (k.clone(), v.iter().map(|x| text(x)).collect()))
                .collect(),
            pictures: self
                .pictures
                .iter()
                .map(|p| Picture {
                    format: match p.format {
                        13 => ImageType::Jpeg,
                        14 => ImageType::Png,
                        15 => ImageType::Auto,
                        _ => ImageType::Unset,
                    },
                    data: b64(&p.data),
                })
                .collect(),
            publisher: text(&self.publisher),
            title: text(&self.title),
            track_number: self.track_number,
            track_total: self.track_total,
            year: self.year,
        }
    }
}

/// What a tag set reads back as, in the manifest's shape.
fn normalise(t: &Tags) -> NTags {
    let st = |b: &Vec<u8>| String::from_utf8_lossy(b).into_owned();
    NTags {
        album: st(&t.album),
        album_artist: st(&t.album_artist),
        artist: st(&t.artist),
        bpm: t.bpm,
        comment: st(&t.comment),
        composer: st(&t.composer),
        conductor: st(&t.conductor),
        copyright: st(&t.copyright),
        custom: t.custom.iter().map(|(k, v)| (k.clone(), st(v))).collect(),
        custom_genre: st(&t.custom_genre),
        date: st(&t.date),
        description: st(&t.description),
        disc_number: t.disc_number,
        disc_total: t.disc_total,
        genre: t.genre,
        advisory: t.itunes_advisory,
        album_id: t.itunes_album_id,
        artist_id: t.itunes_artist_id,
        lyrics: st(&t.lyrics),
        other_custom: t
            .other_custom
            .iter()
            .map(|(k, v)| (k.clone(), v.iter().map(st).collect()))
            .collect(),
        pictures: t
            .pictures
            .iter()
            .map(|p| NPic {
                format: match p.format {
                    ImageType::Unset => 0,
                    ImageType::Jpeg => 13,
                    ImageType::Png => 14,
                    ImageType::Auto => 15,
                },
                data: base64::engine::general_purpose::STANDARD.encode(&p.data),
            })
            .collect(),
        publisher: st(&t.publisher),
        title: st(&t.title),
        track_number: t.track_number,
        track_total: t.track_total,
        year: t.year,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    input: String,
    tags: NTags,
    #[serde(default)]
    output: String,
    byte_exact: bool,
    #[serde(default)]
    error: String,
    #[serde(default)]
    read_back: Option<NTags>,
    #[serde(default)]
    read_input: Option<NTags>,
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/compat/mp4tag")
}

fn cases() -> Vec<Case> {
    serde_json::from_slice(&fs::read(fixtures().join("manifest.json")).unwrap()).unwrap()
}

/// `(start, end)` of the box at `path` below `[from, to)`.
fn find(b: &[u8], from: usize, to: usize, path: &[&str]) -> Option<(usize, usize)> {
    let mut pos = from;
    while pos + 8 <= to {
        let size = u32::from_be_bytes(b[pos..pos + 4].try_into().unwrap()) as usize;
        if size < 8 {
            return None;
        }
        if &b[pos + 4..pos + 8] == path[0].as_bytes() {
            if path.len() == 1 {
                return Some((pos, pos + size));
            }
            let skip = if path[0] == "meta" { 12 } else { 8 };
            return find(b, pos + skip, pos + size, &path[1..]);
        }
        pos += size;
    }
    None
}

/// The file with its `ilst` taken apart: the bytes before, the atoms (custom ones sorted, since Go writes them in map order),
/// the bytes after.
type Split = (Vec<u8>, Vec<Vec<u8>>, Vec<Vec<u8>>, Vec<u8>);

fn split(b: &[u8]) -> Split {
    let (s, e) = find(b, 0, b.len(), &["moov", "udta", "meta", "ilst"]).expect("ilst");
    let (mut atoms, mut custom) = (Vec::new(), Vec::new());
    let mut pos = s + 8;
    while pos < e {
        let size = u32::from_be_bytes(b[pos..pos + 4].try_into().unwrap()) as usize;
        let atom = b[pos..pos + size].to_vec();
        if &b[pos + 4..pos + 8] == b"----" {
            custom.push(atom);
        } else {
            atoms.push(atom);
        }
        pos += size;
    }
    custom.sort();
    (b[..s].to_vec(), atoms, custom, b[e..].to_vec())
}

fn tag_copy(input: &str, tags: &Tags) -> (tempfile::TempDir, PathBuf, Result<(), Mp4Error>) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("w.m4a");
    fs::copy(fixtures().join(input), &p).unwrap();
    let r = Mp4::open(&p).and_then(|mut f| f.write(tags));
    (d, p, r)
}

#[test]
fn it_writes_the_bytes_go_wrote() {
    let out_dir = std::env::var_os("ADAM_COMPAT_OUT").map(PathBuf::from);
    let mut checked = 0;
    for c in cases() {
        let (_d, p, r) = tag_copy(&c.input, &c.tags.to_tags());
        if !c.error.is_empty() {
            assert_eq!(r.unwrap_err().to_string(), c.error, "{}: the error", c.name);
            continue;
        }
        r.unwrap_or_else(|e| panic!("{}: {e}", c.name));
        let got = fs::read(&p).unwrap();
        let want = fs::read(fixtures().join(&c.output)).unwrap();
        if c.byte_exact {
            assert_eq!(got, want, "{}: not byte for byte what Go wrote", c.name);
        } else {
            assert_eq!(got.len(), want.len(), "{}: length", c.name);
            assert_eq!(
                split(&got),
                split(&want),
                "{}: differs beyond the order of the custom tags",
                c.name
            );
        }
        let back = normalise(&Mp4::open(&p).unwrap().read().unwrap());
        assert_eq!(
            &back,
            c.read_back.as_ref().unwrap(),
            "{}: reads back differently",
            c.name
        );
        if let Some(dir) = &out_dir {
            fs::create_dir_all(dir.join("rust")).unwrap();
            fs::copy(&p, dir.join("rust").join(format!("{}.m4a", c.name))).unwrap();
        }
        checked += 1;
    }
    assert_eq!(checked, 6, "the cases that write");
}

#[test]
fn it_reads_what_go_reads() {
    for c in cases() {
        let Some(want) = &c.read_input else { continue };
        let got = normalise(&Mp4::open(&fixtures().join(&c.input)).unwrap().read().unwrap());
        assert_eq!(&got, want, "{}", c.name);
    }
}

#[test]
fn the_merge_keeps_old_pictures_and_an_old_year_wins() {
    let c = cases().into_iter().find(|c| c.name == "merge").unwrap();
    let r = c.read_back.unwrap();
    // Existing JPEG kept, the new PNG appended after it.
    assert_eq!(r.pictures.iter().map(|p| p.format).collect::<Vec<_>>(), [13, 14]);
    // The file had the numeric year 2020, so the new date was not written.
    assert_eq!((r.year, r.date.as_str()), (2020, ""));
    // The tags the library does not carry are dropped from the rewritten ilst.
    let (_d, p, r) = tag_copy("input-merge.m4a", &Tags::default());
    r.unwrap();
    let bytes = fs::read(&p).unwrap();
    assert!(
        !bytes.windows(4).any(|w| w == b"soal" || w == b"\xa9too"),
        "unread atoms must not survive"
    );
}

#[test]
fn the_chunk_offsets_follow_the_new_ilst() {
    let c = cases().into_iter().find(|c| c.name == "plain").unwrap();
    let before = fs::read(fixtures().join(&c.input)).unwrap();
    let after = fs::read(fixtures().join(&c.output)).unwrap();
    let stco = |b: &[u8]| {
        let (s, _) = find(b, 0, b.len(), &["moov", "trak", "mdia", "minf", "stbl", "stco"]).unwrap();
        (0..2)
            .map(|i| u32::from_be_bytes(b[s + 16 + 4 * i..s + 20 + 4 * i].try_into().unwrap()) as i64)
            .collect::<Vec<_>>()
    };
    let grew = after.len() as i64 - before.len() as i64;
    assert_ne!(grew, 0);
    let (a, b) = (stco(&before), stco(&after));
    assert_eq!(b, [a[0] + grew, a[1] + grew]);
    // mdat starts where the first offset says.
    let (m, _) = find(&after, 0, after.len(), &["mdat"]).unwrap();
    assert_eq!(b[0] as usize, m + 8);
}

#[cfg(unix)]
#[test]
fn the_file_is_rewritten_in_place_and_nothing_is_left_behind() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("keep.m4a");
    fs::copy(fixtures().join("input-plain.m4a"), &p).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
    let inode = fs::metadata(&p).unwrap().ino();
    let name = "keep.m4a_tmp_"; // the scratch name starts with the file name
    let temps = || {
        fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(name))
            .count()
    };
    let before = temps();
    let t = Tags {
        title: text("T"),
        ..Default::default()
    };
    Mp4::open(&p).unwrap().write(&t).unwrap();
    let m = fs::metadata(&p).unwrap();
    assert_eq!(
        (m.ino(), m.mode() & 0o777),
        (inode, 0o640),
        "the original file is overwritten, not replaced"
    );
    assert_eq!(temps(), before, "the scratch file must be removed");
}

#[test]
fn a_failed_write_leaves_the_file_alone() {
    for name in ["input-no-ilst.m4a", "input-no-mdat.m4a", "input-year-overflow.m4a"] {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f.m4a");
        fs::copy(fixtures().join(name), &p).unwrap();
        let before = fs::read(&p).unwrap();
        let r = Mp4::open(&p).and_then(|mut f| f.write(&Tags::default()));
        assert!(r.is_err(), "{name}");
        assert_eq!(fs::read(&p).unwrap(), before, "{name}");
    }
}

#[test]
fn hostile_boxes_are_errors_not_loops() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("h.m4a");
    // A box of size 0 (Go recurses on it for ever).
    let mut b = fs::read(fixtures().join("input-plain.m4a")).unwrap();
    b.extend_from_slice(&[0, 0, 0, 0, b'f', b'r', b'e', b'e']);
    fs::write(&p, &b).unwrap();
    let e = Mp4::open(&p).unwrap().read().unwrap_err();
    assert!(e.to_string().contains("invalid size"), "{e}");
    // Containers nested without end.
    let mut deep = fs::read(fixtures().join("input-plain.m4a")).unwrap()[..20].to_vec();
    let mut inner: Vec<u8> = Vec::new();
    for _ in 0..200 {
        let mut w = ((inner.len() + 8) as u32).to_be_bytes().to_vec();
        w.extend_from_slice(b"moov");
        w.extend_from_slice(&inner);
        inner = w;
    }
    deep.extend_from_slice(&inner);
    fs::write(&p, &deep).unwrap();
    let e = Mp4::open(&p).unwrap().read().unwrap_err();
    assert!(
        e.to_string().contains("nested too deeply") || e.to_string().contains("invalid size"),
        "{e}"
    );
}

#[test]
fn the_brand_and_magic_checks() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("m.m4a");
    fs::write(&p, b"12345678free0000").unwrap();
    assert_eq!(
        Mp4::open(&p).err().unwrap().to_string(),
        "file header is corrupted or not an mp4 file"
    );
    fs::write(&p, b"\0\0\0\x10ftypabcd0000").unwrap();
    assert_eq!(Mp4::open(&p).err().unwrap().to_string(), "unsupported ftyp: 61626364");
    fs::write(&p, b"\0\0\0").unwrap();
    assert_eq!(Mp4::open(&p).err().unwrap().to_string(), "EOF");
    fs::write(&p, b"\0\0\0\x10ftyp").unwrap();
    assert_eq!(Mp4::open(&p).err().unwrap().to_string(), "unexpected EOF");
    for brand in [
        "M4A ", "M4B ", "dash", "mp41", "mp42", "isom", "iso2", "avc1", "iso3", "iso4", "iso5", "iso6", "iso7", "iso8",
    ] {
        let mut b = b"\0\0\0\x10ftyp".to_vec();
        b.extend_from_slice(brand.as_bytes());
        b.extend_from_slice(b"0000");
        fs::write(&p, &b).unwrap();
        assert!(Mp4::open(&p).is_ok(), "{brand}");
    }
}
