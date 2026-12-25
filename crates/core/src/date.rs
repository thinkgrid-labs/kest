//! Calendar dates, for expiry.

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A calendar date, written `YYYY-MM-DD`. Ordered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Date {
    year: i64,
    month: i64,
    day: i64,
}

impl Date {
    /// Today in UTC; the epoch if the clock is set before it.
    #[must_use]
    pub fn today() -> Self {
        let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs());
        Self::from_days(i64::try_from(seconds / 86_400).unwrap_or(0))
    }

    /// This date moved by a number of days.
    #[must_use]
    pub fn plus_days(self, days: i64) -> Self {
        Self::from_days(self.days().saturating_add(days))
    }

    /// Days since 1970-01-01 in the proleptic Gregorian calendar.
    fn days(self) -> i64 {
        // Years start in March, so that the leap day comes last.
        let year = if self.month <= 2 { self.year.saturating_sub(1) } else { self.year };
        let month = (self.month.saturating_add(9)).rem_euclid(12);
        let day_of_year = (month.saturating_mul(153).saturating_add(2) / 5).saturating_add(self.day).saturating_sub(1);
        year.saturating_mul(365)
            .saturating_add(year.div_euclid(4))
            .saturating_sub(year.div_euclid(100))
            .saturating_add(year.div_euclid(400))
            .saturating_add(day_of_year)
            .saturating_sub(719_468)
    }

    fn from_days(days: i64) -> Self {
        // An estimate that is never too late, corrected by at most two steps.
        let mut year = days.div_euclid(366).saturating_add(1970);
        while (Self { year: year.saturating_add(1), month: 1, day: 1 }).days() <= days {
            year = year.saturating_add(1);
        }
        let starts = (1..=12).rev().map(|month| Self { year, month, day: 1 });
        // January starts no later than `days`, as the year does.
        let first = starts.into_iter().find(|first| first.days() <= days).unwrap_or(Self { year, month: 1, day: 1 });
        Self { day: days.saturating_sub(first.days()).saturating_add(1), ..first }
    }
}

impl TryFrom<String> for Date {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let invalid = || format!("`{text}` is not a date; write `YYYY-MM-DD`");
        let mut parts = text.split('-');
        let mut number = |width: usize| {
            parts
                .next()
                .filter(|part| part.len() == width && part.bytes().all(|byte| byte.is_ascii_digit()))
                .and_then(|part| part.parse::<i64>().ok())
                .ok_or_else(invalid)
        };
        let date = Self { year: number(4)?, month: number(2)?, day: number(2)? };
        // A day the calendar does not have comes back as another one.
        let real = (1..=12).contains(&date.month) && Self::from_days(date.days()) == date;
        if parts.next().is_some() || !real || date.year < 1970 { Err(invalid()) } else { Ok(date) }
    }
}

impl From<Date> for String {
    fn from(date: Date) -> Self {
        date.to_string()
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(text: &str) -> Result<Date, String> {
        Date::try_from(text.to_owned())
    }

    #[test]
    fn every_day_of_four_centuries_survives_a_round_trip() {
        let mut previous = Date::from_days(-1);
        for days in 0..146_097 {
            let date = Date::from_days(days);
            assert_eq!(date.days(), days);
            assert!(date > previous, "{date}");
            previous = date;
        }
        assert_eq!(Date::from_days(0).to_string(), "1970-01-01");
        assert_eq!(Date::from_days(20_812).to_string(), "2026-12-25");
    }

    #[test]
    fn only_real_dates_are_accepted() {
        assert_eq!(date("2028-02-29").map(|date| date.plus_days(1).to_string()), Ok("2028-03-01".into()));
        for text in ["2027-02-29", "2026-13-01", "2026-00-10", "2026-1-1", "26-01-01", "2026-01-01-01", "", "never"] {
            assert!(date(text).is_err(), "{text}");
        }
    }
}
