//! Closed captions carried inside a video's picture stream (CEA-608 CC1 to CC4, and CEA-708 services), as Apple's music
//! videos and broadcast recordings have them. They are read from fMP4 bytes without decoding any picture.

use std::collections::BTreeMap;
use std::sync::Mutex;

use bad_apple_localmedia::rich::{self, Align, Block, Style};

mod dtvcc;

use crate::mvbuf::{be32, be64, boxes, find};

/// What is on screen for a stretch of the video.
#[derive(Debug, Clone, PartialEq)]
pub struct Caption {
    pub start_ms: i64,
    /// `i64::MAX` while it has not been taken down yet.
    pub end_ms: i64,
    /// What shows, with its looks and places.
    pub blocks: Vec<Block>,
}

/// Which captions: 0 to 3 are CEA-608's CC1 to CC4, then CEA-708's services from 1.
pub type Channel = u8;

pub const FIRST_SERVICE: Channel = 4;

/// "CC1", "Service 2".
pub fn channel_name(channel: Channel) -> String {
    match channel.checked_sub(FIRST_SERVICE) {
        None => format!("CC{}", channel + 1),
        Some(service) => format!("Service {}", service + 1),
    }
}

/// The captions read so far, by channel, in order.
#[derive(Default)]
pub(crate) struct Captions(Mutex<BTreeMap<Channel, Vec<Caption>>>);

impl Captions {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<Channel, Vec<Caption>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn at(&self, channel: Channel, ms: i64) -> Option<Caption> {
        let all = self.lock();
        all.get(&channel)?
            .iter()
            .rev()
            .find(|c| c.start_ms <= ms)
            .filter(|c| ms < c.end_ms)
            .cloned()
    }

    /// The channels that have said something.
    pub fn channels(&self) -> Vec<Channel> {
        self.lock()
            .iter()
            .filter(|(_, c)| !c.is_empty())
            .map(|(&ch, _)| ch)
            .collect()
    }

    /// The video is read again from `ms`: what was read from there on will come again.
    fn rewind(&self, ms: i64) {
        for all in self.lock().values_mut() {
            all.retain(|c| c.start_ms < ms);
            if let Some(last) = all.last_mut() {
                last.end_ms = last.end_ms.min(ms);
            }
        }
    }

    /// What is on screen from `ms` on: `shown`, empty for nothing.
    fn show(&self, channel: Channel, ms: i64, shown: Vec<Block>) {
        let mut channels = self.lock();
        let all = channels.entry(channel).or_default();
        if let Some(last) = all.last_mut()
            && last.end_ms == i64::MAX
        {
            if shown == last.blocks {
                return;
            }
            last.end_ms = ms;
        }
        if !shown.is_empty() {
            all.push(Caption {
                start_ms: ms,
                end_ms: i64::MAX,
                blocks: shown,
            });
        }
    }
}

const ROWS: usize = 15;
const COLUMNS: usize = 32;
/// The part of the picture the 608 grid covers, centred.
const SAFE: f32 = 0.8;

#[derive(Clone, Copy, Default, PartialEq)]
struct Cell {
    /// `None` where nothing was written.
    c: Option<char>,
    style: Style,
}

const BLANK: Cell = Cell {
    c: None,
    style: Style {
        italic: false,
        bold: false,
        underline: false,
        flash: false,
        colour: None,
        background: None,
    },
};

#[derive(Clone)]
struct Grid([[Cell; COLUMNS]; ROWS]);

impl Default for Grid {
    fn default() -> Grid {
        Grid([[BLANK; COLUMNS]; ROWS])
    }
}

impl Grid {
    /// The rows in use, neighbours standing together, each group where the grid has it.
    fn blocks(&self) -> Vec<Block> {
        let used = |row: &[Cell; COLUMNS]| {
            let letter = |c: &Cell| c.c.is_some_and(|c| c != ' ');
            Some((row.iter().position(letter)?, row.iter().rposition(letter)?))
        };
        let mut out = Vec::new();
        let mut i = 0;
        while i < ROWS {
            let first = i;
            let mut spans = Vec::new();
            while i < ROWS
                && let Some(span) = used(&self.0[i])
            {
                spans.push(span);
                i += 1;
            }
            if spans.is_empty() {
                i += 1;
                continue;
            }
            // Lines centred on the grid stay centred; others keep their indent from the leftmost one.
            let centred = spans.iter().all(|&(a, b)| (a + b + 1).abs_diff(COLUMNS) <= 3);
            let left = spans.iter().map(|s| s.0).min().unwrap_or(0);
            let lines = spans
                .iter()
                .enumerate()
                .map(|(n, &(a, b))| {
                    let mut line = Vec::new();
                    for cell in &self.0[first + n][if centred { a } else { left }..=b] {
                        rich::push(&mut line, cell.c.unwrap_or('\u{a0}'), cell.style);
                    }
                    line
                })
                .collect();
            let margin = (1.0 - SAFE) / 2.0;
            let top = first + i <= ROWS;
            let edge = if top { first } else { ROWS - i };
            out.push(Block {
                lines,
                vertical: Some((top, margin + SAFE * edge as f32 / ROWS as f32)),
                align: if centred { Align::Center } else { Align::Left },
                inset: (!centred).then(|| margin + SAFE * left as f32 / COLUMNS as f32),
                scale: 1.0,
            });
        }
        out
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Mode {
    /// Built unseen, then shown at once.
    #[default]
    PopOn,
    /// Typed on screen.
    PaintOn,
    /// Typed on a bottom line that rolls up, keeping this many lines.
    RollUp(usize),
}

/// One CEA-608 caption channel.
#[derive(Default)]
struct Decoder {
    mode: Mode,
    shown: Grid,
    hidden: Grid,
    row: usize,
    column: usize,
    /// How the next letters look.
    pen: Style,
    /// The channel is sending its text service, which is not captions.
    text_service: bool,
}

/// One field's byte pairs, which carry two channels: CC1 and CC2, or CC3 and CC4.
#[derive(Default)]
struct Field {
    channels: [Decoder; 2],
    current: usize,
    /// The last control pair: each is sent twice and acts once.
    last_control: Option<(u8, u8)>,
    /// The bytes now are other data (XDS), until a caption control.
    other: bool,
}

impl Field {
    /// Takes one pair (parity bits included); the channel (0 or 1) whose screen may have changed.
    fn pair(&mut self, a: u8, b: u8) -> Option<usize> {
        let (a, b) = (a & 0x7f, b & 0x7f);
        if a == 0 && b == 0 {
            return None;
        }
        if (0x10..0x20).contains(&a) {
            if self.last_control == Some((a, b)) {
                self.last_control = None;
                return None;
            }
            self.last_control = Some((a, b));
            self.other = false;
            self.current = usize::from(a & 0x08 != 0);
            return self.channels[self.current].control(a & 0x17, b).then_some(self.current);
        }
        self.last_control = None;
        if a < 0x10 {
            self.other = true;
        }
        if self.other {
            return None;
        }
        self.channels[self.current].characters(a, b).then_some(self.current)
    }
}

/// The seven colours; white is left to the viewer.
const COLOURS: [Option<u32>; 7] = [
    None,
    Some(0x00ff00),
    Some(0x0000ff),
    Some(0x00ffff),
    Some(0xff0000),
    Some(0xffff00),
    Some(0xff00ff),
];

const SPECIAL: [char; 16] = [
    '®', '°', '½', '¿', '™', '¢', '£', '♪', 'à', ' ', 'è', 'â', 'ê', 'î', 'ô', 'û',
];
const EXTENDED_12: [char; 32] = [
    'Á', 'É', 'Ó', 'Ú', 'Ü', 'ü', '‘', '¡', '*', '\'', '—', '©', '℠', '•', '“', '”', 'À', 'Â', 'Ç', 'È', 'Ê', 'Ë', 'ë',
    'Î', 'Ï', 'ï', 'Ô', 'Ù', 'ù', 'Û', '«', '»',
];
const EXTENDED_13: [char; 32] = [
    'Ã', 'ã', 'Í', 'Ì', 'ì', 'Ò', 'ò', 'Õ', 'õ', '{', '}', '\\', '^', '_', '|', '~', 'Ä', 'ä', 'Ö', 'ö', 'ß', '¥', '¤',
    '│', 'Å', 'å', 'Ø', 'ø', '┌', '┐', '└', '┘',
];

fn basic(b: u8) -> char {
    match b {
        0x27 => '’',
        0x2a => 'á',
        0x5c => 'é',
        0x5e => 'í',
        0x5f => 'ó',
        0x60 => 'ú',
        0x7b => 'ç',
        0x7c => '÷',
        0x7d => 'Ñ',
        0x7e => 'ñ',
        0x7f => '█',
        b => char::from(b),
    }
}

impl Decoder {
    /// The grid being typed into.
    fn typing(&mut self) -> &mut Grid {
        if self.mode == Mode::PopOn {
            &mut self.hidden
        } else {
            &mut self.shown
        }
    }

    fn put(&mut self, c: char) {
        let (row, column, style) = (self.row, self.column.min(COLUMNS - 1), self.pen);
        self.typing().0[row][column] = Cell { c: Some(c), style };
        self.column = column + 1;
    }

    fn back(&mut self) {
        self.column = self.column.min(COLUMNS).saturating_sub(1);
        let (row, column) = (self.row, self.column);
        self.typing().0[row][column] = BLANK;
    }

    fn characters(&mut self, a: u8, b: u8) -> bool {
        if self.text_service {
            return false;
        }
        for c in [a, b] {
            if c >= 0x20 {
                self.put(basic(c));
            }
        }
        self.mode != Mode::PopOn
    }

    fn control(&mut self, a: u8, b: u8) -> bool {
        // "Text restart" and "resume text display" begin the text service; a caption mode ends it.
        if matches!((a, b), (0x14 | 0x15, 0x2a | 0x2b)) {
            self.text_service = true;
        } else if matches!((a, b), (0x14 | 0x15, 0x20 | 0x25..=0x27 | 0x29 | 0x2f)) {
            self.text_service = false;
        }
        if self.text_service {
            return false;
        }
        match (a, b) {
            (0x11, 0x30..=0x3f) => self.put(SPECIAL[usize::from(b - 0x30)]),
            // Each replaces the plain letter sent before it for old decoders.
            (0x12 | 0x13, 0x20..=0x3f) => {
                self.back();
                let table = if a == 0x12 { &EXTENDED_12 } else { &EXTENDED_13 };
                self.put(table[usize::from(b - 0x20)]);
            }
            // A style change in the line takes a space.
            (0x11, 0x20..=0x2f) => {
                self.put(' ');
                self.pen.underline = b & 1 != 0;
                self.pen.flash = false;
                match (b & 0x0e) >> 1 {
                    // Italics keep the colour.
                    7 => self.pen.italic = true,
                    n => (self.pen.italic, self.pen.colour) = (false, COLOURS[usize::from(n)]),
                }
            }
            // The background, sent after a space that it takes the place of.
            (0x10, 0x20..=0x2f) => {
                self.back();
                let alpha = if b & 1 != 0 { 0x80 } else { 0xff };
                let n = usize::from((b - 0x20) >> 1);
                // Black is what captions stand on anyway, so it has no entry.
                self.pen.background = COLOURS.get(n).map(|c| c.unwrap_or(0xffffff) << 8 | alpha);
                self.put(' ');
            }
            (0x17, 0x2d) => {
                self.back();
                self.pen.background = None;
                self.put(' ');
            }
            (0x17, 0x2e | 0x2f) => {
                self.back();
                (self.pen.colour, self.pen.underline) = (Some(0), b == 0x2f);
                self.put(' ');
            }
            (0x14 | 0x15, 0x20..=0x2f) => return self.command(b),
            (0x17, 0x21..=0x23) => self.column = (self.column + usize::from(b - 0x20)).min(COLUMNS - 1),
            (_, 0x40..=0x7f) => self.place(a, b),
            _ => return false,
        }
        self.mode != Mode::PopOn
    }

    /// A preamble: the row, and the indent or style the text starts with.
    fn place(&mut self, a: u8, b: u8) {
        let lower = usize::from(b & 0x20 != 0);
        let row = match a {
            0x11 => 1 + lower,
            0x12 => 3 + lower,
            0x15 => 5 + lower,
            0x16 => 7 + lower,
            0x17 => 9 + lower,
            0x10 => 11,
            0x13 => 12 + lower,
            0x14 => 14 + lower,
            _ => return,
        } - 1;
        if let Mode::RollUp(lines) = self.mode
            && row != self.row
        {
            // The rolling window moves with its bottom line.
            let old = self.shown.clone();
            self.shown = Grid::default();
            for i in 0..lines {
                if let (Some(from), Some(to)) = (self.row.checked_sub(i), row.checked_sub(i)) {
                    self.shown.0[to] = old.0[from];
                }
            }
        }
        self.row = row;
        let style = b & 0x1f;
        self.column = if style >= 0x10 {
            usize::from((style & 0x0e) >> 1) * 4
        } else {
            0
        };
        self.pen = Style {
            underline: style & 1 != 0,
            ..Style::default()
        };
        match (style < 0x10).then_some((style & 0x0e) >> 1) {
            Some(7) => self.pen.italic = true,
            Some(n) => self.pen.colour = COLOURS[usize::from(n)],
            None => {}
        }
    }

    fn command(&mut self, b: u8) -> bool {
        match b {
            0x20 => self.mode = Mode::PopOn,
            0x21 => self.back(),
            0x24 => {
                let (row, column) = (self.row, self.column);
                self.typing().0[row][column.min(COLUMNS)..].fill(BLANK);
            }
            0x25..=0x27 => {
                if !matches!(self.mode, Mode::RollUp(_)) {
                    (self.shown, self.hidden) = Default::default();
                    (self.row, self.column) = (ROWS - 1, 0);
                }
                self.mode = Mode::RollUp(usize::from(b - 0x23));
            }
            0x28 => {
                self.put(' ');
                self.pen.flash = true;
            }
            0x29 => self.mode = Mode::PaintOn,
            0x2c => self.shown = Grid::default(),
            0x2d => {
                let Mode::RollUp(lines) = self.mode else { return false };
                let top = (self.row + 1).saturating_sub(lines);
                for i in 0..ROWS {
                    self.shown.0[i] = if i >= top && i < self.row {
                        self.shown.0[i + 1]
                    } else {
                        [BLANK; COLUMNS]
                    };
                }
                self.column = 0;
            }
            0x2e => self.hidden = Grid::default(),
            0x2f => {
                std::mem::swap(&mut self.shown, &mut self.hidden);
                self.mode = Mode::PopOn;
            }
            _ => return false,
        }
        true
    }
}

/// A frame's caption triples (kind and two bytes) and the time it is shown, in the track's units.
type Triples = Vec<(u64, u8, u8, u8)>;

/// Follows one run of an fMP4 picture stream, box by box.
#[derive(Default)]
pub(crate) struct Reader {
    held: Vec<u8>,
    /// What is left of a box being passed over.
    skip: u64,
    tracks: Vec<Track>,
    /// The last `moof`, with its size, until its `mdat` arrives.
    moof: Vec<u8>,
    /// The video time of the run's first picture, in milliseconds of the stream's own clock.
    first: Option<u64>,
    fields: [Field; 2],
    services: dtvcc::Dtvcc,
}

#[derive(Default, Clone, Copy)]
struct Track {
    id: u32,
    timescale: u64,
    default_duration: u32,
    default_size: u32,
    /// H.264 and HEVC keep start codes out of their data with bytes that must be taken out again.
    escaped: bool,
    /// A track of CEA-608 byte pairs beside the picture, as Apple's music videos have.
    pairs: bool,
}

impl Reader {
    /// Takes the next bytes. `base_ms` is the video time of the run's first fragment.
    pub fn feed(&mut self, mut data: &[u8], base_ms: i64, out: &Captions) {
        while !data.is_empty() {
            if self.skip > 0 {
                let n = self.skip.min(data.len() as u64);
                self.skip -= n;
                data = &data[n as usize..];
                continue;
            }
            let head = self.head();
            let want = match head {
                Some((size, _, _)) => size as usize,
                None if self.held.len() < 8 => 8,
                None => 16,
            };
            let n = want.saturating_sub(self.held.len()).min(data.len());
            self.held.extend_from_slice(&data[..n]);
            data = &data[n..];
            let Some((size, header, name)) = self.head() else {
                continue;
            };
            if size < header as u64 || size > 64 << 20 {
                // Not a box this follows: stop rather than guess.
                self.skip = u64::MAX;
                self.held.clear();
            } else if !matches!(&name, b"moov" | b"moof" | b"mdat") {
                self.skip = size - self.held.len() as u64;
                self.held.clear();
            } else if self.held.len() as u64 == size {
                let whole = std::mem::take(&mut self.held);
                match &name {
                    b"moov" => self.moov(&whole[header..]),
                    b"moof" => self.moof = whole,
                    _ => self.mdat(&whole[header..], header, base_ms, out),
                }
            }
        }
    }

    fn head(&self) -> Option<(u64, usize, [u8; 4])> {
        let size = u64::from(be32(&self.held, 0)?);
        let name: [u8; 4] = self.held.get(4..8)?.try_into().ok()?;
        if size == 1 {
            Some((be64(&self.held, 8)?, 16, name))
        } else {
            Some((size, 8, name))
        }
    }

    fn moov(&mut self, body: &[u8]) {
        self.tracks.clear();
        for (n, trak) in boxes(body) {
            if &n != b"trak" {
                continue;
            }
            let version_1 = |b: &[u8]| b.first() == Some(&1);
            let mut track = Track::default();
            if let Some(tkhd) = find(trak, &[b"tkhd"]) {
                track.id = be32(tkhd, if version_1(tkhd) { 20 } else { 12 }).unwrap_or(0);
            }
            if let Some(mdhd) = find(trak, &[b"mdia", b"mdhd"]) {
                track.timescale = be32(mdhd, if version_1(mdhd) { 20 } else { 12 }).map_or(0, u64::from);
            }
            if let Some(stsd) = find(trak, &[b"mdia", b"minf", b"stbl", b"stsd"])
                && let Some(entry) = stsd.get(8..)
                && let Some((name, _)) = boxes(entry).next()
            {
                track.escaped = matches!(&name, b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"dvh1");
                track.pairs = &name == b"c608";
            }
            self.tracks.push(track);
        }
        let extends = find(body, &[b"mvex"]).unwrap_or_default();
        for (_, trex) in boxes(extends).filter(|(n, _)| n == b"trex") {
            let id = be32(trex, 4).unwrap_or(0);
            let only = self.tracks.len() == 1;
            if let Some(track) = self.tracks.iter_mut().find(|t| only || t.id == id) {
                track.default_duration = be32(trex, 12).unwrap_or(0);
                track.default_size = be32(trex, 16).unwrap_or(0);
            }
        }
    }

    /// The samples of the fragment `moof` describes are all here.
    fn mdat(&mut self, body: &[u8], header: usize, base_ms: i64, out: &Captions) {
        let moof = std::mem::take(&mut self.moof);
        let Some(inside) = moof.get(8..) else { return };
        let mut at_data = 0usize;
        let mut triples: Triples = Vec::new();
        // The earliest picture of the fragment is shown first: composition offsets are counted from it.
        let mut earliest = u64::MAX;
        for (_, traf) in boxes(inside).filter(|(n, _)| n == b"traf") {
            let Some(tfhd) = find(traf, &[b"tfhd"]) else { continue };
            let id = be32(tfhd, 4).unwrap_or(0);
            let only = self.tracks.len() == 1;
            let Some(&track) = self.tracks.iter().find(|t| only || t.id == id) else {
                continue;
            };
            if track.timescale == 0 {
                continue;
            }
            let (mut duration, mut size) = (track.default_duration, track.default_size);
            let flags = be32(tfhd, 0).unwrap_or(0) & 0x00ff_ffff;
            let mut at = 8 + if flags & 0x01 != 0 { 8 } else { 0 } + if flags & 0x02 != 0 { 4 } else { 0 };
            if flags & 0x08 != 0 {
                duration = be32(tfhd, at).unwrap_or(duration);
                at += 4;
            }
            if flags & 0x10 != 0 {
                size = be32(tfhd, at).unwrap_or(size);
            }
            let Some(tfdt) = find(traf, &[b"tfdt"]) else { continue };
            let start = if tfdt.first() == Some(&1) {
                be64(tfdt, 4)
            } else {
                be32(tfdt, 4).map(u64::from)
            };
            let Some(mut time) = start else { continue };
            let ms = |units: i64| (units.max(0) as u64).saturating_mul(1000) / track.timescale;
            for (_, trun) in boxes(traf).filter(|(n, _)| n == b"trun") {
                let flags = be32(trun, 0).unwrap_or(0) & 0x00ff_ffff;
                let count = be32(trun, 4).unwrap_or(0) as usize;
                let mut at = 8;
                if flags & 0x01 != 0 {
                    // Counted from the start of the `moof`.
                    let offset = be32(trun, at).map_or(0, |o| o as i32 as i64);
                    at_data = usize::try_from(offset - (moof.len() + header) as i64).unwrap_or(at_data);
                    at += 4;
                }
                if flags & 0x04 != 0 {
                    at += 4;
                }
                // A sample holds at least a byte, so a fragment has no more than this: the count alone is not trusted.
                for _ in 0..count.min(body.len()) {
                    let field = |present: u32, at: &mut usize| {
                        (flags & present != 0).then(|| {
                            let v = be32(trun, *at);
                            *at += 4;
                            v
                        })?
                    };
                    let dur = field(0x100, &mut at).unwrap_or(duration);
                    let len = field(0x200, &mut at).unwrap_or(size) as usize;
                    field(0x400, &mut at);
                    let shift = field(0x800, &mut at).map_or(0, |v| v as i32 as i64);
                    let Some(sample) = at_data.checked_add(len).and_then(|end| body.get(at_data..end)) else {
                        break;
                    };
                    let shown = time as i64 + shift;
                    earliest = earliest.min(ms(shown));
                    if track.pairs {
                        pairs_of(sample, |k, n, all, a, b| {
                            // The pairs of a sample are spread evenly over the time it lasts.
                            triples.push((ms(shown + i64::from(dur) * n as i64 / all as i64), k, a, b));
                        });
                    } else {
                        captions_of(sample, track.escaped, |k, a, b| triples.push((ms(shown), k, a, b)));
                    }
                    at_data += len;
                    time += u64::from(dur);
                }
            }
        }
        if earliest == u64::MAX {
            return;
        }
        let first = match self.first {
            Some(first) => first,
            None => {
                self.first = Some(earliest);
                out.rewind(base_ms);
                earliest
            }
        };
        // Pictures arrive in decoding order; their captions read in the order they are shown.
        triples.sort_by_key(|p| p.0);
        for (time, kind, a, b) in triples {
            let ms = base_ms + time.saturating_sub(first) as i64;
            match kind {
                0 | 1 => {
                    let field = &mut self.fields[usize::from(kind)];
                    if let Some(at) = field.pair(a, b) {
                        out.show(kind * 2 + at as u8, ms, field.channels[at].shown.blocks());
                    }
                }
                _ => self.services.feed(kind == 3, a, b, |service, screen| {
                    out.show(FIRST_SERVICE + service - 1, ms, screen);
                }),
            }
        }
    }
}

/// The byte pairs of a `c608` sample: a `cdat` box for the first field and a `cdt2` box for the second.
/// Calls `pair` with the field, the pair's place among the box's, how many there are, and the two bytes.
fn pairs_of(sample: &[u8], mut pair: impl FnMut(u8, usize, usize, u8, u8)) {
    for (name, body) in boxes(sample) {
        let field = match &name {
            b"cdat" => 0,
            b"cdt2" => 1,
            _ => continue,
        };
        let all = body.len() / 2;
        for (n, p) in body.as_chunks::<2>().0.iter().enumerate() {
            pair(field, n, all, p[0], p[1]);
        }
    }
}

/// The caption triples in one picture, wherever its codec keeps ATSC A/53 data: an H.264 or HEVC message, MPEG-2 user
/// data or AV1 metadata all carry "GA94", the type, a count and the triples.
fn captions_of(sample: &[u8], escaped: bool, mut triple: impl FnMut(u8, u8, u8)) {
    let mut from = 0;
    while let Some(found) = sample[from..].windows(5).position(|w| w == b"GA94\x03") {
        from += found + 5;
        let mut data = Vec::with_capacity(96);
        for &b in &sample[from..] {
            if escaped && b == 3 && data.ends_with(&[0, 0]) {
                continue;
            }
            data.push(b);
            // Flags, a reserved byte and up to 31 triples.
            if data.len() == 2 + 31 * 3 {
                break;
            }
        }
        let Some(&flags) = data.first() else { continue };
        if flags & 0x40 == 0 {
            continue;
        }
        for t in data
            .get(2..)
            .unwrap_or_default()
            .as_chunks::<3>()
            .0
            .iter()
            .take(usize::from(flags & 0x1f))
        {
            if t[0] & 0x04 != 0 {
                triple(t[0] & 0x03, t[1], t[2]);
            }
        }
    }
}

#[cfg(test)]
mod tests;
