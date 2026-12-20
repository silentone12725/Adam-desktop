//! Sample formats and buffer periods, the parts of negotiation that need no Windows.

use bad_apple_sink::Container;

/// The label of spec section 1.2, verbatim.
pub const BACKEND: &str = "exclusive, integer, native rate";

/// One way to hold the material in a `WAVEFORMATEXTENSIBLE`: the container size and how many of its bits are the sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub store_bits: u8,
    pub valid_bits: u8,
    /// What the sink reports, and how `pack_samples` lays the `i32` samples out for it.
    pub container: Container,
}

/// The formats to ask the device for, best first. 24-bit material goes in a 32-bit container with 24 valid bits (the decoder's
/// MSB-aligned `i32` is already that shape: no repacking), then packed 24-bit for devices that only take that. Nothing that
/// would drop bits of the material is ever offered.
pub fn candidates(bits: u8) -> Vec<Candidate> {
    match bits {
        0..=16 => vec![Candidate {
            store_bits: 16,
            valid_bits: 16,
            container: Container::I16,
        }],
        17..=24 => vec![
            Candidate {
                store_bits: 32,
                valid_bits: 24,
                container: Container::I24In32,
            },
            Candidate {
                store_bits: 24,
                valid_bits: 24,
                container: Container::I24Packed,
            },
        ],
        _ => vec![Candidate {
            store_bits: 32,
            valid_bits: 32,
            container: Container::I32,
        }],
    }
}

/// The period to ask for, in 100 ns units: twenty milliseconds. In exclusive event mode the buffer is one period, so this is
/// also the longest a write can wait.
pub const PERIOD_HNS: i64 = 200_000;

/// The period (100 ns units) that makes a device buffer of `frames` frames at `rate`: what to re-ask for after the device
/// answers `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` with the buffer size it can do.
pub fn period_for_frames(frames: u32, rate: u32) -> i64 {
    // Rounded up, so the device never gets a period shorter than the frames it asked for.
    (i64::from(frames) * 10_000_000 + i64::from(rate) - 1) / i64::from(rate)
}

/// The frames of one period of `hns` at `rate`.
pub fn frames_in_period(hns: i64, rate: u32) -> u64 {
    (hns.max(0) as u64 * u64::from(rate)).div_ceil(10_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_goes_to_a_container_that_keeps_every_bit() {
        assert_eq!(candidates(16).len(), 1);
        assert_eq!(candidates(16)[0].container, Container::I16);
        let c24 = candidates(24);
        assert_eq!(
            (c24[0].store_bits, c24[0].valid_bits, c24[0].container),
            (32, 24, Container::I24In32)
        );
        assert_eq!(
            (c24[1].store_bits, c24[1].valid_bits, c24[1].container),
            (24, 24, Container::I24Packed)
        );
        assert_eq!(candidates(32)[0].container, Container::I32);
        // Nothing is ever narrower than the material.
        for bits in [8u8, 16, 20, 24, 32] {
            assert!(
                candidates(bits)
                    .iter()
                    .all(|c| c.valid_bits >= bits.min(32) || bits < 16 && c.valid_bits == 16)
            );
        }
    }

    #[test]
    fn a_realigned_period_covers_at_least_the_frames_the_device_asked_for() {
        for (frames, rate) in [(1024u32, 44_100u32), (4800, 48_000), (8192, 192_000), (1, 96_000)] {
            let hns = period_for_frames(frames, rate);
            assert!(frames_in_period(hns, rate) >= u64::from(frames), "{frames} at {rate}");
        }
        assert_eq!(period_for_frames(480, 48_000), 100_000, "10 ms exactly");
        assert_eq!(frames_in_period(PERIOD_HNS, 48_000), 960);
    }
}
