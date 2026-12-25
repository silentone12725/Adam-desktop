use bad_apple_sink::*;

fn fmt(rate: u32, channels: u16, bits: u8) -> StreamFormat {
    StreamFormat {
        rate,
        channels,
        bits,
        container: Container::for_bits(bits),
    }
}

#[test]
fn volume_unity_is_a_literal_no_op() {
    let mut s: Vec<i32> = vec![i32::MIN, -1, 0, 1, 12345, i32::MAX];
    let before = s.clone();
    VolumeCurve::new(100).apply(&mut s);
    assert_eq!(s, before);
    VolumeCurve::new(250).apply(&mut s); // clamped to 100
    assert_eq!(s, before);
    assert!(VolumeCurve::default().is_unity());
    assert_eq!(VolumeCurve::new(99).percent(), 99);
}

#[test]
fn volume_curve_is_db_linear() {
    let g = |p: u8| VolumeCurve::new(p).gain();
    assert_eq!(g(100), 1.0);
    assert_eq!(g(0), 0.0);
    // 0.6 dB per percent: 50% is -30 dB, 1% is -59.4 dB
    assert!((20.0 * g(50).log10() + 30.0).abs() < 1e-9);
    assert!((20.0 * g(1).log10() + 59.4).abs() < 1e-9);
    // equal steps in percent are equal ratios in gain
    let r1 = g(60) / g(50);
    let r2 = g(90) / g(80);
    assert!((r1 - r2).abs() < 1e-12);
    for p in 1..100u8 {
        assert!(g(p) < g(p + 1), "monotonic at {p}");
    }
}

#[test]
fn volume_applies_with_rounding_not_truncation() {
    let c = VolumeCurve::new(50);
    let gain = c.gain();
    let mut s = vec![1_000_000, -1_000_000, 3, -3, i32::MAX, i32::MIN];
    let want: Vec<i32> = s.iter().map(|&v| (f64::from(v) * gain).round() as i32).collect();
    c.apply(&mut s);
    assert_eq!(s, want);
    assert_eq!(s[2], 0); // 3 * 0.031 rounds to 0
    let mut z = vec![5, -5, i32::MAX];
    VolumeCurve::new(0).apply(&mut z);
    assert_eq!(z, vec![0, 0, 0]);
}

#[test]
fn labels_are_the_spec_strings_plus_the_two_suffixes() {
    let n = Negotiated {
        rate: 96000,
        channels: 2,
        container: Container::I24In32,
        valid_bits: 24,
        exclusive: true,
        backend: "exclusive, integer, native rate",
        device: "x".into(),
    };
    assert_eq!(status_label(&n, false, 100), "exclusive, integer, native rate");
    assert_eq!(
        status_label(&n, true, 100),
        "exclusive, integer, native rate, mono duplicated"
    );
    assert_eq!(
        status_label(&n, true, 99),
        "exclusive, integer, native rate, mono duplicated, software volume applied"
    );
}

#[test]
fn packing_keeps_the_top_bits() {
    let s = [0x1234_5600u32 as i32, -0x0100_0000];
    let mut b = Vec::new();
    pack_samples(Container::I32, &s, &mut b);
    assert_eq!(b, [0x00, 0x56, 0x34, 0x12, 0x00, 0x00, 0x00, 0xff]);
    b.clear();
    pack_samples(Container::I24Packed, &s, &mut b);
    assert_eq!(b, [0x56, 0x34, 0x12, 0x00, 0x00, 0xff]);
    b.clear();
    pack_samples(Container::I16, &s, &mut b);
    assert_eq!(b, [0x34, 0x12, 0x00, 0xff]);
    assert_eq!(Container::for_bits(16), Container::I16);
    assert_eq!(Container::for_bits(24), Container::I24In32);
    assert_eq!(Container::for_bits(32), Container::I32);
    assert_eq!(Container::I24Packed.bytes(), 3);
}

#[test]
fn file_sink_writes_the_negotiated_container() {
    let mut s = FileSink::new(Vec::new());
    let n = s.open(fmt(48000, 2, 16)).unwrap();
    assert_eq!(n.container, Container::I16);
    assert_eq!(
        s.write(&[0x0001_0000, 0x0002_0000, 0x0003_0000, -0x0001_0000]).unwrap(),
        2
    );
    assert!(s.write(&[1, 2, 3]).is_err(), "a partial frame is refused");
    assert_eq!(s.frames_written(), 2);
    s.close();
    assert_eq!(s.into_inner(), [1, 0, 2, 0, 3, 0, 0xff, 0xff]);
}

#[test]
fn fake_sink_auto_mode_hears_what_it_is_given() {
    let mut s = FakeSink::new();
    let probe = s.clone();
    let n = s.open(fmt(44100, 2, 16)).unwrap();
    assert_eq!((n.rate, n.channels), (44100, 2));
    assert_eq!(s.write(&[1, 2, 3, 4]).unwrap(), 2);
    assert_eq!(probe.heard(), [1, 2, 3, 4]);
    assert_eq!(s.delay_frames(), 0);
    s.close();
    assert!(!probe.is_open());
    assert!(matches!(s.write(&[1, 2]), Err(SinkError::Invalidated)));
    assert_eq!(probe.control_calls(), vec![Call::Open(fmt(44100, 2, 16)), Call::Close]);
}

#[test]
fn fake_sink_short_writes_and_latency() {
    let mut s = FakeSink::new().with_accept_limit(3).with_latency(2);
    let probe = s.clone();
    s.open(fmt(44100, 1, 16)).unwrap();
    assert_eq!(s.write(&[1, 2, 3, 4, 5]).unwrap(), 3);
    assert_eq!(s.delay_frames(), 2);
    assert_eq!(probe.heard(), [1]);
    s.flush();
    assert_eq!(s.delay_frames(), 0);
    assert_eq!(probe.heard(), [1]);
}

#[test]
fn fake_sink_manual_clock_blocks_until_the_device_plays() {
    let mut s = FakeSink::new().manual_clock(4);
    let probe = s.clone();
    s.open(fmt(48000, 1, 24)).unwrap();
    assert_eq!(s.write(&[1, 2, 3, 4, 5, 6]).unwrap(), 4, "only the room that is there");
    assert_eq!(s.delay_frames(), 4);
    let t = std::thread::spawn(move || {
        let n = s.write(&[7, 8]).unwrap(); // blocks: the queue is full
        (n, s)
    });
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(!t.is_finished());
    assert_eq!(probe.advance(3), 3);
    let (n, _s) = t.join().unwrap();
    assert_eq!(n, 2);
    assert_eq!(probe.heard(), [1, 2, 3]);
    assert_eq!(probe.queued_frames(), 3); // 4, 7, 8
    probe.advance_all();
    assert_eq!(probe.heard(), [1, 2, 3, 4, 7, 8]);
}

#[test]
fn fake_sink_pause_holds_the_clock_and_flush_drops_the_queue() {
    let mut s = FakeSink::new().manual_clock(100);
    let probe = s.clone();
    s.open(fmt(48000, 1, 16)).unwrap();
    s.write(&[1, 2, 3, 4]).unwrap();
    s.pause();
    assert_eq!(probe.advance(10), 0);
    s.resume();
    assert_eq!(probe.advance(1), 1);
    s.flush();
    assert_eq!(probe.advance_all(), 0);
    assert_eq!(probe.heard(), [1]);
}

#[test]
fn fake_sink_injected_faults() {
    let mut s = FakeSink::new().with_rates(&[44100, 48000]);
    let probe = s.clone();
    assert!(matches!(s.open(fmt(96000, 2, 24)), Err(SinkError::Unsupported)));
    probe.fail_next_open(SinkError::Busy);
    assert!(matches!(s.open(fmt(44100, 2, 16)), Err(SinkError::Busy)));
    s.open(fmt(44100, 2, 16)).unwrap();
    assert!(
        matches!(s.open(fmt(44100, 2, 16)), Err(SinkError::Busy)),
        "already open"
    );
    probe.fail_writes_after(2, SinkError::Invalidated);
    assert_eq!(s.write(&[1, 2, 3, 4]).unwrap(), 2);
    assert!(matches!(s.write(&[1, 2]), Err(SinkError::Invalidated)));
    let rx = s.events().unwrap();
    assert!(s.events().is_none());
    probe.inject_event(DeviceEvent::FormatLost);
    assert_eq!(rx.recv().unwrap(), DeviceEvent::FormatLost);
}

#[test]
fn fake_sink_can_be_a_stereo_only_device() {
    let mut s = FakeSink::new()
        .with_channels(2)
        .with_backend("direct hw, integer, native rate");
    let n = s.open(fmt(44100, 1, 16)).unwrap();
    assert_eq!(n.channels, 2);
    assert_eq!(n.backend, "direct hw, integer, native rate");
    assert!(
        s.write(&[1, 2, 3]).is_err(),
        "frames are counted in negotiated channels"
    );
}
