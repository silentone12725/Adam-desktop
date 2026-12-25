//! The Go package's own unit tests, ported. Fixture playlists are served by an in-memory client instead of an
//! `httptest` server, so they exercise the same parse and resolve path without a socket.

use super::*;
use std::collections::HashMap;
use std::sync::Mutex;

const BASE: &str = "http://127.0.0.1:8080";

type Request = (String, Vec<(String, String)>);

/// Serves `testdata/hls` and records the headers of each request.
struct Fixtures {
    seen: Mutex<Vec<Request>>,
    overrides: HashMap<String, (u16, Vec<u8>)>,
}

impl Fixtures {
    fn new() -> Self {
        Fixtures {
            seen: Mutex::new(Vec::new()),
            overrides: HashMap::new(),
        }
    }
}

impl HttpGet for Fixtures {
    fn get(&self, _ctx: &Context, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        self.seen.lock().unwrap().push((
            url.to_string(),
            headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        ));
        if let Some((status, body)) = self.overrides.get(url) {
            return Ok(HttpResponse {
                status: *status,
                body: Box::new(std::io::Cursor::new(body.clone())),
            });
        }
        let name = url.strip_prefix(&format!("{BASE}/")).unwrap_or("");
        match std::fs::read(format!("{}/../../testdata/hls/{name}", env!("CARGO_MANIFEST_DIR"))) {
            Ok(b) => Ok(HttpResponse {
                status: 200,
                body: Box::new(std::io::Cursor::new(b)),
            }),
            Err(_) => Ok(HttpResponse {
                status: 404,
                body: Box::new(std::io::Cursor::new(b"not found".to_vec())),
            }),
        }
    }
}

fn ctx() -> Context {
    Context::background()
}

fn v(url: &str) -> Variant {
    Variant {
        url: url.to_string(),
        ..Variant::default()
    }
}

// ── hls_test.go ─────────────────────────────────────────────────────────────────────────────

#[test]
fn open_master_audio_variants() {
    let m = open_master(&Fixtures::new(), &ctx(), &format!("{BASE}/master_audio.m3u8")).unwrap();
    assert_eq!(m.variants.len(), 3);
    for v in &m.variants {
        assert!(
            v.url.starts_with(BASE),
            "variant URL {:?} not resolved to absolute",
            v.url
        );
        assert_ne!(v.bandwidth, 0, "variant {:?} has zero bandwidth", v.url);
    }
}

#[test]
fn open_master_video_with_alts() {
    let m = open_master(&Fixtures::new(), &ctx(), &format!("{BASE}/master_video.m3u8")).unwrap();
    let groups: HashMap<_, _> = m
        .alternatives
        .iter()
        .map(|a| (a.group_id.clone(), a.uri.clone()))
        .collect();
    assert!(
        groups.contains_key("audio-stereo-256"),
        "missing alternative group audio-stereo-256; got {groups:?}"
    );
    let atmos = groups
        .get("audio-atmos")
        .unwrap_or_else(|| panic!("missing alternative group audio-atmos; got {groups:?}"));
    assert!(atmos.contains("_gr3_"), "atmos URI {atmos:?} lost _gr3_ rank marker");
}

#[test]
fn open_master_relative_urls() {
    let m = open_master(&Fixtures::new(), &ctx(), &format!("{BASE}/master_audio.m3u8")).unwrap();
    for v in &m.variants {
        assert!(!v.url.starts_with("audio_"), "URL {:?} still relative", v.url);
        assert!(v.url.starts_with("http"), "URL {:?} not absolute", v.url);
    }
}

#[test]
fn open_master_media_playlist_fallback() {
    // A media playlist handed to open_master comes back as a single wrapped variant.
    let url = format!("{BASE}/media_unencrypted.m3u8");
    let m = open_master(&Fixtures::new(), &ctx(), &url).unwrap();
    assert_eq!(m.variants.len(), 1);
    assert_eq!(m.variants[0].url, url);
}

#[test]
fn open_media_encrypted() {
    let med = open_media(&Fixtures::new(), &ctx(), &format!("{BASE}/media_encrypted.m3u8")).unwrap();
    assert!(med.init_url.ends_with("/init.mp4"), "init_url = {:?}", med.init_url);
    assert_eq!(med.segment_urls.len(), 3);
    let enc = med.encryption.expect("expected Encryption info, got nil");
    assert_eq!(enc.kid_base64, "base64kidhere==");
    assert_eq!(enc.uri_prefix, "skd://key001");
}

#[test]
fn open_media_unencrypted() {
    let med = open_media(&Fixtures::new(), &ctx(), &format!("{BASE}/media_unencrypted.m3u8")).unwrap();
    assert!(
        med.encryption.is_none(),
        "expected nil Encryption, got {:?}",
        med.encryption
    );
    assert_eq!(med.segment_urls.len(), 2);
}

#[test]
fn open_media_all_urls() {
    let med = open_media(&Fixtures::new(), &ctx(), &format!("{BASE}/media_encrypted.m3u8")).unwrap();
    let all = med.all_urls();
    assert_eq!(all.len(), 4);
    for (u, s) in all.iter().zip(["/init.mp4", "/seg0.mp4", "/seg1.mp4", "/seg2.mp4"]) {
        assert!(u.ends_with(s), "{u:?} want suffix {s:?}");
    }
}

#[test]
fn select_by_codec_match() {
    let m = Master {
        variants: vec![
            Variant {
                url: "a".into(),
                bandwidth: 256000,
                codecs: "mp4a.40.2".into(),
                ..Default::default()
            },
            Variant {
                url: "b".into(),
                bandwidth: 320000,
                codecs: "mp4a.40.2".into(),
                ..Default::default()
            },
            Variant {
                url: "c".into(),
                bandwidth: 900000,
                codecs: "alac".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    assert_eq!(m.select_by_codec("mp4a.40.2"), "b", "highest matching bandwidth");
    assert_eq!(m.select_by_codec("alac"), "c");
}

#[test]
fn select_by_codec_no_match() {
    let m = Master {
        variants: vec![
            Variant {
                url: "a".into(),
                bandwidth: 256000,
                codecs: "mp4a.40.2".into(),
                ..Default::default()
            },
            Variant {
                url: "b".into(),
                bandwidth: 320000,
                codecs: "mp4a.40.2".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    assert_eq!(
        m.select_by_codec("ec-3"),
        "b",
        "falls back to the highest bandwidth overall"
    );
}

fn alt(group: &str, uri: &str) -> Alternative {
    Alternative {
        group_id: group.into(),
        uri: uri.into(),
        ..Default::default()
    }
}

#[test]
fn select_audio_variant_first_priority() {
    let m = Master {
        alternatives: vec![
            alt("audio-stereo-256", "s_gr1_.m3u8"),
            alt("audio-atmos", "a_gr1_.m3u8"),
        ],
        ..Default::default()
    };
    assert_eq!(
        m.select_audio_variant(&["audio-atmos", "audio-stereo-256"]).unwrap(),
        "a_gr1_.m3u8"
    );
}

#[test]
fn select_audio_variant_rank_wins() {
    let m = Master {
        alternatives: vec![alt("audio-atmos", "a_gr1_.m3u8"), alt("audio-atmos", "a_gr3_.m3u8")],
        ..Default::default()
    };
    assert_eq!(m.select_audio_variant(&["audio-atmos"]).unwrap(), "a_gr3_.m3u8");
}

#[test]
fn select_audio_variant_no_match_falls_back_to_the_first() {
    let m = Master {
        alternatives: vec![alt("audio-stereo-256", "s_gr1_.m3u8")],
        ..Default::default()
    };
    assert_eq!(m.select_audio_variant(&["audio-atmos"]).unwrap(), "s_gr1_.m3u8");
}

#[test]
fn select_audio_variant_empty_alternatives() {
    assert!(Master::default().select_audio_variant(&["audio-atmos"]).is_err());
}

fn vc(url: &str, res: &str, codecs: &str, avg: u32) -> Variant {
    Variant {
        url: url.into(),
        resolution: res.into(),
        codecs: codecs.into(),
        average_bandwidth: avg,
        ..Default::default()
    }
}

#[test]
fn select_video_variant_4k_hevc() {
    // Apple's 4K variants: HEVC-only at 3840x1920, H.264 available up to 1080p.
    let m = Master {
        variants: vec![
            vc("http://x/4k.m3u8", "3840x1920", "hvc1.2.20000000.H150.B0", 15000000),
            vc("http://x/1080p.m3u8", "1920x1080", "avc1.640032", 8000000),
            vc("http://x/720p.m3u8", "1280x720", "avc1.64001F", 4000000),
        ],
        ..Default::default()
    };
    // The quality menu sends max_height=1920 for the HEVC tier.
    let (url, codecs, _) = m.select_video_variant_with_codec(1920).unwrap();
    assert!(url.contains("4k.m3u8"), "got URL {url:?}");
    assert!(codecs.to_lowercase().contains("hvc1"), "got codecs {codecs:?}");
}

#[test]
fn select_video_variant_1080_prefers_h264() {
    let m = Master {
        variants: vec![
            vc("http://x/4k.m3u8", "3840x1920", "hvc1.2.20000000.H150.B0", 15000000),
            vc("http://x/1080p.m3u8", "1920x1080", "avc1.640032", 8000000),
        ],
        ..Default::default()
    };
    let (url, codecs, _) = m.select_video_variant_with_codec(1080).unwrap();
    assert!(url.contains("1080p.m3u8"), "got URL {url:?}");
    assert!(codecs.to_lowercase().contains("avc1"), "got codecs {codecs:?}");
}

#[test]
fn video_heights_includes_4k() {
    let m = Master {
        variants: vec![
            vc("http://x/4k.m3u8", "3840x1920", "hvc1.2.20000000.H150.B0", 0),
            vc("http://x/1080p.m3u8", "1920x1080", "avc1.640032", 0),
            vc("http://x/720p.m3u8", "1280x720", "avc1.64001F", 0),
        ],
        ..Default::default()
    };
    let heights = m.video_heights();
    for h in [720, 1080, 1920] {
        assert!(heights.contains(&h), "VideoHeights missing {h}: {heights:?}");
    }
}

#[test]
fn open_media_cbcs_alac_byterange() {
    let med = open_media_cbcs(&Fixtures::new(), &ctx(), &format!("{BASE}/media_cbcs_alac.m3u8")).unwrap();
    assert!(med.file_url.ends_with("/track_m.mp4"), "file_url = {:?}", med.file_url);
    assert!(med.file_url.starts_with("http"));
    assert_eq!(med.key_uris.len(), 4);
    assert!(
        med.key_uris[0].contains("P000000000/s1/e1"),
        "segment 0 carries the prefetch key: {:?}",
        med.key_uris[0]
    );
    assert!(
        med.key_uris[1].contains("p1238037727/c6"),
        "segment 1 carries the content key: {:?}",
        med.key_uris[1]
    );
    assert_eq!(med.key_uris[2], "", "no key change at segment 2");
    assert_eq!(med.key_uris[3], "", "no key change at segment 3");
}

#[test]
fn open_media_cbcs_file_url_is_absolute() {
    let med = open_media_cbcs(&Fixtures::new(), &ctx(), &format!("{BASE}/media_cbcs_alac.m3u8")).unwrap();
    assert!(!med.file_url.starts_with("track_m.mp4"));
    assert!(med.file_url.starts_with("http://"), "file_url {:?}", med.file_url);
}

#[test]
fn open_media_cbcs_filters_mixed_keys() {
    // The playlist has both identity and streamingkeydelivery EXT-X-KEY lines; only the latter survive.
    let med = open_media_cbcs(&Fixtures::new(), &ctx(), &format!("{BASE}/media_cbcs_mixed_keys.m3u8")).unwrap();
    for (i, u) in med.key_uris.iter().enumerate() {
        assert!(
            !u.contains("identityKeyRequest"),
            "key_uris[{i}] = {u:?} holds the identity key"
        );
    }
    assert!(med.key_uris[0].contains("P000000000/s1/e1"), "{:?}", med.key_uris[0]);
}

#[test]
fn filter_keeps_streaming_key_delivery() {
    let input = "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://itunes.apple.com/P000000000/s1/e1\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n#EXTINF:6.0,\nseg0.mp4\n";
    assert!(filter_streaming_key_delivery(input).contains("streamingkeydelivery"));
}

#[test]
fn filter_strips_non_streaming_key_delivery() {
    let input = "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"https://play.itunes.apple.com/identityKeyRequest/abc\",KEYFORMAT=\"identity\",IV=0xdeadbeef\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://itunes.apple.com/P000000000/s1/e1\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n#EXTINF:6.0,\nseg0.mp4\n";
    let out = filter_streaming_key_delivery(input);
    assert!(
        !out.contains("identityKeyRequest"),
        "identity key line survived the filter"
    );
    assert!(out.contains("streamingkeydelivery"));
}

#[test]
fn filter_passes_through_a_playlist_with_no_keys() {
    let out = filter_streaming_key_delivery("#EXTM3U\n#EXTINF:6.0,\nseg0.mp4\n#EXT-X-ENDLIST\n");
    assert!(out.contains("seg0.mp4"));
}

#[test]
fn select_video_variant_above_ceiling_does_not_pick_lower_hevc() {
    // A request above the H.264 ceiling is answered only by an HEVC variant taller than that ceiling; an HEVC
    // 1080p must never displace the H.264 1080p the caller would otherwise get.
    let m = Master {
        variants: vec![
            vc("http://x/hevc1080.m3u8", "1920x1080", "hvc1.2.4.L120", 9000000),
            vc("http://x/avc1080.m3u8", "1920x1080", "avc1.640032", 8000000),
            vc("http://x/avc720.m3u8", "1280x720", "avc1.64001F", 4000000),
        ],
        ..Default::default()
    };
    let (url, codecs, _) = m.select_video_variant_with_codec(1440).unwrap();
    assert!(
        url.contains("avc1080"),
        "got {url:?} ({codecs}), want the H.264 1080p variant"
    );
}

#[test]
fn select_video_variant_without_a_codecs_attribute() {
    let m = Master {
        variants: vec![
            Variant {
                url: "http://x/a.m3u8".into(),
                resolution: "1920x1080".into(),
                bandwidth: 8000000,
                ..Default::default()
            },
            Variant {
                url: "http://x/b.m3u8".into(),
                resolution: "1280x720".into(),
                bandwidth: 4000000,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let (url, _, _) = m.select_video_variant_with_codec(720).unwrap();
    assert!(url.contains("b.m3u8"), "got {url:?}, want b.m3u8");
    assert!(
        m.select_video_variant_with_codec(480).is_err(),
        "expected an error when every variant exceeds the height"
    );
}

const ALAC_MASTER: &str = "#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-alac-stereo-48000-24\",AUTOSELECT=YES,CHANNELS=\"2\",NAME=\"songEnhanced\",SAMPLE-RATE=48000,BIT-DEPTH=24
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-alac-stereo-192000-24\",AUTOSELECT=YES,CHANNELS=\"2\",NAME=\"songEnhanced\",SAMPLE-RATE=192000,BIT-DEPTH=24
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-stereo-256\",AUTOSELECT=YES,CHANNELS=\"2\",NAME=\"songEnhanced\"
#EXT-X-STREAM-INF:BANDWIDTH=1851627,CODECS=\"alac\",AUDIO=\"audio-alac-stereo-48000-24\"
alac_48.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=6500000,CODECS=\"alac\",AUDIO=\"audio-alac-stereo-192000-24\"
alac_192.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=270000,CODECS=\"mp4a.40.2\",AUDIO=\"audio-stereo-256\"
aac.m3u8
";

#[test]
fn parse_master_alac_format() {
    let url = "https://example.com/p/master.m3u8";
    let m = parse_master(url, ALAC_MASTER.as_bytes()).unwrap();
    let want: HashMap<&str, (i64, i64)> = [
        ("alac_48.m3u8", (48000, 24)),
        ("alac_192.m3u8", (192000, 24)),
        ("aac.m3u8", (0, 0)),
    ]
    .into();
    for v in &m.variants {
        let name = &v.url[v.url.rfind('/').unwrap() + 1..];
        assert_eq!((v.sample_rate, v.bit_depth), want[name], "{name}");
    }
}

#[test]
fn select_alac() {
    let m = parse_master("https://example.com/p/master.m3u8", ALAC_MASTER.as_bytes()).unwrap();
    let hi = m.select_alac(true).expect("hi-res");
    assert_eq!(hi.sample_rate, 192000);
    let lo = m.select_alac(false).expect("no hi-res");
    assert_eq!((lo.sample_rate, lo.bit_depth), (48000, 24));

    let only_hi_res = Master {
        variants: vec![Variant {
            url: "h".into(),
            bandwidth: 9,
            codecs: "alac".into(),
            sample_rate: 96000,
            bit_depth: 24,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_eq!(
        only_hi_res.select_alac(false).map(|v| v.url),
        Some("h".to_string()),
        "only a hi-res rendition"
    );
    let unstated = Master {
        variants: vec![
            Variant {
                url: "a".into(),
                bandwidth: 1,
                codecs: "alac".into(),
                ..Default::default()
            },
            Variant {
                url: "b".into(),
                bandwidth: 2,
                codecs: "alac".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    assert_eq!(
        unstated.select_alac(false).map(|v| v.url),
        Some("b".to_string()),
        "format unstated: highest bandwidth"
    );
    let none = Master {
        variants: vec![Variant {
            url: "x".into(),
            bandwidth: 1,
            codecs: "mp4a.40.2".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(none.select_alac(true).is_none());
}

// ── hls_fuzz_test.go ────────────────────────────────────────────────────────────────────────

#[test]
fn urls_from_past_the_end_reports_the_last_segments_start() {
    let m = Media {
        segment_urls: vec!["s0".into(), "s1".into(), "s2".into()],
        segment_durations: vec![10.0, 10.0, 10.0],
        ..Default::default()
    };
    let (urls, actual) = m.urls_from(999.0);
    // Clamped to the last segment (index 2), then stepped back one: index 1 at 10 s.
    assert_eq!(urls, ["s1", "s2"]);
    assert_eq!(actual, 10.0);
}

/// The fuzz targets' seeds, and the one corpus entry Go checked in: none may panic or hang.
#[test]
fn fuzz_seeds_and_corpus_do_not_panic() {
    let media_seeds: [&[u8]; 2] = [
        b"#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:9.9,\nseg0.mp4\n#EXT-X-ENDLIST\n",
        b"#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"100@0\"\n#EXTINF:4,\n#EXT-X-BYTERANGE:500@100\nfile.mp4\n",
    ];
    let master_seeds: [&[u8]; 2] = [
        b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=256000,CODECS=\"mp4a.40.2\"\nv.m3u8\n",
        b"#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"x\",URI=\"a.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=1,AUDIO=\"a\"\nv.m3u8\n",
    ];
    for s in media_seeds {
        let _ = parse_media("https://example.test/a/p.m3u8", s);
    }
    for s in master_seeds {
        let _ = parse_master("https://example.test/a/master.m3u8", s);
    }
    let body = "#EXTM3U\n#EXT-X-KEY:METHOD=NONE\nseg.mp4";
    assert!(
        parse_media("https://example.test/a/p.m3u8", body.as_bytes()).is_err(),
        "a key before any segment is an error, not a panic"
    );
}

// ── fallback_test.go ────────────────────────────────────────────────────────────────────────

#[test]
fn video_fallback() {
    let mk = |u: &str, res: &str, codecs: &str, bw: u32| Variant {
        url: u.into(),
        resolution: res.into(),
        codecs: codecs.into(),
        bandwidth: bw,
        ..Default::default()
    };
    let m = Master {
        variants: vec![
            mk(
                "https://example.test/uhd.m3u8",
                "3840x1598",
                "hvc1.2.4.L153.B0",
                20000000,
            ),
            mk(
                "https://example.test/hevc1080.m3u8",
                "1920x806",
                "hvc1.1.6.L120.90",
                9000000,
            ),
            mk("https://example.test/hd.m3u8", "1918x798", "avc1.640028", 10000000),
            mk("https://example.test/hd-low.m3u8", "1918x798", "avc1.640028", 6000000),
            mk("https://example.test/sd.m3u8", "1024x428", "avc1.64001f", 3000000),
            mk("https://example.test/small.m3u8", "864x360", "avc1.64001e", 1000000),
        ],
        ..Default::default()
    };
    for (name, failed, want) in [
        ("4K falls back to the tallest H.264, not HEVC", "uhd", Some("hd")),
        ("H.264 falls back to the next lower height", "hd", Some("sd")),
        ("then lower again", "sd", Some("small")),
        ("nothing is lower than the smallest", "small", None),
    ] {
        let failed = m
            .variant_for(&format!("https://example.test/{failed}.m3u8"))
            .expect("test variant missing");
        let got = m.video_fallback(failed).map(|v| v.url);
        assert_eq!(got, want.map(|w| format!("https://example.test/{w}.m3u8")), "{name}");
    }
    assert!(
        m.video_fallback(&v("https://example.test/unknown.m3u8")).is_none(),
        "a variant with no height must not produce a fallback"
    );
}

#[test]
fn variant_height() {
    assert_eq!(
        Variant {
            resolution: "3840x1598".into(),
            ..Default::default()
        }
        .height(),
        1598
    );
    assert_eq!(
        v("https://cdn.test/x/MV_video_gr290_sdr_1918x798_cbcs.m3u8").height(),
        798
    );
    assert_eq!(Variant::default().height(), 0);
}

// ── hdcp_test.go ────────────────────────────────────────────────────────────────────────────

/// A variant's HDCP-LEVEL says what output protection it demands, which is what separates a tier a software
/// client may play from one it may not.
#[test]
fn parse_master_keeps_hdcp_level() {
    let body = "#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=20000000,AVERAGE-BANDWIDTH=19000000,CODECS=\"hvc1.2.20000000.H150.B0,mp4a.40.2\",RESOLUTION=3840x1598,VIDEO-RANGE=SDR,HDCP-LEVEL=TYPE-1
uhd.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=10000000,AVERAGE-BANDWIDTH=9500000,CODECS=\"avc1.640028,mp4a.40.2\",RESOLUTION=1918x798,VIDEO-RANGE=SDR
hd.m3u8
";
    let m = parse_master("https://example.test/master.m3u8", body.as_bytes()).unwrap();
    assert_eq!(m.variants.len(), 2);
    assert_eq!(m.variants[0].hdcp_level, "TYPE-1");
    assert_eq!(m.variants[1].hdcp_level, "");
}

/// ALLOWED-CPC names the key systems (and their security levels) that may play a variant. The m3u8 library does
/// not expose it, so it is read from the EXT-X-STREAM-INF lines.
#[test]
fn parse_master_keeps_allowed_cpc() {
    let body = "#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=20000000,CODECS=\"hvc1.2.4,mp4a.40.2\",RESOLUTION=3840x1598,ALLOWED-CPC=\"com.apple.streamingkeydelivery:Main/AppleMain,com.microsoft.playready:SL3000\"
uhd.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=10000000,CODECS=\"avc1.640028,mp4a.40.2\",RESOLUTION=1918x798,ALLOWED-CPC=\"com.microsoft.playready:SL2000,urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed:WIDEVINE_SOFTWARE\"
hd.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1000000,CODECS=\"avc1.64001e,mp4a.40.2\",RESOLUTION=864x360
sd.m3u8
";
    let m = parse_master("https://example.test/master.m3u8", body.as_bytes()).unwrap();
    let want = [
        "com.apple.streamingkeydelivery:Main/AppleMain,com.microsoft.playready:SL3000",
        "com.microsoft.playready:SL2000,urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed:WIDEVINE_SOFTWARE",
        "",
    ];
    for (i, w) in want.iter().enumerate() {
        assert_eq!(m.variants[i].allowed_cpc, *w, "variant {i}");
    }
}

#[test]
fn cpc_summary_names_the_key_systems() {
    for (input, want) in [
        ("", "unspecified"),
        (
            "com.apple.streamingkeydelivery:Main/AppleMain,com.microsoft.playready:SL3000",
            "fairplay:Main/AppleMain playready:SL3000",
        ),
        (
            "urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed:WIDEVINE_SOFTWARE",
            "widevine:WIDEVINE_SOFTWARE",
        ),
    ] {
        assert_eq!(cpc_summary(input), want, "{input:?}");
    }
}

// ── keyinfo_test.go ─────────────────────────────────────────────────────────────────────────

fn key_info_playlist(mid: &str) -> String {
    format!(
        "#EXTM3U
#EXT-X-VERSION:6
#EXT-X-TARGETDURATION:10
#EXT-X-MAP:URI=\"init.mp4\"
#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"data:;base64,QUJDREVGR0hJSktMTU5PUA==\",KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\",KEYFORMATVERSIONS=\"1\"
#EXTINF:5.0,
seg0.mp4
{mid}#EXTINF:5.0,
seg1.mp4
#EXT-X-ENDLIST
"
    )
}

/// The key attributes are kept for diagnostics: they show which key system a playlist declares, and a key that
/// changes between segments is visible as more than one distinct key URI.
#[test]
fn parse_media_records_key_info() {
    let second = "#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"data:;base64,UVJTVFVWV1hZWjAxMjM0NQ==\",KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\",KEYFORMATVERSIONS=\"1\"\n";
    for (name, mid, want_keys) in [("one key", "", 1), ("key changes mid-playlist", second, 2)] {
        let med = parse_media("https://example.test/a/media.m3u8", key_info_playlist(mid).as_bytes()).unwrap();
        let e = med
            .encryption
            .unwrap_or_else(|| panic!("{name}: no encryption info parsed"));
        assert_eq!(
            (e.method.as_str(), e.key_format.as_str()),
            ("SAMPLE-AES", "urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed"),
            "{name}"
        );
        assert_eq!(
            (e.uri_prefix.as_str(), e.kid_base64.as_str()),
            ("data:;base64", "QUJDREVGR0hJSktMTU5PUA=="),
            "{name}"
        );
        assert_eq!(e.key_count, want_keys, "{name}");
    }
}

#[test]
fn master_variant_for() {
    let m = Master {
        variants: vec![
            Variant {
                url: "https://example.test/hd.m3u8".into(),
                resolution: "1918x798".into(),
                video_range: "SDR".into(),
                ..Default::default()
            },
            Variant {
                url: "https://example.test/uhd.m3u8".into(),
                resolution: "3840x1598".into(),
                video_range: "PQ".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let v = m.variant_for("https://example.test/uhd.m3u8").expect("variant");
    assert_eq!((v.resolution.as_str(), v.video_range.as_str()), ("3840x1598", "PQ"));
    assert!(
        m.variant_for("https://example.test/none.m3u8").is_none(),
        "found a variant that is not in the master"
    );
}

// ── fetch policy (hls.go fetchWithHeaders) ──────────────────────────────────────────────────

#[test]
fn a_playlist_over_one_mebibyte_is_an_error_not_a_shorter_track() {
    let mut f = Fixtures::new();
    let url = format!("{BASE}/big.m3u8");
    let mut body = b"#EXTM3U\n#EXTINF:1,\na.mp4\n".to_vec();
    body.resize(MAX_PLAYLIST, b'#');
    f.overrides.insert(url.clone(), (200, body.clone()));
    assert!(open_media(&f, &ctx(), &url).is_ok(), "exactly the limit is fine");
    body.push(b'#');
    f.overrides.insert(url.clone(), (200, body));
    let e = open_media(&f, &ctx(), &url).unwrap_err().to_string();
    assert!(e.contains("larger than"), "{e}");
}

#[test]
fn a_non_200_status_is_an_error_naming_the_redacted_url() {
    let f = Fixtures::new();
    let e = open_media(&f, &ctx(), &format!("{BASE}/missing.m3u8?token=secret"))
        .unwrap_err()
        .to_string();
    assert!(e.contains("HTTP 404"), "{e}");
    assert!(!e.contains("secret"), "the query string must not reach an error: {e}");
}

#[test]
fn auth_variants_send_the_apple_headers() {
    let f = Fixtures::new();
    open_master_auth(&f, &ctx(), &format!("{BASE}/master_audio.m3u8"), "tok", "mut").unwrap();
    open_media_auth(&f, &ctx(), &format!("{BASE}/media_encrypted.m3u8"), "tok", "mut").unwrap();
    for (_, headers) in f.seen.lock().unwrap().iter() {
        let get = |k: &str| headers.iter().find(|(h, _)| h == k).map(|(_, v)| v.as_str());
        assert_eq!(get("Authorization"), Some("Bearer tok"));
        assert_eq!(get("x-apple-music-user-token"), Some("mut"));
        assert_eq!(get("Origin"), Some("https://music.apple.com"));
    }
}

#[test]
fn bytes_that_are_not_utf8_are_carried_through_like_go_carries_them() {
    // A stray 0xff in a segment name: Go percent-encodes it in the path; in the query it stays a raw byte.
    let body = b"#EXTM3U\n#EXTINF:1,\na\xff.mp4\n#EXTINF:1,\nb.mp4?x=\xc3\n";
    let m = parse_media("https://example.test/p.m3u8", body).unwrap();
    assert_eq!(m.segment_urls[0], "https://example.test/a%FF.mp4");
    assert_eq!(
        gourl::string_to_bytes(&m.segment_urls[1]).as_ref(),
        b"https://example.test/b.mp4?x=\xc3"
    );
}

#[test]
fn select_alac_max() {
    let m = parse_master("https://example.com/p/master.m3u8", ALAC_MASTER.as_bytes()).unwrap();
    for (hi_res, max, want) in [
        (true, 0, 192000),
        (true, 192000, 192000),
        (true, 96000, 48000),
        (false, 192000, 48000),
        (true, 44100, 48000),
    ] {
        let v = m.select_alac_max(hi_res, max).expect("a variant");
        assert_eq!(v.sample_rate, want, "hi_res={hi_res} max={max}");
    }
    let unstated = Master {
        variants: vec![Variant {
            url: "a".into(),
            bandwidth: 1,
            codecs: "alac".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_eq!(
        unstated.select_alac_max(true, 48000).unwrap().url,
        "a",
        "a rendition with no stated rate survives a bound"
    );
}

#[test]
fn has_hires_alac() {
    let m = parse_master("https://example.com/p/master.m3u8", ALAC_MASTER.as_bytes()).unwrap();
    assert!(m.has_hires_alac());
    let only48 = Master {
        variants: vec![
            Variant {
                url: "a".into(),
                codecs: "alac".into(),
                sample_rate: 48000,
                ..Default::default()
            },
            Variant {
                url: "b".into(),
                codecs: "mp4a.40.2".into(),
                sample_rate: 96000,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    assert!(!only48.has_hires_alac());
}
