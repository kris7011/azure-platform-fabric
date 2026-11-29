use std::fmt;

use thiserror::Error;

pub mod azure;
pub mod execution;
pub mod finops;
pub mod governance;
mod intent;
pub use intent::{Aggregate, Environment, Event, EventError, EventKind, Manifest};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Slug(String);

#[derive(Debug, Error, PartialEq, Eq)]
#[error("use 1–63 lowercase ASCII letters or digits, with single hyphens between segments")]
pub struct InvalidSlug;

impl Slug {
    pub fn parse(value: String) -> Result<Self, InvalidSlug> {
        let valid = value.len() <= 63
            && value.split('-').all(|segment| {
                !segment.is_empty()
                    && segment
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            });

        if valid {
            Ok(Self(value))
        } else {
            Err(InvalidSlug)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Slug {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Workload {
    pub name: Slug,
    pub owner: Slug,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_lowercase_segments_at_the_length_boundaries() {
        for value in ["x".to_owned(), "team-42".to_owned(), "a".repeat(63)] {
            assert_eq!(Slug::parse(value.clone()).unwrap().as_str(), value);
        }
    }

    #[test]
    fn rejects_invalid_segments_and_lengths() {
        for value in ["", "North", "-a", "a-", "a--b", "a_b", "a b", "føø"] {
            assert_eq!(Slug::parse(value.to_owned()), Err(InvalidSlug), "{value}");
        }
        assert_eq!(Slug::parse("a".repeat(64)), Err(InvalidSlug));
    }
}
