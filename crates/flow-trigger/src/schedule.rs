//! Cron schedules. A schedule sleeps towards its next time in short steps
//! and re-reads the wall clock after each one, because tokio's clock is
//! monotonic and stops while the computer sleeps. A time missed during
//! sleep fires once on waking (marked `late`), never once per missed time.

use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use croner::Cron;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// Wall-clock time. Swappable so tests can run on tokio's paused clock and
/// simulate the computer sleeping.
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> DateTime<Utc>;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// The longest single sleep. After each one the wall clock is read again,
/// so a jump (the computer waking up) is noticed within this long.
pub const STEP: Duration = Duration::from_secs(30);
/// Fired later than this after its time, a tick counts as `late`.
pub const LATE_AFTER: chrono::Duration = chrono::Duration::seconds(60);
/// How many upcoming times a status shows.
pub const UPCOMING: usize = 5;

#[derive(Debug, Clone)]
enum Zone {
    Local,
    Named(chrono_tz::Tz),
}

/// A parsed cron expression in a time zone.
#[derive(Debug, Clone)]
pub struct CronSpec {
    cron: Cron,
    zone: Zone,
    pub expr: String,
    pub timezone: String,
}

impl CronSpec {
    /// `timezone` is `local`, `UTC` or an IANA name like `Europe/Berlin`.
    pub fn parse(expr: &str, timezone: &str) -> Result<Self, String> {
        let expr = expr.trim();
        if expr.is_empty() {
            return Err("Enter a cron expression".into());
        }
        let cron = Cron::from_str(expr).map_err(|e| format!("Invalid cron expression: {e}"))?;
        let tz = timezone.trim();
        let zone = match tz {
            "" | "local" => Zone::Local,
            name => Zone::Named(
                chrono_tz::Tz::from_str(name).map_err(|_| format!("Unknown time zone `{name}`"))?,
            ),
        };
        Ok(Self {
            cron,
            zone,
            expr: expr.into(),
            timezone: if tz.is_empty() {
                "local".into()
            } else {
                tz.into()
            },
        })
    }

    /// The first time strictly after `t`.
    pub fn next_after(&self, t: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match &self.zone {
            Zone::Local => self
                .cron
                .find_next_occurrence(&t.with_timezone(&Local), false)
                .ok()
                .map(|d| d.with_timezone(&Utc)),
            Zone::Named(tz) => self
                .cron
                .find_next_occurrence(&t.with_timezone(tz), false)
                .ok()
                .map(|d| d.with_timezone(&Utc)),
        }
    }

    /// The next `n` times after `t`.
    pub fn upcoming(&self, mut t: DateTime<Utc>, n: usize) -> Vec<DateTime<Utc>> {
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            let Some(next) = self.next_after(t) else {
                break;
            };
            out.push(next);
            t = next;
        }
        out
    }

    /// The Schedule node's output for a tick at `at`.
    pub fn event(&self, at: DateTime<Utc>, late: bool) -> Value {
        let mut event = match &self.zone {
            Zone::Local => flow_nodes::nodes::schedule_event(
                &at.with_timezone(&Local),
                &self.expr,
                &self.timezone,
            ),
            Zone::Named(tz) => {
                flow_nodes::nodes::schedule_event(&at.with_timezone(tz), &self.expr, &self.timezone)
            }
        };
        event["late"] = Value::Bool(late);
        event
    }
}

/// What a running schedule reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Tick {
    /// The upcoming times changed (on start and after every fire).
    Upcoming(Vec<DateTime<Utc>>),
    /// Time to run. `at` is the scheduled time; `late` if the computer
    /// slept through it.
    Fire { at: DateTime<Utc>, late: bool },
    /// The expression never matches again.
    Exhausted,
}

/// Runs a schedule until `cancel`.
pub async fn run(
    spec: CronSpec,
    clock: std::sync::Arc<dyn Clock>,
    cancel: CancellationToken,
    mut on: impl FnMut(Tick) + Send,
) {
    loop {
        let now = clock.now();
        let upcoming = spec.upcoming(now, UPCOMING);
        let Some(&next) = upcoming.first() else {
            on(Tick::Exhausted);
            return;
        };
        on(Tick::Upcoming(upcoming));
        loop {
            let now = clock.now();
            if now >= next {
                break;
            }
            let wait = (next - now).to_std().unwrap_or_default().min(STEP);
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(wait) => {}
            }
        }
        if cancel.is_cancelled() {
            return;
        }
        // Only `next` fires, however much later it is: the following time
        // is looked up from now, so missed times aren't replayed.
        let late = clock.now() - next > LATE_AFTER;
        on(Tick::Fire { at: next, late });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::PausedClock;
    use chrono::TimeZone;
    use std::sync::{Arc, Mutex};

    fn utc(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 2, h, m, 0).unwrap()
    }

    #[test]
    fn parses_and_lists_upcoming_times_in_a_zone() {
        let spec = CronSpec::parse("0 9 * * 1-5", "Europe/Berlin").unwrap();
        // Friday 2026-03-06 12:00 UTC → next is Monday 09:00 Berlin (08:00 UTC).
        let fri = Utc.with_ymd_and_hms(2026, 3, 6, 12, 0, 0).unwrap();
        let next = spec.upcoming(fri, 2);
        assert_eq!(next[0], Utc.with_ymd_and_hms(2026, 3, 9, 8, 0, 0).unwrap());
        assert_eq!(next[1], Utc.with_ymd_and_hms(2026, 3, 10, 8, 0, 0).unwrap());
        let event = spec.event(next[0], false);
        assert_eq!(event["time"], "2026-03-09T09:00:00+01:00");
        assert_eq!(event["timezone"], "Europe/Berlin");
        assert_eq!(event["late"], false);

        assert!(CronSpec::parse("", "UTC").is_err());
        assert!(
            CronSpec::parse("61 * * * *", "UTC")
                .unwrap_err()
                .contains("Invalid cron")
        );
        assert!(
            CronSpec::parse("* * * * *", "Mars/Olympus")
                .unwrap_err()
                .contains("time zone")
        );
        assert_eq!(CronSpec::parse("@hourly", "").unwrap().timezone, "local");
    }

    #[tokio::test(start_paused = true)]
    async fn fires_on_time_and_once_after_the_computer_sleeps() {
        let clock = Arc::new(PausedClock::new(utc(10, 30)));
        let spec = CronSpec::parse("0 * * * *", "UTC").unwrap();
        let ticks = Arc::new(Mutex::new(Vec::new()));
        let cancel = CancellationToken::new();
        let task = tokio::spawn(run(spec, clock.clone(), cancel.clone(), {
            let (ticks, clock) = (ticks.clone(), clock.clone());
            move |t| {
                if let Tick::Fire { at, late } = t {
                    ticks.lock().unwrap().push((at, late, clock.now()));
                }
            }
        }));

        // Two hours of paused time: 11:00 and 12:00, each exactly on time.
        tokio::time::sleep(Duration::from_secs(2 * 3600 + 10)).await;
        assert_eq!(
            *ticks.lock().unwrap(),
            [
                (utc(11, 0), false, utc(11, 0)),
                (utc(12, 0), false, utc(12, 0))
            ]
        );

        // The computer sleeps from 12:30 to 17:30: the wall clock jumps but
        // tokio's clock doesn't. 13:00 fires once, late, within one step;
        // 14:00–17:00 are not replayed.
        clock.jump(chrono::Duration::hours(5));
        tokio::time::sleep(STEP + Duration::from_secs(1)).await;
        {
            let ticks = ticks.lock().unwrap();
            assert_eq!(ticks.len(), 3);
            assert_eq!((ticks[2].0, ticks[2].1), (utc(13, 0), true));
        }

        // Back on schedule: next is 18:00.
        tokio::time::sleep(Duration::from_secs(3600)).await;
        {
            let ticks = ticks.lock().unwrap();
            assert_eq!(ticks.len(), 4);
            assert_eq!(ticks[3], (utc(18, 0), false, utc(18, 0)));
        }
        cancel.cancel();
        task.await.unwrap();
    }
}
