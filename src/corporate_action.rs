//! Stock splits from IBKR's `Corporate Actions` statement section.
//!
//! The FIFO engine in [`crate::tax`] tracks lots per symbol. A split changes
//! the share count and the per-share price of every lot held at the time, and
//! IBKR does **not** restate the original trade rows — so without this a
//! pre-split lot keeps its old quantity and price. Two things then go wrong:
//!
//! * the position undercounts, so later sales find no lot to match and get a
//!   zero cost basis (a wildly overstated gain), and
//! * the pre-split lots that *do* match are priced N times too high, inventing
//!   a capital loss.
//!
//! Both were observed against real data: NVDA's 10-for-1 in June 2024 produced
//! a 5-share uncovered sale plus ~338k RSD of fictional loss.

use anyhow::Result;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

use regex::Regex;

/// `NVDA(US67066G1040) Split 10 for 1 (NVDA, NVIDIA CORP, US67066G1040)`
/// and the reverse form `GSAT(...) Split 1 for 15 (...)`.
static SPLIT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bSplit\s+([0-9]+(?:\.[0-9]+)?)\s+for\s+([0-9]+(?:\.[0-9]+)?)").unwrap()
});

/// One share split, already reduced to the factor applied to held lots.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SplitEvent {
    pub symbol: String,
    /// IBKR's `Report Date` — the day the adjusted position appears.
    pub date: NaiveDate,
    /// `N` of `Split N for M`.
    pub numerator: Decimal,
    /// `M` of `Split N for M`.
    pub denominator: Decimal,
}

impl SplitEvent {
    /// Quantity multiplier: `> 1` for a forward split, `< 1` for a reverse one.
    #[must_use]
    pub fn factor(&self) -> Decimal {
        self.numerator / self.denominator
    }

    /// Parses one `Corporate Actions` description.
    ///
    /// Returns `None` for anything that is not a split — notably
    /// `CUSIP/ISIN Change`, which IBKR reports in the same section with equal
    /// and opposite quantities and must not touch the lots.
    #[must_use]
    pub fn parse(description: &str, date: NaiveDate) -> Option<Self> {
        let symbol = crate::ticker_alias::ticker_from_description(description)?;
        let caps = SPLIT_RE.captures(description)?;
        let numerator: Decimal = caps.get(1)?.as_str().parse().ok()?;
        let denominator: Decimal = caps.get(2)?.as_str().parse().ok()?;
        if numerator.is_zero() || denominator.is_zero() {
            return None;
        }
        Some(Self {
            symbol: symbol.to_string(),
            date,
            numerator,
            denominator,
        })
    }
}

/// Drops the duplicate half of IBKR's `+new / -old` pairs and orders events so
/// the FIFO engine can walk them alongside the trades.
#[must_use]
pub fn normalize(mut events: Vec<SplitEvent>) -> Vec<SplitEvent> {
    events.sort_by(|a, b| {
        a.symbol
            .cmp(&b.symbol)
            .then_with(|| a.date.cmp(&b.date))
            .then_with(|| a.numerator.cmp(&b.numerator))
    });
    events.dedup();
    events
}

/// Splits affecting `symbol`, oldest first.
#[must_use]
pub fn for_symbol<'a>(events: &'a [SplitEvent], symbol: &str) -> Vec<&'a SplitEvent> {
    let mut v: Vec<&SplitEvent> = events.iter().filter(|e| e.symbol == symbol).collect();
    v.sort_by_key(|e| e.date);
    v
}

/// Reads splits out of a whole statement's `Corporate Actions` rows.
///
/// `rows` is `(report_date, description)`.
pub fn from_rows<I>(rows: I) -> Result<Vec<SplitEvent>>
where
    I: IntoIterator<Item = (NaiveDate, String)>,
{
    Ok(normalize(
        rows.into_iter()
            .filter_map(|(date, desc)| SplitEvent::parse(&desc, date))
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn parses_a_forward_split() {
        let e = SplitEvent::parse(
            "NVDA(US67066G1040) Split 10 for 1 (NVDA, NVIDIA CORP, US67066G1040)",
            d(2024, 6, 10),
        )
        .unwrap();
        assert_eq!(e.symbol, "NVDA");
        assert_eq!(e.factor(), dec!(10));
    }

    #[test]
    fn parses_a_reverse_split() {
        let e = SplitEvent::parse(
            "GSAT(US3789734080) Split 1 for 15 (GSAT, GLOBALSTAR INC, US3789735079)",
            d(2025, 2, 11),
        )
        .unwrap();
        assert_eq!(e.symbol, "GSAT");
        // 100 shares become 6.67 — the factor must shrink the position.
        assert!(e.factor() < dec!(1));
    }

    /// IBKR files ISIN changes in the same section, with +N / -N quantities.
    /// Treating one as a split would multiply the position by 1... or worse,
    /// match the digits in the ISIN.
    #[test]
    fn ignores_a_cusip_change() {
        assert!(
            SplitEvent::parse(
                "RKLB(US7731221062) CUSIP/ISIN Change to (US7731211089) \
                 (RKLB, ROCKET LAB CORP, US7731211089)",
                d(2025, 5, 27)
            )
            .is_none()
        );
    }

    #[test]
    fn ignores_rows_without_an_issuer() {
        assert!(SplitEvent::parse("Split 2 for 1", d(2025, 1, 1)).is_none());
    }

    /// The `+new / -old` pair describes one event, not two.
    #[test]
    fn deduplicates_the_old_and_new_rows() {
        let rows = vec![
            (
                d(2024, 12, 4),
                "ANET(US0404131064) Split 4 for 1 (ANET, ARISTA NETWORKS INC, US0404132054)"
                    .to_string(),
            ),
            (
                d(2024, 12, 4),
                "ANET(US0404131064) Split 4 for 1 (ANET.OLD, ARISTA NETWORKS INC, US0404131064)"
                    .to_string(),
            ),
        ];
        let events = from_rows(rows).unwrap();
        assert_eq!(events.len(), 1, "one split, reported on two rows");
        assert_eq!(events[0].factor(), dec!(4));
    }

    #[test]
    fn for_symbol_filters_and_orders() {
        let events = normalize(vec![
            SplitEvent {
                symbol: "NVDA".into(),
                date: d(2024, 6, 10),
                numerator: dec!(10),
                denominator: dec!(1),
            },
            SplitEvent {
                symbol: "ANET".into(),
                date: d(2024, 12, 4),
                numerator: dec!(4),
                denominator: dec!(1),
            },
        ]);
        let nvda = for_symbol(&events, "NVDA");
        assert_eq!(nvda.len(), 1);
        assert_eq!(nvda[0].date, d(2024, 6, 10));
        assert!(for_symbol(&events, "MSFT").is_empty());
    }
}
