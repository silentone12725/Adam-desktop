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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::Container;

    #[test]
    fn a_file_sink_writes_the_negotiated_container_and_has_no_device_behaviour() {
        let mut s = FileSink::new(Vec::new());
        assert!(matches!(s.write(&[0, 0]), Err(SinkError::Invalidated)));
        let want = StreamFormat {
            rate: 48_000,
            channels: 2,
            bits: 16,
            container: Container::I16,
        };
        assert_eq!(s.open(want).unwrap().backend, "file");
        assert!(matches!(s.write(&[0]), Err(SinkError::Io(_))), "half a frame");
        assert_eq!(s.write(&[0, 0, 0, 0]).unwrap(), 2);
        s.pause();
        s.resume();
        s.flush();
        s.drain();
        assert_eq!((s.delay_frames(), s.frames_written()), (0, 2));
        assert!(s.events().is_some() && s.events().is_none());
        s.close();
        assert!(s.write(&[0, 0]).is_err());
        assert_eq!(s.into_inner().len(), 8);
        // The errors say what happened, and the containers how wide they are.
        let io: SinkError = std::io::Error::other("unplugged").into();
        assert_eq!(io.to_string(), "audio output: unplugged");
        for e in [SinkError::Busy, SinkError::Unsupported, SinkError::Invalidated] {
            assert!(e.to_string().starts_with("the audio device"), "{e}");
        }
        for (c, bytes) in [
            (Container::I16, 2),
            (Container::I24Packed, 3),
            (Container::I24In32, 4),
            (Container::I32, 4),
        ] {
            assert_eq!(c.bytes(), bytes);
        }
    }
}
