use chrono::NaiveDate;
use pretty_assertions::assert_eq;
use rust_decimal_macros::dec;

use ibkr_porez::ibkr_csv::parse_csv_activity;
use ibkr_porez::models::{Currency, TransactionType};

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/resources/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

// ---------------------------------------------------------------------------
// complex_activity.csv
// ---------------------------------------------------------------------------

#[test]
fn test_parse_csv_all_transactions() {
    let content = fixture("complex_activity.csv");
    let txns = parse_csv_activity(content.as_bytes()).unwrap();
    assert_eq!(txns.len(), 4); // 2 trades + 1 dividend + 1 withholding tax
}

#[test]
fn test_parse_csv_trades() {
    let content = fixture("complex_activity.csv");
    let txns = parse_csv_activity(content.as_bytes()).unwrap();
    let trades: Vec<_> = txns
        .iter()
        .filter(|t| t.r#type == TransactionType::Trade)
        .collect();
    assert_eq!(trades.len(), 2);

    // Prices carry the commission, as IBKR's own Closed Lot basis does:
    // the fixture's AAPL row is 10 @ 150 with a 1.00 fee, MSFT 100 @ 300
    // with 2.00. `amount` is the net cash and feeds no gains calculation.
    let aapl = &trades[0];
    assert_eq!(aapl.transaction_id, "csv-XML_AAPL_BUY_1");
    assert_eq!(aapl.symbol, "AAPL");
    assert_eq!(aapl.quantity, dec!(10));
    assert_eq!(aapl.price, dec!(150.10));
    assert_eq!(aapl.amount, dec!(1499));
    assert_eq!(aapl.currency, Currency::USD);
    assert_eq!(aapl.date, NaiveDate::from_ymd_opt(2023, 1, 1).unwrap());

    let msft = &trades[1];
    assert_eq!(msft.transaction_id, "csv-MSFT_ONLY_CSV");
    assert_eq!(msft.symbol, "MSFT");
    assert_eq!(msft.quantity, dec!(100));
    assert_eq!(msft.price, dec!(300.02));
    assert_eq!(msft.amount, dec!(29998));
}

#[test]
fn test_parse_csv_dividends() {
    let content = fixture("complex_activity.csv");
    let txns = parse_csv_activity(content.as_bytes()).unwrap();

    let dividends: Vec<_> = txns
        .iter()
        .filter(|t| t.r#type == TransactionType::Dividend)
        .collect();
    assert_eq!(dividends.len(), 1);
    assert_eq!(dividends[0].transaction_id, "csv-XML_DIV_KO");
    assert_eq!(dividends[0].symbol, "KO");
    assert_eq!(dividends[0].amount, dec!(50));
    assert_eq!(
        dividends[0].date,
        NaiveDate::from_ymd_opt(2023, 3, 15).unwrap()
    );
}

#[test]
fn test_parse_csv_withholding_tax() {
    let content = fixture("complex_activity.csv");
    let txns = parse_csv_activity(content.as_bytes()).unwrap();

    let wht: Vec<_> = txns
        .iter()
        .filter(|t| t.r#type == TransactionType::WithholdingTax)
        .collect();
    assert_eq!(wht.len(), 1);
    assert_eq!(wht[0].transaction_id, "csv-XML_TAX_KO");
    assert_eq!(wht[0].amount, dec!(-7.5));
}

/// Real IBKR statements omit the `Symbol` column from the income sections
/// entirely — the issuer only appears inside the description. Left as
/// "UNKNOWN", `report_income` would group unrelated issuers paid on the same
/// day into a single PP OPO declaration.
#[test]
fn dividend_symbol_recovered_from_description_when_column_absent() {
    let csv = "\
\"Dividends\",\"Header\",\"Data\",\"Currency\",\"Date\",\"Amount\",\"Description\"\n\
\"Dividends\",\"Data\",\"Data\",\"USD\",\"2024-07-12\",\"2\",\"BABA(US01609W1027) Cash Dividend USD 1.00 per Share (Ordinary Dividend)\"\n\
\"Withholding Tax\",\"Header\",\"Data\",\"Currency\",\"Date\",\"Amount\",\"Description\"\n\
\"Withholding Tax\",\"Data\",\"Data\",\"USD\",\"2024-09-16\",\"-1.5\",\"GOOG(US02079K1079) Cash Dividend USD 0.20 per Share - US Tax\"\n";

    let txns = parse_csv_activity(csv.as_bytes()).unwrap();
    let div = txns
        .iter()
        .find(|t| t.r#type == TransactionType::Dividend)
        .unwrap();
    assert_eq!(div.symbol, "BABA");

    let wht = txns
        .iter()
        .find(|t| t.r#type == TransactionType::WithholdingTax)
        .unwrap();
    assert_eq!(wht.symbol, "GOOG");
}

/// An explicit `Symbol` column still wins over the description.
#[test]
fn dividend_symbol_column_takes_precedence() {
    let content = fixture("complex_activity.csv");
    let txns = parse_csv_activity(content.as_bytes()).unwrap();
    let div = txns
        .iter()
        .find(|t| t.r#type == TransactionType::Dividend)
        .unwrap();
    assert_eq!(div.symbol, "KO", "description says only 'Dividend Payment'");
}

// ---------------------------------------------------------------------------
// Edge cases
// ---------------------------------------------------------------------------

#[test]
fn test_parse_empty_csv() {
    let txns = parse_csv_activity(b"" as &[u8]).unwrap();
    assert!(txns.is_empty());
}

#[test]
fn test_parse_csv_non_stock_skipped() {
    let csv = r#""Trades","Header","Data","Asset Category","Currency","Symbol","Date/Time","Quantity","T. Price","Proceeds","Transaction ID"
"Trades","Data","Order","Options","USD","AAPL 230120C00150000","2023-01-01","10","5","500","T1"
"#;
    let txns = parse_csv_activity(csv.as_bytes()).unwrap();
    assert!(txns.is_empty(), "non-stock asset should be skipped");
}

#[test]
fn test_parse_csv_fallback_tx_id() {
    let csv = r#""Trades","Header","Data","Asset Category","Currency","Symbol","Date/Time","Quantity","T. Price","Proceeds"
"Trades","Data","Order","Stocks","USD","AAPL","2023-01-01","10","150","1500"
"#;
    let txns = parse_csv_activity(csv.as_bytes()).unwrap();
    assert_eq!(txns.len(), 1);
    assert!(
        txns[0].transaction_id.starts_with("csv-"),
        "should synthesize csv- prefixed ID"
    );
}

#[test]
fn test_parse_csv_unknown_currency_skipped() {
    let csv = r#""Trades","Header","Data","Asset Category","Currency","Symbol","Date/Time","Quantity","T. Price","Proceeds","Transaction ID"
"Trades","Data","Order","Stocks","CHF","NESN","2023-01-01","10","100","1000","T1"
"#;
    let txns = parse_csv_activity(csv.as_bytes()).unwrap();
    assert!(txns.is_empty(), "unknown currency should be skipped");
}

#[test]
fn test_parse_csv_date_with_time() {
    let csv = r#""Trades","Header","Data","Asset Category","Currency","Symbol","Date/Time","Quantity","T. Price","Proceeds","Transaction ID"
"Trades","Data","Order","Stocks","USD","AAPL","2023-01-01, 10:30:00","10","150","1500","T1"
"#;
    let txns = parse_csv_activity(csv.as_bytes()).unwrap();
    assert_eq!(txns.len(), 1);
    assert_eq!(txns[0].date, NaiveDate::from_ymd_opt(2023, 1, 1).unwrap());
}

/// A statement imported before the cash-row id change stored its dividends
/// under `csv-{section}-{date}-{amount}-{currency}` with symbol `UNKNOWN`.
/// Importing the same statement again must replace those rows, not add a
/// second copy of each dividend and withholding.
#[test]
fn reimport_replaces_cash_rows_stored_under_legacy_ids() {
    use ibkr_porez::holidays::HolidayCalendar;
    use ibkr_porez::models::Transaction;
    use ibkr_porez::nbs::NBSClient;
    use ibkr_porez::storage::Storage;

    let tmp = tempfile::TempDir::new().unwrap();
    let storage = Storage::with_dir(tmp.path());
    let mut cal = HolidayCalendar::empty();
    cal.set_fallback(true);
    let nbs = NBSClient::with_base_url(&storage, &cal, "offline://nbs")
        .with_retries(1, std::time::Duration::ZERO);

    let date = NaiveDate::from_ymd_opt(2024, 12, 26).unwrap();
    let legacy = |id: &str, r#type: TransactionType, amount| Transaction {
        transaction_id: id.to_string(),
        date,
        r#type,
        symbol: "UNKNOWN".to_string(),
        description: String::new(),
        quantity: rust_decimal::Decimal::ZERO,
        price: rust_decimal::Decimal::ZERO,
        amount,
        currency: Currency::USD,
        open_date: None,
        open_price: None,
        exchange_rate: None,
        amount_rsd: None,
        action_id: None,
    };
    // The old ids collided, so of VOOG and VUG only one row was stored.
    storage
        .save_transactions(&[
            legacy(
                "csv-Dividends-2024-12-26-0.53-USD",
                TransactionType::Dividend,
                dec!(0.53),
            ),
            legacy(
                "csv-Withholding Tax-2024-12-26--0.08-USD",
                TransactionType::WithholdingTax,
                dec!(-0.08),
            ),
        ])
        .unwrap();

    let csv = "\
Dividends,Header,Data,Currency,Date,Amount,Description\n\
Dividends,Data,Data,USD,2024-12-26,0.53,\"VOOG(US9219325050) Payment in Lieu of Dividend (Ordinary Dividend)\"\n\
Dividends,Data,Data,USD,2024-12-26,0.53,\"VUG(US9229087369) Payment in Lieu of Dividend (Ordinary Dividend)\"\n\
Withholding Tax,Header,Data,Currency,Date,Amount,Description\n\
Withholding Tax,Data,Data,USD,2024-12-26,-0.08,\"VOOG(US9219325050) Payment in Lieu of Dividend - US Tax\"\n";

    let result = ibkr_porez::import::import_from_reader(&storage, &nbs, csv.as_bytes()).unwrap();

    let stored = storage.load_transactions();
    let mut symbols: Vec<(&str, TransactionType)> = stored
        .iter()
        .map(|t| (t.symbol.as_str(), t.r#type.clone()))
        .collect();
    symbols.sort_by_key(|(symbol, kind)| (*symbol, format!("{kind:?}")));
    assert_eq!(
        symbols,
        vec![
            ("VOOG", TransactionType::Dividend),
            ("VOOG", TransactionType::WithholdingTax),
            ("VUG", TransactionType::Dividend),
        ],
        "legacy rows are replaced, and the row the old ids lost is added"
    );
    assert_eq!((result.inserted, result.updated), (1, 2));

    // A second import of the same statement changes nothing.
    let again = ibkr_porez::import::import_from_reader(&storage, &nbs, csv.as_bytes()).unwrap();
    assert_eq!((again.inserted, again.updated), (0, 0));
    assert_eq!(storage.load_transactions().len(), 3);
}
