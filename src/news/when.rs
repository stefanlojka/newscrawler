//! The time frame that news is asked for.

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;

/// From one moment up to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub from: Timestamp,
    pub to: Timestamp,
}

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// Ten years. The archive starts in 2017.
const LONGEST: i64 = 3653 * DAY;

fn moment(seconds: i64) -> Result<Timestamp, String> {
    Timestamp::from_second(seconds).map_err(|_| "that time frame is out of range".into())
}

fn date_of(flag: &str, text: &str) -> Result<Date, String> {
    text.parse().map_err(|_| format!("{flag} {text}: write the date as 2026-01-31"))
}

impl Span {
    /// The time up to `now`: "24h", "7d", "2w", "3m" or "1y".
    pub fn last(text: &str, now: Timestamp) -> Result<Span, String> {
        let wrong = || format!("--last {text}: write it as 24h, 7d, 2w, 3m (months) or 1y");
        let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let unit = match &text[digits.len()..] {
            "h" => HOUR,
            "d" => DAY,
            "w" => 7 * DAY,
            "m" => 30 * DAY,
            "y" => 365 * DAY,
            _ => return Err(wrong()),
        };
        let n: u32 = digits.parse().map_err(|_| wrong())?;
        let long = i64::from(n) * unit;
        if long == 0 || long > LONGEST {
            return Err(wrong());
        }
        Ok(Span { from: moment(now.as_second() - long)?, to: now })
    }

    /// Whole days where the user is, the last one included. Without `to` it ends now.
    pub fn days(from: &str, to: &str, tz: &TimeZone, now: Timestamp) -> Result<Span, String> {
        let start = |d: Date| d.to_zoned_datetime(tz.clone()).map(|z| z.timestamp()).map_err(|_| "that date is out of range".to_owned());
        let first = date_of("--from", from)?;
        let begin = start(first)?;
        if begin >= now {
            return Err(format!("--from {from} is not in the past"));
        }
        if to.is_empty() {
            return Ok(Span { from: begin, to: now });
        }
        let last = date_of("--to", to)?;
        if last < first {
            return Err(format!("--to {to} is before --from {from}"));
        }
        let end = start(last.tomorrow().map_err(|_| "that date is out of range".to_owned())?)?;
        Ok(Span { from: begin, to: end.min(now) })
    }

    pub fn holds(&self, t: Timestamp) -> bool {
        self.from <= t && t <= self.to
    }

    fn seconds(&self) -> i64 {
        self.to.as_second() - self.from.as_second()
    }

    /// The time frame in parts of the same length, so that a search in each finds news from all of it.
    pub fn parts(&self) -> Vec<Span> {
        let n = match self.seconds() / DAY {
            0..=3 => 1,
            4..=14 => 2,
            _ => 3,
        };
        let at = |k: i64| moment(self.from.as_second() + self.seconds() * k / n).unwrap_or(self.to);
        (0..n).map(|k| Span { from: at(k), to: if k + 1 == n { self.to } else { at(k + 1) } }).collect()
    }

    /// The end of the last day is the start of the next one, so this is a second before (clamped to `from`).
    fn last_moment(&self) -> Timestamp {
        moment(self.to.as_second() - 1).unwrap_or(self.to).max(self.from)
    }

    /// The first and the last day, as "2026-11-01".
    pub fn days_of(&self, tz: &TimeZone) -> (String, String) {
        (day(self.from, tz), day(self.last_moment(), tz))
    }

    /// "1 November 2026 to 15 November 2026", in the user's days.
    pub fn label(&self, tz: &TimeZone) -> String {
        let (a, b) = (long_date(self.from, tz), long_date(self.last_moment(), tz));
        if a == b { a } else { format!("{a} to {b}") }
    }
}

pub fn long_date(t: Timestamp, tz: &TimeZone) -> String {
    t.to_zoned_datetime(tz.clone()).strftime("%-d %B %Y").to_string()
}

/// "2026-11-03", in the user's days.
pub fn day(t: Timestamp, tz: &TimeZone) -> String {
    t.to_zoned_datetime(tz.clone()).strftime("%Y-%m-%d").to_string()
}
