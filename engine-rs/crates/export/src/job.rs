//! `job.go`: the export job model, its phases and the request that describes one.

use bad_apple_core::context::{Canceller, Context};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// `Phase`: the stage of an export job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Queued,
    /// Fetching catalog metadata.
    Resolving,
    /// Streaming and decrypting the fMP4.
    Downloading,
    /// Embedding metadata, artwork and lyrics.
    Tagging,
    /// Temp file to the final path.
    Moving,
    Done,
    Failed,
    Cancelled,
}

impl Phase {
    pub const ALL: [Phase; 8] = [
        Phase::Queued,
        Phase::Resolving,
        Phase::Downloading,
        Phase::Tagging,
        Phase::Moving,
        Phase::Done,
        Phase::Failed,
        Phase::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Queued => "queued",
            Phase::Resolving => "resolving",
            Phase::Downloading => "downloading",
            Phase::Tagging => "tagging",
            Phase::Moving => "moving",
            Phase::Done => "done",
            Phase::Failed => "failed",
            Phase::Cancelled => "cancelled",
        }
    }

    /// `IsTerminal`: a final state. A job that reaches it never leaves it; retrying a failed or cancelled export enqueues
    /// a new job rather than reviving the old one.
    pub fn is_terminal(self) -> bool {
        matches!(self, Phase::Done | Phase::Failed | Phase::Cancelled)
    }

    /// `rank`: orders the non-terminal phases (a job only moves forward through them); terminal phases have none.
    pub fn rank(self) -> Option<u8> {
        match self {
            Phase::Queued => Some(0),
            Phase::Resolving => Some(1),
            Phase::Downloading => Some(2),
            Phase::Tagging => Some(3),
            Phase::Moving => Some(4),
            _ => None,
        }
    }
}

/// `canTransition`: the job's transition relation. From a terminal state nothing is allowed; any non-terminal phase may
/// end in a terminal one (failure and cancellation can strike anywhere, and skipped or collection jobs finish without
/// visiting every stage); otherwise the move stays in place (a progress update) or goes forward.
pub fn can_transition(from: Phase, to: Phase) -> bool {
    let Some(f) = from.rank() else { return false };
    if to.is_terminal() {
        return true;
    }
    to.rank().is_some_and(|t| t >= f)
}

/// `ExportCapabilities`: selects the content variant to export.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportCapabilities {
    /// ALAC.
    pub lossless: bool,
    /// With `lossless`: allow the tiers above 48 kHz; false caps at 48 kHz / 24-bit.
    #[serde(rename = "hiRes")]
    pub hi_res: bool,
    /// Dolby Atmos.
    pub atmos: bool,
    /// Music video.
    pub video: bool,
    /// Expand a playlist into per-track jobs.
    pub playlist: bool,
    /// Use the library API (`p.xxx` IDs).
    #[serde(rename = "libraryPlaylist")]
    pub library_playlist: bool,
}

/// `ExportOptions`: how the downloaded file is post-processed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportOptions {
    /// Download and embed the cover art. `artwork_size` is the square pixel size asked of Apple's CDN (3000 by default).
    #[serde(rename = "embedArtwork")]
    pub embed_artwork: bool,
    #[serde(rename = "artworkSize")]
    pub artwork_size: i64,

    /// Fetch synchronised lyrics and embed them in the lyrics tag; a `.lrc` sidecar is also written with
    /// `save_lrc_sidecar`.
    #[serde(rename = "embedLyrics")]
    pub embed_lyrics: bool,
    /// "lrc" or "ttml".
    #[serde(rename = "lrcFormat")]
    pub lrc_format: String,
    /// "lyrics" or "syllable-lyrics".
    #[serde(rename = "lrcType")]
    pub lrc_type: String,
    #[serde(rename = "saveLrcSidecar")]
    pub save_lrc_sidecar: bool,

    /// What happens when the output file exists: "skip" (the default, leave it), "overwrite", or "rename" (a counter
    /// suffix makes a unique name).
    #[serde(rename = "overwritePolicy")]
    pub overwrite_policy: String,

    /// Convert ALAC to FLAC after tagging. VLC decodes (it handles Apple's fragmented MP4 with identical `tfdt`s) and
    /// ffmpeg tags with `-c copy`. The original `.m4a` is removed unless `keep_original`.
    #[serde(rename = "convertToFlac")]
    pub convert_to_flac: bool,
    #[serde(rename = "vlcPath")]
    pub vlc_path: String,
    #[serde(rename = "ffmpegPath")]
    pub ffmpeg_path: String,
    #[serde(rename = "keepOriginal")]
    pub keep_original: bool,

    /// The markers appended for `{tag}` in a template: "[E]" explicit, "[C]" clean, "[M]" Apple Digital Master. An empty
    /// string disables its marker.
    #[serde(rename = "explicitChoice")]
    pub explicit_choice: String,
    #[serde(rename = "cleanChoice")]
    pub clean_choice: String,
    #[serde(rename = "masterChoice")]
    pub master_choice: String,
}

/// `FilenameTemplate`: a path template relative to the output folder (`{title}`, `{artist}`, `{album_artist}`, `{album}`,
/// `{track_number}` with an optional `:02d`, `{disc_number}`, `{year}`, `{genre}`, `{codec}`, `{ext}` and the extended
/// ones). The default when empty is `{album_artist}/{album}/{track_number:02d} - {title}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FilenameTemplate(pub String);

impl From<&str> for FilenameTemplate {
    fn from(s: &str) -> Self {
        FilenameTemplate(s.to_owned())
    }
}

/// Where the bytes of a job came from (`ExportJob.source`).
pub const SOURCE_CACHE: &str = "cache";
pub const SOURCE_PLAYBACK: &str = "playback";
pub const SOURCE_NETWORK: &str = "network";

fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}

fn is_zero_i32(n: &i32) -> bool {
    *n == 0
}

/// `ExportRequest`: everything that describes one export job.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportRequest {
    // Track selection
    #[serde(rename = "assetId")]
    pub asset_id: String,
    pub storefront: String,
    pub token: String,
    /// `x-apple-music-user-token`.
    #[serde(rename = "mut")]
    pub mut_: String,
    pub language: String,

    // What to export
    pub capabilities: ExportCapabilities,
    /// 0 is automatic (1080p in the provider).
    #[serde(rename = "mvMaxHeight", skip_serializing_if = "is_zero_i32")]
    pub mv_max_height: i32,

    // Where to write
    #[serde(rename = "outputDir")]
    pub output_dir: String,
    #[serde(rename = "filenameTemplate")]
    pub filename_template: FilenameTemplate,

    pub options: ExportOptions,

    // Hints: metadata the client supplies so the job row shows title, artist and artwork before the catalog answers.
    #[serde(rename = "hintTitle", skip_serializing_if = "String::is_empty")]
    pub hint_title: String,
    #[serde(rename = "hintArtist", skip_serializing_if = "String::is_empty")]
    pub hint_artist: String,
    #[serde(rename = "hintArtwork", skip_serializing_if = "String::is_empty")]
    pub hint_artwork: String,

    /// Orders this job in the queue: higher runs sooner, FIFO among equals. Tracks expanded from an album or playlist
    /// inherit it.
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub priority: i64,
}

/// `ExportEvent`: emitted for each significant state change and forwarded to SSE clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExportEvent {
    #[serde(rename = "jobId")]
    pub job_id: String,
    #[serde(rename = "assetId")]
    pub asset_id: String,
    pub phase: Phase,
    /// 0 to 100; meaningful only while downloading.
    pub percent: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub output: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// `ExportJob`: the public view of an in-flight or finished job; safe to serialise and return to API clients.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExportJob {
    #[serde(rename = "jobId")]
    pub id: String,
    #[serde(rename = "assetId")]
    pub asset_id: String,
    pub phase: Phase,
    pub percent: i64,
    /// Enqueue order, ever increasing.
    #[serde(rename = "queuePos")]
    pub queue_pos: i64,
    /// The 1-based position in run order while queued; 0 once running or finished.
    #[serde(rename = "queueIndex", skip_serializing_if = "is_zero_i64")]
    pub queue_index: i64,
    /// Orders queued jobs: higher runs sooner, FIFO among equals.
    pub priority: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(rename = "artistName", skip_serializing_if = "String::is_empty")]
    pub artist_name: String,
    #[serde(rename = "artworkUrl", skip_serializing_if = "String::is_empty")]
    pub artwork_url: String,
    #[serde(rename = "bytesDone", skip_serializing_if = "is_zero_i64")]
    pub bytes_done: i64,
    #[serde(rename = "bytesTotal", skip_serializing_if = "is_zero_i64")]
    pub bytes_total: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub output: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// Where the media bytes came from: "cache", "playback" (the tail of a playback download in progress) or "network".
    /// Empty until downloading.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// The export bandwidth limit (bytes/s) in force when this snapshot was taken; `null` is unlimited.
    #[serde(rename = "limitBps")]
    pub limit_bps: Option<i64>,
    /// Mirrors `limit_bps` being set.
    pub throttled: bool,
    #[serde(rename = "createdAt", with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(rename = "updatedAt", with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl ExportJob {
    pub fn new(id: &str, asset_id: &str) -> ExportJob {
        let now = OffsetDateTime::now_utc();
        ExportJob {
            id: id.to_owned(),
            asset_id: asset_id.to_owned(),
            phase: Phase::Queued,
            percent: 0,
            queue_pos: 0,
            queue_index: 0,
            priority: 0,
            title: String::new(),
            artist_name: String::new(),
            artwork_url: String::new(),
            bytes_done: 0,
            bytes_total: 0,
            output: String::new(),
            error: String::new(),
            source: String::new(),
            limit_bps: None,
            throttled: false,
            created_at: now,
            updated_at: now,
        }
    }
}

/// What a worker holds of a job: its identity and the context a cancel ends. The mutable state lives in the manager's
/// table under its lock.
pub struct JobHandle {
    pub id: String,
    pub asset_id: String,
    pub ctx: Context,
    pub(crate) canceller: Canceller,
}

impl JobHandle {
    pub fn cancel(&self) {
        self.canceller.cancel();
    }
}
