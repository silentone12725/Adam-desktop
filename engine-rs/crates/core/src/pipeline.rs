//! The foundational types of the media engine (port of `core/pipeline`):
//!
//! ```text
//! Source -> Stage -> Stage -> Stage -> io::Write
//! ```
//!
//! A [`Source`] produces encrypted bytes, each [`Stage`] reads from the previous one and writes to the
//! next, and the last writes to whatever the caller passes. Stages run on their own threads joined by
//! in-memory pipes, as Go's goroutines are joined by `io.Pipe`.

use std::any::Any;
use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use anyhow::{Result, anyhow};

use crate::context::Context;
use crate::pipe::{err_closed_pipe, pipe};

/// The media track a stream carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StreamKind {
    /// Primary audio (ALAC, AAC, Atmos).
    #[default]
    Audio,
    /// Video track (H.264, HEVC).
    Video,
}

impl StreamKind {
    pub fn as_str(self) -> &'static str {
        match self {
            StreamKind::Audio => "audio",
            StreamKind::Video => "video",
        }
    }
}

impl std::fmt::Display for StreamKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The stream's output format. For streams with a decrypt stage, the codec inside the fMP4; for
/// transcoded streams, the transcoded format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Codec {
    #[default]
    Alac,
    Aac,
    Atmos,
    H264,
}

impl Codec {
    pub fn as_str(self) -> &'static str {
        match self {
            Codec::Alac => "alac",
            Codec::Aac => "aac",
            Codec::Atmos => "atmos",
            Codec::H264 => "h264",
        }
    }
}

impl std::fmt::Display for Codec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Assembles a complete encrypted byte stream and writes it to `w`. It handles segment fetching,
/// ordering, caching and retry internally, and never touches key material.
///
/// The optional capabilities Go expressed as extra interfaces (`SeekableSource`, `URLSource`) are
/// reached through the `as_*` methods, which default to "not supported".
pub trait Source: Send + Sync {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()>;
    fn as_seekable(&self) -> Option<&dyn SeekableSource> {
        None
    }
    fn as_url(&self) -> Option<&dyn UrlSource> {
        None
    }
    /// Reached when a download that was cut off can be taken up again where it stopped.
    fn as_resumable(&self) -> Option<&dyn ResumableSource> {
        None
    }
}

/// Where a download that writes a fragmented MP4 can be taken up again: after a whole fragment, with everything needed to carry
/// on as if it had never stopped (the bytes that follow must be the same as in an uninterrupted run).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResumePoint {
    /// Fragments written in full.
    pub fragments: u64,
    /// Bytes written to the output (the init segment and those fragments).
    pub out_bytes: u64,
    /// Where the next fragment starts in the source file.
    pub source_offset: u64,
    /// Where the init segment ends in the source file (the first fragment starts here).
    pub init_end: u64,
    /// The decode time the written fragments cover: the running total the next fragment's time stamp is built on.
    pub accumulated_tfdt: u64,
    /// The length of the source file; 0 when it was not known.
    pub source_len: u64,
    /// Identifies the source file and its keys, so a point made for one file is never applied to another.
    pub fingerprint: String,
}

/// A resume point does not belong to the source it was given: the file or its keys are not the ones it was made for. Nothing has
/// been written when this is returned, so the caller starts again from the beginning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeRefused(pub String);

impl std::fmt::Display for ResumeRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cannot resume: {}", self.0)
    }
}

impl std::error::Error for ResumeRefused {}

/// A source whose output can be resumed after a failure.
pub trait ResumableSource: Source {
    /// Streams as [`Source::stream`] does, calling `progress` with the point after each fragment once it is fully written. With
    /// `from`, takes up where that point left off and writes only what follows it. Returns [`ResumeRefused`], before writing
    /// anything, when `from` is not for this source.
    fn stream_resumable(
        &self,
        ctx: &Context,
        w: &mut dyn Write,
        from: Option<&ResumePoint>,
        progress: &mut dyn FnMut(&ResumePoint),
    ) -> Result<()>;
}

/// A source that can produce a new source starting at an approximate time offset. Seeking is
/// segment-granular: `actual_start` is the presentation timestamp of the first segment, which may be
/// slightly earlier than `start_sec`. The new source uses the same transport and must be run through
/// the same stages as the original stream.
pub trait SeekableSource: Source {
    fn source_from(&self, start_sec: f64) -> (Arc<dyn Source>, f64);
    fn as_segment_timing(&self) -> Option<&dyn SegmentTimingSource> {
        None
    }
    fn as_direct(&self) -> Option<&dyn DirectSeekable> {
        None
    }
}

/// Exposes the complete HLS segment timing table: entry `i` is the start time (seconds) of segment
/// `i`, so entry 0 is always 0.
pub trait SegmentTimingSource: SeekableSource {
    fn segment_timings(&self) -> Vec<f64>;
}

/// Describes a fragment-level seek: the source emits only the fragments from the one holding the
/// target onward, still on the stream's raw timeline.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DirectInfo {
    /// Playlist time of the first emitted fragment.
    pub start_sec: f64,
    /// Seconds to add to emitted timestamps to get playlist time.
    pub ts_offset: f64,
}

/// Seeks at fragment granularity. Planning takes a few small network reads, so it takes a context;
/// callers fall back to `source_from` when it returns an error.
pub trait DirectSeekable: SeekableSource {
    fn direct_source_from(&self, ctx: &Context, start_sec: f64) -> Result<(Arc<dyn Source>, DirectInfo)>;
}

/// A source backed by a direct CDN URL, so the engine can forward browser Range headers straight to
/// the CDN instead of buffering the full download locally.
pub trait UrlSource: Source {
    fn source_url(&self) -> String;
}

/// Decrypts an encrypted fMP4 stream into clear output. The sole holder of key bytes anywhere in the
/// engine; only the fairplay layer creates decryptors.
pub trait Decryptor: Send + Sync {
    fn decrypt(&self, ctx: &Context, r: &mut dyn Read, w: &mut dyn Write) -> Result<()>;
}

/// One transformation step: reads from `r` (the previous stage's output) and writes to `w`.
pub trait Stage: Send + Sync {
    fn process(&self, ctx: &Context, r: &mut dyn Read, w: &mut dyn Write) -> Result<()>;
}

/// A writer that can receive HTTP headers, so a source can pass `Content-Length` on to the client.
pub trait HeaderWriter: Write {
    fn set_header(&mut self, key: &str, value: &str);
}

/// Where a source reports response headers it learned while streaming (Go's `pipeline.HeaderWriter` on the
/// destination writer). The server puts one in the context; a source that finds it calls it, for example with the
/// `Content-Length` of a whole-file download.
pub type HeaderFn = Arc<dyn Fn(&str, &str) + Send + Sync>;

#[derive(Clone)]
pub struct HeaderSink(pub HeaderFn);

/// Wraps a [`Decryptor`] as a [`Stage`]; the only stage that creates or touches key material.
pub fn decrypt_stage(dec: Arc<dyn Decryptor>) -> Arc<dyn Stage> {
    struct DecryptStage(Arc<dyn Decryptor>);
    impl Stage for DecryptStage {
        fn process(&self, ctx: &Context, r: &mut dyn Read, w: &mut dyn Write) -> Result<()> {
            self.0.decrypt(ctx, r, w)
        }
    }
    Arc::new(DecryptStage(dec))
}

/// A complete, self-contained media stream ready to run: a source, its stages and the type metadata.
/// Kind and codec are set by the provider that built the track, not by the DRM layer.
#[derive(Clone)]
pub struct Stream {
    pub source: Arc<dyn Source>,
    pub stages: Vec<Arc<dyn Stage>>,
    pub kind: StreamKind,
    pub codec: Codec,
    /// The length the stream's own playlist declares (the sum of its segment durations), or 0 when
    /// unknown. It can differ from the catalog length, and it is what the player will actually reach
    /// the end of.
    pub duration_ms: i64,
    /// The MSE codec string of the variant actually opened, when it can differ from the one the track
    /// was advertised with (a video that fell back to a lower variant). Empty means the track's own.
    pub codec_string: String,
}

impl Stream {
    pub fn new(source: Arc<dyn Source>) -> Stream {
        Stream {
            source,
            stages: Vec::new(),
            kind: StreamKind::default(),
            codec: Codec::default(),
            duration_ms: 0,
            codec_string: String::new(),
        }
    }
}

/// Context value: the actual start time (seconds) of the first segment of a seek stream, which
/// passthrough streaming uses to seed its tfdt accumulator at the song position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActualStart(pub f64);

/// Context value: the user-requested seek time, so passthrough streaming can drop leading fragments
/// before it (sub-segment accuracy).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeekTarget(pub f64);

pub fn context_with_actual_start(ctx: &Context, sec: f64) -> Context {
    ctx.with_value(ActualStart(sec))
}

pub fn actual_start_from_context(ctx: &Context) -> Option<f64> {
    ctx.value::<ActualStart>().map(|v| v.0)
}

pub fn context_with_seek_target(ctx: &Context, sec: f64) -> Context {
    ctx.with_value(SeekTarget(sec))
}

pub fn seek_target_from_context(ctx: &Context) -> Option<f64> {
    ctx.value::<SeekTarget>().map(|v| v.0)
}

/// Runs the stream into `dst`: source, then each stage in order, blocking until the pipeline
/// completes or fails. `dst` may be an HTTP body, a file, a pipe into another process, anything.
pub fn run(ctx: &Context, stream: &Stream, dst: &mut dyn Write) -> Result<()> {
    run_chain(ctx, stream.source.as_ref(), &stream.stages, dst)
}

/// The stream cannot be taken up again: its source does not offer it, or stages sit between the source and the output (their state
/// is not part of a resume point). The caller streams from the start instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotResumable;

impl std::fmt::Display for NotResumable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("this stream cannot be resumed")
    }
}

impl std::error::Error for NotResumable {}

/// [`run`] for a stream that can be resumed: only a source that offers it and has no stage after it. `progress` hears of every
/// fragment written; `from` takes the stream up where a point left off. [`NotResumable`] before anything is written otherwise.
pub fn run_resumable(
    ctx: &Context,
    stream: &Stream,
    dst: &mut dyn Write,
    from: Option<&ResumePoint>,
    progress: &mut dyn FnMut(&ResumePoint),
) -> Result<()> {
    let Some(src) = stream.source.as_resumable().filter(|_| stream.stages.is_empty()) else {
        return Err(NotResumable.into());
    };
    recover("source", || src.stream_resumable(ctx, dst, from, progress))
}

/// Chains the stages with in-memory pipes: the last stage writes straight to `dst`, every earlier
/// one writes into a pipe that becomes the next stage's input.
fn run_chain(ctx: &Context, src: &dyn Source, stages: &[Arc<dyn Stage>], dst: &mut dyn Write) -> Result<()> {
    let Some((last, upstream)) = stages.split_last() else {
        return stream_safely(ctx, src, dst);
    };
    let (mut pr, mut pw) = pipe();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let r = if upstream.is_empty() {
                stream_safely(ctx, src, &mut pw)
            } else {
                run_chain(ctx, src, upstream, &mut pw)
            };
            match r {
                Ok(()) => pw.close(),
                Err(e) => pw.close_with_error(e),
            }
        });
        let res = process_safely(ctx, last.as_ref(), &mut pr, dst);
        // If the stage returned before draining its input (error, or it simply stopped reading), the
        // upstream thread would block forever on the pipe.
        pr.close_with_error(err_closed_pipe());
        res
    })
}

// Sources and stages parse network data (fMP4 from the CDN) with code that can panic on malformed
// input. A panic in a stream thread must not take the engine down, so it becomes an error for that
// one stream.
fn stream_safely(ctx: &Context, src: &dyn Source, w: &mut dyn Write) -> Result<()> {
    recover("source", || src.stream(ctx, w))
}

fn process_safely(ctx: &Context, st: &dyn Stage, r: &mut dyn Read, w: &mut dyn Write) -> Result<()> {
    recover("stage", || st.process(ctx, r, w))
}

fn recover(what: &str, f: impl FnOnce() -> Result<()>) -> Result<()> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(p) => {
            let msg = panic_message(p.as_ref());
            eprintln!(
                "[pipeline] {what} panicked: {msg}\n{}",
                std::backtrace::Backtrace::force_capture()
            );
            Err(anyhow!("pipeline {what} panicked: {msg}"))
        }
    }
}

fn panic_message(p: &(dyn Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::CtxError;
    use std::io::{self, Read};
    use std::sync::Mutex;
    use std::sync::mpsc;
    use std::time::Duration;

    struct FixedSource(Vec<u8>);
    impl Source for FixedSource {
        fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
            ctx.check()?;
            w.write_all(&self.0)?;
            Ok(())
        }
    }

    #[derive(Debug)]
    struct Sentinel(&'static str);
    impl std::fmt::Display for Sentinel {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }
    impl std::error::Error for Sentinel {}

    struct ErrorSource;
    impl Source for ErrorSource {
        fn stream(&self, _: &Context, w: &mut dyn Write) -> Result<()> {
            let _ = w.write_all(b"partial");
            Err(Sentinel("source boom").into())
        }
    }

    /// Appends a suffix to everything it reads, logging its name once it has drained its input.
    struct SuffixStage {
        suffix: &'static str,
        name: &'static str,
        log: Arc<Mutex<Vec<&'static str>>>,
    }
    impl SuffixStage {
        fn arc(suffix: &'static str) -> Arc<dyn Stage> {
            Arc::new(SuffixStage {
                suffix,
                name: "",
                log: Arc::default(),
            })
        }
    }
    impl Stage for SuffixStage {
        fn process(&self, _: &Context, r: &mut dyn Read, w: &mut dyn Write) -> Result<()> {
            let mut data = Vec::new();
            r.read_to_end(&mut data)?;
            self.log.lock().unwrap().push(self.name);
            w.write_all(&data)?;
            w.write_all(self.suffix.as_bytes())?;
            Ok(())
        }
    }

    struct ErrorStage;
    impl Stage for ErrorStage {
        fn process(&self, _: &Context, r: &mut dyn Read, _: &mut dyn Write) -> Result<()> {
            io::copy(r, &mut io::sink())?;
            Err(Sentinel("stage boom").into())
        }
    }

    fn with_stages(src: impl Source + 'static, stages: Vec<Arc<dyn Stage>>) -> Stream {
        Stream {
            stages,
            ..Stream::new(Arc::new(src))
        }
    }

    fn run_to_vec(stream: &Stream) -> (Result<()>, Vec<u8>) {
        let mut dst = Vec::new();
        let r = run(&Context::background(), stream, &mut dst);
        (r, dst)
    }

    #[test]
    fn zero_stages() {
        let (r, out) = run_to_vec(&with_stages(FixedSource(b"hello world".to_vec()), vec![]));
        r.unwrap();
        assert_eq!(out, b"hello world");
    }

    #[test]
    fn one_stage() {
        let (r, out) = run_to_vec(&with_stages(
            FixedSource(b"body".to_vec()),
            vec![SuffixStage::arc("-END")],
        ));
        r.unwrap();
        assert_eq!(out, b"body-END");
    }

    #[test]
    fn three_stages_run_in_order() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mk = |name, suffix| -> Arc<dyn Stage> {
            Arc::new(SuffixStage {
                suffix,
                name,
                log: log.clone(),
            })
        };
        let stream = with_stages(
            FixedSource(b"x".to_vec()),
            vec![mk("s1", "1"), mk("s2", "2"), mk("s3", "3")],
        );
        let (r, out) = run_to_vec(&stream);
        r.unwrap();
        assert_eq!(out, b"x123");
        assert_eq!(*log.lock().unwrap(), vec!["s1", "s2", "s3"]);
    }

    #[test]
    fn cancelled_context() {
        let (ctx, cancel) = Context::background().with_cancel();
        cancel.cancel();
        let err = run(
            &ctx,
            &with_stages(FixedSource(b"data".to_vec()), vec![]),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(crate::is::<CtxError>(&err), "{err:#}");
        assert_eq!(err.downcast_ref::<CtxError>(), Some(&CtxError::Canceled));
    }

    #[test]
    fn source_error_comes_out_of_the_stage_chain() {
        let (r, _) = run_to_vec(&with_stages(ErrorSource, vec![SuffixStage::arc("x")]));
        let err = r.unwrap_err();
        assert!(crate::is::<Sentinel>(&err), "{err:#}");
    }

    #[test]
    fn stage_error() {
        let (r, _) = run_to_vec(&with_stages(FixedSource(b"data".to_vec()), vec![Arc::new(ErrorStage)]));
        let err = r.unwrap_err();
        assert!(crate::is::<Sentinel>(&err), "{err:#}");
    }

    #[test]
    fn large_payload_is_not_corrupted() {
        let payload: Vec<u8> = (0..1usize << 20).map(|i| (i * 31) as u8).collect();
        let (r, out) = run_to_vec(&with_stages(FixedSource(payload.clone()), vec![]));
        r.unwrap();
        assert_eq!(out.len(), payload.len());
        assert!(out == payload, "payload corrupted");
        let (r, out) = run_to_vec(&with_stages(FixedSource(payload.clone()), vec![SuffixStage::arc("")]));
        r.unwrap();
        assert!(out == payload, "payload corrupted through a stage");
    }

    #[test]
    fn decrypt_stage_calls_the_decryptor() {
        struct Echo(Mutex<bool>);
        impl Decryptor for Echo {
            fn decrypt(&self, _: &Context, r: &mut dyn Read, w: &mut dyn Write) -> Result<()> {
                *self.0.lock().unwrap() = true;
                io::copy(r, w)?;
                Ok(())
            }
        }
        let dec = Arc::new(Echo(Mutex::new(false)));
        let stream = with_stages(
            FixedSource(b"encrypted-bytes".to_vec()),
            vec![decrypt_stage(dec.clone())],
        );
        let (r, out) = run_to_vec(&stream);
        r.unwrap();
        assert!(*dec.0.lock().unwrap(), "Decrypt not called");
        assert_eq!(out, b"encrypted-bytes");
    }

    struct PanicSource;
    impl Source for PanicSource {
        fn stream(&self, _: &Context, _: &mut dyn Write) -> Result<()> {
            panic!("slice bounds out of range");
        }
    }
    struct PanicStage;
    impl Stage for PanicStage {
        fn process(&self, _: &Context, _: &mut dyn Read, _: &mut dyn Write) -> Result<()> {
            panic!("bad box");
        }
    }
    struct CopyStage;
    impl Stage for CopyStage {
        fn process(&self, _: &Context, r: &mut dyn Read, w: &mut dyn Write) -> Result<()> {
            io::copy(r, w)?;
            Ok(())
        }
    }

    // A malformed fragment that makes a parser panic must fail that one stream, not crash the engine,
    // including when the source runs on its own thread.
    #[test]
    fn panics_become_errors() {
        let cases: Vec<(&str, Stream)> = vec![
            ("source alone", with_stages(PanicSource, vec![])),
            (
                "source behind stages",
                with_stages(PanicSource, vec![Arc::new(CopyStage), Arc::new(CopyStage)]),
            ),
            (
                "stage",
                with_stages(FixedSource(b"audio".to_vec()), vec![Arc::new(PanicStage)]),
            ),
        ];
        for (name, stream) in cases {
            let err = run(&Context::background(), &stream, &mut io::sink()).unwrap_err();
            assert!(err.to_string().contains("panicked"), "{name}: {err:#}");
        }
    }

    struct EndlessSource(Mutex<mpsc::Sender<io::Error>>);
    impl Source for EndlessSource {
        fn stream(&self, _: &Context, w: &mut dyn Write) -> Result<()> {
            let buf = [0u8; 1024];
            loop {
                if let Err(e) = w.write_all(&buf) {
                    let _ = self.0.lock().unwrap().send(io::Error::new(e.kind(), e.to_string()));
                    return Err(e.into());
                }
            }
        }
    }
    struct FailingStage;
    impl Stage for FailingStage {
        fn process(&self, _: &Context, r: &mut dyn Read, _: &mut dyn Write) -> Result<()> {
            let _ = r.read(&mut [0u8; 10]); // read a little, then give up
            Err(anyhow!("stage failed"))
        }
    }

    #[test]
    fn source_is_released_when_a_stage_stops_early() {
        let (tx, rx) = mpsc::channel();
        let stream = with_stages(EndlessSource(Mutex::new(tx)), vec![Arc::new(FailingStage)]);
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let r = run(&Context::background(), &stream, &mut io::sink());
            let _ = done_tx.send(r.map_err(|e| e.to_string()));
        });
        // `run` itself only returns once the source thread has been released, which is the point.
        let res = done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("run still blocked after the stage returned");
        assert_eq!(res.unwrap_err(), "stage failed");
        rx.recv_timeout(Duration::from_secs(2))
            .expect("source was not told its writer is closed");
    }

    #[test]
    fn seek_context_values_round_trip() {
        let ctx = Context::background();
        assert_eq!(actual_start_from_context(&ctx), None);
        assert_eq!(seek_target_from_context(&ctx), None);
        let ctx = context_with_seek_target(&context_with_actual_start(&ctx, 12.5), 13.25);
        assert_eq!(actual_start_from_context(&ctx), Some(12.5));
        assert_eq!(seek_target_from_context(&ctx), Some(13.25));
    }

    #[test]
    fn kind_and_codec_names_match_go() {
        assert_eq!(StreamKind::Audio.to_string(), "audio");
        assert_eq!(StreamKind::Video.to_string(), "video");
        assert_eq!(
            [Codec::Alac, Codec::Aac, Codec::Atmos, Codec::H264].map(Codec::as_str),
            ["alac", "aac", "atmos", "h264"]
        );
    }
}
