//! Freeing a card PipeWire holds (decision D3), for this process's session only.
//!
//! The card's profile is switched to "off" through PipeWire's own client interface (`pw-cli`, a PipeWire client), with
//! `save: false` so WirePlumber does not remember it, and put back by [`Release::restore`], which the engine calls on its way
//! out. No configuration file is written. If PipeWire refuses, the card stays busy and the caller reports
//! [`SinkError::Busy`](bad_apple_sink::SinkError): nothing here retries.
//!
//! A process killed outright never restores, so a note of the profile to return to lies in `$XDG_RUNTIME_DIR` while a card is
//! held, and [`restore_orphaned`] acts on it at the next start.

use std::path::{Path, PathBuf};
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
#[derive(Debug, Default, Clone)]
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
        // Read as it is written: an answer larger than the pipe holds would otherwise never finish.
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
                    let out = reader.and_then(|r| r.join().ok()).unwrap_or_default();
                    return if status.success() {
                        Ok(out)
                    } else {
                        Err(format!("{program} failed: {status}"))
                    };
                }
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait(); // or it stays a zombie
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
        // `pw-dump` puts the parameters under `info`.
        let params = o.pointer("/info/params")?;
        let current = params.pointer("/Profile/0/index").and_then(Value::as_i64)?;
        let off = params
            .get("EnumProfile")?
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
    /// The note of what is held, for [`restore_orphaned`]; none without a runtime folder.
    note: Option<PathBuf>,
}

impl<R: Runner> PipeWireRelease<R> {
    pub fn new(runner: R) -> Self {
        PipeWireRelease {
            runner,
            held: None,
            note: None,
        }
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
        let mut r = PipeWireRelease::new(ProcessRunner);
        r.note = runtime_dir().map(|d| d.join(format!("{NOTE}{}", std::process::id())));
        r
    }
}

const NOTE: &str = "adam-released-card-";

fn runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
}

/// Gives back the cards that processes which no longer run were holding. Nothing is run when there is no note.
pub fn restore_orphaned() {
    if let Some(dir) = runtime_dir() {
        restore_orphaned_in(&dir, &mut ProcessRunner, |pid| {
            Path::new(&format!("/proc/{pid}")).exists()
        });
    }
}

fn restore_orphaned_in<R: Runner + Clone>(dir: &Path, runner: &mut R, alive: impl Fn(u32) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = name
            .to_str()
            .and_then(|n| n.strip_prefix(NOTE))
            .and_then(|p| p.parse().ok());
        if !pid.is_some_and(|p| !alive(p)) {
            continue;
        }
        let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
        let mut words = text.split_whitespace();
        let card = words.next().and_then(|w| w.parse().ok());
        let profile = words.next().and_then(|w| w.parse().ok());
        if let (Some(card), Some(profile)) = (card, profile) {
            // Only a card still off is put back: otherwise someone has chosen a profile since.
            let state = runner.run("pw-dump", &[]).ok().and_then(|d| find_card(&d, card));
            if let Some(s) = state.filter(|s| s.current == s.off) {
                let _ = PipeWireRelease::new(runner.clone()).set_profile(s.id, profile);
            }
        }
        let _ = std::fs::remove_file(entry.path());
    }
}

impl<R: Runner> PipeWireRelease<R> {
    fn forget_note(&self) {
        if let Some(note) = &self.note {
            let _ = std::fs::remove_file(note);
        }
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
        // Written first: a kill right after the switch must still find it.
        if let Some(note) = &self.note {
            let _ = std::fs::write(note, format!("{card} {}", state.current));
        }
        if let Err(e) = self.set_profile(state.id, state.off) {
            self.forget_note();
            return Err(e);
        }
        self.held = Some(state);
        Ok(())
    }

    fn restore(&mut self) {
        if let Some(s) = self.held.take() {
            let _ = self.set_profile(s.id, s.current);
            self.forget_note();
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
    use std::sync::{Arc, Mutex};

    const DUMP: &str = r#"[
      {"id": 40, "type": "PipeWire:Interface:Node", "info": {"props": {"alsa.card": 2}}},
      {"id": 51, "type": "PipeWire:Interface:Device",
       "info": {"props": {"alsa.card": 2, "device.name": "alsa_card.usb-DAC"},
                "params": {"Profile": [{"index": 1, "name": "pro-audio"}],
                           "EnumProfile": [{"index": 0, "name": "off"}, {"index": 1, "name": "pro-audio"}]}}},
      {"id": 52, "type": "PipeWire:Interface:Device",
       "info": {"props": {"alsa.card": "0"},
                "params": {"Profile": [{"index": 0, "name": "off"}],
                           "EnumProfile": [{"index": 0, "name": "off"}, {"index": 3, "name": "analog"}]}}}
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

    #[test]
    fn a_card_left_off_by_a_dead_process_is_given_back_at_the_next_start() {
        let dir = std::env::temp_dir().join(format!("adam-orphan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let held = |pid: u32| dir.join(format!("{NOTE}{pid}"));
        // Card 0 is off in the dump, card 2 is not; process 7 still runs.
        std::fs::write(held(5), "0 3").unwrap();
        std::fs::write(held(6), "2 0").unwrap();
        std::fs::write(held(7), "0 3").unwrap();
        let mut fake = Fake::default();
        restore_orphaned_in(&dir, &mut fake, |pid| pid == 7);
        let sets: Vec<String> = fake
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with("pw-cli"))
            .cloned()
            .collect();
        assert_eq!(sets, ["pw-cli set-param 52 Profile { index: 3, save: false }"]);
        assert!(!held(5).exists() && !held(6).exists() && held(7).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
