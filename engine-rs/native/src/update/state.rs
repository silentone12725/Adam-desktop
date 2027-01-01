//! The one update job and what follows it. A check, a download and a ready update are all here, whoever asked; the
//! caller does the work it is told to and reports back. Nothing is read or written.

use std::path::PathBuf;

use time::PrimitiveDateTime;

use super::feed::Release;
use super::plan::{Channel, Stamp};

/// Who asked for a check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// The check at start and once a day.
    Auto,
    /// The Check button or the tray.
    Check,
    Scheduled,
    /// "Update now".
    Now,
}

/// Work for the caller.
#[derive(Debug, PartialEq)]
pub enum Do {
    Check,
    Download(Release),
    StopDownload,
    Delete(PathBuf),
    /// Say that a new version is available.
    Announce(Release),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Asked {
    scheduled: bool,
    /// "Update now".
    now: bool,
    /// Someone is waiting to be told how it went.
    shown: bool,
}

#[derive(Debug, PartialEq)]
enum Job {
    Checking(Asked),
    Downloading { release: Release, done: u64, asked: Asked },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ready {
    pub release: Release,
    pub file: PathBuf,
    /// A scheduled time has come for it, so it may be installed when Adam is idle.
    pub due: bool,
}

/// What the Status row and the banner say.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    NotChecked,
    Checking,
    UpToDate,
    /// Stable has no release of this app yet.
    NoRelease,
    Available {
        lower: bool,
    },
    /// With the schedule on and nothing downloaded.
    AtSchedule(PrimitiveDateTime),
    Downloading {
        done: u64,
        total: u64,
    },
    ReadyLower,
    Ready,
    Postponed(PrimitiveDateTime),
    InstallsAfter(PrimitiveDateTime),
    Waiting,
    Countdown(u64),
    Failed(String),
}

pub struct Machine {
    pub current: Stamp,
    /// The channel chosen in Settings.
    pub channel: Channel,
    /// This copy can replace itself: nothing is downloaded otherwise.
    pub installable: bool,
    job: Option<Job>,
    /// The release on offer.
    pub found: Option<Release>,
    pub ready: Option<Ready>,
    pub error: Option<String>,
    checked: bool,
    /// Builds, by [`Stamp::key`]: dismissed with Later, already announced, and one whose install failed.
    pub later: Option<String>,
    pub announced: Option<String>,
    pub failed_install: Option<String>,
    /// "Not now": no install before this.
    pub postponed: Option<PrimitiveDateTime>,
}

impl Machine {
    pub fn new(current: Stamp, channel: Channel) -> Machine {
        Machine {
            current,
            channel,
            installable: true,
            job: None,
            found: None,
            ready: None,
            error: None,
            checked: false,
            later: None,
            announced: None,
            failed_install: None,
            postponed: None,
        }
    }

    pub fn lower(&self, r: &Release) -> bool {
        r.stamp().is_some_and(|s| s < self.current)
    }

    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn downloading(&self) -> bool {
        matches!(self.job, Some(Job::Downloading { .. }))
    }

    pub fn check(&mut self, by: By) -> Vec<Do> {
        let asked = Asked {
            scheduled: by == By::Scheduled,
            now: by == By::Now,
            shown: matches!(by, By::Check | By::Now),
        };
        if by == By::Now {
            self.postponed = None;
        }
        // The scheduled time makes what is already downloaded installable, whatever the check then says.
        if by == By::Scheduled
            && let Some(r) = &mut self.ready
        {
            r.due = true;
        }
        match &mut self.job {
            Some(Job::Checking(a) | Job::Downloading { asked: a, .. }) => {
                a.scheduled |= asked.scheduled;
                a.now |= asked.now;
                a.shown |= asked.shown;
                Vec::new()
            }
            None => {
                self.job = Some(Job::Checking(asked));
                if asked.shown {
                    self.error = None;
                }
                vec![Do::Check]
            }
        }
    }

    pub fn checked(&mut self, result: Result<Option<Release>, String>, notify: bool) -> Vec<Do> {
        let Some(Job::Checking(asked)) = self.job else {
            return Vec::new();
        };
        self.job = None;
        let found = match result {
            Ok(found) => found,
            Err(e) => {
                if asked.shown {
                    self.error = Some(e);
                }
                return Vec::new();
            }
        };
        self.checked = true;
        self.error = None;
        // A newer build; or, going from nightly to Stable, the older stable one.
        let offered = found.filter(|r| {
            r.stamp().is_some_and(|s| {
                s > self.current
                    || (self.channel == Channel::Stable
                        && self.current.channel == Channel::Nightly
                        && s != self.current
                        && s.channel == Channel::Stable)
            })
        });
        self.found = offered;
        let Some(release) = self.found.clone() else {
            return Vec::new();
        };
        let key = release.stamp().map(|s| s.key());
        let mut out = Vec::new();
        if notify && !asked.shown && self.later != key && self.announced != key {
            self.announced.clone_from(&key);
            out.push(Do::Announce(release.clone()));
        }
        // The schedule never fetches an older build, nor one whose install failed.
        let scheduled = asked.scheduled && !self.lower(&release) && self.failed_install != key;
        if self.installable
            && (asked.now || scheduled)
            && self.ready.as_ref().is_none_or(|r| r.release.stamp() != release.stamp())
        {
            self.job = Some(Job::Downloading {
                release: release.clone(),
                done: 0,
                asked,
            });
            out.push(Do::Download(release));
        }
        out
    }

    pub fn progress(&mut self, bytes: u64) {
        if let Some(Job::Downloading { done, .. }) = &mut self.job {
            *done = bytes;
        }
    }

    pub fn downloaded(&mut self, result: Result<PathBuf, String>) -> Vec<Do> {
        let Some(Job::Downloading { .. }) = self.job else {
            // Stopped meanwhile: the file is not wanted.
            return result.ok().map(Do::Delete).into_iter().collect();
        };
        let Some(Job::Downloading { release, asked, .. }) = self.job.take() else {
            return Vec::new();
        };
        match result {
            Ok(file) => {
                let old = self.ready.replace(Ready {
                    release,
                    file: file.clone(),
                    due: asked.scheduled,
                });
                old.filter(|o| o.file != file)
                    .map(|o| Do::Delete(o.file))
                    .into_iter()
                    .collect()
            }
            Err(e) => {
                self.error = Some(e);
                Vec::new()
            }
        }
    }

    /// Cancel, on a download.
    pub fn cancel(&mut self) -> Vec<Do> {
        if !self.downloading() {
            return Vec::new();
        }
        self.job = None;
        vec![Do::StopDownload]
    }

    pub fn discard(&mut self) -> Vec<Do> {
        self.ready.take().map(|r| Do::Delete(r.file)).into_iter().collect()
    }

    pub fn set_channel(&mut self, channel: Channel) -> Vec<Do> {
        if channel == self.channel {
            return Vec::new();
        }
        self.channel = channel;
        let mut out = self.cancel();
        self.job = None;
        out.extend(self.discard());
        self.found = None;
        self.error = None;
        self.checked = false;
        out
    }

    pub fn schedule_off(&mut self) {
        match &mut self.job {
            // A running check shows its result but starts nothing for the schedule; "Update now" still downloads.
            Some(Job::Checking(a) | Job::Downloading { asked: a, .. }) => a.scheduled = false,
            None => {}
        }
        if let Some(r) = &mut self.ready {
            r.due = false;
        }
    }

    /// The schedule was turned on or changed: "Not now" meant the old one.
    pub fn schedule_changed(&mut self) {
        self.postponed = None;
    }

    pub fn dismiss(&mut self) {
        self.later = self.offer().and_then(|r| r.stamp()).map(|s| s.key());
    }

    /// What there is to tell about: the downloaded release, else the one found.
    pub fn offer(&self) -> Option<&Release> {
        self.ready.as_ref().map(|r| &r.release).or(self.found.as_ref())
    }

    /// Dismissed with Later.
    pub fn dismissed(&self) -> bool {
        self.offer()
            .and_then(|r| r.stamp())
            .is_some_and(|s| self.later == Some(s.key()))
    }

    /// The ready update may be installed without being asked, once Adam is idle.
    pub fn may_install(&self, schedule_on: bool, now: PrimitiveDateTime) -> bool {
        let Some(r) = &self.ready else { return false };
        let stamp = r.release.stamp();
        schedule_on
            && r.due
            && self.job.is_none()
            && stamp.is_some_and(|s| s > self.current && self.failed_install != Some(s.key()))
            && self.postponed.is_none_or(|until| now >= until)
    }

    /// `next` is the next scheduled time when the schedule is on.
    pub fn status(&self, next: Option<PrimitiveDateTime>, now: PrimitiveDateTime, countdown: Option<u64>) -> Status {
        match &self.job {
            Some(Job::Downloading { release, done, .. }) => {
                let total = release.files.values().next().map_or(0, |p| p.size);
                return Status::Downloading { done: *done, total };
            }
            Some(Job::Checking(_)) => return Status::Checking,
            None => {}
        }
        if let Some(left) = countdown {
            return Status::Countdown(left);
        }
        if let Some(e) = &self.error {
            return Status::Failed(e.clone());
        }
        if let Some(r) = &self.ready {
            // The first that applies.
            if self.lower(&r.release) {
                return Status::ReadyLower;
            }
            let Some(next) = next else { return Status::Ready };
            if let Some(until) = self.postponed.filter(|u| now < *u) {
                return Status::Postponed(until);
            }
            if self.failed_install == r.release.stamp().map(|s| s.key()) {
                return Status::Ready;
            }
            return if r.due {
                Status::Waiting
            } else {
                Status::InstallsAfter(next)
            };
        }
        match &self.found {
            Some(r) => match next {
                Some(next) if !self.lower(r) && self.failed_install != r.stamp().map(|s| s.key()) => {
                    Status::AtSchedule(next)
                }
                _ => Status::Available { lower: self.lower(r) },
            },
            None if !self.checked => Status::NotChecked,
            None if self.channel == Channel::Stable && self.current.channel == Channel::Nightly => Status::NoRelease,
            None => Status::UpToDate,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::update::plan::read_time;

    fn release(version: &str, channel: Channel, build: u64) -> Release {
        Release {
            channel,
            version: version.into(),
            build,
            date: String::new(),
            commit: String::new(),
            files: BTreeMap::new(),
            notes: String::new(),
        }
    }

    fn newer() -> Release {
        release("0.2.1", Channel::Nightly, 2)
    }

    fn machine() -> Machine {
        Machine::new(Stamp::new("0.2.0", Channel::Nightly, 1).unwrap(), Channel::Nightly)
    }

    fn at(s: &str) -> PrimitiveDateTime {
        read_time(s).unwrap()
    }

    /// A machine with `newer` downloaded by `by`.
    fn ready(by: By) -> Machine {
        let mut m = machine();
        assert_eq!(m.check(by), vec![Do::Check]);
        let out = m.checked(Ok(Some(newer())), false);
        assert!(out.contains(&Do::Download(newer())), "{out:?}");
        m.downloaded(Ok("f".into()));
        m
    }

    #[test]
    fn only_a_newer_build_is_offered() {
        for (r, offered) in [
            (newer(), true),
            (release("0.2.0", Channel::Nightly, 1), false),
            (release("0.1.0", Channel::Nightly, 9), false),
        ] {
            let mut m = machine();
            m.check(By::Check);
            m.checked(Ok(Some(r)), true);
            assert_eq!(m.found.is_some(), offered);
        }
    }

    #[test]
    fn requests_join_the_job_that_is_running() {
        let mut m = machine();
        assert_eq!(m.check(By::Auto), vec![Do::Check]);
        assert!(m.check(By::Check).is_empty() && m.check(By::Now).is_empty());
        // Update now joined, so the automatic check goes on to download.
        assert_eq!(m.checked(Ok(Some(newer())), true), vec![Do::Download(newer())]);
        assert!(m.check(By::Scheduled).is_empty());
        m.downloaded(Ok("f".into()));
        assert!(m.ready.as_ref().unwrap().due);
    }

    #[test]
    fn announcing_happens_once_and_not_after_later() {
        let mut m = machine();
        m.check(By::Auto);
        assert_eq!(m.checked(Ok(Some(newer())), true), vec![Do::Announce(newer())]);
        m.check(By::Auto);
        assert!(m.checked(Ok(Some(newer())), true).is_empty());
        m.dismiss();
        assert!(m.dismissed());
        m.check(By::Auto);
        let next = release("0.2.2", Channel::Nightly, 3);
        assert_eq!(m.checked(Ok(Some(next.clone())), true), vec![Do::Announce(next)]);
        assert!(!m.dismissed(), "a newer build is told about again");
        let mut quiet = machine();
        quiet.check(By::Auto);
        assert!(quiet.checked(Ok(Some(newer())), false).is_empty());
    }

    #[test]
    fn a_failed_check_is_only_shown_to_who_asked() {
        let mut m = machine();
        m.check(By::Auto);
        m.checked(Err("offline".into()), true);
        assert_eq!(m.error, None);
        m.check(By::Check);
        m.checked(Err("offline".into()), true);
        assert_eq!(
            m.status(None, at("2027-01-01 00:00"), None),
            Status::Failed("offline".into())
        );
    }

    #[test]
    fn the_schedule_turned_off_stops_its_own_download_but_not_update_now() {
        for (join, downloads) in [(By::Check, false), (By::Now, true)] {
            let mut m = machine();
            m.check(By::Scheduled);
            m.check(join);
            m.schedule_off();
            let out = m.checked(Ok(Some(newer())), true);
            assert_eq!(out.contains(&Do::Download(newer())), downloads, "{join:?}");
            assert!(m.found.is_some(), "the result is still shown");
        }
        // Mid-download it carries on, and waits to be asked.
        let mut m = machine();
        m.check(By::Scheduled);
        m.checked(Ok(Some(newer())), false);
        m.schedule_off();
        m.downloaded(Ok("f".into()));
        assert!(!m.ready.as_ref().unwrap().due);
    }

    #[test]
    fn installing_unasked_needs_a_scheduled_time_and_a_newer_build() {
        let now = at("2027-01-01 04:00");
        let m = ready(By::Scheduled);
        assert!(m.may_install(true, now));
        assert!(!m.may_install(false, now));
        // Downloaded by hand: only from the next scheduled time.
        let mut m = ready(By::Now);
        assert!(!m.may_install(true, now));
        assert_eq!(
            m.status(Some(at("2027-01-02 03:00")), now, None),
            Status::InstallsAfter(at("2027-01-02 03:00"))
        );
        m.check(By::Scheduled);
        m.checked(Ok(Some(newer())), false);
        assert!(m.may_install(true, now));
        // "Not now".
        m.postponed = Some(at("2027-01-02 03:00"));
        assert!(!m.may_install(true, now));
        assert!(m.may_install(true, at("2027-01-02 03:00")));
        // A failed install is not tried again, across a restart too (the key is what is saved).
        let mut m = ready(By::Scheduled);
        m.failed_install = newer().stamp().map(|s| s.key());
        assert!(!m.may_install(true, now));
        m.discard();
        m.check(By::Scheduled);
        assert!(m.checked(Ok(Some(newer())), false).is_empty());
        m.check(By::Now);
        assert_eq!(m.checked(Ok(Some(newer())), false), vec![Do::Download(newer())]);
    }

    #[test]
    fn an_older_stable_build_is_shown_and_only_installed_by_hand() {
        let stable = release("0.1.5", Channel::Stable, 1);
        let mut m = machine();
        m.set_channel(Channel::Stable);
        m.check(By::Scheduled);
        assert!(
            m.checked(Ok(Some(stable.clone())), false).is_empty(),
            "the schedule does not fetch it"
        );
        assert_eq!(
            m.status(Some(at("2027-01-02 03:00")), at("2027-01-01 00:00"), None),
            Status::Available { lower: true }
        );
        m.check(By::Now);
        assert_eq!(m.checked(Ok(Some(stable.clone())), false), vec![Do::Download(stable)]);
        m.downloaded(Ok("f".into()));
        m.check(By::Scheduled);
        assert!(
            m.checked(Ok(Some(release("0.1.5", Channel::Stable, 1))), false)
                .is_empty()
        );
        assert!(!m.may_install(true, at("2027-01-01 00:00")));
        assert_eq!(m.status(None, at("2027-01-01 00:00"), None), Status::ReadyLower);
        // No stable release of this app yet.
        let mut m = machine();
        m.set_channel(Channel::Stable);
        m.check(By::Check);
        m.checked(Ok(None), true);
        assert_eq!(m.status(None, at("2027-01-01 00:00"), None), Status::NoRelease);
    }

    #[test]
    fn cancel_discard_and_a_channel_change_clean_up() {
        let mut m = machine();
        m.check(By::Now);
        m.checked(Ok(Some(newer())), false);
        assert_eq!(m.cancel(), vec![Do::StopDownload]);
        // The download that finishes anyway is deleted.
        assert_eq!(m.downloaded(Ok("f".into())), vec![Do::Delete("f".into())]);
        let mut m = ready(By::Now);
        assert_eq!(m.discard(), vec![Do::Delete("f".into())]);
        let mut m = ready(By::Scheduled);
        assert_eq!(m.set_channel(Channel::Stable), vec![Do::Delete("f".into())]);
        assert!(m.ready.is_none() && m.found.is_none());
        let mut m = machine();
        m.check(By::Scheduled);
        m.set_channel(Channel::Stable);
        assert!(!m.busy() && m.checked(Ok(Some(newer())), false).is_empty());
    }

    #[test]
    fn a_failed_download_is_retried_by_the_next_scheduled_run() {
        let mut m = machine();
        m.check(By::Scheduled);
        m.checked(Ok(Some(newer())), false);
        m.downloaded(Err("cut off".into()));
        assert!(m.ready.is_none());
        m.check(By::Scheduled);
        assert_eq!(m.checked(Ok(Some(newer())), false), vec![Do::Download(newer())]);
    }
}
