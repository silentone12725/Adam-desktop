//! Freeing a card PipeWire holds (decision D3), for this process's session only.
//!
//! The card's profile is switched to "off" through PipeWire's own client interface (`pw-cli`, a PipeWire client), with
//! `save: false` so WirePlumber does not remember it, and put back by [`Release::restore`], which the engine calls on its way
//! out. No configuration file is written. If PipeWire refuses, the card stays busy and the caller reports
//! [`SinkError::Busy`](adam_sink::SinkError): nothing here retries.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

/// Asks something to let go of a card, and gives it back.
pub trait Release: Send {
    /// Frees `card` (the number in `hw:<card>,..`). `Err` when it could not be freed.
    fn release(&mut self, card: u32) -> Result<(), String>;
    /// Undoes whatever `release` did. Harmless when nothing was released; safe to call more than once.
    fn restore(&mut self);
}

/// Releases nothing: used when PipeWire is not in the picture or the user did not allow it.
#[derive(Debug, Default)]
pub struct NoRelease;

impl Release for NoRelease {
    fn release(&mut self, _card: u32) -> Result<(), String> {
        Err("no way to release the device".into())
    }

    fn restore(&mut self) {}
}

/// Runs a program and returns its output; a seam for tests.
pub trait Runner: Send {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<String, String>;
}

/// Runs real processes, giving each a few seconds.
#[derive(Debug, Default)]
pub struct ProcessRunner;

impl Runner for ProcessRunner {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<String, String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;
        // The output is read while the child runs: `pw-dump` prints far more than a pipe holds (hundreds of KB on a
        // real desktop), so a child nobody reads from blocks on its write and never exits.
        let reader = child.stdout.take().map(|mut s| {
            std::thread::spawn(move || {
                use std::io::Read;
                let mut out = String::new();
                let _ = s.read_to_string(&mut out);
                out
            })
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let out = reader.map(|r| r.join().unwrap_or_default()).unwrap_or_default();
                    return if status.success() {
                        Ok(out)
                    } else {
                        Err(format!("{program} failed: {status}"))
                    };
                }
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait(); // closes the pipe, which ends the reader
                    return Err(format!("{program} did not answer"));
                }
                Err(e) => return Err(format!("{program}: {e}")),
            }
        }
    }
}

/// A card's state as `pw-dump` shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardState {
    /// The PipeWire object id of the device.
    pub id: u32,
    /// The profile index in use now.
    pub current: i64,
    /// The index of the profile named "off".
    pub off: i64,
}

/// Finds the device of ALSA card `card` in `pw-dump` output: its object id, the profile it is on, and the "off" profile.
pub fn find_card(dump: &str, card: u32) -> Option<CardState> {
    let v: Value = serde_json::from_str(dump).ok()?;
    v.as_array()?.iter().find_map(|o| {
        let props = o.pointer("/info/props")?;
        let same = |k: &str| {
            props.get(k).is_some_and(|c| {
                c.as_u64() == Some(u64::from(card)) || c.as_str().and_then(|s| s.parse::<u32>().ok()) == Some(card)
            })
        };
        if o.get("type")?.as_str()? != "PipeWire:Interface:Device" || !same("alsa.card") {
            return None;
        }
        let id = u32::try_from(o.get("id")?.as_u64()?).ok()?;
        let current = o
            .pointer("/info/params/Profile/0/index")
            .and_then(Value::as_i64)
            .or_else(|| o.pointer("/params/Profile/0/index").and_then(Value::as_i64))?;
        let off = o
            .pointer("/params/EnumProfile")?
            .as_array()?
            .iter()
            .find(|p| p.get("name").and_then(Value::as_str) == Some("off"))?
            .get("index")?
            .as_i64()?;
        Some(CardState { id, current, off })
    })
}

/// Switches the card's profile off for this session through `pw-cli`, and back.
pub struct PipeWireRelease<R: Runner> {
    runner: R,
    held: Option<CardState>,
}

impl<R: Runner> PipeWireRelease<R> {
    pub fn new(runner: R) -> Self {
        PipeWireRelease { runner, held: None }
    }

    fn set_profile(&mut self, id: u32, index: i64) -> Result<(), String> {
        // `save: false`: the change is for now, and WirePlumber does not write it down.
        let value = format!("{{ index: {index}, save: false }}");
        self.runner
            .run("pw-cli", &["set-param", &id.to_string(), "Profile", &value])
            .map(|_| ())
    }
}

impl Default for PipeWireRelease<ProcessRunner> {
    fn default() -> Self {
        PipeWireRelease::new(ProcessRunner)
    }
}

impl<R: Runner> Release for PipeWireRelease<R> {
    fn release(&mut self, card: u32) -> Result<(), String> {
        if self.held.is_some() {
            return Ok(());
        }
        let dump = self.runner.run("pw-dump", &[])?;
        let state = find_card(&dump, card).ok_or_else(|| format!("PipeWire does not manage card {card}"))?;
        if state.current == state.off {
            return Ok(()); // already off: someone else's doing, and not ours to put back
        }
        self.set_profile(state.id, state.off)?;
        self.held = Some(state);
        Ok(())
    }

    fn restore(&mut self) {
        if let Some(s) = self.held.take() {
            let _ = self.set_profile(s.id, s.current);
        }
    }
}

impl<R: Runner> Drop for PipeWireRelease<R> {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real runner against a child that prints more than a pipe buffer holds (what `pw-dump` does).
    #[cfg(unix)]
    #[test]
    fn the_process_runner_collects_output_larger_than_a_pipe_buffer() {
        let t = Instant::now();
        let out = ProcessRunner
            .run("sh", &["-c", "yes x | head -c 300000"])
            .expect("a child that prints 300 KB and exits is a success");
        assert_eq!(out.len(), 300_000);
        assert!(
            t.elapsed() < Duration::from_secs(4),
            "it must not wait out the 5 s timeout"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_process_runner_gives_up_on_a_child_that_never_answers() {
        let err = ProcessRunner.run("sleep", &["30"]).unwrap_err();
        assert!(err.contains("did not answer"), "{err}");
    }
    use std::sync::{Arc, Mutex};

    const DUMP: &str = r#"[
      {"id": 40, "type": "PipeWire:Interface:Node", "info": {"props": {"alsa.card": 2}}},
      {"id": 51, "type": "PipeWire:Interface:Device",
       "info": {"props": {"alsa.card": 2, "device.name": "alsa_card.usb-DAC"}},
       "params": {"Profile": [{"index": 1, "name": "pro-audio"}],
                  "EnumProfile": [{"index": 0, "name": "off"}, {"index": 1, "name": "pro-audio"}]}},
      {"id": 52, "type": "PipeWire:Interface:Device",
       "info": {"props": {"alsa.card": "0"}},
       "params": {"Profile": [{"index": 0, "name": "off"}],
                  "EnumProfile": [{"index": 0, "name": "off"}, {"index": 3, "name": "analog"}]}}
    ]"#;

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<Vec<String>>>);

    impl Runner for Fake {
        fn run(&mut self, program: &str, args: &[&str]) -> Result<String, String> {
            self.0.lock().unwrap().push(format!("{program} {}", args.join(" ")));
            if program == "pw-dump" {
                Ok(DUMP.into())
            } else {
                Ok(String::new())
            }
        }
    }

    #[test]
    fn the_card_is_found_by_number_whether_pipewire_writes_it_as_a_number_or_a_string() {
        assert_eq!(
            find_card(DUMP, 2),
            Some(CardState {
                id: 51,
                current: 1,
                off: 0
            })
        );
        assert_eq!(
            find_card(DUMP, 0),
            Some(CardState {
                id: 52,
                current: 0,
                off: 0
            })
        );
        assert_eq!(find_card(DUMP, 9), None);
        assert_eq!(find_card("not json", 2), None);
    }

    #[test]
    fn a_release_switches_the_profile_off_unsaved_and_restore_puts_it_back() {
        let fake = Fake::default();
        let log = fake.0.clone();
        let mut r = PipeWireRelease::new(fake);
        r.release(2).unwrap();
        r.restore();
        r.restore(); // a second one does nothing
        let log = log.lock().unwrap().clone();
        assert_eq!(
            log,
            [
                "pw-dump ",
                "pw-cli set-param 51 Profile { index: 0, save: false }",
                "pw-cli set-param 51 Profile { index: 1, save: false }",
            ]
        );
    }

    #[test]
    fn a_card_already_off_is_left_alone_and_an_unknown_card_is_an_error() {
        let fake = Fake::default();
        let log = fake.0.clone();
        let mut r = PipeWireRelease::new(fake);
        r.release(0).unwrap();
        r.restore();
        assert_eq!(log.lock().unwrap().len(), 1, "only the dump");
        assert!(r.release(9).is_err());
    }

    #[test]
    fn dropping_the_release_restores_the_card() {
        let fake = Fake::default();
        let log = fake.0.clone();
        {
            let mut r = PipeWireRelease::new(fake);
            r.release(2).unwrap();
        }
        assert!(log.lock().unwrap().last().unwrap().contains("index: 1"));
    }

    #[test]
    fn no_release_is_always_an_error() {
        assert!(NoRelease.release(0).is_err());
    }
}
