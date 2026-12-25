//! The part of the `mp4ff` fork (`github.com/itouakirai/mp4ff`) that the engine uses, ported.
//!
//! The fork re-encodes every box it has parsed, so the bytes the engine writes depend on its encoder and not
//! only on its input: fixed sizes for some boxes, a rebuilt header for others, sizes taken from the original
//! header for boxes it does not understand. This port follows it box by box, and an oracle recorded from the Go
//! library (`utils/alacstream/mp4_compat_test.go`) checks every box type against it. Boxes the engine never
//! touches stay raw bytes ([`Unknown`]).

mod crypto;
mod decode;
mod file;
mod frag;
mod framing;
pub mod goalloc;
mod init;
mod leaf;
mod leaf2;
mod sr;

pub use crypto::{
    DecryptInfo, DecryptTrackInfo, Frma, Pssh, Saio, Saiz, SampleGroupEntry, Sbgp, Schi, Schm, Senc, Sgpd, Sinf,
    SubSamplePattern, Tenc, USE_SUB_SAMPLE_ENCRYPTION, crypt_sample_cenc, decrypt_fragment, decrypt_init,
    decrypt_sample_cbcs,
};
pub use decode::{decode_box, decode_box_lazy_mdat};
pub use file::{DecodeFlags, DecodeMode, File, MediaSegment, decode_file, decode_file_lazy};
pub use frag::{
    Fragment, FullSample, Mfhd, Moof, SYNC_SAMPLE_FLAGS, Sample, TFHD_BASE_DATA_OFFSET_PRESENT,
    TFHD_DEFAULT_BASE_IS_MOOF, TFHD_DEFAULT_SAMPLE_DURATION_PRESENT, TFHD_DEFAULT_SAMPLE_FLAGS_PRESENT,
    TFHD_DEFAULT_SAMPLE_SIZE_PRESENT, TFHD_SAMPLE_DESCRIPTION_INDEX_PRESENT, TRUN_DATA_OFFSET_PRESENT,
    TRUN_FIRST_SAMPLE_FLAGS_PRESENT, TRUN_SAMPLE_COMPOSITION_TIME_OFFSET_PRESENT, TRUN_SAMPLE_DURATION_PRESENT,
    TRUN_SAMPLE_FLAGS_PRESENT, TRUN_SAMPLE_SIZE_PRESENT, Tfdt, Tfhd, Traf, Trun,
};
pub use framing::{
    Error, Fourcc, Free, Ftyp, Header, Mdat, Styp, Unknown, decode_header, read_box_at, read_full, read_head_at,
};
pub use init::{
    AudioSampleEntry, InitSegment, Mdhd, Mdia, Minf, Moov, Mvex, Mvhd, Stbl, Stsd, Tkhd, Trak, Trex, create_empty_trak,
    raw_box,
};
pub use leaf::{Dinf, Dref, EmptyMediaHeader, Hdlr, Smhd, Stco, Stsc, Stsz, Stts, Url as UrlBox, Vmhd};
pub use leaf2::{Btrt, Co64, Ctts, Edts, Elst, ElstEntry, Mehd, Stss, VisualSampleEntry};

/// The size of a normal box header.
pub const BOX_HEADER_SIZE: u64 = 8;
/// The size of the extension a large-size header adds.
pub const LARGE_SIZE_LEN: u64 = 8;

/// A decoded box. Types the engine does not touch decode to [`Box::Unknown`] and re-encode as they came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Box {
    Ftyp(Ftyp),
    Free(Free),
    Mdat(Mdat),
    Unknown(Unknown),
    Moov(Moov),
    Mvhd(Mvhd),
    Trak(Trak),
    Tkhd(Tkhd),
    Mdia(Mdia),
    Mdhd(Mdhd),
    Minf(Minf),
    Stbl(Stbl),
    Stsd(Stsd),
    Mvex(Mvex),
    Trex(Trex),
    Audio(AudioSampleEntry),
    Frma(Frma),
    Schm(Schm),
    Tenc(Tenc),
    Schi(Schi),
    Sinf(Sinf),
    Pssh(Pssh),
    Sbgp(Sbgp),
    Sgpd(Sgpd),
    Saiz(Saiz),
    Saio(Saio),
    Senc(Senc),
    Moof(Moof),
    Mfhd(Mfhd),
    Traf(Traf),
    Tfhd(Tfhd),
    Tfdt(Tfdt),
    Trun(Trun),
    Hdlr(Hdlr),
    Smhd(Smhd),
    Vmhd(Vmhd),
    EmptyMediaHeader(EmptyMediaHeader),
    Dinf(Dinf),
    Dref(Dref),
    Url(UrlBox),
    Stts(Stts),
    Stsc(Stsc),
    Stsz(Stsz),
    Stco(Stco),
    Btrt(Btrt),
    Elst(Elst),
    Edts(Edts),
    Stss(Stss),
    Co64(Co64),
    Ctts(Ctts),
    Mehd(Mehd),
    Visual(VisualSampleEntry),
    Styp(Styp),
}

impl Box {
    /// The four type bytes.
    pub fn typ(&self) -> Fourcc {
        match self {
            Box::Ftyp(_) => Fourcc(*b"ftyp"),
            Box::Free(b) => b.name,
            Box::Mdat(_) => Fourcc(*b"mdat"),
            Box::Unknown(b) => b.name,
            Box::Moov(_) => Fourcc(*b"moov"),
            Box::Mvhd(_) => Fourcc(*b"mvhd"),
            Box::Trak(_) => Fourcc(*b"trak"),
            Box::Tkhd(_) => Fourcc(*b"tkhd"),
            Box::Mdia(_) => Fourcc(*b"mdia"),
            Box::Mdhd(_) => Fourcc(*b"mdhd"),
            Box::Minf(_) => Fourcc(*b"minf"),
            Box::Stbl(_) => Fourcc(*b"stbl"),
            Box::Stsd(_) => Fourcc(*b"stsd"),
            Box::Mvex(_) => Fourcc(*b"mvex"),
            Box::Trex(_) => Fourcc(*b"trex"),
            Box::Audio(b) => b.name,
            Box::Frma(_) => Fourcc(*b"frma"),
            Box::Schm(_) => Fourcc(*b"schm"),
            Box::Tenc(_) => Fourcc(*b"tenc"),
            Box::Schi(_) => Fourcc(*b"schi"),
            Box::Sinf(_) => Fourcc(*b"sinf"),
            Box::Pssh(_) => Fourcc(*b"pssh"),
            Box::Sbgp(_) => Fourcc(*b"sbgp"),
            Box::Sgpd(_) => Fourcc(*b"sgpd"),
            Box::Saiz(_) => Fourcc(*b"saiz"),
            Box::Saio(_) => Fourcc(*b"saio"),
            Box::Senc(_) => Fourcc(*b"senc"),
            Box::Moof(_) => Fourcc(*b"moof"),
            Box::Mfhd(_) => Fourcc(*b"mfhd"),
            Box::Traf(_) => Fourcc(*b"traf"),
            Box::Tfhd(_) => Fourcc(*b"tfhd"),
            Box::Tfdt(_) => Fourcc(*b"tfdt"),
            Box::Trun(_) => Fourcc(*b"trun"),
            Box::Hdlr(_) => Fourcc(*b"hdlr"),
            Box::Smhd(_) => Fourcc(*b"smhd"),
            Box::Vmhd(_) => Fourcc(*b"vmhd"),
            Box::Dinf(_) => Fourcc(*b"dinf"),
            Box::Dref(_) => Fourcc(*b"dref"),
            Box::Url(_) => Fourcc(*b"url "),
            Box::Stts(_) => Fourcc(*b"stts"),
            Box::Stsc(_) => Fourcc(*b"stsc"),
            Box::Stsz(_) => Fourcc(*b"stsz"),
            Box::Stco(_) => Fourcc(*b"stco"),
            Box::Btrt(_) => Fourcc(*b"btrt"),
            Box::Elst(_) => Fourcc(*b"elst"),
            Box::Edts(_) => Fourcc(*b"edts"),
            Box::Stss(_) => Fourcc(*b"stss"),
            Box::Co64(_) => Fourcc(*b"co64"),
            Box::Ctts(_) => Fourcc(*b"ctts"),
            Box::Mehd(_) => Fourcc(*b"mehd"),
            Box::Visual(b) => b.name,
            Box::Styp(_) => Fourcc(*b"styp"),
            Box::EmptyMediaHeader(b) => b.name,
        }
    }

    /// The encoded size, as the fork computes it.
    pub fn size(&self) -> u64 {
        match self {
            Box::Ftyp(b) => b.size(),
            Box::Free(b) => b.size(),
            Box::Mdat(b) => b.size(),
            Box::Unknown(b) => b.size,
            Box::Moov(b) => b.size(),
            Box::Mvhd(b) => b.size(),
            Box::Trak(b) => b.size(),
            Box::Tkhd(b) => b.size(),
            Box::Mdia(b) => b.size(),
            Box::Mdhd(b) => b.size(),
            Box::Minf(b) => b.size(),
            Box::Stbl(b) => b.size(),
            Box::Stsd(b) => b.size(),
            Box::Mvex(b) => b.size(),
            Box::Trex(b) => b.size(),
            Box::Audio(b) => b.size(),
            Box::Frma(b) => b.size(),
            Box::Schm(b) => b.size(),
            Box::Tenc(b) => b.size(),
            Box::Schi(b) => b.size(),
            Box::Sinf(b) => b.size(),
            Box::Pssh(b) => b.size(),
            Box::Sbgp(b) => b.size(),
            Box::Sgpd(b) => b.size(),
            Box::Saiz(b) => b.size(),
            Box::Saio(b) => b.size(),
            Box::Senc(b) => b.size(),
            Box::Moof(b) => b.size(),
            Box::Mfhd(b) => b.size(),
            Box::Traf(b) => b.size(),
            Box::Tfhd(b) => b.size(),
            Box::Tfdt(b) => b.size(),
            Box::Trun(b) => b.size(),
            Box::Hdlr(b) => b.size(),
            Box::Smhd(b) => b.size(),
            Box::Vmhd(b) => b.size(),
            Box::Dinf(b) => b.size(),
            Box::Dref(b) => b.size(),
            Box::Url(b) => b.size(),
            Box::Stts(b) => b.size(),
            Box::Stsc(b) => b.size(),
            Box::Stsz(b) => b.size(),
            Box::Stco(b) => b.size(),
            Box::Btrt(b) => b.size(),
            Box::Elst(b) => b.size(),
            Box::Edts(b) => b.size(),
            Box::Stss(b) => b.size(),
            Box::Co64(b) => b.size(),
            Box::Ctts(b) => b.size(),
            Box::Mehd(b) => b.size(),
            Box::Visual(b) => b.size(),
            Box::Styp(b) => b.size(),
            Box::EmptyMediaHeader(b) => b.size(),
        }
    }

    /// Appends the box as the fork encodes it.
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), Error> {
        match self {
            Box::Ftyp(b) => b.encode(out),
            Box::Free(b) => b.encode(out),
            Box::Mdat(b) => b.encode(out),
            Box::Unknown(b) => b.encode(out),
            Box::Moov(b) => b.encode(out),
            Box::Mvhd(b) => b.encode(out),
            Box::Trak(b) => b.encode(out),
            Box::Tkhd(b) => b.encode(out),
            Box::Mdia(b) => b.encode(out),
            Box::Mdhd(b) => b.encode(out),
            Box::Minf(b) => b.encode(out),
            Box::Stbl(b) => b.encode(out),
            Box::Stsd(b) => b.encode(out),
            Box::Mvex(b) => b.encode(out),
            Box::Trex(b) => b.encode(out),
            Box::Audio(b) => b.encode(out),
            Box::Frma(b) => b.encode(out),
            Box::Schm(b) => b.encode(out),
            Box::Tenc(b) => b.encode(out),
            Box::Schi(b) => b.encode(out),
            Box::Sinf(b) => b.encode(out),
            Box::Pssh(b) => b.encode(out),
            Box::Sbgp(b) => b.encode(out),
            Box::Sgpd(b) => b.encode(out),
            Box::Saiz(b) => b.encode(out),
            Box::Saio(b) => b.encode(out),
            Box::Senc(b) => b.encode(out),
            Box::Moof(b) => b.encode(out),
            Box::Mfhd(b) => b.encode(out),
            Box::Traf(b) => b.encode(out),
            Box::Tfhd(b) => b.encode(out),
            Box::Tfdt(b) => b.encode(out),
            Box::Trun(b) => b.encode(out),
            Box::Hdlr(b) => b.encode(out),
            Box::Smhd(b) => b.encode(out),
            Box::Vmhd(b) => b.encode(out),
            Box::Dinf(b) => b.encode(out),
            Box::Dref(b) => b.encode(out),
            Box::Url(b) => b.encode(out),
            Box::Stts(b) => b.encode(out),
            Box::Stsc(b) => b.encode(out),
            Box::Stsz(b) => b.encode(out),
            Box::Stco(b) => b.encode(out),
            Box::Btrt(b) => b.encode(out),
            Box::Elst(b) => b.encode(out),
            Box::Edts(b) => b.encode(out),
            Box::Stss(b) => b.encode(out),
            Box::Co64(b) => b.encode(out),
            Box::Ctts(b) => b.encode(out),
            Box::Mehd(b) => b.encode(out),
            Box::Visual(b) => b.encode(out),
            Box::Styp(b) => b.encode(out),
            Box::EmptyMediaHeader(b) => b.encode(out),
        }
    }

    pub fn encode_to_vec(&self) -> Result<Vec<u8>, Error> {
        let mut v = Vec::with_capacity(self.size().min(1 << 20) as usize);
        self.encode(&mut v)?;
        Ok(v)
    }
}

#[cfg(test)]
mod tests;
