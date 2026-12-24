//! Port of the part of `github.com/zhaarey/go-mp4tag` (a89fa417cd97) that `TagFile` uses: read the `ilst` tags of an MP4,
//! merge new ones in and rewrite the file with the new `ilst`, fixing the `moov`, `udta` and `meta` sizes and the first
//! `stco`'s chunk offsets.
//!
//! The format quirks are the library's, kept on purpose so a file tagged here is the file Go would have written: the
//! whole `ilst` is rewritten from the fields below (anything else in it is dropped), existing pictures are kept and the
//! new ones appended, an existing numeric year wins over a new date, the brand list is the library's, and the finished
//! file is copied over the original in place. Differences, all on hostile or unreachable input: custom tags are written in
//! name order (Go iterates a map, so its order is random), a box smaller than its header or nested deeper than
//! [`MAX_DEPTH`] is an error (Go recurses without end), and the fields `TagFile` never sets or the library never reads
//! back (sort names, director, narrator) are not carried.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// The deepest container nesting read (a real file has about eight levels).
const MAX_DEPTH: usize = 64;

#[derive(Debug)]
pub enum Mp4Error {
    BoxNotPresent(String),
    UnsupportedFtyp(String),
    InvalidStcoSize,
    InvalidMagic,
    /// A box or value the file's own structure makes impossible to read.
    Corrupt(String),
    /// `io.EOF` / `io.ErrUnexpectedEOF` (`true`).
    Eof(bool),
    Io(io::Error),
}

impl fmt::Display for Mp4Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Mp4Error::BoxNotPresent(m) | Mp4Error::UnsupportedFtyp(m) | Mp4Error::Corrupt(m) => f.write_str(m),
            Mp4Error::InvalidStcoSize => f.write_str("stco size is invalid"),
            Mp4Error::InvalidMagic => f.write_str("file header is corrupted or not an mp4 file"),
            Mp4Error::Eof(false) => f.write_str("EOF"),
            Mp4Error::Eof(true) => f.write_str("unexpected EOF"),
            Mp4Error::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Mp4Error {}

impl From<io::Error> for Mp4Error {
    fn from(e: io::Error) -> Self {
        Mp4Error::Io(e)
    }
}

type Result<T> = std::result::Result<T, Mp4Error>;

/// `io.ReadFull`: the same error values Go gives for a short read.
fn read_full(f: &mut File, buf: &mut [u8]) -> Result<()> {
    let mut got = 0;
    while got < buf.len() {
        match f.read(&mut buf[got..]) {
            Ok(0) => return Err(Mp4Error::Eof(got > 0)),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Which codec a picture is stored as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ImageType {
    /// The zero value: a picture whose type byte was neither 13 nor 14.
    #[default]
    Unset,
    Jpeg,
    Png,
    Auto,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub format: ImageType,
    pub data: Vec<u8>,
}

pub const ADVISORY_NONE: u8 = 0;
pub const ADVISORY_EXPLICIT: u8 = 1;
pub const ADVISORY_CLEAN: u8 = 2;

/// The tags of an MP4. Text is kept as bytes, as in Go, so a value that is not UTF-8 survives a rewrite.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags {
    pub album: Vec<u8>,
    pub album_artist: Vec<u8>,
    pub artist: Vec<u8>,
    pub bpm: i16,
    pub comment: Vec<u8>,
    pub composer: Vec<u8>,
    pub conductor: Vec<u8>,
    pub copyright: Vec<u8>,
    pub custom: BTreeMap<String, Vec<u8>>,
    pub custom_genre: Vec<u8>,
    pub date: Vec<u8>,
    pub description: Vec<u8>,
    pub disc_number: i16,
    pub disc_total: i16,
    /// The ID3v1 genre number (0 none, 1 to 79 known).
    pub genre: u8,
    pub itunes_advisory: u8,
    pub itunes_album_id: i32,
    pub itunes_artist_id: i32,
    pub lyrics: Vec<u8>,
    pub other_custom: BTreeMap<String, Vec<Vec<u8>>>,
    pub pictures: Vec<Picture>,
    pub publisher: Vec<u8>,
    pub title: Vec<u8>,
    pub track_number: i16,
    pub track_total: i16,
    pub year: i32,
}

/// The major brands the tagger opens: go-mp4tag's list, plus the ISO base-media brands `iso3` to `iso9`. Apple's streams now
/// carry `iso5` (the fragmented-MP4 brand), which go-mp4tag refuses, so every audio download failed its tag step.
const FTYPS: [&[u8; 4]; 14] = [
    b"M4A ", b"M4B ", b"dash", b"mp41", b"mp42", b"isom", b"iso2", b"avc1", b"iso3", b"iso4", b"iso5", b"iso6",
    b"iso7", b"iso8",
];

const CONTAINERS: [&str; 37] = [
    "moov", "udta", "meta", "ilst", "----", "(c)alb", "aART", "(c)art", "(c)nam", "(c)cmt", "(c)gen", "gnre", "(c)wrt",
    "(c)con", "cprt", "desc", "(c)lyr", "(c)nrt", "(c)pub", "trkn", "covr", "(c)day", "disk", "(c)too", "trak", "mdia",
    "minf", "stbl", "rtng", "plID", "atID", "tmpo", "sonm", "soal", "soar", "soco", "soaa",
];

#[derive(Clone, Debug)]
struct MBox {
    start: i64,
    end: i64,
    size: i64,
    path: String,
}

struct Boxes(Vec<MBox>);

impl Boxes {
    fn get(&self, path: &str) -> Option<&MBox> {
        self.0.iter().find(|b| b.path == path)
    }

    fn all(&self, path: &str) -> Vec<&MBox> {
        self.0.iter().filter(|b| b.path == path).collect()
    }
}

/// An open MP4 (`mp4tag.MP4`, with custom-tag names upper-cased as `Open` sets them).
pub struct Mp4 {
    f: File,
    path: PathBuf,
    size: i64,
}

impl Mp4 {
    /// `mp4tag.Open`: opens the file and checks its `ftyp` brand.
    pub fn open(path: &Path) -> Result<Mp4> {
        let f = File::open(path)?;
        let size = f.metadata()?.len() as i64;
        let mut m = Mp4 {
            f,
            path: path.to_path_buf(),
            size,
        };
        m.check_header()?;
        Ok(m)
    }

    fn check_header(&mut self) -> Result<()> {
        let mut buf = [0u8; 8];
        self.f.seek(SeekFrom::Start(4))?;
        read_full(&mut self.f, &mut buf)?;
        if &buf[..4] != b"ftyp" {
            return Err(Mp4Error::InvalidMagic);
        }
        if FTYPS.iter().any(|t| t[..] == buf[4..]) {
            return Ok(());
        }
        let hex: String = buf[4..].iter().map(|b| format!("{b:02x}")).collect();
        Err(Mp4Error::UnsupportedFtyp(format!("unsupported ftyp: {hex}")))
    }

    fn pos(&mut self) -> Result<i64> {
        Ok(self.f.stream_position()? as i64)
    }

    fn seek(&mut self, to: i64) -> Result<()> {
        if to < 0 {
            return Err(Mp4Error::Corrupt("negative seek offset".into()));
        }
        self.f.seek(SeekFrom::Start(to as u64))?;
        Ok(())
    }

    fn read_i32(&mut self) -> Result<i32> {
        let mut b = [0u8; 4];
        read_full(&mut self.f, &mut b)?;
        Ok(i32::from_be_bytes(b))
    }

    fn read_i16(&mut self) -> Result<i16> {
        let mut b = [0u8; 2];
        read_full(&mut self.f, &mut b)?;
        Ok(i16::from_be_bytes(b))
    }

    fn read_byte(&mut self) -> Result<u8> {
        let mut b = [0u8; 1];
        match self.f.read(&mut b)? {
            0 => Err(Mp4Error::Eof(false)),
            _ => Ok(b[0]),
        }
    }

    fn read_bytes(&mut self, size: i64) -> Result<Vec<u8>> {
        if size < 0 || size > self.size {
            return Err(Mp4Error::Corrupt(format!(
                "box value of {size} bytes does not fit the file"
            )));
        }
        let mut buf = vec![0u8; size as usize];
        read_full(&mut self.f, &mut buf)?;
        Ok(buf)
    }

    fn read_box_name(&mut self) -> Result<String> {
        let mut b = [0u8; 4];
        read_full(&mut self.f, &mut b)?;
        if b[0] == 0xA9 {
            return Ok(format!("(c){}", String::from_utf8_lossy(&b[1..]).to_lowercase()));
        }
        Ok(String::from_utf8_lossy(&b).into_owned())
    }

    /// `readBoxes`: every box in `[pos, parent_end)`, depth first, with its dotted path. `p` is the path so far with a
    /// leading dot, as in Go.
    fn read_boxes(&mut self, out: &mut Vec<MBox>, parent_end: i64, p: &str, depth: usize) -> Result<()> {
        loop {
            let pos = self.pos()?;
            if pos >= parent_end {
                return Ok(());
            }
            let size = i64::from(self.read_i32()?);
            let name = self.read_box_name()?;
            if size < 8 {
                return Err(Mp4Error::Corrupt(format!(
                    "box {name:?} at {pos} has the invalid size {size}"
                )));
            }
            let ends = pos + size;
            if name == "meta" {
                self.f.seek(SeekFrom::Current(4))?;
            }
            let path = format!("{p}.{name}");
            out.push(MBox {
                start: pos,
                end: ends,
                size,
                path: path[1..].to_owned(),
            });
            if CONTAINERS.contains(&name.as_str()) {
                if depth >= MAX_DEPTH {
                    return Err(Mp4Error::Corrupt("boxes nested too deeply".into()));
                }
                self.read_boxes(out, ends, &path, depth + 1)?;
            }
            self.seek(pos + size)?;
        }
    }

    fn read_tag(&mut self, boxes: &Boxes, name: &str) -> Result<Vec<u8>> {
        let Some(b) = boxes.get(&format!("moov.udta.meta.ilst.{name}.data")) else {
            return Ok(Vec::new());
        };
        self.seek(b.start + 16)?;
        self.read_bytes(b.size - 16)
    }

    fn read_trkn_disk(&mut self, boxes: &Boxes, name: &str) -> (i16, i16) {
        let Some(b) = boxes.get(&format!("moov.udta.meta.ilst.{name}.data")) else {
            return (-1, -1);
        };
        // Go answers (-1, -1) for a read that fails, too.
        let r = (|| -> Result<(i16, i16)> {
            self.seek(b.start + 18)?;
            Ok((self.read_i16()?, self.read_i16()?))
        })();
        r.unwrap_or((-1, -1))
    }

    fn read_pics(&mut self, boxes: &Boxes) -> Result<Vec<Picture>> {
        let mut out = Vec::new();
        for b in boxes.all("moov.udta.meta.ilst.covr.data") {
            self.seek(b.start + 11)?;
            let t = self.read_byte()?;
            let format = match t {
                13 => ImageType::Jpeg,
                14 => ImageType::Png,
                _ => ImageType::Unset,
            };
            self.f.seek(SeekFrom::Current(4))?;
            let data = self.read_bytes(b.size - 16)?;
            out.push(Picture { format, data });
        }
        Ok(out)
    }

    #[allow(clippy::type_complexity)]
    fn read_custom(&mut self, boxes: &Boxes) -> Result<(BTreeMap<String, Vec<u8>>, BTreeMap<String, Vec<Vec<u8>>>)> {
        let path = "moov.udta.meta.ilst.----";
        let name_boxes = boxes.all(&format!("{path}.name"));
        if name_boxes.is_empty() {
            return Ok(Default::default());
        }
        let mut names: Vec<String> = Vec::new();
        for b in name_boxes {
            self.seek(b.start + 12)?;
            let raw = self.read_bytes(b.size - 12)?;
            names.push(upper(&raw));
        }
        let mut others: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
        let mut values: Vec<Vec<u8>> = Vec::new();
        let (mut prev, mut idx) = (0i64, 0usize);
        for b in boxes.all(&format!("{path}.data")) {
            self.seek(b.start + 16)?;
            let value = self.read_bytes(b.size - 16)?;
            if b.start == prev {
                let name = idx
                    .checked_sub(1)
                    .and_then(|i| names.get(i))
                    .ok_or_else(|| Mp4Error::Corrupt("a custom value has no name".into()))?;
                others.entry(name.clone()).or_default().push(value);
                prev = b.end;
                continue;
            }
            values.push(value);
            prev = b.end;
            idx += 1;
        }
        let mut custom: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (i, name) in names.iter().enumerate() {
            let v = values
                .get(i)
                .ok_or_else(|| Mp4Error::Corrupt("a custom name has no value".into()))?;
            if custom.contains_key(name) {
                others.entry(name.clone()).or_default().push(v.clone());
            } else {
                custom.insert(name.clone(), v.clone());
            }
        }
        Ok((custom, others))
    }

    fn read_tags(&mut self, boxes: &Boxes) -> Result<Tags> {
        let album = self.read_tag(boxes, "(c)alb")?;
        let album_artist = self.read_tag(boxes, "aART")?;
        let artist = self.read_tag(boxes, "(c)art")?;
        let bpm = match boxes.get("moov.udta.meta.ilst.tmpo.data") {
            None => -1,
            Some(b) => {
                self.seek(b.start + 16)?;
                self.read_i16()?
            }
        };
        let comment = self.read_tag(boxes, "(c)cmt")?;
        let composer = self.read_tag(boxes, "(c)wrt")?;
        let conductor = self.read_tag(boxes, "(c)con")?;
        let copyright = self.read_tag(boxes, "cprt")?;
        let (custom, other_custom) = self.read_custom(boxes)?;
        let custom_genre = self.read_tag(boxes, "(c)gen")?;
        let description = self.read_tag(boxes, "desc")?;
        let lyrics = self.read_tag(boxes, "(c)lyr")?;
        let _narrator = self.read_tag(boxes, "(c)nrt")?;
        let publisher = self.read_tag(boxes, "(c)pub")?;
        let title = self.read_tag(boxes, "(c)nam")?;
        let pictures = self.read_pics(boxes)?;
        let (track_number, track_total) = self.read_trkn_disk(boxes, "trkn");
        let (disc_number, disc_total) = self.read_trkn_disk(boxes, "disk");
        let genre = match boxes.get("moov.udta.meta.ilst.gnre.data") {
            None => 0,
            Some(b) => {
                self.seek(b.start + 17)?;
                let g = self.read_byte()?;
                if (1..=79).contains(&g) { g } else { 0 }
            }
        };
        let itunes_advisory = match boxes.get("moov.udta.meta.ilst.rtng.data") {
            None => ADVISORY_NONE,
            Some(b) => {
                self.seek(b.start + 16)?;
                match self.read_byte()? {
                    v @ (ADVISORY_EXPLICIT | ADVISORY_CLEAN) => v,
                    _ => ADVISORY_NONE,
                }
            }
        };
        let itunes_album_id = match boxes.get("moov.udta.meta.ilst.plID.data") {
            None => -1,
            Some(b) => {
                self.seek(b.start + 20)?;
                self.read_i32()?
            }
        };
        let itunes_artist_id = match boxes.get("moov.udta.meta.ilst.atID.data") {
            None => -1,
            Some(b) => {
                self.seek(b.start + 16)?;
                self.read_i32()?
            }
        };
        let mut tags = Tags {
            album,
            album_artist,
            artist,
            bpm,
            comment,
            composer,
            conductor,
            copyright,
            custom,
            custom_genre,
            description,
            disc_number,
            disc_total,
            genre,
            itunes_advisory,
            itunes_album_id,
            itunes_artist_id,
            lyrics,
            other_custom,
            pictures,
            publisher,
            title,
            track_number,
            track_total,
            ..Default::default()
        };
        let year = self.read_tag(boxes, "(c)day")?;
        if !year.is_empty() {
            if year.iter().all(u8::is_ascii_digit) {
                let text = String::from_utf8_lossy(&year).into_owned();
                match text.parse::<i64>() {
                    Ok(n) if n <= i64::from(i32::MAX) => tags.year = n as i32,
                    _ => {
                        return Err(Mp4Error::Corrupt(format!(
                            "strconv.ParseInt: parsing {text:?}: value out of range"
                        )));
                    }
                }
            } else {
                tags.date = year;
            }
        }
        Ok(tags)
    }

    fn read_all(&mut self) -> Result<(Tags, Boxes)> {
        self.seek(0)?;
        let mut v = Vec::new();
        self.read_boxes(&mut v, self.size, "", 0)?;
        let boxes = Boxes(v);
        for path in [
            "moov",
            "mdat",
            "moov.udta",
            "moov.udta.meta",
            "moov.trak.mdia.minf.stbl.stco",
        ] {
            if boxes.get(path).is_none() {
                return Err(Mp4Error::BoxNotPresent(format!("{path} box not present")));
            }
        }
        if boxes.get("moov.udta.meta.ilst").is_none() {
            return Ok((Tags::default(), boxes));
        }
        let tags = self.read_tags(&boxes)?;
        Ok((tags, boxes))
    }

    /// `Read`.
    pub fn read(&mut self) -> Result<Tags> {
        Ok(self.read_all()?.0)
    }

    /// `Write(tags, []string{})`: merges `tags` over what the file has and rewrites the file.
    pub fn write(&mut self, tags: &Tags) -> Result<()> {
        // Apple's newer streams carry no `udta/meta/ilst`; an empty one is added so the tags have somewhere to go.
        if add_tag_boxes(&self.path)? {
            let again = Mp4::open(&self.path)?;
            self.f = again.f;
            self.size = again.size;
        }
        let (merged, boxes) = self.read_all()?;
        if boxes.get("moov.udta.meta.ilst").is_none() {
            return Err(Mp4Error::BoxNotPresent("ilst box not present, implement me".into()));
        }
        let merged = overwrite_tags(merged, tags);
        let temp = temp_path(&self.path);
        if let Err(e) = self.write_tags(&boxes, &merged, &temp) {
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }
        // The source is read-only and may stay open; the destination is replaced in place, as Go does.
        let moved = move_mp4(&temp, &self.path);
        let _ = std::fs::remove_file(&temp);
        moved?;
        let again = Mp4::open(&self.path)?;
        self.f = again.f;
        self.size = again.size;
        Ok(())
    }

    fn write_tags(&mut self, boxes: &Boxes, tags: &Tags, temp: &Path) -> Result<()> {
        let ilst = boxes.get("moov.udta.meta.ilst").expect("checked by the caller").clone();
        let old_ilst = ilst.size;
        let mut out = OpenOptions::new().create(true).write(true).truncate(true).open(temp)?;
        self.seek(0)?;
        io::copy(&mut (&mut self.f).take(ilst.start as u64), &mut out)?;
        let ilst_start = out.stream_position()? as i64;

        out.write_all(&[0; 4])?;
        out.write_all(b"ilst")?;
        out.write_all(&ilst_body(tags)?)?;
        let new_end = out.stream_position()? as i64;
        let new_ilst = new_end - ilst_start;
        out.seek(SeekFrom::Start(ilst_start as u64))?;

        // resizeBoxes
        let put = |out: &mut File, at: Option<i64>, n: i64| -> Result<()> {
            if let Some(at) = at {
                out.seek(SeekFrom::Start(at as u64))?;
            }
            out.write_all(&(n as i32).to_be_bytes())?;
            Ok(())
        };
        let moov = boxes.get("moov").expect("checked");
        let udta = boxes.get("moov.udta").expect("checked");
        let meta = boxes.get("moov.udta.meta").expect("checked");
        put(&mut out, None, new_ilst)?;
        put(&mut out, Some(moov.start), moov.size - old_ilst + new_ilst)?;
        put(&mut out, Some(udta.start), udta.size - old_ilst + new_ilst)?;
        put(&mut out, Some(meta.start), meta.size - old_ilst + new_ilst)?;

        let mdat = boxes.get("mdat").expect("checked");
        if mdat.start > ilst_start && old_ilst != new_ilst {
            self.update_chunk_offsets(&mut out, boxes, old_ilst, new_ilst)?;
        }
        out.seek(SeekFrom::Start(new_end as u64))?;
        self.seek(ilst.end)?;
        io::copy(&mut self.f, &mut out)?;
        Ok(())
    }

    fn update_chunk_offsets(&mut self, out: &mut File, boxes: &Boxes, old: i64, new: i64) -> Result<()> {
        let stco = boxes.get("moov.trak.mdia.minf.stbl.stco").expect("checked");
        self.seek(stco.start + 12)?;
        out.seek(SeekFrom::Start((stco.start + 16) as u64))?;
        let count = self.read_i32()?;
        if stco.size != i64::from(count) * 4 + 16 {
            return Err(Mp4Error::InvalidStcoSize);
        }
        for _ in 0..count {
            let offset = self.read_i32()?;
            let moved = offset.wrapping_sub(old as i32).wrapping_add(new as i32);
            out.write_all(&moved.to_be_bytes())?;
        }
        Ok(())
    }
}

/// `strings.ToUpper` of a name (invalid UTF-8 becomes U+FFFD, as Go's does).
fn upper(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .chars()
        .map(|c| {
            let mut u = c.to_uppercase();
            match (u.next(), u.next()) {
                (Some(one), None) => one,
                _ => c,
            }
        })
        .collect()
}

/// `overwriteTags` with no delete strings.
fn overwrite_tags(mut m: Tags, t: &Tags) -> Tags {
    let text = |dst: &mut Vec<u8>, src: &Vec<u8>| {
        if !src.is_empty() {
            dst.clone_from(src);
        }
    };
    text(&mut m.album, &t.album);
    text(&mut m.album_artist, &t.album_artist);
    text(&mut m.artist, &t.artist);
    if t.bpm > 0 {
        m.bpm = t.bpm;
    }
    text(&mut m.comment, &t.comment);
    text(&mut m.composer, &t.composer);
    text(&mut m.conductor, &t.conductor);
    text(&mut m.copyright, &t.copyright);
    text(&mut m.custom_genre, &t.custom_genre);
    text(&mut m.date, &t.date);
    text(&mut m.description, &t.description);
    if t.disc_number > 0 {
        m.disc_number = t.disc_number;
    }
    if t.disc_total > 0 {
        m.disc_total = t.disc_total;
    }
    if t.itunes_advisory != ADVISORY_NONE {
        m.itunes_advisory = t.itunes_advisory;
    }
    if t.itunes_album_id > 0 {
        m.itunes_album_id = t.itunes_album_id;
    }
    if t.itunes_artist_id > 0 {
        m.itunes_artist_id = t.itunes_artist_id;
    }
    text(&mut m.lyrics, &t.lyrics);
    text(&mut m.publisher, &t.publisher);
    text(&mut m.title, &t.title);
    if t.track_number > 0 {
        m.track_number = t.track_number;
    }
    if t.track_total > 0 {
        m.track_total = t.track_total;
    }
    if t.year > 0 {
        m.year = t.year;
    }
    if t.genre != 0 {
        m.genre = t.genre;
    }
    for (k, v) in &t.custom {
        if !v.is_empty() {
            m.custom.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in &t.other_custom {
        if v.is_empty() {
            continue;
        }
        m.other_custom.entry(k.clone()).or_default().extend(v.iter().cloned());
    }
    m.pictures.extend(t.pictures.iter().cloned());
    m
}

fn put_i32(buf: &mut Vec<u8>, n: i64) {
    buf.extend_from_slice(&(n as i32).to_be_bytes());
}

/// `writeRegular`: a text atom. `prefix` puts the 0xA9 byte before a three-letter name.
fn write_regular(buf: &mut Vec<u8>, name: &str, val: &[u8], prefix: bool) {
    let size = val.len() as i64 + 24;
    put_i32(buf, size);
    if prefix {
        buf.push(0xA9);
    }
    buf.extend_from_slice(name.as_bytes());
    put_i32(buf, size - 8);
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0]);
    buf.extend_from_slice(val);
}

fn write_trkn_disk(buf: &mut Vec<u8>, n: i16, total: i16, trkn: bool) {
    let (n, total) = (n.max(0), total.max(0));
    let size = if trkn { 32 } else { 30 };
    put_i32(buf, size);
    buf.extend_from_slice(if trkn { b"trkn" } else { b"disk" });
    put_i32(buf, size - 8);
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&[0; 10]);
    buf.extend_from_slice(&n.to_be_bytes());
    buf.extend_from_slice(&total.to_be_bytes());
    if trkn {
        buf.extend_from_slice(&[0, 0]);
    }
}

fn write_custom(buf: &mut Vec<u8>, name: &str, value: &[u8], others: &BTreeMap<String, Vec<Vec<u8>>>) {
    let name = upper(name.as_bytes());
    let other: &[Vec<u8>] = others.get(&name).map_or(&[], Vec::as_slice);
    let mut total = (name.len() + value.len() + 64) as i64;
    total += other.iter().map(|o| o.len() as i64 + 16).sum::<i64>();
    put_i32(buf, total);
    buf.extend_from_slice(b"----");
    buf.extend_from_slice(&[0, 0, 0, 0x1C]);
    buf.extend_from_slice(b"mean");
    buf.extend_from_slice(&[0; 4]);
    buf.extend_from_slice(b"com.apple.iTunes");
    put_i32(buf, name.len() as i64 + 12);
    buf.extend_from_slice(b"name");
    buf.extend_from_slice(&[0; 4]);
    buf.extend_from_slice(name.as_bytes());
    for v in std::iter::once(value).chain(other.iter().map(Vec::as_slice)) {
        put_i32(buf, v.len() as i64 + 16);
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0]);
        buf.extend_from_slice(v);
    }
}

fn write_pics(buf: &mut Vec<u8>, pics: &[Picture]) -> Result<()> {
    let mut size = 8i64;
    for p in pics.iter().filter(|p| !p.data.is_empty()) {
        size += p.data.len() as i64 + 16;
    }
    if size == 8 {
        return Ok(());
    }
    put_i32(buf, size);
    buf.extend_from_slice(b"covr");
    for p in pics.iter().filter(|p| !p.data.is_empty()) {
        if p.data.len() < 4 {
            return Err(Mp4Error::Corrupt("a picture shorter than four bytes".into()));
        }
        put_i32(buf, p.data.len() as i64 + 16);
        buf.extend_from_slice(b"data");
        let png = match p.format {
            ImageType::Auto => p.data[..4] == [0x89, 0x50, 0x4E, 0x47],
            ImageType::Png => true,
            _ => false,
        };
        buf.extend_from_slice(&[0, 0, 0, if png { 0xE } else { 0x0D }, 0, 0, 0, 0]);
        buf.extend_from_slice(&p.data);
    }
    Ok(())
}

/// Everything after the `ilst` header, in the library's fixed order.
fn ilst_body(t: &Tags) -> Result<Vec<u8>> {
    let mut b = Vec::new();
    for (name, val, prefix) in [
        ("nam", &t.title, true),
        ("alb", &t.album, true),
        ("aART", &t.album_artist, false),
        ("ART", &t.artist, true),
        ("cmt", &t.comment, true),
        ("wrt", &t.composer, true),
        ("cprt", &t.copyright, false),
        ("lyr", &t.lyrics, true),
        ("gen", &t.custom_genre, true),
        ("desc", &t.description, false),
        ("pub", &t.publisher, true),
        ("con", &t.conductor, true),
    ] {
        if !val.is_empty() {
            write_regular(&mut b, name, val, prefix);
        }
    }
    if t.itunes_advisory != ADVISORY_NONE {
        b.extend_from_slice(&[0, 0, 0, 0x19]);
        b.extend_from_slice(b"rtng");
        b.extend_from_slice(&[0, 0, 0, 0x11]);
        b.extend_from_slice(b"data");
        b.extend_from_slice(&[0, 0, 0, 0x15, 0, 0, 0, 0]);
        b.push(t.itunes_advisory);
    }
    if t.itunes_album_id > 0 {
        b.extend_from_slice(&[0, 0, 0, 0x20]);
        b.extend_from_slice(b"plID");
        b.extend_from_slice(&[0, 0, 0, 0x18]);
        b.extend_from_slice(b"data");
        b.extend_from_slice(&[0, 0, 0, 0x15, 0, 0, 0, 0, 0, 0, 0, 0]);
        b.extend_from_slice(&t.itunes_album_id.to_be_bytes());
    }
    if t.itunes_artist_id > 0 {
        b.extend_from_slice(&[0, 0, 0, 0x1C]);
        b.extend_from_slice(b"atID");
        b.extend_from_slice(&[0, 0, 0, 0x14]);
        b.extend_from_slice(b"data");
        b.extend_from_slice(&[0, 0, 0, 0x15, 0, 0, 0, 0]);
        b.extend_from_slice(&t.itunes_artist_id.to_be_bytes());
    }
    if t.track_number > 0 || t.track_total > 0 {
        write_trkn_disk(&mut b, t.track_number, t.track_total, true);
    }
    if t.disc_number > 0 || t.disc_total > 0 {
        write_trkn_disk(&mut b, t.disc_number, t.disc_total, false);
    }
    if t.bpm > 0 {
        b.extend_from_slice(&[0, 0, 0, 0x1A]);
        b.extend_from_slice(b"tmpo");
        b.extend_from_slice(&[0, 0, 0, 0x12]);
        b.extend_from_slice(b"data");
        b.extend_from_slice(&[0, 0, 0, 0x15, 0, 0, 0, 0]);
        b.extend_from_slice(&t.bpm.to_be_bytes());
    }
    if t.year > 0 {
        write_regular(&mut b, "day", t.year.to_string().as_bytes(), true);
    } else if !t.date.is_empty() {
        write_regular(&mut b, "day", &t.date, true);
    }
    if t.genre != 0 {
        b.extend_from_slice(&[0, 0, 0, 0x1A]);
        b.extend_from_slice(b"gnre");
        b.extend_from_slice(&[0, 0, 0, 0x12]);
        b.extend_from_slice(b"data");
        b.extend_from_slice(&[0; 9]);
        b.push(t.genre);
    }
    for (k, v) in &t.custom {
        write_custom(&mut b, k, v, &t.other_custom);
    }
    write_pics(&mut b, &t.pictures)?;
    Ok(b)
}

/// `getTempPath`: the library's scratch file in the system temp directory. Go names it by file name and millisecond only, so
/// two files of one name tagged in the same millisecond share it; a counter and the process ID keep them apart here.
fn temp_path(path: &Path) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("{name}_tmp_{ms}_{}_{n}", std::process::id()))
}

/// `moveMP4`: copies the finished file over the original in place (keeping its inode and mode), then removes the copy.
fn move_mp4(src: &Path, dest: &Path) -> Result<()> {
    let mut input = File::open(src)?;
    let mut output = File::create(dest)?;
    io::copy(&mut input, &mut output)?;
    Ok(())
}

/// An empty `meta` box (with its handler and an empty `ilst`), 53 bytes.
fn empty_meta_box() -> Vec<u8> {
    let mut hdlr = Vec::new();
    hdlr.extend_from_slice(&33u32.to_be_bytes());
    hdlr.extend_from_slice(b"hdlr");
    hdlr.extend_from_slice(&[0; 8]); // version and flags, predefined
    hdlr.extend_from_slice(b"mdir");
    hdlr.extend_from_slice(b"appl");
    hdlr.extend_from_slice(&[0; 9]); // reserved, and the empty name
    let mut meta = Vec::new();
    meta.extend_from_slice(&(8 + 4 + hdlr.len() as u32 + 8).to_be_bytes());
    meta.extend_from_slice(b"meta");
    meta.extend_from_slice(&[0; 4]);
    meta.extend_from_slice(&hdlr);
    meta.extend_from_slice(&8u32.to_be_bytes());
    meta.extend_from_slice(b"ilst");
    meta
}

/// An empty `udta/meta/ilst`, 61 bytes.
fn empty_tag_boxes() -> Vec<u8> {
    let meta = empty_meta_box();
    let mut udta = Vec::new();
    udta.extend_from_slice(&(8 + meta.len() as u32).to_be_bytes());
    udta.extend_from_slice(b"udta");
    udta.extend_from_slice(&meta);
    udta
}

/// Adds an empty `udta/meta/ilst` at the end of the movie box when it has no `udta`. The chunk offsets move with the media data
/// when the movie box comes first. `true` when the file was changed.
pub(crate) fn add_tag_boxes(path: &Path) -> Result<bool> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let (mut pos, mut moov, mut mdat) = (0u64, None, None);
    while pos + 8 <= len {
        let mut h = [0u8; 16];
        f.seek(SeekFrom::Start(pos))?;
        let n = f.read(&mut h)?;
        if n < 8 {
            break;
        }
        let size32 = u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
        let size = match size32 {
            0 => len - pos,
            1 if n >= 16 => u64::from_be_bytes([h[8], h[9], h[10], h[11], h[12], h[13], h[14], h[15]]),
            1 => return Ok(false),
            s => s,
        };
        if size < 8 || pos + size > len {
            return Ok(false);
        }
        match &h[4..8] {
            b"moov" => moov = Some((pos, size)),
            b"mdat" => mdat = Some(pos),
            _ => {}
        }
        pos += size;
    }
    let (Some((m_start, m_size)), Some(m_data)) = (moov, mdat) else {
        return Ok(false);
    };
    if m_size > 64 << 20 {
        return Ok(false);
    }
    let mut body = vec![0u8; m_size as usize];
    f.seek(SeekFrom::Start(m_start))?;
    f.read_exact(&mut body)?;
    // Where the missing piece goes, what it is, and the boxes (offsets in `body`) that grow with it.
    let udta = children(&body[8..])
        .find(|(t, _, _)| t == b"udta")
        .map(|(_, s, e)| (s + 8, e + 8));
    let (at, add, grow) = match udta {
        None => (body.len(), empty_tag_boxes(), vec![0usize]),
        Some((us, ue)) => {
            match children(&body[us + 8..ue])
                .find(|(t, _, _)| t == b"meta")
                .map(|(_, s, e)| (s + us + 8, e + us + 8))
            {
                None => (ue, empty_meta_box(), vec![0, us]),
                Some((ms, me)) => {
                    // A `meta` box starts with four bytes of version and flags before its children.
                    if me < ms + 12 || children(&body[ms + 12..me]).any(|(t, _, _)| &t == b"ilst") {
                        return Ok(false);
                    }
                    let mut ilst = 8u32.to_be_bytes().to_vec();
                    ilst.extend_from_slice(b"ilst");
                    (me, ilst, vec![0, us, ms])
                }
            }
        }
    };
    body.splice(at..at, add.iter().copied());
    for g in grow {
        let size = u32::from_be_bytes(body[g..g + 4].try_into().unwrap()) + add.len() as u32;
        body[g..g + 4].copy_from_slice(&size.to_be_bytes());
    }
    if m_data > m_start {
        shift_offsets(&mut body, add.len() as u64);
    }
    let temp = temp_path(path);
    let done = (|| -> Result<()> {
        let mut out = OpenOptions::new().create(true).write(true).truncate(true).open(&temp)?;
        f.seek(SeekFrom::Start(0))?;
        io::copy(&mut (&mut f).take(m_start), &mut out)?;
        out.write_all(&body)?;
        f.seek(SeekFrom::Start(m_start + m_size))?;
        io::copy(&mut f, &mut out)?;
        Ok(())
    })();
    let moved = done.and_then(|()| move_mp4(&temp, path));
    let _ = std::fs::remove_file(&temp);
    moved?;
    Ok(true)
}

/// The boxes in `b`: type, start and end of each.
fn children(b: &[u8]) -> impl Iterator<Item = ([u8; 4], usize, usize)> + '_ {
    let mut at = 0usize;
    std::iter::from_fn(move || {
        if at + 8 > b.len() {
            return None;
        }
        let size = u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize;
        if size < 8 || at + size > b.len() {
            return None;
        }
        let item = ([b[at + 4], b[at + 5], b[at + 6], b[at + 7]], at, at + size);
        at += size;
        Some(item)
    })
}

/// Adds `delta` to every chunk offset (`stco`, `co64`) under the movie box `moov` (a whole box, header included).
fn shift_offsets(moov: &mut [u8], delta: u64) {
    fn walk(b: &mut [u8], delta: u64) {
        let kids: Vec<([u8; 4], usize, usize)> = children(b).collect();
        for (t, s, e) in kids {
            match &t {
                b"trak" | b"mdia" | b"minf" | b"stbl" => walk(&mut b[s + 8..e], delta),
                b"stco" | b"co64" => {
                    let wide = &t == b"co64";
                    let step = if wide { 8 } else { 4 };
                    let body = &mut b[s + 8..e];
                    if body.len() < 8 {
                        continue;
                    }
                    let n = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
                    for i in 0..n {
                        let at = 8 + i * step;
                        if at + step > body.len() {
                            break;
                        }
                        if wide {
                            let v = u64::from_be_bytes(body[at..at + 8].try_into().unwrap()).wrapping_add(delta);
                            body[at..at + 8].copy_from_slice(&v.to_be_bytes());
                        } else {
                            let v = u32::from_be_bytes(body[at..at + 4].try_into().unwrap()).wrapping_add(delta as u32);
                            body[at..at + 4].copy_from_slice(&v.to_be_bytes());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    walk(&mut moov[8..], delta);
}
