use std::io::{Cursor, Read, Write};

use anyhow::{Result, anyhow};
use bad_apple_core::cbcs::{Conn, net_pipe};
use bad_apple_core::context::Context;

use crate::cbcs_serve::{Decrypt, serve_cbcs};

/// Serves a fixed byte stream and records what is written back (`pipeConn` in the Go test).
struct ScriptConn {
    r: Cursor<Vec<u8>>,
    w: Vec<u8>,
}
impl Read for ScriptConn {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.r.read(b)
    }
}
impl Write for ScriptConn {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.w.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Conn for ScriptConn {}

fn rec(adam: &str, uri: &str, samples: &[&[u8]]) -> Vec<u8> {
    let mut b = vec![adam.len() as u8];
    b.extend_from_slice(adam.as_bytes());
    b.push(uri.len() as u8);
    b.extend_from_slice(uri.as_bytes());
    for s in samples {
        b.extend_from_slice(&(s.len() as u32).to_le_bytes());
        b.extend_from_slice(s);
    }
    b.extend_from_slice(&[0, 0, 0, 0]);
    b
}

fn xor_key(_: &str, _: &str) -> Result<Decrypt> {
    Ok(Box::new(|s: &mut [u8]| {
        s.iter_mut().for_each(|b| *b ^= 0xFF);
        Ok(())
    }))
}

fn run(input: Vec<u8>, open: &mut dyn FnMut(&str, &str) -> Result<Decrypt>) -> (ScriptConn, Result<()>) {
    let mut c = ScriptConn {
        r: Cursor::new(input),
        w: Vec::new(),
    };
    let r = serve_cbcs(&Context::background(), &mut c, open);
    (c, r)
}

#[test]
fn a_key_switch_keeps_the_connection_and_uses_each_key() {
    let mut opened = Vec::new();
    let mut input = rec("111", "uri-a", &[&[1, 2, 3]]);
    input.extend(rec("222", "uri-b", &[&[9]]));
    let (c, r) = run(input, &mut |a, u| {
        opened.push(a.to_owned());
        xor_key(a, u)
    });
    r.unwrap();
    assert_eq!(opened, ["111", "222"]);
    assert_eq!(c.w, [0xFE, 0xFD, 0xFC, 0xF6]);
}

#[test]
fn an_empty_adam_id_ends_the_session() {
    let (c, r) = run(vec![0], &mut xor_key);
    r.unwrap();
    assert!(c.w.is_empty());
}

/// EOF is a clean end only at a record boundary: where the next adamID would start, or where the next sample's size
/// header would. Stopping anywhere else is a truncated record and must be an error.
#[test]
fn truncated_input_is_an_error_not_a_clean_end() {
    let good = rec("111", "uri", &[&[1, 2, 3, 4]]);
    const AFTER_HEADER: usize = 8;
    const AFTER_SAMPLE: usize = 16;
    for cut in 1..good.len() {
        let (_, r) = run(good[..cut].to_vec(), &mut xor_key);
        let legal = cut == AFTER_HEADER || cut == AFTER_SAMPLE;
        if legal {
            assert!(
                r.is_ok(),
                "prefix {cut}/{} is a record boundary but failed: {r:?}",
                good.len()
            );
        } else {
            assert!(
                r.is_err(),
                "prefix {cut}/{} stops mid-record yet ended cleanly",
                good.len()
            );
        }
    }
    assert!(
        run(Vec::new(), &mut xor_key).1.is_ok(),
        "an empty stream is a clean end"
    );
    assert!(run(good, &mut xor_key).1.is_ok(), "the complete record");
}

#[derive(Debug)]
struct NoKey;
impl std::fmt::Display for NoKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no key")
    }
}
impl std::error::Error for NoKey {}

#[test]
fn a_key_that_will_not_open_ends_the_session_with_that_error() {
    let (_, r) = run(rec("1", "u", &[&[1]]), &mut |_, _| Err(anyhow::Error::new(NoKey)));
    assert!(bad_apple_core::is::<NoKey>(&r.unwrap_err()));
}

#[test]
fn an_oversized_sample_is_refused_before_allocating() {
    let mut b = vec![1, b'a', 1, b'u'];
    b.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    let (_, r) = run(b, &mut xor_key);
    assert!(r.unwrap_err().to_string().contains("exceeds the"));
}

#[test]
fn a_decrypt_failure_names_the_step_and_nothing_is_written() {
    let (c, r) = run(rec("1", "u", &[&[1, 2]]), &mut |_, _| {
        Ok(Box::new(|_: &mut [u8]| Err(anyhow!("stale"))))
    });
    assert_eq!(r.unwrap_err().to_string(), "decrypt CBCS sample: stale");
    assert!(c.w.is_empty());
}

#[test]
fn a_finished_context_ends_the_session() {
    let (ctx, cancel) = Context::background().with_cancel();
    cancel.cancel();
    let mut c = ScriptConn {
        r: Cursor::new(rec("1", "u", &[&[1]])),
        w: Vec::new(),
    };
    assert!(serve_cbcs(&ctx, &mut c, &mut xor_key).is_err());
}

/// Whatever bytes arrive, the automaton halts without panicking.
#[test]
fn random_bytes_never_panic_or_hang() {
    let mut seed: u64 = 7;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for i in 0..3000 {
        let len = (next() % 300) as usize;
        let mut input: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        if i % 3 == 0 && input.len() > 8 {
            input[0] = 1 + (next() % 3) as u8; // plausible headers so deeper states are reached
        }
        let _ = run(input, &mut xor_key);
    }
}

/// The real transport: a synchronous in-memory pipe, a key switch on the same connection, and the client closing.
#[test]
fn a_key_switch_over_a_real_pipe_and_the_client_closing() {
    let (mut client, mut server) = net_pipe();
    let h = std::thread::spawn(move || {
        let mut opened = Vec::new();
        let r = serve_cbcs(&Context::background(), &mut server, &mut |a, u| {
            opened.push(format!("{a}|{u}"));
            let k = opened.len() as u8;
            Ok(Box::new(move |b: &mut [u8]| {
                b.iter_mut().for_each(|x| *x ^= k);
                Ok(())
            }))
        });
        (r, opened)
    });
    let round = |c: &mut dyn Conn, s: &[u8]| {
        c.write_all(&(s.len() as u32).to_le_bytes()).unwrap();
        c.write_all(s).unwrap();
        let mut out = vec![0u8; s.len()];
        c.read_exact(&mut out).unwrap();
        out
    };
    client.write_all(&[1, b'0', 14]).unwrap();
    client.write_all(b"skd://prefetch").unwrap();
    assert_eq!(round(&mut client, &[0, 0])[0], 1);
    client.write_all(&[0, 0, 0, 0]).unwrap();
    client.write_all(&[10]).unwrap();
    client.write_all(b"1440833098").unwrap();
    client.write_all(&[10]).unwrap();
    client.write_all(b"skd://real").unwrap();
    assert_eq!(round(&mut client, &[0, 0])[0], 2);
    drop(client);
    let (r, opened) = h.join().unwrap();
    r.unwrap();
    assert_eq!(opened, ["0|skd://prefetch", "1440833098|skd://real"]);
}
