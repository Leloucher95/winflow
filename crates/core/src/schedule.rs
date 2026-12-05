//! Schedule math and idle tracking. Pure: no I/O, no clock reads.

use crate::model::{Day, Trigger};
use chrono::{
    DateTime, Datelike, Duration, Local, LocalResult, NaiveDate, NaiveTime, TimeZone, Utc, Weekday,
};

/// How late a missed occurrence may still be run (e.g. after wake-up).
pub const MISSED_TOLERANCE: std::time::Duration = std::time::Duration::from_secs(10 * 60);

fn day_of(w: Weekday) -> Day {
    match w {
        Weekday::Mon => Day::Mon,
        Weekday::Tue => Day::Tue,
        Weekday::Wed => Day::Wed,
        Weekday::Thu => Day::Thu,
        Weekday::Fri => Day::Fri,
        Weekday::Sat => Day::Sat,
        Weekday::Sun => Day::Sun,
    }
}

/// Resolves a local wall-clock time: a DST gap yields the first valid instant after
/// it (+1 h), an ambiguous time the earliest instant.
pub fn resolve_local<Tz: TimeZone>(
    tz: &Tz,
    naive: chrono::NaiveDateTime,
    r: LocalResult<DateTime<Tz>>,
) -> Option<DateTime<Tz>> {
    match r {
        LocalResult::Single(t) => Some(t),
        LocalResult::Ambiguous(a, b) => Some(a.min(b)),
        LocalResult::None => tz
            .from_local_datetime(&(naive + Duration::hours(1)))
            .earliest(),
    }
}

fn next_after_in<Tz: TimeZone>(
    time: &str,
    days: &[Day],
    date: Option<&str>,
    after: DateTime<Tz>,
) -> Option<DateTime<Tz>> {
    let time = NaiveTime::parse_from_str(time, "%H:%M").ok()?;
    let tz = after.timezone();
    let at = |d: NaiveDate| {
        let naive = d.and_time(time);
        resolve_local(&tz, naive, tz.from_local_datetime(&naive))
    };
    if let Some(date) = date {
        let d = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
        return at(d).filter(|t| *t > after);
    }
    let today = after.date_naive();
    (0..=8)
        .filter_map(|i| today.checked_add_signed(Duration::days(i)))
        .filter(|d| days.is_empty() || days.contains(&day_of(d.weekday())))
        .filter_map(at)
        .find(|t| *t > after)
}

/// The first occurrence strictly after `after`; `None` if a one-off `date` has passed
/// or `time`/`date` are malformed. `days` is ignored when `date` is set.
pub fn next_after(
    time: &str,
    days: &[Day],
    date: Option<&str>,
    after: DateTime<Local>,
) -> Option<DateTime<Local>> {
    next_after_in(time, days, date, after)
}

/// The latest occurrence of an `AtTime` trigger in `(last, now]`, if any.
pub fn due(
    trigger: &Trigger,
    last: DateTime<Local>,
    now: DateTime<Local>,
) -> Option<DateTime<Local>> {
    let Trigger::AtTime {
        time, days, date, ..
    } = trigger
    else {
        return None;
    };
    // The latest occurrence wins: after a long sleep only the freshest one is relevant.
    let mut latest = None;
    let mut from = last;
    for _ in 0..1000 {
        match next_after(time, days, date.as_deref(), from) {
            Some(t) if t <= now => {
                latest = Some(t);
                from = t;
            }
            _ => break,
        }
    }
    latest
}

/// Cumulative counters taken by the platform layer.
#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub at: DateTime<Utc>,
    pub input_idle_secs: u64,
    pub net_bytes: u64,
    pub cpu_busy: u64,
    pub cpu_total: u64,
}

#[derive(Debug)]
pub struct IdleTracker {
    window: i64,
    max_kib_per_s: Option<u32>,
    max_cpu_percent: Option<u32>,
    prev: Option<Sample>,
    quiet_since: Option<DateTime<Utc>>,
    armed: bool,
}

impl IdleTracker {
    pub fn new(minutes: u32, max_kib_per_s: Option<u32>, max_cpu_percent: Option<u32>) -> Self {
        Self {
            window: i64::from(minutes) * 60,
            max_kib_per_s,
            max_cpu_percent,
            prev: None,
            quiet_since: None,
            armed: true,
        }
    }

    /// False once it fired, until new keyboard or mouse input.
    pub fn armed(&self) -> bool {
        self.armed
    }

    /// True exactly once when the machine has been quiet for the whole window.
    pub fn observe(&mut self, s: &Sample) -> bool {
        let mut quiet_since = self.quiet_since.unwrap_or(s.at);
        if let Some(p) = self.prev {
            let dt = (s.at - p.at).num_seconds();
            if dt > 0 {
                let input = s.input_idle_secs + 1 < dt as u64;
                let net_kib_s = s.net_bytes.saturating_sub(p.net_bytes) as f64 / 1024.0 / dt as f64;
                let dtotal = s.cpu_total.saturating_sub(p.cpu_total);
                let cpu = if dtotal == 0 {
                    0.0
                } else {
                    s.cpu_busy.saturating_sub(p.cpu_busy) as f64 * 100.0 / dtotal as f64
                };
                let busy = self.max_kib_per_s.is_some_and(|m| net_kib_s > f64::from(m))
                    || self.max_cpu_percent.is_some_and(|m| cpu > f64::from(m));
                if input {
                    self.armed = true;
                }
                if input || busy {
                    quiet_since = s.at;
                }
            }
        }
        // A backward clock must not leave quiet_since in the future.
        let quiet_since = quiet_since.min(s.at);
        self.prev = Some(*s);
        self.quiet_since = Some(quiet_since);
        let fire = self.armed
            && s.input_idle_secs >= self.window as u64
            && (s.at - quiet_since).num_seconds() >= self.window;
        if fire {
            self.armed = false;
        }
        fire
    }
}
