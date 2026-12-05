#![no_main]
// The MP4 layer on arbitrary bytes: box by box, as an init segment, as fragments, and through the sanitise,
// transform, sample, encode and decrypt steps. Nothing may panic or hang; errors are fine.
use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

use bad_apple_alacstream::{decrypt_fragment, read_init_segment, read_next_fragment, sanitize_init, transform_init};
use libfuzzer_sys::fuzz_target;

/// A key service that answers every packet with zeros.
struct Zeros(Vec<u8>, usize);

impl Write for Zeros {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.extend(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Read for Zeros {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        buf.fill(0);
        self.1 += buf.len();
        Ok(buf.len())
    }
}

fuzz_target!(|data: &[u8]| {
    // Whole files, normal and lazy.
    if let Ok(mut f) = bad_apple_mp4::decode_file(&mut Cursor::new(data), bad_apple_mp4::DecodeFlags::default()) {
        let _ = f.encode(&mut Vec::new());
    }
    let _ = bad_apple_mp4::decode_file_lazy(
        &mut Cursor::new(data),
        bad_apple_mp4::DecodeFlags { start_on_moof: true },
    );
    let mut r = Cursor::new(data);
    let mut off = 0;
    for _ in 0..64 {
        match bad_apple_mp4::decode_box(off, &mut r) {
            Ok(b) => {
                off += b.size();
                let _ = b.encode_to_vec();
            }
            Err(_) => break,
        }
    }
    let mut tracks = HashMap::new();
    let mut r = Cursor::new(data);
    let mut next = 0;
    if let Ok((mut init, o)) = read_init_segment(&mut r) {
        next = o;
        let _ = sanitize_init(Some(&mut init));
        let (t, _) = transform_init(&mut init);
        tracks = t;
        let _ = init.encode_to_vec();
    }
    for _ in 0..8 {
        match read_next_fragment(&mut r, next) {
            Ok((Some(mut frag), o)) => {
                next = o;
                let _ = frag.get_full_samples(None);
                let _ = frag.encode_to_vec();
                let _ = decrypt_fragment(&mut frag, &tracks, &mut Zeros(Vec::new(), 0));
            }
            _ => break,
        }
    }
});
