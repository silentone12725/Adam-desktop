use std::io::Write;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::format::{AudioOutputSink, DeviceEvent, Negotiated, SinkError, StreamFormat, pack_samples};

/// Writes what it is given to a `Write` as raw little-endian PCM in the negotiated container. For listening tests and
/// for comparing a whole pipeline's output with a reference.
pub struct FileSink<W: Write + Send> {
    out: W,
    format: Option<StreamFormat>,
    frames_written: u64,
    buf: Vec<u8>,
    _tx: Sender<DeviceEvent>,
    rx: Option<Receiver<DeviceEvent>>,
}

impl<W: Write + Send> FileSink<W> {
    pub fn new(out: W) -> Self {
        let (tx, rx) = channel();
        FileSink {
            out,
            format: None,
            frames_written: 0,
            buf: Vec::new(),
            _tx: tx,
            rx: Some(rx),
        }
    }

    pub fn frames_written(&self) -> u64 {
        self.frames_written
    }

    pub fn into_inner(self) -> W {
        self.out
    }
}

impl<W: Write + Send> AudioOutputSink for FileSink<W> {
    fn open(&mut self, want: StreamFormat) -> Result<Negotiated, SinkError> {
        self.format = Some(want);
        Ok(Negotiated {
            rate: want.rate,
            channels: want.channels,
            container: want.container,
            valid_bits: want.bits,
            exclusive: false,
            backend: "file",
            device: "file".into(),
        })
    }

    fn write(&mut self, frames: &[i32]) -> Result<usize, SinkError> {
        let f = self.format.ok_or(SinkError::Invalidated)?;
        let ch = usize::from(f.channels);
        if ch == 0 || !frames.len().is_multiple_of(ch) {
            return Err(SinkError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "a write must hold whole frames",
            )));
        }
        self.buf.clear();
        pack_samples(f.container, frames, &mut self.buf);
        self.out.write_all(&self.buf)?;
        let n = frames.len() / ch;
        self.frames_written += n as u64;
        Ok(n)
    }

    fn delay_frames(&self) -> u64 {
        0
    }
    fn pause(&mut self) {}
    fn resume(&mut self) {}
    fn flush(&mut self) {}
    fn drain(&mut self) {
        let _ = self.out.flush();
    }
    fn close(&mut self) {
        let _ = self.out.flush();
        self.format = None;
    }
    fn events(&mut self) -> Option<Receiver<DeviceEvent>> {
        self.rx.take()
    }
}
