use std::{fmt, str::FromStr};

use thiserror::Error;

use crate::Slug;

mod period;
pub use period::{BillingPeriod, Date};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FinOpsError {
    #[error("unsupported currency")]
    Currency,
    #[error("unsupported cost basis")]
    Basis,
    #[error("amounts use a plain decimal with at most six fractional digits")]
    Precision,
    #[error("the amount exceeds the supported range")]
    Overflow,
    #[error("the amount sign does not match its charge category")]
    Sign,
    #[error("invalid calendar date or period")]
    Period,
    #[error("invalid cost allocation identifier")]
    AllocationId,
    #[error("shared costs need at least one positive weight")]
    Weights,
    #[error("budget thresholds must be strictly increasing percentages from 1 to 1000")]
    Thresholds,
    #[error("a budget amount cannot be negative")]
    NegativeBudget,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Currency {
    Dkk,
    Eur,
    Usd,
}

impl Currency {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dkk => "DKK",
            Self::Eur => "EUR",
            Self::Usd => "USD",
        }
    }
}

impl FromStr for Currency {
    type Err = FinOpsError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "DKK" => Ok(Self::Dkk),
            "EUR" => Ok(Self::Eur),
            "USD" => Ok(Self::Usd),
            _ => Err(FinOpsError::Currency),
        }
    }
}

/// An exact amount in millionths of a currency unit. The currency travels beside it.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Amount(i64);

impl Amount {
    const SCALE: i64 = 1_000_000;
    /// One source amount is limited to one billion units.
    const MAX: i64 = 1_000_000_000 * Self::SCALE;
    pub const ZERO: Self = Self(0);

    pub fn from_micros(value: i64) -> Self {
        Self(value)
    }

    pub fn micros(self) -> i64 {
        self.0
    }

    pub fn checked_add(self, other: Self) -> Result<Self, FinOpsError> {
        self.0
            .checked_add(other.0)
            .map(Self)
            .ok_or(FinOpsError::Overflow)
    }

    pub fn checked_sub(self, other: Self) -> Result<Self, FinOpsError> {
        self.0
            .checked_sub(other.0)
            .map(Self)
            .ok_or(FinOpsError::Overflow)
    }

    pub fn sum(values: impl IntoIterator<Item = Self>) -> Result<Self, FinOpsError> {
        values.into_iter().try_fold(Self::ZERO, Self::checked_add)
    }

    /// Splits the amount by weight with the largest-remainder method. Equal remainders go to the
    /// earlier position, so callers fix the order of their targets. The parts sum to the input.
    pub fn split(self, weights: &[u32]) -> Result<Vec<Self>, FinOpsError> {
        let total: i128 = weights.iter().map(|weight| i128::from(*weight)).sum();
        if total == 0 {
            return Err(FinOpsError::Weights);
        }
        let magnitude = i128::from(self.0).abs();
        let mut parts = weights
            .iter()
            .map(|weight| magnitude * i128::from(*weight) / total)
            .collect::<Vec<_>>();
        let mut order = (0..weights.len()).collect::<Vec<_>>();
        order.sort_by_key(|index| {
            let remainder = magnitude * i128::from(weights[*index]) % total;
            (std::cmp::Reverse(remainder), *index)
        });
        let mut remaining = magnitude - parts.iter().sum::<i128>();
        for index in order {
            if remaining == 0 {
                break;
            }
            parts[index] += 1;
            remaining -= 1;
        }
        let sign = i128::from(self.0.signum());
        parts
            .into_iter()
            .map(|part| {
                i64::try_from(part * sign)
                    .map(Self)
                    .map_err(|_| FinOpsError::Overflow)
            })
            .collect()
    }
}

impl FromStr for Amount {
    type Err = FinOpsError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (negative, digits) = match value.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, value),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
        let decimal = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        if !decimal(whole)
            || !decimal(fraction)
            || fraction.len() > 6
            || (whole.len() > 1 && whole.starts_with('0'))
        {
            return Err(FinOpsError::Precision);
        }
        let whole: i64 = whole.parse().map_err(|_| FinOpsError::Overflow)?;
        let fraction: i64 = format!("{fraction:0<6}")
            .parse()
            .map_err(|_| FinOpsError::Precision)?;
        let micros = whole
            .checked_mul(Self::SCALE)
            .and_then(|units| units.checked_add(fraction))
            .filter(|micros| *micros <= Self::MAX)
            .ok_or(FinOpsError::Overflow)?;
        Ok(Self(if negative { -micros } else { micros }))
    }
}

impl fmt::Display for Amount {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let magnitude = self.0.unsigned_abs();
        let scale = Self::SCALE.unsigned_abs();
        write!(
            formatter,
            "{sign}{}.{:06}",
            magnitude / scale,
            magnitude % scale
        )
    }
}

/// Actual, amortized and estimated costs answer different questions and are never added together.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum CostBasis {
    Actual,
    Amortized,
    Estimated,
}

impl CostBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Actual => "actual",
            Self::Amortized => "amortized",
            Self::Estimated => "estimated",
        }
    }
}

impl FromStr for CostBasis {
    type Err = FinOpsError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "actual" => Ok(Self::Actual),
            "amortized" => Ok(Self::Amortized),
            "estimated" => Ok(Self::Estimated),
            _ => Err(FinOpsError::Basis),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChargeCategory {
    Usage,
    Credit,
    Adjustment,
}

impl ChargeCategory {
    pub fn check(self, amount: Amount) -> Result<(), FinOpsError> {
        let valid = match self {
            Self::Usage => amount >= Amount::ZERO,
            Self::Credit => amount <= Amount::ZERO,
            Self::Adjustment => true,
        };
        if valid {
            Ok(())
        } else {
            Err(FinOpsError::Sign)
        }
    }
}

/// The trusted tag value `team--workload`. Slugs cannot contain two adjacent hyphens, so the
/// separator is unambiguous.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CostAllocationId {
    pub team: Slug,
    pub workload: Slug,
}

impl CostAllocationId {
    pub fn new(team: &Slug, workload: &Slug) -> Self {
        Self {
            team: team.clone(),
            workload: workload.clone(),
        }
    }
}

impl fmt::Display for CostAllocationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}--{}", self.team, self.workload)
    }
}

impl FromStr for CostAllocationId {
    type Err = FinOpsError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (team, workload) = value.split_once("--").ok_or(FinOpsError::AllocationId)?;
        let slug = |part: &str| Slug::parse(part.to_owned()).map_err(|_| FinOpsError::AllocationId);
        Ok(Self {
            team: slug(team)?,
            workload: slug(workload)?,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Budget {
    amount: Amount,
    thresholds: Vec<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BudgetResult {
    pub remaining: Amount,
    /// Hundredths of a percent, rounded toward zero. Absent for a zero budget.
    pub utilization_basis_points: Option<i64>,
    /// Highest reached percentage. Absent below the first threshold.
    pub reached: Option<u32>,
}

impl Budget {
    pub fn new(amount: Amount, thresholds: Vec<u32>) -> Result<Self, FinOpsError> {
        if amount < Amount::ZERO {
            return Err(FinOpsError::NegativeBudget);
        }
        if thresholds.is_empty()
            || thresholds.len() > 5
            || thresholds.iter().any(|value| !(1..=1000).contains(value))
            || thresholds.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(FinOpsError::Thresholds);
        }
        Ok(Self { amount, thresholds })
    }

    pub fn evaluate(&self, cost: Amount) -> Result<BudgetResult, FinOpsError> {
        let (spent, limit) = (i128::from(cost.micros()), i128::from(self.amount.micros()));
        // A zero budget reaches every threshold as soon as any cost is recorded.
        let reached = self
            .thresholds
            .iter()
            .copied()
            .rfind(|percent| spent > 0 && spent * 100 >= limit * i128::from(*percent));
        let utilization_basis_points = (limit > 0)
            .then(|| i64::try_from(spent * 10_000 / limit).map_err(|_| FinOpsError::Overflow))
            .transpose()?;
        Ok(BudgetResult {
            remaining: self.amount.checked_sub(cost)?,
            utilization_basis_points,
            reached,
        })
    }
}

#[cfg(test)]
mod tests;
