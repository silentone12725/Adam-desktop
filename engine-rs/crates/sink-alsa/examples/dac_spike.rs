//! The hardware spike (spec sections 9 and 12.6, decision D7): plays a tone to a real device through the ALSA sink and prints
//! what the device agreed to, the delay it reports and how far its clock runs from the wall clock.
//!
//!   cargo run -p bad-apple-sink-alsa --example dac_spike -- --device hw:2,0 --rate 96000 --bits 24 --seconds 10 [--pipewire]
//!
//! Nothing here runs in tests: it needs a card, and `--pipewire` lets the sink ask PipeWire to free it for this run only (the
//! card's profile is put back when the program ends). Listen for clicks at the start, the end and every rate change, and write
//! down the printed `negotiated` line with the DAC's own display of the incoming format.

use std::time::Instant;

use bad_apple_sink::{AudioOutputSink, Container, StreamFormat, VolumeCurve};
use bad_apple_sink_alsa::{AlsaConfig, AlsaSink, default_device, list_cards};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let device = arg(&args, "--device").unwrap_or_else(default_device);
    let rate: u32 = arg(&args, "--rate").and_then(|v| v.parse().ok()).unwrap_or(44_100);
    let bits: u8 = arg(&args, "--bits").and_then(|v| v.parse().ok()).unwrap_or(24);
    let channels: u16 = arg(&args, "--channels").and_then(|v| v.parse().ok()).unwrap_or(2);
    let seconds: u32 = arg(&args, "--seconds").and_then(|v| v.parse().ok()).unwrap_or(10);
    let volume: u8 = arg(&args, "--volume").and_then(|v| v.parse().ok()).unwrap_or(30);
    let pipewire = args.iter().any(|a| a == "--pipewire");

    println!("cards: {:?}", list_cards());
    let mut sink = match AlsaSink::system(
        AlsaConfig {
            device: Some(device.clone()),
        },
        pipewire,
    ) {
        Ok(s) => s,
        Err(e) => return eprintln!("cannot load libasound: {e}"),
    };
    let want = StreamFormat {
        rate,
        channels,
        bits,
        container: Container::for_bits(bits),
    };
    let n = match sink.open(want) {
        Ok(n) => n,
        Err(e) => return eprintln!("open {device} at {rate} Hz {bits}-bit x{channels}: {e}"),
    };
    println!("negotiated: {n:?}");

    // A 440 Hz tone at the chosen volume (the curve the player uses), in blocks of 1/50 s.
    let curve = VolumeCurve::new(volume);
    let block = (rate / 50) as usize;
    let (mut phase, step) = (0f64, 440.0 * std::f64::consts::TAU / f64::from(rate));
    let started = Instant::now();
    let mut written: u64 = 0;
    let mut slowest = std::time::Duration::ZERO;
    let mut buf = vec![0i32; block * usize::from(channels)];
    while written < u64::from(rate) * u64::from(seconds) {
        for f in buf.chunks_mut(usize::from(channels)) {
            let s = (phase.sin() * f64::from(i32::MAX) * 0.5) as i32;
            f.fill(s);
            phase += step;
        }
        curve.apply(&mut buf);
        let t = Instant::now();
        match sink.write(&buf) {
            Ok(n) => written += n as u64,
            Err(e) => return eprintln!("write failed after {written} frames: {e}"),
        }
        slowest = slowest.max(t.elapsed());
        if written % u64::from(rate) < block as u64 {
            println!(
                "{:>4} s  delay {:>6} frames  slowest write {:?}",
                written / u64::from(rate),
                sink.delay_frames(),
                slowest
            );
        }
    }
    sink.drain();
    let wall = started.elapsed().as_secs_f64();
    let played = written as f64 / f64::from(rate);
    println!("wrote {written} frames = {played:.3} s of audio in {wall:.3} s of wall clock");
    println!(
        "clock offset ~ {:+.1} ppm (the device is the master: nothing corrects it)",
        (wall / played - 1.0) * 1e6
    );
    sink.close();
    sink.restore_pipewire();
}
