//! Optional ticker remapping for renamed / replaced symbols.
//!
//! A stock that changed its symbol (e.g. `ARMN` -> `ARIS` after a corporate
//! name change) shows up under both tickers across an account's history. The
//! FIFO engine in [`crate::tax`] groups lots per symbol, so buys booked under
//! the old ticker never cover sells booked under the new one, producing
//! spurious uncovered-sale warnings and a zero cost basis.
//!
//! This module reads a user-maintained alias file and rewrites every
//! transaction's symbol to its canonical form before the FIFO engine runs, so
//! old and new tickers share a single inventory. Splits are renamed the same
//! way, so a split stored under the old ticker still restates those lots.
//! Every FIFO caller loads through [`TickerAliases::load_fifo_inputs`], so a
//! declaration and the statistics see the same inventory.
//!
//! PP-OPO income is not renamed. Withholding tax is matched by distribution,
//! not by symbol, and an existing declaration under the old symbol must still
//! match its income group.
//!
//! The file is a flat JSON object of `{"OLD": "NEW"}`, located at
//! `<config_dir>/symbol_aliases.json`:
//!
//! ```json
//! {
//!   "ARMN": "ARIS",
//!   "BRK B": "BRK-B"
//! }
//! ```
//!
//! Loading is fail-open: a missing file or invalid JSON yields an empty,
//! no-op map rather than an error. Matching is case-insensitive.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::config::config_dir;
use crate::corporate_action::SplitEvent;
use crate::models::Transaction;
use crate::storage::Storage;

const ALIAS_FILENAME: &str = "symbol_aliases.json";

/// IBKR writes the issuer into cash-transaction descriptions as
/// `TICKER(ISIN) Cash Dividend USD 0.66 per Share ...`.
static ENTITY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9A-Za-z.]+)\s*\(([0-9A-Za-z]+)\)").unwrap());

/// Ticker and ISIN parsed out of a dividend / withholding-tax description.
///
/// IBKR's CSV `Dividends` section has no `Symbol` column at all, so for
/// CSV-sourced income the description is the only place the issuer appears.
#[must_use]
pub fn entity_from_description(description: &str) -> Option<(&str, &str)> {
    let caps = ENTITY_RE.captures(description)?;
    Some((caps.get(1)?.as_str(), caps.get(2)?.as_str()))
}

/// Just the ticker from [`entity_from_description`].
#[must_use]
pub fn ticker_from_description(description: &str) -> Option<&str> {
    entity_from_description(description).map(|(ticker, _)| ticker)
}

/// A case-insensitive map of old ticker symbols to their canonical replacement.
#[derive(Debug, Clone, Default)]
pub struct TickerAliases {
    /// Keys are upper-cased; values keep their original case (the canonical
    /// symbol exactly as it should appear downstream).
    map: HashMap<String, String>,
}

impl TickerAliases {
    /// Path of the alias file: `<config_dir>/symbol_aliases.json`.
    #[must_use]
    pub fn default_path() -> PathBuf {
        config_dir().join(ALIAS_FILENAME)
    }

    /// Load aliases from the default config-dir location.
    ///
    /// Fail-open: a missing file or invalid JSON yields an empty (no-op) map.
    #[must_use]
    pub fn load_default() -> Self {
        Self::load(&Self::default_path())
    }

    /// Load aliases from `path`. Fail-open like [`Self::load_default`].
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(content) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let raw: HashMap<String, String> = serde_json::from_str(&content).unwrap_or_default();
        let map = raw
            .into_iter()
            .map(|(k, v)| (k.trim().to_uppercase(), v.trim().to_string()))
            .filter(|(k, v)| !k.is_empty() && !v.is_empty())
            .collect();
        Self { map }
    }

    /// `true` when no aliases are configured (the common case).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Canonical symbol for `symbol`. Unknown symbols pass through unchanged.
    #[must_use]
    pub fn canonical(&self, symbol: &str) -> String {
        self.map
            .get(&symbol.trim().to_uppercase())
            .cloned()
            .unwrap_or_else(|| symbol.to_string())
    }

    /// Rewrite each transaction's `symbol` to its canonical form in place.
    ///
    /// A no-op when no aliases are configured.
    pub fn apply(&self, transactions: &mut [Transaction]) {
        for t in transactions {
            self.rename(&mut t.symbol);
        }
    }

    /// Rewrite each split's `symbol` to its canonical form in place. The FIFO
    /// engine matches a split to lots by exact symbol, so the split must carry
    /// the same symbol as the renamed lots.
    pub fn apply_to_splits(&self, splits: &mut [SplitEvent]) {
        for s in splits {
            self.rename(&mut s.symbol);
        }
    }

    /// Stored transactions and splits, with these aliases applied to both.
    #[must_use]
    pub fn load_fifo_inputs(&self, storage: &Storage) -> (Vec<Transaction>, Vec<SplitEvent>) {
        let mut transactions = storage.load_transactions();
        let mut splits = storage.load_splits();
        self.apply(&mut transactions);
        self.apply_to_splits(&mut splits);
        (transactions, splits)
    }

    fn rename(&self, symbol: &mut String) {
        if let Some(canon) = self.map.get(&symbol.trim().to_uppercase())
            && canon != symbol
        {
            symbol.clone_from(canon);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use rust_decimal::Decimal;

    use crate::models::{Currency, TransactionType};

    fn write_aliases(json: &str) -> tempfile::NamedTempFile {
        use std::io::Write;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(json.as_bytes()).unwrap();
        f
    }

    fn txn(symbol: &str) -> Transaction {
        Transaction {
            transaction_id: "T1".into(),
            date: NaiveDate::from_ymd_opt(2025, 1, 9).unwrap(),
            r#type: TransactionType::Trade,
            symbol: symbol.into(),
            description: String::new(),
            quantity: Decimal::ONE,
            price: Decimal::ONE,
            amount: Decimal::ZERO,
            currency: Currency::USD,
            open_date: None,
            open_price: None,
            exchange_rate: None,
            amount_rsd: None,
            action_id: None,
        }
    }

    #[test]
    fn missing_file_is_noop() {
        let aliases = TickerAliases::load(Path::new("/no/such/file.json"));
        assert!(aliases.is_empty());
        assert_eq!(aliases.canonical("ARMN"), "ARMN");
    }

    #[test]
    fn invalid_json_is_noop() {
        let f = write_aliases("{ not json");
        let aliases = TickerAliases::load(f.path());
        assert!(aliases.is_empty());
    }

    #[test]
    fn remaps_known_and_passes_through_unknown() {
        let f = write_aliases(r#"{"ARMN": "ARIS", "BRK B": "BRK-B"}"#);
        let aliases = TickerAliases::load(f.path());
        assert_eq!(aliases.canonical("ARMN"), "ARIS");
        assert_eq!(aliases.canonical("BRK B"), "BRK-B");
        assert_eq!(aliases.canonical("MSFT"), "MSFT");
    }

    #[test]
    fn lookup_is_case_insensitive() {
        let f = write_aliases(r#"{"armn": "ARIS"}"#);
        let aliases = TickerAliases::load(f.path());
        assert_eq!(aliases.canonical("ARMN"), "ARIS");
        assert_eq!(aliases.canonical("ArMn"), "ARIS");
    }

    #[test]
    fn apply_rewrites_in_place() {
        let f = write_aliases(r#"{"ARMN": "ARIS"}"#);
        let aliases = TickerAliases::load(f.path());
        let mut txns = vec![txn("ARMN"), txn("MSFT")];
        aliases.apply(&mut txns);
        assert_eq!(txns[0].symbol, "ARIS");
        assert_eq!(txns[1].symbol, "MSFT");
    }

    #[test]
    fn ticker_parsed_from_ibkr_description() {
        assert_eq!(
            entity_from_description("BABA(US01609W1027) Cash Dividend USD 0.66 per Share"),
            Some(("BABA", "US01609W1027"))
        );
        assert_eq!(
            ticker_from_description("VOO(US9229083632) Payment in Lieu of Dividend"),
            Some("VOO")
        );
        // Withholding-tax rows carry the same prefix.
        assert_eq!(
            ticker_from_description("GOOG(US02079K1079) Cash Dividend USD 0.21 per Share - US Tax"),
            Some("GOOG")
        );
    }

    #[test]
    fn description_without_an_issuer_yields_nothing() {
        assert_eq!(ticker_from_description("Imported Trade MSFT"), None);
        assert_eq!(ticker_from_description(""), None);
        assert_eq!(ticker_from_description("(US123) leading paren"), None);
    }

    #[test]
    fn empty_map_apply_is_noop() {
        let aliases = TickerAliases::default();
        let mut txns = vec![txn("ARMN")];
        aliases.apply(&mut txns);
        assert_eq!(txns[0].symbol, "ARMN");
    }
}
