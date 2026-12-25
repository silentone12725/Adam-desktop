//! The fork's `bits.FixedSliceReader`: a cursor that, once it has read past the end, reports the error only when
//! asked, and reads zeros until then.

use crate::framing::Error;

pub struct Sr<'a> {
    buf: &'a [u8],
    pos: usize,
    err: bool,
}

impl<'a> Sr<'a> {
    pub fn new(buf: &'a [u8]) -> Sr<'a> {
        Sr {
            buf,
            pos: 0,
            err: false,
        }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    /// `NrRemainingBytes`: zero once an error has happened.
    pub fn remaining(&self) -> usize {
        if self.err { 0 } else { self.buf.len() - self.pos }
    }

    /// `AccError`.
    pub fn finish(&self) -> Result<(), Error> {
        if self.err {
            Err(Error::Msg("slice read out of bounds".into()))
        } else {
            Ok(())
        }
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.err || n > self.buf.len() - self.pos {
            self.err = true;
            return None;
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Some(s)
    }

    pub fn u8(&mut self) -> u8 {
        self.take(1).map_or(0, |b| b[0])
    }

    pub fn u16(&mut self) -> u16 {
        self.take(2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]))
    }

    pub fn i16(&mut self) -> i16 {
        self.u16() as i16
    }

    #[allow(dead_code)]
    pub fn u24(&mut self) -> u32 {
        self.take(3).map_or(0, |b| u32::from_be_bytes([0, b[0], b[1], b[2]]))
    }

    pub fn u32(&mut self) -> u32 {
        self.take(4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    #[allow(dead_code)]
    pub fn i32(&mut self) -> i32 {
        self.u32() as i32
    }

    pub fn u64(&mut self) -> u64 {
        self.take(8).map_or(0, |b| {
            u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
        })
    }

    /// `ReadBytes`: a length that does not fit is an error, as is a negative one.
    pub fn bytes(&mut self, n: u64) -> Vec<u8> {
        if n > isize::MAX as u64 {
            self.err = true;
            return Vec::new();
        }
        self.take(n as usize).map(<[u8]>::to_vec).unwrap_or_default()
    }

    pub fn i64(&mut self) -> i64 {
        self.u64() as i64
    }

    pub fn set_pos(&mut self, pos: usize) {
        if pos > self.buf.len() {
            self.err = true;
        } else {
            self.pos = pos;
        }
    }

    /// `ReadZeroTerminatedString(max_len)`: up to `max_len` bytes, which must hold a zero.
    pub fn zero_terminated(&mut self, max_len: u64) -> Vec<u8> {
        if self.err {
            return Vec::new();
        }
        let start = self.pos;
        let max_pos = (start as u64).saturating_add(max_len).min(self.buf.len() as u64) as usize;
        match self.buf[start..max_pos].iter().position(|&c| c == 0) {
            Some(i) => {
                self.pos = start + i + 1;
                self.buf[start..start + i].to_vec()
            }
            None => {
                self.err = true;
                Vec::new()
            }
        }
    }

    /// Everything from the cursor on, whether or not a read has failed (the fork's `RemainingBytes`).
    pub fn rest(&self) -> &'a [u8] {
        &self.buf[self.pos..]
    }

    /// The next up-to-`n` bytes, without consuming them.
    pub fn peek(&self, n: usize) -> &'a [u8] {
        if self.err {
            return &[];
        }
        let end = self.pos.saturating_add(n).min(self.buf.len());
        &self.buf[self.pos..end]
    }

    pub fn skip(&mut self, n: usize) {
        if self.err || self.pos + n > self.buf.len() {
            self.err = true;
            return;
        }
        self.pos += n;
    }
}
