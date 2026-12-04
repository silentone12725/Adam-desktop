//! No-op timing stub (port of `core/tracer`); the real instrumentation lives in another repo.

use crate::context::Context;

#[derive(Debug, Default, Clone, Copy)]
pub struct Tracer;

impl Tracer {
    pub fn from_context(_ctx: &Context) -> Tracer {
        Tracer
    }
    pub fn record_webplayback_start(&self) {}
    pub fn record_webplayback_end(&self) {}
    pub fn record_catalog_fetch_start(&self) {}
    pub fn record_catalog_fetch_end(&self) {}
    pub fn record_license_start(&self) {}
    pub fn record_license_end(&self) {}
    pub fn record_playback_ready(&self) {}
    pub fn record_retry(&self) {}
    pub fn record_cbcs_dial_start(&self) {}
    pub fn record_cbcs_dial_connected(&self) {}
    pub fn record_cbcs_download_start(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_call_is_a_no_op() {
        let t = Tracer::from_context(&Context::background());
        t.record_retry();
        t.record_playback_ready();
    }
}
