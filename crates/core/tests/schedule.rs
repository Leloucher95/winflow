use chrono::{DateTime, Duration, FixedOffset, Local, LocalResult, TimeZone, Utc};
use winflow_core::model::{Day, Trigger};
use winflow_core::schedule::{
    due, next_after, resolve_local, IdleTracker, Sample, MISSED_TOLERANCE,
};

fn local(y: i32, m: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(y, m, d, h, mi, 0)
        .earliest()
        .unwrap()
}

#[test]
fn next_after_daily() {
    let n = next_after("22:00", &[], None, local(2026, 12, 4, 21, 0));
    assert_eq!(n, Some(local(2026, 12, 4, 22, 0)));
    let n = next_after("22:00", &[], None, local(2026, 12, 4, 23, 0));
    assert_eq!(n, Some(local(2026, 12, 5, 22, 0)));
    // strictly after
    let n = next_after("22:00", &[], None, local(2026, 12, 4, 22, 0));
    assert_eq!(n, Some(local(2026, 12, 5, 22, 0)));
}

#[test]
fn next_after_weekdays_only() {
    // 2026-12-04 is a Friday.
    let n = next_after("08:00", &[Day::Mon], None, local(2026, 12, 4, 9, 0));
    assert_eq!(n, Some(local(2026, 12, 7, 8, 0)));
    let n = next_after(
        "08:00",
        &[Day::Sat, Day::Fri],
        None,
        local(2026, 12, 4, 7, 0),
    );
    assert_eq!(n, Some(local(2026, 12, 4, 8, 0)));
}

#[test]
fn next_after_one_off_date_then_none() {
    let d = Some("2026-12-10");
    assert_eq!(
        next_after("22:00", &[], d, local(2026, 12, 4, 9, 0)),
        Some(local(2026, 12, 10, 22, 0))
    );
    assert_eq!(
        next_after("22:00", &[], d, local(2026, 12, 10, 22, 0)),
        None
    );
    assert_eq!(next_after("22:00", &[], d, local(2026, 12, 11, 0, 0)), None);
}

#[test]
fn next_after_invalid_strings_return_none() {
    assert_eq!(
        next_after("25:00", &[], None, local(2026, 12, 4, 9, 0)),
        None
    );
    assert_eq!(
        next_after("22:00", &[], Some("nope"), local(2026, 12, 4, 9, 0)),
        None
    );
}

#[test]
fn next_after_handles_nonexistent_local_time() {
    let tz = FixedOffset::east_opt(3600).unwrap();
    // Gap: first valid instant after the missing local time is +1 h.
    let gap = LocalResult::<DateTime<FixedOffset>>::None;
    let naive = chrono::NaiveDate::from_ymd_opt(2026, 3, 29)
        .unwrap()
        .and_hms_opt(2, 30, 0)
        .unwrap();
    let got = resolve_local(&tz, naive, gap).unwrap();
    assert_eq!(
        got,
        tz.from_local_datetime(&(naive + Duration::hours(1)))
            .unwrap()
    );
    // Ambiguous: earliest.
    let a = tz.with_ymd_and_hms(2026, 10, 25, 2, 30, 0).unwrap();
    let b = a + Duration::hours(1);
    assert_eq!(
        resolve_local(&tz, naive, LocalResult::Ambiguous(b, a)),
        Some(a)
    );
    // Single passes through.
    assert_eq!(resolve_local(&tz, naive, LocalResult::Single(a)), Some(a));
}

fn at_time(time: &str) -> Trigger {
    Trigger::AtTime {
        time: time.into(),
        days: vec![],
        date: None,
        folders: vec![],
        recursive: false,
    }
}

#[test]
fn due_returns_occurrence_in_window() {
    let t = at_time("22:00");
    let got = due(&t, local(2026, 12, 4, 21, 55), local(2026, 12, 4, 22, 3));
    assert_eq!(got, Some(local(2026, 12, 4, 22, 0)));
    assert_eq!(
        due(&t, local(2026, 12, 4, 22, 0), local(2026, 12, 4, 22, 3)),
        None
    );
    assert_eq!(
        due(&t, local(2026, 12, 4, 21, 0), local(2026, 12, 4, 21, 30)),
        None
    );
    let idle = Trigger::Idle {
        minutes: 5,
        max_network_kib_per_s: None,
        max_cpu_percent: None,
    };
    assert_eq!(
        due(&idle, local(2026, 12, 4, 0, 0), local(2026, 12, 5, 0, 0)),
        None
    );
    assert_eq!(MISSED_TOLERANCE, std::time::Duration::from_secs(600));
}

fn sample(t0: DateTime<Utc>, secs: i64, idle: u64, bytes: u64, busy: u64, total: u64) -> Sample {
    Sample {
        at: t0 + Duration::seconds(secs),
        input_idle_secs: idle,
        net_bytes: bytes,
        cpu_busy: busy,
        cpu_total: total,
    }
}

/// A quiet sample at `secs`: user idle since t0, no traffic, 1 % cpu.
fn quiet(t0: DateTime<Utc>, secs: i64) -> Sample {
    sample(t0, secs, secs as u64, 0, secs as u64, secs as u64 * 100)
}

#[test]
fn idle_tracker_fires_after_quiet_minutes() {
    let t0 = Utc::now();
    let mut t = IdleTracker::new(5, Some(100), Some(50));
    let mut fired = vec![];
    for s in (0..=600).step_by(30) {
        if t.observe(&quiet(t0, s)) {
            fired.push(s);
        }
    }
    assert_eq!(fired, vec![300]);
}

#[test]
fn idle_tracker_resets_on_spike() {
    let t0 = Utc::now();
    let mut t = IdleTracker::new(5, Some(100), None);
    let mut fired = vec![];
    for s in (0..=900).step_by(30) {
        let mut x = quiet(t0, s);
        // 2 MiB/s burst during the 120..150 interval, cumulative afterwards.
        if s >= 150 {
            x.net_bytes = 2 * 1024 * 1024 * 30;
        }
        if t.observe(&x) {
            fired.push(s);
        }
    }
    assert_eq!(fired, vec![450]);
}

#[test]
fn idle_tracker_ignores_unset_thresholds() {
    let t0 = Utc::now();
    let mut t = IdleTracker::new(5, None, None);
    let mut fired = false;
    for s in (0..=300).step_by(30) {
        let mut x = quiet(t0, s);
        x.net_bytes = s as u64 * 50 * 1024 * 1024;
        x.cpu_busy = x.cpu_total; // 100 % busy
        fired |= t.observe(&x);
    }
    assert!(fired);
}

#[test]
fn idle_tracker_rearms_only_after_input() {
    let t0 = Utc::now();
    let mut t = IdleTracker::new(5, None, None);
    let mut fired = 0;
    for s in (0..=1200).step_by(30) {
        fired += t.observe(&quiet(t0, s)) as u32;
    }
    assert_eq!(fired, 1);
    // Input at 1230 (idle counter back to 0), then quiet again for 5 min.
    let base = 1230;
    for s in (base..=base + 360).step_by(30) {
        let idle = (s - base) as u64;
        let x = sample(t0, s, idle, 0, 0, s as u64 * 100);
        fired += t.observe(&x) as u32;
    }
    assert_eq!(fired, 2);
}

#[test]
fn due_returns_latest_missed_occurrence() {
    let t = at_time("08:00");
    // Slept three days; today's 08:00 was missed by 5 min.
    let got = due(&t, local(2026, 12, 1, 9, 0), local(2026, 12, 4, 8, 5));
    assert_eq!(got, Some(local(2026, 12, 4, 8, 0)));
    // Inclusive on `now`.
    let got = due(&t, local(2026, 12, 3, 9, 0), local(2026, 12, 4, 8, 0));
    assert_eq!(got, Some(local(2026, 12, 4, 8, 0)));
}

#[test]
fn idle_tracker_survives_decreasing_counters() {
    let t0 = Utc::now();
    let mut t = IdleTracker::new(5, Some(100), Some(50));
    for (i, s) in (0..=120).step_by(30).enumerate() {
        let mut x = quiet(t0, s);
        x.net_bytes = 10_000 - i as u64 * 1000;
        x.cpu_busy = 100 - i as u64 * 10;
        assert!(!t.observe(&x));
    }
}
