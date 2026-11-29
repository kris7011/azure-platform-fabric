use super::*;

fn amount(value: &str) -> Amount {
    value.parse().unwrap()
}

#[test]
fn amounts_are_exact_and_reject_imprecise_or_oversized_input() {
    for (input, micros, output) in [
        ("0", 0, "0.000000"),
        ("12.5", 12_500_000, "12.500000"),
        ("0.000001", 1, "0.000001"),
        ("-3.10", -3_100_000, "-3.100000"),
        ("-0.5", -500_000, "-0.500000"),
        ("1000000000", Amount::MAX, "1000000000.000000"),
    ] {
        assert_eq!(amount(input).micros(), micros, "{input}");
        assert_eq!(amount(input).to_string(), output);
    }
    for input in [
        "",
        "-",
        ".5",
        "1.",
        "1.0000001",
        "1e3",
        "+1",
        "01",
        "1,5",
        "NaN",
        " 1",
        "--1",
        "1.-5",
    ] {
        assert_eq!(
            input.parse::<Amount>(),
            Err(FinOpsError::Precision),
            "{input}"
        );
    }
    for input in ["1000000000.000001", "99999999999999999999"] {
        assert_eq!(
            input.parse::<Amount>(),
            Err(FinOpsError::Overflow),
            "{input}"
        );
    }
    let limit = Amount::from_micros(i64::MAX);
    let one = Amount::from_micros(1);
    assert_eq!(limit.checked_add(one), Err(FinOpsError::Overflow));
    assert_eq!(Amount::sum([limit, one]), Err(FinOpsError::Overflow));
}

#[test]
fn splits_conserve_every_unit_with_stable_tie_breaking() {
    let micros = |value: &str, weights: &[u32]| {
        let parts = amount(value).split(weights).unwrap();
        parts.into_iter().map(Amount::micros).collect::<Vec<_>>()
    };
    assert_eq!(micros("0.000010", &[1, 1, 1]), [4, 3, 3]);
    assert_eq!(micros("-0.000010", &[1, 1, 1]), [-4, -3, -3]);
    assert_eq!(micros("0.000007", &[3, 2, 2]), [3, 2, 2]);
    assert_eq!(micros("0.000001", &[0, 1]), [0, 1]);
    for total in [1, 2, 99, 1_000_003, Amount::MAX, i64::MAX, -i64::MAX] {
        for weights in [&[1, 1, 1][..], &[7, 11, 13, 17], &[u32::MAX, 1, 0]] {
            let parts = Amount::from_micros(total).split(weights).unwrap();
            assert_eq!(Amount::sum(parts).unwrap().micros(), total);
        }
    }
    assert_eq!(amount("1").split(&[]), Err(FinOpsError::Weights));
    assert_eq!(amount("1").split(&[0, 0]), Err(FinOpsError::Weights));
}

#[test]
fn currencies_bases_and_charge_signs_are_closed_sets() {
    assert_eq!("EUR".parse::<Currency>().unwrap().as_str(), "EUR");
    for value in ["eur", "XXX", ""] {
        assert_eq!(value.parse::<Currency>(), Err(FinOpsError::Currency));
    }
    assert_eq!("billed".parse::<CostBasis>(), Err(FinOpsError::Basis));
    assert!(ChargeCategory::Usage.check(amount("-0.1")).is_err());
    assert!(ChargeCategory::Credit.check(amount("0.1")).is_err());
    assert!(ChargeCategory::Credit.check(amount("-0.1")).is_ok());
    assert!(ChargeCategory::Adjustment.check(amount("-0.1")).is_ok());
}

#[test]
fn calendar_periods_are_half_open_and_validated() {
    let date = |value: &str| value.parse::<Date>();
    assert_eq!(date("2024-02-29").unwrap().unix_ms(), 1_709_164_800_000);
    assert_eq!(date("2100-03-01").unwrap().unix_ms(), 4_107_542_400_000);
    for value in [
        "1970-01-01",
        "2026-02-29",
        "2026-13-01",
        "2026-1-01",
        "2026-01-32",
        "2026-01-00",
        "2026-01-1",
        "2026-01-011",
        "éééééééé",
    ] {
        assert!(date(value).is_err(), "{value}");
    }
    let november: BillingPeriod = "2026-11".parse().unwrap();
    let inside = |start, end| november.contains(date(start).unwrap(), date(end).unwrap());
    assert!(inside("2026-11-01", "2026-12-01").is_ok());
    assert!(inside("2026-11-01", "2026-12-02").is_err());
    assert!(inside("2026-10-31", "2026-11-02").is_err());
    assert!(inside("2026-11-02", "2026-11-02").is_err());
    let december = november.next();
    assert_eq!(december.next().to_string(), "2027-01");
    assert_eq!(november.through(december).unwrap(), [november, december]);
    assert!(december.through(november).is_err());
    assert_eq!(
        november.through("2027-10".parse().unwrap()).unwrap().len(),
        12
    );
    assert!(november.through("2027-11".parse().unwrap()).is_err());
}

#[test]
fn allocation_identifiers_are_unambiguous() {
    let id: CostAllocationId = "ledger-team--ledger".parse().unwrap();
    assert_eq!(id.team.as_str(), "ledger-team");
    assert_eq!(id.workload.as_str(), "ledger");
    assert_eq!(id.to_string(), "ledger-team--ledger");
    for value in ["ledger", "a--", "--b", "a--b--c", "A--b", "a---b"] {
        assert!(value.parse::<CostAllocationId>().is_err(), "{value}");
    }
}

#[test]
fn budget_thresholds_are_inclusive_and_zero_budgets_are_defined() {
    let budget = Budget::new(amount("100"), vec![50, 80, 100]).unwrap();
    for (cost, reached, basis_points, remaining) in [
        ("0", None, 0, "100.000000"),
        ("49.999999", None, 4_999, "50.000001"),
        ("50", Some(50), 5_000, "50.000000"),
        ("79.999999", Some(50), 7_999, "20.000001"),
        ("80", Some(80), 8_000, "20.000000"),
        ("99.999999", Some(80), 9_999, "0.000001"),
        ("100", Some(100), 10_000, "0.000000"),
        ("120.5", Some(100), 12_050, "-20.500000"),
        ("-10", None, -1_000, "110.000000"),
    ] {
        let result = budget.evaluate(amount(cost)).unwrap();
        assert_eq!(result.reached, reached, "{cost}");
        assert_eq!(result.utilization_basis_points, Some(basis_points));
        assert_eq!(result.remaining.to_string(), remaining);
    }
    let zero = Budget::new(Amount::ZERO, vec![50, 100]).unwrap();
    assert_eq!(zero.evaluate(Amount::ZERO).unwrap().reached, None);
    let exceeded = zero.evaluate(amount("0.000001")).unwrap();
    assert_eq!(exceeded.reached, Some(100));
    assert_eq!(exceeded.utilization_basis_points, None);
    assert!(Budget::new(amount("-1"), vec![50]).is_err());
    for invalid in [
        vec![],
        vec![0],
        vec![80, 50],
        vec![50, 50],
        vec![1001],
        vec![1, 2, 3, 4, 5, 6],
    ] {
        assert_eq!(
            Budget::new(Amount::ZERO, invalid),
            Err(FinOpsError::Thresholds)
        );
    }
}
