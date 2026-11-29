use std::{fmt, str::FromStr};

use super::FinOpsError;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Date {
    year: u16,
    month: u8,
    day: u8,
}

impl Date {
    /// Milliseconds since the Unix epoch at 00:00 UTC, using the civil calendar.
    pub fn unix_ms(self) -> i64 {
        let (year, month, day) = (
            i64::from(self.year),
            i64::from(self.month),
            i64::from(self.day),
        );
        // Count from 1 March so the leap day is the last day of its shifted year.
        let shifted = if month <= 2 { year - 1 } else { year };
        let era = shifted / 400;
        let year_of_era = shifted - era * 400;
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        (era * 146_097 + day_of_era - 719_468) * 86_400_000
    }
}

impl FromStr for Date {
    type Err = FinOpsError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let period: BillingPeriod = value.get(..7).ok_or(FinOpsError::Period)?.parse()?;
        let day = value
            .get(7..)
            .and_then(|rest| rest.strip_prefix('-'))
            .and_then(two_digits)
            .filter(|day| (1..=period.days()).contains(day))
            .ok_or(FinOpsError::Period)?;
        Ok(Self {
            year: period.year,
            month: period.month,
            day,
        })
    }
}

impl fmt::Display for Date {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:04}-{:02}-{:02}",
            self.year, self.month, self.day
        )
    }
}

fn two_digits(value: &str) -> Option<u8> {
    let valid = value.len() == 2 && value.bytes().all(|byte| byte.is_ascii_digit());
    valid.then(|| value.parse().ok()).flatten()
}

/// One UTC calendar month.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct BillingPeriod {
    year: u16,
    month: u8,
}

impl BillingPeriod {
    fn days(self) -> u8 {
        let leap = self.year.is_multiple_of(4)
            && (!self.year.is_multiple_of(100) || self.year.is_multiple_of(400));
        match self.month {
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => 31,
        }
    }

    pub fn start(self) -> Date {
        Date {
            year: self.year,
            month: self.month,
            day: 1,
        }
    }

    pub fn next(self) -> Self {
        if self.month == 12 {
            Self {
                year: self.year + 1,
                month: 1,
            }
        } else {
            Self {
                month: self.month + 1,
                ..self
            }
        }
    }

    /// Usage periods are half-open and must lie inside their billing month.
    pub fn contains(self, start: Date, end: Date) -> Result<(), FinOpsError> {
        if start < end && start >= self.start() && end <= self.next().start() {
            Ok(())
        } else {
            Err(FinOpsError::Period)
        }
    }

    /// The inclusive range of months up to `last`, limited to one year.
    pub fn through(self, last: Self) -> Result<Vec<Self>, FinOpsError> {
        let mut months = Vec::new();
        let mut current = self;
        while current <= last && months.len() < 13 {
            months.push(current);
            current = current.next();
        }
        if (1..=12).contains(&months.len()) {
            Ok(months)
        } else {
            Err(FinOpsError::Period)
        }
    }
}

impl FromStr for BillingPeriod {
    type Err = FinOpsError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (year, month) = value.split_once('-').ok_or(FinOpsError::Period)?;
        let digits = year.len() == 4 && year.bytes().all(|byte| byte.is_ascii_digit());
        let year = year
            .parse()
            .ok()
            .filter(|year| digits && (2017..=2999).contains(year));
        let month = two_digits(month).filter(|month| (1..=12).contains(month));
        match (year, month) {
            (Some(year), Some(month)) => Ok(Self { year, month }),
            _ => Err(FinOpsError::Period),
        }
    }
}

impl fmt::Display for BillingPeriod {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:04}-{:02}", self.year, self.month)
    }
}
