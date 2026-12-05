//! `DecodeFile`: a whole file as an init segment (or a progressive `moov` and `mdat`) and media segments of
//! fragments, as the fork builds it.
//!
//! Not ported: `sidx` and `mfra` (DASH on-demand and ISM files) and the decode flag for them. The engine never
//! reads such a file, and a file that has one is refused rather than read differently.

use std::io::{Read, Seek};

use crate::framing::{Error, msg};
use crate::{Box, Fragment, InitSegment, Mdat, Styp, decode_box, decode_box_lazy_mdat};

/// How `mdat` boxes are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DecodeMode {
    /// Read the data.
    #[default]
    Normal,
    /// Keep only the size of each `mdat` and skip its data; the reader must be seekable.
    LazyMdat,
}

/// `DecFileFlags`: `StartOnMoof` starts a new media segment at every `moof`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DecodeFlags {
    pub start_on_moof: bool,
}

/// A media segment: an optional `styp` and its fragments.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaSegment {
    pub styp: Option<Styp>,
    pub fragments: Vec<Fragment>,
    pub start_pos: u64,
}

impl MediaSegment {
    pub fn last_fragment(&self) -> Option<&Fragment> {
        self.fragments.last()
    }

    pub fn size(&self) -> u64 {
        self.styp.as_ref().map_or(0, Styp::size) + self.fragments.iter().map(Fragment::size).sum::<u64>()
    }

    pub fn encode(&mut self, out: &mut Vec<u8>) -> Result<(), Error> {
        if let Some(s) = &self.styp {
            s.encode(out)?;
        }
        for f in &mut self.fragments {
            f.encode(out)?;
        }
        Ok(())
    }
}

/// Where a top-level box lives. The fork holds each box once and points at it from the file's list of children
/// and from the init segment or the fragment that took it, so changing one view changes the other (encoding a
/// fragment sets its run data offsets, for one). Here the box lives in one place and the list points to it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ChildRef {
    Own(Box),
    Init(usize),
    Styp(usize),
    Frag(usize, usize, usize),
    ProgressiveMdat,
}

/// A decoded file. The init segment, the progressive `mdat` and the segments hold the boxes; [`File::children`]
/// lists every top-level box in file order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct File {
    pub init: Option<InitSegment>,
    pub mdat: Option<Mdat>,
    pub segments: Vec<MediaSegment>,
    children: Vec<ChildRef>,
    is_fragmented: bool,
    flags: DecodeFlags,
}

impl File {
    pub fn is_fragmented(&self) -> bool {
        self.is_fragmented
    }

    pub fn last_segment(&self) -> Option<&MediaSegment> {
        self.segments.last()
    }

    /// The top-level boxes that are stored as boxes (all but a `styp`, which a segment holds, and the progressive
    /// `mdat`), in file order.
    pub fn children(&self) -> Vec<&Box> {
        self.children.iter().filter_map(|c| self.resolve(c)).collect()
    }

    fn resolve<'a>(&'a self, c: &'a ChildRef) -> Option<&'a Box> {
        match c {
            ChildRef::Own(b) => Some(b),
            ChildRef::Init(i) => self.init.as_ref()?.children.get(*i),
            ChildRef::Styp(_) => None,
            ChildRef::Frag(s, f, c) => self.segments.get(*s)?.fragments.get(*f)?.children.get(*c),
            ChildRef::ProgressiveMdat => None,
        }
    }

    pub fn size(&self) -> u64 {
        self.children.iter().map(|c| self.child_size(c)).sum()
    }

    fn child_size(&self, c: &ChildRef) -> u64 {
        match c {
            ChildRef::Styp(s) => self
                .segments
                .get(*s)
                .and_then(|s| s.styp.as_ref())
                .map_or(0, Styp::size),
            ChildRef::ProgressiveMdat => self.mdat.as_ref().map_or(0, Mdat::size),
            c => self.resolve(c).map_or(0, Box::size),
        }
    }

    /// The type of every top-level box, in file order.
    pub fn child_types(&self) -> Vec<crate::Fourcc> {
        self.children
            .iter()
            .map(|c| match c {
                ChildRef::Styp(_) => crate::Fourcc(*b"styp"),
                ChildRef::ProgressiveMdat => crate::Fourcc(*b"mdat"),
                c => self.resolve(c).map_or(crate::Fourcc([0; 4]), Box::typ),
            })
            .collect()
    }

    /// `AddChild` for one top-level box read at `pos`.
    fn add_child(&mut self, child: Box, pos: u64) -> Result<(), Error> {
        let mut slot = None;
        match &child {
            Box::Moov(moov) => {
                // The fork reads the first track's sample table here and panics when there is none.
                let stts = moov
                    .trak()
                    .and_then(|t| t.mdia())
                    .and_then(|m| m.minf())
                    .and_then(|m| m.stbl())
                    .and_then(|s| s.stts());
                let Some(stts) = stts else {
                    return msg("moov has no track with a time-to-sample table");
                };
                if stts.sample_count.is_empty() {
                    self.is_fragmented = true;
                    let mut init = InitSegment::new();
                    // The last ftyp read moves into the init segment; the list of children points at it there.
                    if let Some(idx) = self
                        .children
                        .iter()
                        .rposition(|c| matches!(c, ChildRef::Own(Box::Ftyp(_))))
                        && let ChildRef::Own(ftyp) = std::mem::replace(&mut self.children[idx], ChildRef::Init(0))
                    {
                        init.add_child(ftyp);
                    }
                    let at = init.children.len();
                    init.add_child(child.clone());
                    self.init = Some(init);
                    slot = Some(ChildRef::Init(at));
                }
            }
            _ if matches!(&child.typ().0, b"sidx" | b"mfra") => return msg("sidx and mfra boxes are not supported"),
            Box::Styp(styp) => {
                self.is_fragmented = true;
                self.segments.push(MediaSegment {
                    styp: Some(styp.clone()),
                    fragments: Vec::new(),
                    start_pos: pos,
                });
                slot = Some(ChildRef::Styp(self.segments.len() - 1));
            }
            _ if child.typ() == "emsg" => {
                self.start_segment_if_needed(pos);
                let si = self
                    .segments
                    .len()
                    .checked_sub(1)
                    .ok_or_else(|| Error::Msg("no media segment".into()))?;
                let seg = &mut self.segments[si];
                if seg.fragments.is_empty() {
                    seg.fragments.push(Fragment {
                        children: Vec::new(),
                        start_pos: pos,
                    });
                }
                let fi = seg.fragments.len() - 1;
                seg.fragments[fi].add_child(child.clone());
                slot = Some(ChildRef::Frag(si, fi, seg.fragments[fi].children.len() - 1));
            }
            Box::Moof(moof) => {
                self.is_fragmented = true;
                let mut moof = moof.clone();
                moof.start_pos = pos;
                self.start_segment_if_needed(pos);
                let si = self
                    .segments
                    .len()
                    .checked_sub(1)
                    .ok_or_else(|| Error::Msg("no media segment".into()))?;
                let seg = &mut self.segments[si];
                if seg.last_fragment().is_none_or(|f| f.moof().is_some()) {
                    seg.fragments.push(Fragment {
                        children: Vec::new(),
                        start_pos: pos,
                    });
                }
                let fi = seg.fragments.len() - 1;
                seg.fragments[fi].add_child(Box::Moof(moof));
                slot = Some(ChildRef::Frag(si, fi, seg.fragments[fi].children.len() - 1));
            }
            Box::Mdat(mdat) => {
                if !self.is_fragmented {
                    // Only kept when the previous one is missing or empty.
                    if self.mdat.as_ref().is_none_or(|m| m.size() - m.header_size() == 0) {
                        self.mdat = Some(mdat.clone());
                        // Any earlier mdat that was kept is no longer the file's, but stays a child as read.
                        for c in &mut self.children {
                            if matches!(c, ChildRef::ProgressiveMdat) {
                                *c = ChildRef::Own(Box::Mdat(Mdat::new(0, Vec::new())));
                            }
                        }
                        slot = Some(ChildRef::ProgressiveMdat);
                    }
                } else {
                    let si = self
                        .segments
                        .len()
                        .checked_sub(1)
                        .ok_or_else(|| Error::Msg("mdat without a fragment".into()))?;
                    let seg = &mut self.segments[si];
                    let fi = seg
                        .fragments
                        .len()
                        .checked_sub(1)
                        .ok_or_else(|| Error::Msg("mdat without a fragment".into()))?;
                    seg.fragments[fi].add_child(child.clone());
                    slot = Some(ChildRef::Frag(si, fi, seg.fragments[fi].children.len() - 1));
                }
            }
            _ => {}
        }
        self.children.push(slot.unwrap_or(ChildRef::Own(child)));
        Ok(())
    }

    fn start_segment_if_needed(&mut self, pos: u64) {
        let seg_idx = self.segments.len();
        let seg_start = if self.flags.start_on_moof { true } else { seg_idx == 0 };
        if seg_start {
            self.is_fragmented = true;
            self.segments.push(MediaSegment {
                styp: None,
                fragments: Vec::new(),
                start_pos: pos,
            });
        }
    }

    /// `Encode`: a fragmented file is its init segment followed by its segments; any other file is its boxes.
    pub fn encode(&mut self, out: &mut Vec<u8>) -> Result<(), Error> {
        if self.is_fragmented {
            if let Some(init) = &self.init {
                init.encode(out)?;
            }
            for seg in &mut self.segments {
                seg.encode(out)?;
            }
            return Ok(());
        }
        self.encode_box_tree(out)
    }

    /// `EncModeBoxTree`: the boxes in the order they were read.
    pub fn encode_box_tree(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        for c in &self.children {
            match c {
                ChildRef::Styp(s) => {
                    if let Some(styp) = self.segments.get(*s).and_then(|s| s.styp.as_ref()) {
                        styp.encode(out)?;
                    }
                }
                ChildRef::ProgressiveMdat => {
                    if let Some(m) = &self.mdat {
                        m.encode(out)?;
                    }
                }
                c => {
                    if let Some(b) = self.resolve(c) {
                        b.encode(out)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn handle_box(&mut self, b: &mut Box, last_type: &str) -> Result<(), Error> {
        match b {
            Box::Mdat(new_mdat) => {
                if self.is_fragmented {
                    if last_type != "moof" {
                        return msg(format!("does not support {last_type} between moof and mdat"));
                    }
                } else if let Some(old) = &self.mdat {
                    let old_payload = old.size() - old.header_size();
                    let new_payload = new_mdat.size() - new_mdat.header_size();
                    if old_payload > 0 && new_payload > 0 {
                        return msg(format!(
                            "only one non-empty mdat box supported (payload sizes {old_payload} and {new_payload})"
                        ));
                    }
                }
            }
            Box::Moof(moof) => {
                let moof_start = moof.start_pos;
                for i in 0..moof.trafs().count() {
                    let Some(traf) = moof.trafs().nth(i) else { continue };
                    let (has, parsed) = traf.contains_senc_box();
                    if !(has && !parsed) {
                        continue;
                    }
                    let Some(track_id) = traf.tfhd().map(|t| t.track_id) else {
                        return msg("traf without tfhd");
                    };
                    let (mut is_encrypted, mut default_iv_size) = (true, 0u8);
                    if let Some(moov) = self
                        .children()
                        .into_iter()
                        .rev()
                        .find_map(|b| if let Box::Moov(m) = b { Some(m) } else { None })
                    {
                        is_encrypted = moov.is_encrypted(track_id)?;
                        if let Some(tenc) = moov.get_sinf(track_id)?.and_then(|s| s.schi()).and_then(|s| s.tenc()) {
                            default_iv_size = tenc.default_per_sample_iv_size;
                        }
                    }
                    if is_encrypted && let Some(t) = moof.trafs_mut().nth(i) {
                        t.parse_read_senc(default_iv_size, moof_start)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// `DecodeFile`: reads every top-level box of `r` and sorts them into an init segment, media segments and
/// fragments. For a file that is not fragmented the one non-empty `mdat` is kept in `mdat`.
pub fn decode_file<R: Read>(r: &mut R, flags: DecodeFlags) -> Result<File, Error> {
    decode_file_with(flags, |pos| decode_box(pos, r))
}

/// `DecodeFile` with [`DecodeMode::LazyMdat`]: each `mdat` keeps only its size.
pub fn decode_file_lazy<R: Read + Seek>(r: &mut R, flags: DecodeFlags) -> Result<File, Error> {
    decode_file_with(flags, |pos| decode_box_lazy_mdat(pos, r))
}

fn decode_file_with(flags: DecodeFlags, mut next: impl FnMut(u64) -> Result<Box, Error>) -> Result<File, Error> {
    let mut f = File {
        flags,
        ..File::default()
    };
    let (mut pos, mut last_type) = (0u64, String::new());
    loop {
        let b = match next(pos) {
            Err(Error::Eof) => break,
            Err(e) => return Err(e),
            Ok(b) => b,
        };
        let mut b = b;
        let (typ, size) = (b.typ().to_string(), b.size());
        f.handle_box(&mut b, &last_type)?;
        f.add_child(b, pos)?;
        last_type = typ;
        pos += size;
    }
    Ok(f)
}
