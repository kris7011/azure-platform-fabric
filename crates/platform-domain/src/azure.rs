use std::{net::Ipv4Addr, str::FromStr};

use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
#[error("invalid Azure IPv4 network")]
pub struct InvalidNetwork;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cidr {
    first: u32,
    prefix: u8,
}

impl FromStr for Cidr {
    type Err = InvalidNetwork;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (address, width) = value.split_once('/').ok_or(InvalidNetwork)?;
        let first = address.parse::<Ipv4Addr>().map_err(|_| InvalidNetwork)?;
        let prefix = width.parse::<u8>().map_err(|_| InvalidNetwork)?;
        if prefix.to_string() != width || !(8..=29).contains(&prefix) {
            return Err(InvalidNetwork);
        }
        let range = Self {
            first: first.into(),
            prefix,
        };
        if range.first & range.host_mask() != 0 {
            return Err(InvalidNetwork);
        }
        let last = Ipv4Addr::from(range.last());
        let [a, b, ..] = first.octets();
        let [c, d, ..] = last.octets();
        if a != c
            || !match a {
                10 => true,
                172 => (16..=31).contains(&b) && (16..=31).contains(&d),
                192 => b == 168 && d == 168,
                _ => false,
            }
        {
            return Err(InvalidNetwork);
        }
        Ok(range)
    }
}

impl Cidr {
    fn host_mask(self) -> u32 {
        u32::MAX >> self.prefix
    }

    fn last(self) -> u32 {
        self.first | self.host_mask()
    }

    pub fn contains(self, other: Self) -> bool {
        self.first <= other.first && self.last() >= other.last()
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.first <= other.last() && other.first <= self.last()
    }
}

pub fn validate_subnets(
    address: Cidr,
    workloads: Cidr,
    endpoints: Cidr,
) -> Result<(), InvalidNetwork> {
    if !address.contains(workloads) || !address.contains(endpoints) || workloads.overlaps(endpoints)
    {
        return Err(InvalidNetwork);
    }
    Ok(())
}

pub fn storage_name_valid(value: &str) -> bool {
    (3..=24).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_require_canonical_private_ipv4_prefixes() {
        for value in [
            "10.0.1.1/24",
            "10.0.0.0/0",
            "10.0.0.0/30",
            "10.0.0.0/016",
            "192.168.0.0/15",
            "172.0.0.0/8",
            "8.8.8.0/24",
            "::/24",
            "10.0.0.0",
        ] {
            assert_eq!(value.parse::<Cidr>(), Err(InvalidNetwork), "{value}");
        }
        for value in [
            "10.0.0.0/8",
            "172.16.0.0/12",
            "192.168.0.0/16",
            "10.0.1.0/29",
        ] {
            assert!(value.parse::<Cidr>().is_ok(), "{value}");
        }
    }

    #[test]
    fn subnets_must_be_contained_and_disjoint() {
        let parse = |value: &str| value.parse::<Cidr>().unwrap();
        let address = parse("10.0.0.0/16");
        let workloads = parse("10.0.1.0/24");
        assert!(validate_subnets(address, workloads, parse("10.0.2.0/24")).is_ok());
        assert!(validate_subnets(address, workloads, parse("10.0.1.128/25")).is_err());
        assert!(validate_subnets(address, workloads, parse("10.1.0.0/24")).is_err());
        assert!(!address.overlaps(parse("10.1.0.0/16")));
    }

    #[test]
    fn validates_storage_account_names() {
        assert!(storage_name_valid("stfabric123"));
        for value in [
            "a",
            "a-b",
            "stFabric",
            "st_fabric",
            "abcdefghijklmnopqrstuvwxy",
        ] {
            assert!(!storage_name_valid(value), "{value}");
        }
    }
}
