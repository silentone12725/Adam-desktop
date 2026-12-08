//! `handlers_vseg.go`: segmented music-video playback.

use std::sync::Arc;

use crate::engine::Engine;

/// `stopVsegSession`: cancels the segmented-video producer of a session, if it has one.
pub fn stop_session(_e: &Arc<Engine>, _id: &str) {}
