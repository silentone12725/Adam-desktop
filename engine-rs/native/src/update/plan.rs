//! The updater's decisions, with nothing read or written: which build ranks above which, when a scheduled run is due,
//! and when Adam has been idle long enough.

use serde::{Deserialize, Serialize};
use time::{Date, Duration, PrimitiveDateTime, Time};

/// How long everything must have been quiet before an install.
pub const IDLE_SECS: i64 = 5 * 60;
/// A longer gap between two looks means the computer slept: the quiet time starts again.
const GAP_SECS: i64 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    // The order matters: a stable build ranks above a nightly of the same version.
    Nightly,
    Stable,
}

impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Channel::Nightly => "nightly",
            Channel::Stable => "stable",
        }
    }

    pub fn from_name(s: &str) -> Option<Channel> {
        match s {
            "nightly" => Some(Channel::Nightly),
            "stable" => Some(Channel::Stable),
            _ => None,
        }
    }
}

/// A build's place in the order: version, then stable above nightly, then the build number. Fields compare in turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stamp {
    pub version: [u64; 3],
    pub channel: Channel,
    pub build: u64,
}

impl Stamp {
    pub fn new(version: &str, channel: Channel, build: u64) -> Option<Stamp> {
        let mut parts = version.split('.').map(|p| p.parse::<u64>().ok());
        let v = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(Stamp {
            version: v,
            channel,
            build,
        })
    }

    /// The build this program is.
    pub fn current() -> Stamp {
        let channel = Channel::from_name(env!("ADAM_BUILD_CHANNEL")).unwrap_or(Channel::Nightly);
        let build = env!("ADAM_BUILD_NUMBER").parse().unwrap_or(0);
        Stamp::new(env!("CARGO_PKG_VERSION"), channel, build).unwrap_or(Stamp {
            version: [0; 3],
            channel,
            build,
        })
    }

    /// The name a build is remembered by.
    pub fn key(&self) -> String {
        let [a, b, c] = self.version;
        format!("{a}.{b}.{c} {} {}", self.channel.name(), self.build)
    }
}

/// When scheduled runs happen, in local wall-clock time. `day` counts from Monday (0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schedule {
    pub weekly: bool,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}

impl Schedule {
    fn on(&self, date: Date) -> PrimitiveDateTime {
        let time = Time::from_hms(self.hour.min(23), self.minute.min(59), 0).unwrap_or(Time::MIDNIGHT);
        PrimitiveDateTime::new(date, time)
    }

    fn runs_on(&self, date: Date) -> bool {
        !self.weekly || date.weekday().number_days_from_monday() == self.day % 7
    }

    /// The latest scheduled moment at or before `now`.
    ///
    /// Comparing wall-clock times is what settles daylight saving: a time skipped by the clock is passed as soon as the
    /// clock shows a later one, and a repeated time is one date, handled once.
    pub fn latest(&self, now: PrimitiveDateTime) -> PrimitiveDateTime {
        let mut date = now.date();
        loop {
            if self.runs_on(date) && self.on(date) <= now {
                return self.on(date);
            }
            let Some(before) = date.previous_day() else { return now };
            date = before;
        }
    }

    /// The first scheduled moment after `now`.
    pub fn next(&self, now: PrimitiveDateTime) -> PrimitiveDateTime {
        let mut date = now.date();
        loop {
            if self.runs_on(date) && self.on(date) > now {
                return self.on(date);
            }
            let Some(after) = date.next_day() else {
                return now + Duration::days(1);
            };
            date = after;
        }
    }

    /// The date of the run that is owed now: the latest one, unless it was handled or lies before the schedule was set.
    /// Any number of missed runs is this one.
    pub fn due(&self, now: PrimitiveDateTime, handled: Option<Date>, since: PrimitiveDateTime) -> Option<Date> {
        let at = self.latest(now);
        (at > since && handled.is_none_or(|h| at.date() > h)).then_some(at.date())
    }
}

/// `YYYY-MM-DD HH:MM`, the form local times are saved in.
pub fn write_time(t: PrimitiveDateTime) -> String {
    format!("{} {:02}:{:02}", write_date(t.date()), t.hour(), t.minute())
}

pub fn write_date(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

pub fn read_date(s: &str) -> Option<Date> {
    let mut p = s.split('-');
    let (y, m, d) = (
        p.next()?.parse().ok()?,
        p.next()?.parse::<u8>().ok()?,
        p.next()?.parse().ok()?,
    );
    Date::from_calendar_date(y, time::Month::try_from(m).ok()?, d).ok()
}

pub fn read_time(s: &str) -> Option<PrimitiveDateTime> {
    let (date, clock) = s.split_once(' ')?;
    let (h, m) = clock.split_once(':')?;
    Some(PrimitiveDateTime::new(
        read_date(date)?,
        Time::from_hms(h.parse().ok()?, m.parse().ok()?, 0).ok()?,
    ))
}

/// How long everything has been quiet.
#[derive(Default)]
pub struct Idle {
    since: Option<i64>,
    seen: i64,
}

impl Idle {
    /// Looked at every few seconds with the current second, whether nothing is going on, and when the mouse or keyboard
    /// was last used. True once that has held for [`IDLE_SECS`].
    pub fn look(&mut self, now: i64, quiet: bool, last_input: i64) -> bool {
        if now - self.seen > GAP_SECS || now < self.seen {
            self.since = None;
        }
        self.seen = now;
        if !quiet {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        now - since.max(last_input) >= IDLE_SECS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> PrimitiveDateTime {
        read_time(s).unwrap()
    }

    fn day(s: &str) -> Date {
        read_date(s).unwrap()
    }

    const DAILY: Schedule = Schedule {
        weekly: false,
        day: 0,
        hour: 3,
        minute: 0,
    };

    #[test]
    fn builds_rank_by_version_then_channel_then_number() {
        let s = |v, c, b| Stamp::new(v, c, b).unwrap();
        use Channel::{Nightly, Stable};
        assert!(s("0.2.1", Nightly, 2) > s("0.2.0", Nightly, 9));
        assert!(s("1.7.0", Stable, 3) > s("1.7.0", Nightly, 8));
        assert!(s("1.7.1", Nightly, 9) > s("1.7.0", Stable, 3));
        assert!(s("0.10.0", Nightly, 1) > s("0.9.0", Nightly, 2));
        assert!(s("0.2.0", Nightly, 3) > s("0.2.0", Nightly, 2));
        assert_eq!(s("0.2.0", Nightly, 3), s("0.2.0", Nightly, 3));
        assert_eq!(s("0.2.0", Nightly, 3).key(), "0.2.0 nightly 3");
        for bad in ["1.7", "1.7.0.1", "v1.7.0", ""] {
            assert!(Stamp::new(bad, Stable, 1).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_run_is_due_once_per_date_and_missed_runs_become_one() {
        let since = at("2027-01-01 00:00");
        assert_eq!(DAILY.due(at("2027-01-01 02:59"), None, since), None);
        assert_eq!(DAILY.due(at("2027-01-01 03:00"), None, since), Some(day("2027-01-01")));
        assert_eq!(DAILY.due(at("2027-01-01 23:00"), Some(day("2027-01-01")), since), None);
        // Asleep for a week: one run, for the latest date.
        assert_eq!(
            DAILY.due(at("2027-01-08 12:00"), Some(day("2027-01-01")), since),
            Some(day("2027-01-08"))
        );
        // The clock set back, or a timezone behind: a handled date never comes again.
        assert_eq!(DAILY.due(at("2027-01-07 04:00"), Some(day("2027-01-08")), since), None);
    }

    #[test]
    fn setting_the_schedule_counts_from_the_next_time() {
        let since = at("2027-01-01 10:00");
        assert_eq!(DAILY.due(at("2027-01-01 10:01"), None, since), None);
        assert_eq!(DAILY.due(at("2027-01-02 03:00"), None, since), Some(day("2027-01-02")));
    }

    #[test]
    fn a_skipped_or_repeated_hour_runs_once() {
        let s = Schedule {
            hour: 2,
            minute: 30,
            ..DAILY
        };
        let since = at("2027-03-27 12:00");
        // The clock went from 02:00 to 03:00: the first look after it finds the run owed.
        assert_eq!(
            s.due(at("2027-03-28 03:00"), Some(day("2027-03-27")), since),
            Some(day("2027-03-28"))
        );
        // The clock went back and shows 02:30 again.
        assert_eq!(s.due(at("2027-03-28 02:30"), Some(day("2027-03-28")), since), None);
    }

    #[test]
    fn weekly_runs_on_its_day() {
        // 2027-01-03 is a Sunday.
        let s = Schedule {
            weekly: true,
            day: 6,
            ..DAILY
        };
        assert_eq!(s.latest(at("2027-01-09 12:00")), at("2027-01-03 03:00"));
        assert_eq!(s.next(at("2027-01-03 03:00")), at("2027-01-10 03:00"));
        assert_eq!(s.next(at("2027-01-03 02:00")), at("2027-01-03 03:00"));
        assert_eq!(DAILY.next(at("2027-12-31 04:00")), at("2028-01-01 03:00"));
    }

    #[test]
    fn times_read_back_as_written() {
        assert_eq!(write_time(at("2027-01-03 03:05")), "2027-01-03 03:05");
        for bad in ["", "2027-13-01 00:00", "2027-01-01", "2027-01-01 25:00"] {
            assert!(read_time(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn idle_needs_five_quiet_minutes() {
        let mut idle = Idle::default();
        let run = |idle: &mut Idle, from: i64, to: i64, quiet: bool, input: i64| {
            (from..=to)
                .step_by(30)
                .map(|t| idle.look(t, quiet, input))
                .last()
                .unwrap()
        };
        assert!(!run(&mut idle, 1000, 1270, true, 0));
        assert!(run(&mut idle, 1300, 1300, true, 0));
        // Something played: the five minutes start again.
        assert!(!run(&mut idle, 1330, 1330, false, 0));
        assert!(!run(&mut idle, 1360, 1630, true, 0));
        assert!(run(&mut idle, 1660, 1660, true, 0));
        // The mouse moved.
        assert!(!run(&mut idle, 1690, 1690, true, 1690));
        assert!(run(&mut idle, 1720, 1990, true, 1690));
        // The computer slept.
        assert!(!idle.look(9000, true, 1690));
        assert!(run(&mut idle, 9030, 9300, true, 1690));
    }
}
