use anyhow::Result;
use chrono::{Datelike, NaiveDate, NaiveTime, Weekday};
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::str::FromStr;
use tracing::debug;

use crate::corporate_action::SplitEvent;
use crate::models::{Currency, Transaction, TransactionType};

/// Parse an IBKR Activity Statement CSV and return extracted transactions.
///
/// The CSV is section-based: rows are grouped under section names like "Trades",
/// "Dividends", "Withholding Tax". Each section has a "Header" row followed by
/// "Data" rows.
pub fn parse_csv_activity<R: BufRead>(reader: R) -> Result<Vec<Transaction>> {
    Ok(parse_csv_statement(reader)?.transactions)
}

/// Everything one statement carries that the tax engine needs.
pub struct ParsedStatement {
    pub transactions: Vec<Transaction>,
    pub splits: Vec<SplitEvent>,
    /// Ids that this statement's cash rows had under the older id scheme,
    /// `csv-{section}-{date}-{amount}-{currency}`. A stored row with one of
    /// these ids is the same cash row, so the import must replace it.
    pub superseded_ids: HashSet<String>,
}

pub fn parse_csv_statement<R: BufRead>(reader: R) -> Result<ParsedStatement> {
    let mut csv_reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(reader);

    let mut transactions = Vec::new();
    let mut splits: Vec<SplitEvent> = Vec::new();
    let mut superseded_ids: HashSet<String> = HashSet::new();
    let mut trades_header: Option<HashMap<String, usize>> = None;
    let mut divs_header: Option<HashMap<String, usize>> = None;
    let mut actions_header: Option<HashMap<String, usize>> = None;

    for result in csv_reader.records() {
        let Ok(record) = result else { continue };

        if record.is_empty() {
            continue;
        }

        let section = record.get(0).unwrap_or("");
        let discriminator = record.get(1).unwrap_or("");

        if discriminator == "Header" {
            let header_map: HashMap<String, usize> = record
                .iter()
                .enumerate()
                .map(|(i, col)| (col.to_string(), i))
                .collect();

            match section {
                "Trades" => trades_header = Some(header_map),
                "Dividends" | "Withholding Tax" => divs_header = Some(header_map),
                "Corporate Actions" => actions_header = Some(header_map),
                _ => {}
            }
            continue;
        }

        if discriminator == "Data" {
            match section {
                "Trades" => {
                    if let Some(ref header) = trades_header
                        && let Some(t) = parse_trade_row(&record, header)
                    {
                        transactions.push(t);
                    }
                }
                "Dividends" | "Withholding Tax" => {
                    if let Some(ref header) = divs_header
                        && let Some((t, legacy_id)) = parse_dividend_row(&record, header, section)
                    {
                        superseded_ids.extend(legacy_id);
                        transactions.push(t);
                    }
                }
                "Corporate Actions" => {
                    if let Some(ref header) = actions_header
                        && let Some(e) = parse_corporate_action_row(&record, header)
                    {
                        splits.push(e);
                    }
                }
                _ => {}
            }
        }
    }

    let splits = crate::corporate_action::normalize(splits);
    debug!(
        count = transactions.len(),
        splits = splits.len(),
        "parsed CSV statement"
    );
    Ok(ParsedStatement {
        transactions,
        splits,
        superseded_ids,
    })
}

/// One `Corporate Actions` row. The section has no `Symbol` column — like
/// `Dividends`, the issuer lives in the description — and it mixes splits with
/// ISIN changes, so non-splits fall out here as `None`.
fn parse_corporate_action_row(
    record: &csv::StringRecord,
    header: &HashMap<String, usize>,
) -> Option<SplitEvent> {
    let date_str = get_field(record, header, "Report Date")?;
    let description = get_field(record, header, "Description")?;
    let date = NaiveDate::parse_from_str(date_str, "%Y-%m-%d").ok()?;
    SplitEvent::parse(description, date)
}

fn get_field<'a>(
    record: &'a csv::StringRecord,
    header: &HashMap<String, usize>,
    name: &str,
) -> Option<&'a str> {
    let &idx = header.get(name)?;
    let val = record.get(idx)?;
    if val.is_empty() { None } else { Some(val) }
}

fn parse_trade_row(
    record: &csv::StringRecord,
    header: &HashMap<String, usize>,
) -> Option<Transaction> {
    let asset_cat = get_field(record, header, "Asset Category").unwrap_or("");
    if !asset_cat.is_empty() && asset_cat != "Stocks" && asset_cat != "Equity" {
        return None;
    }

    let symbol = get_field(record, header, "Symbol")?;
    let dt_str = get_field(record, header, "Date/Time")?;
    let qty_str = get_field(record, header, "Quantity")?;
    let price_str = get_field(record, header, "T. Price")?;
    let curr_str = get_field(record, header, "Currency")?;
    let proceeds_str = get_field(record, header, "Proceeds").unwrap_or("0");
    let comm_str = get_field(record, header, "Comm/Fee").unwrap_or("0");

    let date = parse_csv_date(dt_str)?;
    let currency = Currency::from_code(curr_str)?;
    let quantity = Decimal::from_str(&qty_str.replace(',', "")).ok()?;
    let raw_price = Decimal::from_str(&price_str.replace(',', "")).ok()?;
    let proceeds = Decimal::from_str(&proceeds_str.replace(',', "")).unwrap_or_default();
    // IBKR reports Comm/Fee as a negative number on both sides of a trade.
    let commission = Decimal::from_str(&comm_str.replace(',', "")).unwrap_or_default();

    let price = with_commission(raw_price, quantity, commission);
    let amount = proceeds + commission;

    let tx_id = get_field(record, header, "Transaction ID").map_or_else(
        || format!("csv-{symbol}-{dt_str}-{qty_str}-{price_str}"),
        String::from,
    );

    Some(Transaction {
        transaction_id: tx_id,
        date,
        r#type: TransactionType::Trade,
        symbol: symbol.to_string(),
        description: format!("Imported Trade {symbol}"),
        quantity,
        price,
        amount,
        currency,
        open_date: None,
        open_price: None,
        exchange_rate: None,
        amount_rsd: None,
        action_id: None,
    })
}

/// Compact, stable discriminator drawn from a cash-row description.
/// Deliberately not a hash: these ids are written to disk, so they must not
/// change when the toolchain does.
fn description_slug(description: &str) -> String {
    let mut out = String::with_capacity(32);
    let mut last_dash = true;
    for ch in description.chars() {
        if out.len() >= 32 {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            out.extend(ch.to_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

/// Folds the trade commission into the per-share price, which is what the
/// FIFO engine multiplies out into the acquisition and disposal values.
///
/// A purchase costs more per share than the quoted price and a sale nets
/// less, so the commission moves the price toward the taxpayer on both sides.
/// This reproduces the basis IBKR itself prints in its `Closed Lot` rows: a
/// 2-share buy at 194.38 with a $1.00 commission is booked at 194.88.
pub(crate) fn with_commission(price: Decimal, quantity: Decimal, commission: Decimal) -> Decimal {
    if quantity.is_zero() || commission.is_zero() {
        return price;
    }
    let per_share = commission.abs() / quantity.abs();
    if quantity > Decimal::ZERO {
        price + per_share
    } else {
        price - per_share
    }
}

/// Returns the row and, when its id is generated, the id the older scheme
/// gave the same row.
fn parse_dividend_row(
    record: &csv::StringRecord,
    header: &HashMap<String, usize>,
    section: &str,
) -> Option<(Transaction, Option<String>)> {
    let dt_str = get_field(record, header, "Date")?;
    let amount_str = get_field(record, header, "Amount")?;
    let curr_str = get_field(record, header, "Currency")?;
    let description = get_field(record, header, "Description").unwrap_or(section);
    // IBKR's `Dividends` / `Withholding Tax` CSV sections have no `Symbol`
    // column — the issuer only appears inside the description. Without this
    // every income row lands as "UNKNOWN", and `report_income` groups by
    // (date, symbol), silently merging unrelated issuers paid on the same
    // day into a single PP OPO declaration.
    let symbol = get_field(record, header, "Symbol")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| crate::ticker_alias::ticker_from_description(description))
        .unwrap_or("UNKNOWN");

    let date = NaiveDate::parse_from_str(dt_str, "%Y-%m-%d").ok()?;
    let currency = Currency::from_code(curr_str)?;
    let amount = Decimal::from_str(&amount_str.replace(',', "")).ok()?;

    let tx_type = if section == "Dividends" {
        TransactionType::Dividend
    } else {
        TransactionType::WithholdingTax
    };

    let broker_id = get_field(record, header, "Transaction ID");
    // Stored rows from earlier imports have this id. The new id below does
    // not match it, and `merge_transactions` also misses the row by key,
    // because the symbol changed from `UNKNOWN` to the parsed ticker.
    let legacy_id = broker_id
        .is_none()
        .then(|| format!("csv-{section}-{dt_str}-{amount_str}-{curr_str}"));

    let tx_id = broker_id.map_or_else(
        // Section, date, amount and currency do not identify a cash row.
        // IBKR pays a dividend and a payment-in-lieu on the same day for the
        // same holding, and two ETFs can pay the same cent amount on the same
        // date. Colliding ids make `merge_transactions` treat the second row
        // as an edit of the first and silently drop it — four rows were lost
        // that way in a real statement. The issuer and a slug of the
        // description separate them.
        || {
            format!(
                "csv-{section}-{symbol}-{dt_str}-{amount_str}-{curr_str}-{}",
                description_slug(description)
            )
        },
        String::from,
    );

    let txn = Transaction {
        transaction_id: tx_id,
        date,
        r#type: tx_type,
        symbol: symbol.to_string(),
        description: description.to_string(),
        quantity: Decimal::ZERO,
        price: Decimal::ZERO,
        amount,
        currency,
        open_date: None,
        open_price: None,
        exchange_rate: None,
        amount_rsd: None,
        action_id: None,
    };
    Some((txn, legacy_id))
}

/// Trade date of an Activity Statement `Date/Time` such as
/// `"2024-07-28, 20:00:00"` (US Eastern).
///
/// IBKR's overnight session opens at 20:00 ET, and its fills belong to the
/// next trading day: the Flex report dates a Sunday 20:00 fill Monday. Keeping
/// the clock date would leave the CSV row unmatched by its Flex copy, and the
/// trade would be stored twice.
fn parse_csv_date(s: &str) -> Option<NaiveDate> {
    let (date_part, time_part) = s
        .split_once(',')
        .or_else(|| s.split_once(' '))
        .map_or((s, ""), |(d, t)| (d.trim(), t.trim()));
    let date = NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok()?;
    let overnight = NaiveTime::parse_from_str(time_part, "%H:%M:%S")
        .is_ok_and(|t| t >= NaiveTime::from_hms_opt(20, 0, 0).unwrap());
    if !overnight {
        return Some(date);
    }
    // ponytail: skips weekends only; a fill the evening before a US market
    // holiday lands on the holiday. Use the holiday calendar if that matters.
    let mut next = date.succ_opt()?;
    while matches!(next.weekday(), Weekday::Sat | Weekday::Sun) {
        next = next.succ_opt()?;
    }
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    /// An overnight-session fill takes the next trading day, as Flex dates it.
    #[test]
    fn overnight_fill_takes_next_trading_day() {
        let d = |s| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        // Sunday 20:00 ET fill: Flex says Monday.
        assert_eq!(
            parse_csv_date("2024-07-28, 20:00:00"),
            Some(d("2024-07-29"))
        );
        assert_eq!(
            parse_csv_date("2024-11-17, 20:03:42"),
            Some(d("2024-11-18"))
        );
        // Regular session keeps its date.
        assert_eq!(
            parse_csv_date("2024-07-29, 09:30:01"),
            Some(d("2024-07-29"))
        );
        assert_eq!(
            parse_csv_date("2024-07-29, 19:59:59"),
            Some(d("2024-07-29"))
        );
        // Friday evening rolls past the weekend.
        assert_eq!(
            parse_csv_date("2024-07-26, 20:00:00"),
            Some(d("2024-07-29"))
        );
        // No time part.
        assert_eq!(parse_csv_date("2024-07-28"), Some(d("2024-07-28")));
    }

    /// A generated cash-row id reports the id the older scheme gave the same
    /// row, so the import can replace a stored copy. A broker id never changed,
    /// so it supersedes nothing.
    #[test]
    fn generated_cash_row_ids_report_their_legacy_id() {
        let csv = "\
Dividends,Header,Data,Currency,Date,Amount,Description\n\
Dividends,Data,Data,USD,2025-03-13,0.17,\"KNSL(US49714P1084) Cash Dividend USD 0.17 per Share (Ordinary Dividend)\"\n\
Withholding Tax,Header,Data,Currency,Date,Amount,Description,Transaction ID\n\
Withholding Tax,Data,Data,USD,2025-03-13,-0.03,\"KNSL(US49714P1084) Cash Dividend USD 0.17 per Share - US Tax\",T-42\n";

        let parsed = parse_csv_statement(csv.as_bytes()).unwrap();
        assert_eq!(parsed.transactions.len(), 2);
        assert_eq!(
            parsed.superseded_ids,
            HashSet::from(["csv-Dividends-2025-03-13-0.17-USD".to_string()])
        );
        assert!(
            !parsed
                .superseded_ids
                .contains(&parsed.transactions[0].transaction_id),
            "the new id is never superseded by itself"
        );
    }

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!(
            "{}/tests/resources/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    /// Two cash rows differing only by description must not share an id:
    /// `merge_transactions` matches by id first, so a collision silently
    /// drops one of them. Both pairs below are verbatim from a real
    /// statement — VOOG/VUG paid the same cent on the same day, and KNSL
    /// paid a dividend and a payment-in-lieu on the same day.
    #[test]
    fn colliding_cash_rows_get_distinct_ids() {
        let csv = "\
Dividends,Header,Data,Currency,Date,Amount,Description\n\
Dividends,Data,Data,USD,2024-12-26,0.53,\"VOOG(US9219325050) Payment in Lieu of Dividend (Ordinary Dividend)\"\n\
Dividends,Data,Data,USD,2024-12-26,0.53,\"VUG(US9229087369) Payment in Lieu of Dividend (Ordinary Dividend)\"\n\
Dividends,Data,Data,USD,2025-03-13,0.17,\"KNSL(US49714P1084) Cash Dividend USD 0.17 per Share (Ordinary Dividend)\"\n\
Dividends,Data,Data,USD,2025-03-13,0.17,\"KNSL(US49714P1084) Payment in Lieu of Dividend (Ordinary Dividend)\"\n";

        let txns = parse_csv_activity(csv.as_bytes()).unwrap();
        assert_eq!(txns.len(), 4, "every row survives parsing");

        let ids: std::collections::HashSet<&str> =
            txns.iter().map(|t| t.transaction_id.as_str()).collect();
        assert_eq!(ids.len(), 4, "ids must be unique: {ids:?}");

        // Different issuers, same amount and date.
        assert_eq!(txns[0].symbol, "VOOG");
        assert_eq!(txns[1].symbol, "VUG");
        // Same issuer, separated by the description alone.
        assert_eq!(txns[2].symbol, "KNSL");
        assert_eq!(txns[3].symbol, "KNSL");
        assert_ne!(txns[2].transaction_id, txns[3].transaction_id);
    }

    /// A real `Transaction ID` column always wins over the derived one.
    #[test]
    fn explicit_transaction_id_is_kept() {
        let content = fixture("complex_activity.csv");
        let txns = parse_csv_activity(content.as_bytes()).unwrap();
        assert!(
            txns.iter().any(|t| t.transaction_id == "csv-XML_DIV_KO"),
            "the statement's own id is used verbatim"
        );
    }

    #[test]
    fn description_slug_is_bounded_and_stable() {
        assert_eq!(
            description_slug("KNSL(US49714P1084) Cash Dividend USD 0.17 per Share"),
            "knsl-us49714p1084-cash-dividend"
        );
        assert_eq!(description_slug(""), "");
        assert_eq!(description_slug("---"), "");
    }

    /// Reproduces the basis IBKR prints in its own `Closed Lot` rows for a
    /// real AAPL sale, so the declaration agrees with the broker's PDF.
    #[test]
    fn commission_is_folded_into_the_share_price() {
        // Buy 2 @ 194.38, $1.00 commission -> IBKR books the lot at 194.88.
        assert_eq!(
            with_commission(dec!(194.38), dec!(2), dec!(-1.00)),
            dec!(194.88)
        );
        // Buy 5 @ 229.45, $1.00 -> 229.65.
        assert_eq!(
            with_commission(dec!(229.45), dec!(5), dec!(-1.00)),
            dec!(229.65)
        );
        // A sale nets less per share: 10 @ 223.95 with $1.06.
        assert_eq!(
            with_commission(dec!(223.95), dec!(-10), dec!(-1.06)),
            dec!(223.844)
        );
    }

    /// Commission is reported negative, but a positive value must not flip the
    /// direction — the side is decided by the quantity alone.
    #[test]
    fn commission_sign_does_not_decide_the_direction() {
        assert_eq!(
            with_commission(dec!(100), dec!(2), dec!(1)),
            with_commission(dec!(100), dec!(2), dec!(-1))
        );
    }

    #[test]
    fn missing_or_zero_commission_leaves_the_price_alone() {
        assert_eq!(
            with_commission(dec!(194.38), dec!(2), Decimal::ZERO),
            dec!(194.38)
        );
        assert_eq!(
            with_commission(dec!(194.38), Decimal::ZERO, dec!(-1)),
            dec!(194.38)
        );
    }

    /// The section header has no `Symbol` column and the rows mix splits with
    /// ISIN changes; both shapes are taken verbatim from a real statement.
    #[test]
    fn parses_splits_and_skips_isin_changes() {
        let csv = "\
Corporate Actions,Header,Asset Category,Currency,Report Date,Date/Time,Description,Quantity,Proceeds,Value,Realized P/L,Code\n\
Corporate Actions,Data,Stocks,USD,2024-06-10,\"2024-06-07, 20:25:00\",\"NVDA(US67066G1040) Split 10 for 1 (NVDA, NVIDIA CORP, US67066G1040)\",36,0,0,0,\n\
Corporate Actions,Data,Stocks,USD,2024-12-04,\"2024-12-03, 20:25:00\",\"ANET(US0404131064) Split 4 for 1 (ANET, ARISTA NETWORKS INC, US0404132054)\",20,0,0,0,\n\
Corporate Actions,Data,Stocks,USD,2024-12-04,\"2024-12-03, 20:25:00\",\"ANET(US0404131064) Split 4 for 1 (ANET.OLD, ARISTA NETWORKS INC, US0404131064)\",-5,0,0,0,\n\
Corporate Actions,Data,Stocks,USD,2025-05-27,\"2025-05-26, 20:25:00\",\"RKLB(US7731221062) CUSIP/ISIN Change to (US7731211089) (RKLB, ROCKET LAB CORP, US7731211089)\",10,0,0,0,\n";

        let parsed = parse_csv_statement(csv.as_bytes()).unwrap();
        let symbols: Vec<&str> = parsed.splits.iter().map(|s| s.symbol.as_str()).collect();
        assert_eq!(symbols, vec!["ANET", "NVDA"], "ISIN change is not a split");
        assert_eq!(parsed.splits.len(), 2, "the +new/-old pair is one event");
    }
}
