use chrono::NaiveDate;
use ibkr_porez::corporate_action::SplitEvent;
use ibkr_porez::holidays::HolidayCalendar;
use ibkr_porez::models::{Currency, Transaction, TransactionType};
use ibkr_porez::nbs::NBSClient;
use ibkr_porez::storage::Storage;
use ibkr_porez::tax::TaxCalculator;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;

fn make_trade(
    symbol: &str,
    date: &str,
    quantity: Decimal,
    price: Decimal,
    currency: Currency,
) -> Transaction {
    Transaction {
        transaction_id: format!("t-{symbol}-{date}-{quantity}"),
        date: NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap(),
        r#type: TransactionType::Trade,
        symbol: symbol.to_string(),
        description: String::new(),
        quantity,
        price,
        amount: quantity * price,
        currency,
        open_date: None,
        open_price: None,
        exchange_rate: None,
        amount_rsd: None,
        action_id: None,
    }
}

/// Unroutable scheme so tests never hit the real NBS API. reqwest rejects it
/// before opening a socket, which a dead port does not: on Windows connecting
/// to one blocks for seconds instead of being refused outright.
const FAKE_NBS_URL: &str = "offline://nbs";

fn setup_with_rates(rates: &[(&str, &str, &str)]) -> (tempfile::TempDir, Storage, HolidayCalendar) {
    let tmp = tempfile::TempDir::new().unwrap();
    let storage = Storage::with_dir(tmp.path());

    let mut rate_map = indexmap::IndexMap::new();
    for (date, currency, rate) in rates {
        let key = format!("{date}_{currency}");
        rate_map.insert(key, rate.to_string());
    }
    storage.write_rates(&rate_map).unwrap();

    let mut cal = HolidayCalendar::empty();
    cal.set_fallback(true);

    (tmp, storage, cal)
}

fn nbs_offline<'a>(storage: &'a Storage, cal: &'a HolidayCalendar) -> NBSClient<'a> {
    // Single attempt with no delay: the production retry-with-backoff would
    // otherwise add seconds per lookup.
    NBSClient::with_base_url(storage, cal, FAKE_NBS_URL).with_retries(1, std::time::Duration::ZERO)
}

#[test]
fn test_fifo_single_buy_single_sell() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2023-01-15", "USD", "117.5"),
        ("2023-06-15", "USD", "108.0"),
    ]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    let txns = vec![
        make_trade("AAPL", "2023-01-15", dec!(10), dec!(150.0), Currency::USD),
        make_trade("AAPL", "2023-06-15", dec!(-10), dec!(170.0), Currency::USD),
    ];

    let entries = calc.process_trades(&txns).unwrap();
    assert_eq!(entries.len(), 1);

    let e = &entries[0];
    assert_eq!(e.ticker, "AAPL");
    assert_eq!(e.quantity, dec!(10));
    assert_eq!(e.sale_date, NaiveDate::from_ymd_opt(2023, 6, 15).unwrap());
    assert_eq!(
        e.purchase_date,
        NaiveDate::from_ymd_opt(2023, 1, 15).unwrap()
    );
    assert_eq!(e.sale_price, dec!(170.0));
    assert_eq!(e.purchase_price, dec!(150.0));
    assert!(!e.is_tax_exempt);
}

#[test]
fn test_fifo_partial_lot_consumption() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2023-01-10", "USD", "100.0"),
        ("2023-03-01", "USD", "100.0"),
        ("2023-06-01", "USD", "100.0"),
    ]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    let txns = vec![
        make_trade("VOO", "2023-01-10", dec!(20), dec!(100.0), Currency::USD),
        make_trade("VOO", "2023-03-01", dec!(-5), dec!(110.0), Currency::USD),
        make_trade("VOO", "2023-06-01", dec!(-8), dec!(120.0), Currency::USD),
    ];

    let entries = calc.process_trades(&txns).unwrap();
    assert_eq!(entries.len(), 2);

    // First sell: 5 from the lot of 20
    assert_eq!(entries[0].quantity, dec!(5));
    assert_eq!(
        entries[0].purchase_date,
        NaiveDate::from_ymd_opt(2023, 1, 10).unwrap()
    );
    assert_eq!(entries[0].purchase_price, dec!(100.0));

    // Second sell: 8 from remaining 15 in the lot
    assert_eq!(entries[1].quantity, dec!(8));
    assert_eq!(
        entries[1].purchase_date,
        NaiveDate::from_ymd_opt(2023, 1, 10).unwrap()
    );
    assert_eq!(entries[1].purchase_price, dec!(100.0));
}

#[test]
fn test_fifo_multi_lot_sell() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2023-01-10", "USD", "100.0"),
        ("2023-02-10", "USD", "100.0"),
        ("2023-06-01", "USD", "100.0"),
    ]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    let txns = vec![
        make_trade("VOO", "2023-01-10", dec!(5), dec!(100.0), Currency::USD),
        make_trade("VOO", "2023-02-10", dec!(5), dec!(110.0), Currency::USD),
        make_trade("VOO", "2023-06-01", dec!(-8), dec!(120.0), Currency::USD),
    ];

    let entries = calc.process_trades(&txns).unwrap();
    assert_eq!(entries.len(), 2);

    assert_eq!(entries[0].quantity, dec!(5));
    assert_eq!(entries[0].purchase_price, dec!(100.0));
    assert_eq!(
        entries[0].purchase_date,
        NaiveDate::from_ymd_opt(2023, 1, 10).unwrap()
    );

    assert_eq!(entries[1].quantity, dec!(3));
    assert_eq!(entries[1].purchase_price, dec!(110.0));
    assert_eq!(
        entries[1].purchase_date,
        NaiveDate::from_ymd_opt(2023, 2, 10).unwrap()
    );
}

#[test]
fn test_fifo_empty_inventory_zero_cost_basis() {
    let (_tmp, storage, cal) = setup_with_rates(&[("2023-06-01", "USD", "100.0")]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    let txns = vec![make_trade(
        "TSLA",
        "2023-06-01",
        dec!(-10),
        dec!(200.0),
        Currency::USD,
    )];

    let entries = calc.process_trades(&txns).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].purchase_price, dec!(0));
    assert_eq!(entries[0].purchase_date, entries[0].sale_date);
}

#[test]
fn test_ten_year_exemption() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2010-03-15", "USD", "80.0"),
        ("2020-04-01", "USD", "120.0"),
    ]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    let txns = vec![
        make_trade("IBM", "2010-03-15", dec!(10), dec!(100.0), Currency::USD),
        make_trade("IBM", "2020-04-01", dec!(-10), dec!(200.0), Currency::USD),
    ];

    let entries = calc.process_trades(&txns).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].is_tax_exempt);
}

#[test]
fn test_ten_year_exemption_not_reached() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2015-03-15", "USD", "80.0"),
        ("2024-03-14", "USD", "120.0"),
    ]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    let txns = vec![
        make_trade("IBM", "2015-03-15", dec!(10), dec!(100.0), Currency::USD),
        make_trade("IBM", "2024-03-14", dec!(-10), dec!(200.0), Currency::USD),
    ];

    let entries = calc.process_trades(&txns).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].is_tax_exempt);
}

#[test]
fn test_ten_year_leap_day_feb29() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2016-02-29", "USD", "100.0"),
        ("2026-02-28", "USD", "100.0"),
    ]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    // Feb 29, 2016 + 10 years = Feb 28, 2026 (non-leap year)
    let txns = vec![
        make_trade("MSFT", "2016-02-29", dec!(10), dec!(50.0), Currency::USD),
        make_trade("MSFT", "2026-02-28", dec!(-10), dec!(300.0), Currency::USD),
    ];

    let entries = calc.process_trades(&txns).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].is_tax_exempt);
}

#[test]
fn test_force_mode_no_rate_errors_when_cache_empty() {
    let (_tmp, storage, cal) = setup_with_rates(&[]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::with_force(&nbs, true);

    let txns = vec![
        make_trade("AAPL", "2023-01-15", dec!(10), dec!(150.0), Currency::USD),
        make_trade("AAPL", "2023-06-15", dec!(-10), dec!(170.0), Currency::USD),
    ];

    let result = calc.process_trades(&txns);
    assert!(
        result.is_err(),
        "force mode with empty cache should still error"
    );
}

#[test]
fn test_force_mode_uses_nearest_cached_rate() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2023-01-15", "USD", "117.50"),
        // No rate on 2023-06-15, but there's one from Jan that the force lookback should find
    ]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::with_force(&nbs, true);

    let txns = vec![
        make_trade("AAPL", "2023-01-15", dec!(10), dec!(150.0), Currency::USD),
        make_trade("AAPL", "2023-06-15", dec!(-10), dec!(170.0), Currency::USD),
    ];

    let entries = calc.process_trades(&txns).unwrap();
    assert_eq!(entries.len(), 1);
    // Force mode should use cached rate from 2023-01-15 for the sale date
    assert_eq!(entries[0].sale_exchange_rate, dec!(117.5));
}

#[test]
fn test_normal_mode_no_rate_errors() {
    let (_tmp, storage, cal) = setup_with_rates(&[]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    let txns = vec![
        make_trade("AAPL", "2023-01-15", dec!(10), dec!(150.0), Currency::USD),
        make_trade("AAPL", "2023-06-15", dec!(-10), dec!(170.0), Currency::USD),
    ];

    let result = calc.process_trades(&txns);
    assert!(result.is_err());
}

#[test]
fn test_non_trade_transactions_ignored() {
    let (_tmp, storage, cal) = setup_with_rates(&[("2023-03-15", "USD", "100.0")]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    let txns = vec![Transaction {
        transaction_id: "div-1".into(),
        date: NaiveDate::from_ymd_opt(2023, 3, 15).unwrap(),
        r#type: TransactionType::Dividend,
        symbol: "AAPL".into(),
        description: String::new(),
        quantity: Decimal::ZERO,
        price: Decimal::ZERO,
        amount: dec!(50.0),
        currency: Currency::USD,
        open_date: None,
        open_price: None,
        exchange_rate: None,
        amount_rsd: None,
        action_id: None,
    }];

    let entries = calc.process_trades(&txns).unwrap();
    assert!(entries.is_empty());
}

#[test]
fn test_rsd_amounts_correctly_computed() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2023-01-15", "USD", "117.50"),
        ("2023-06-15", "USD", "108.00"),
    ]);

    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    let txns = vec![
        make_trade("A", "2023-01-15", dec!(10), dec!(100.0), Currency::USD),
        make_trade("A", "2023-06-15", dec!(-10), dec!(120.0), Currency::USD),
    ];

    let entries = calc.process_trades(&txns).unwrap();
    assert_eq!(entries.len(), 1);
    let e = &entries[0];

    // sale: 10 * 120 * 108 = 129600
    assert_eq!(e.sale_value_rsd, dec!(129600.00));
    // purchase: 10 * 100 * 117.5 = 117500
    assert_eq!(e.purchase_value_rsd, dec!(117500.00));
    assert_eq!(e.capital_gain_rsd, dec!(12100.00));
}

// ---------------------------------------------------------------------------
// FIFO robustness: same-day ordering, uncovered sales, IBKR cost-basis fallback
// ---------------------------------------------------------------------------

/// A same-day buy listed *after* the sell in the source must still cover it:
/// the engine orders buys before sells within a date, so no spurious uncovered
/// sale is produced.
#[test]
fn test_same_day_buy_after_sell_is_ordered_before() {
    let (_tmp, storage, cal) = setup_with_rates(&[("2023-03-01", "USD", "100.0")]);
    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    // Sell appears first in the input, buy second — both on the same day.
    let txns = vec![
        make_trade("AAPL", "2023-03-01", dec!(-5), dec!(110.0), Currency::USD),
        make_trade("AAPL", "2023-03-01", dec!(5), dec!(100.0), Currency::USD),
    ];

    let entries = calc.process_trades(&txns).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].quantity, dec!(5));
    assert_eq!(entries[0].purchase_price, dec!(100.0));
    assert_eq!(entries[0].sale_price, dec!(110.0));
    assert!(calc.warnings().is_empty(), "covered sale must not warn");
}

/// A sale with no matching purchase and no IBKR opening-lot data falls back to a
/// zero cost basis *and* records a loud warning.
#[test]
fn test_uncovered_sale_warns_and_defaults_basis_to_zero() {
    let (_tmp, storage, cal) = setup_with_rates(&[("2023-06-15", "USD", "100.0")]);
    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    let txns = vec![make_trade(
        "VOO",
        "2023-06-15",
        dec!(-10),
        dec!(170.0),
        Currency::USD,
    )];

    let entries = calc.process_trades(&txns).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].purchase_price, dec!(0));
    assert_eq!(entries[0].purchase_date, entries[0].sale_date);

    let warnings = calc.warnings();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].symbol, "VOO");
    assert_eq!(warnings[0].quantity, dec!(10));
    assert_eq!(
        warnings[0].sale_date,
        NaiveDate::from_ymd_opt(2023, 6, 15).unwrap()
    );
}

/// When no in-memory lot exists but the closing trade carries IBKR's own opening
/// lot (origTradeDate / origTradePrice), that basis is used and no warning fires.
#[test]
fn test_uncovered_sale_uses_ibkr_open_lot_when_present() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2023-01-10", "USD", "117.5"),
        ("2023-06-15", "USD", "108.0"),
    ]);
    let nbs = nbs_offline(&storage, &cal);
    let calc = TaxCalculator::new(&nbs);

    let sell = Transaction {
        transaction_id: "t-MSFT-close".to_string(),
        date: NaiveDate::from_ymd_opt(2023, 6, 15).unwrap(),
        r#type: TransactionType::Trade,
        symbol: "MSFT".to_string(),
        description: String::new(),
        quantity: dec!(-10),
        price: dec!(170.0),
        amount: dec!(-1700.0),
        currency: Currency::USD,
        open_date: Some(NaiveDate::from_ymd_opt(2023, 1, 10).unwrap()),
        open_price: Some(dec!(150.0)),
        exchange_rate: None,
        amount_rsd: None,
        action_id: None,
    };

    let entries = calc.process_trades(&[sell]).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].purchase_date,
        NaiveDate::from_ymd_opt(2023, 1, 10).unwrap()
    );
    assert_eq!(entries[0].purchase_price, dec!(150.0));
    assert!(
        calc.warnings().is_empty(),
        "IBKR-provided basis must not warn"
    );
}

// ── share splits ─────────────────────────────────────────────

fn split(symbol: &str, date: &str, num: Decimal, den: Decimal) -> SplitEvent {
    SplitEvent {
        symbol: symbol.to_string(),
        date: NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap(),
        numerator: num,
        denominator: den,
    }
}

/// The real NVDA case: 4 shares held over a 10-for-1 split become 40, so a
/// later sale of 20 is fully covered. Without the split the engine sees only
/// 4 shares, reports 16 as uncovered with a zero cost basis, and prices the
/// matched ones ten times too high.
#[test]
fn split_covers_a_sale_that_would_otherwise_be_uncovered() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2024-04-16", "USD", "108.00"),
        ("2024-07-24", "USD", "108.00"),
    ]);
    let nbs = nbs_offline(&storage, &cal);

    let txns = vec![
        make_trade("NVDA", "2024-04-16", dec!(4), dec!(870), Currency::USD),
        make_trade("NVDA", "2024-07-24", dec!(-20), dec!(116), Currency::USD),
    ];

    let without = TaxCalculator::new(&nbs).process_trades(&txns).unwrap();
    assert!(
        !without.is_empty(),
        "baseline: the sale is reported somehow"
    );
    let uncovered: Decimal = without
        .iter()
        .filter(|e| e.purchase_price.is_zero())
        .map(|e| e.quantity)
        .sum();
    assert_eq!(
        uncovered,
        dec!(16),
        "16 shares have no lot without the split"
    );

    let with = TaxCalculator::new(&nbs)
        .with_splits(vec![split("NVDA", "2024-06-10", dec!(10), dec!(1))])
        .process_trades(&txns)
        .unwrap();
    assert!(
        with.iter().all(|e| !e.purchase_price.is_zero()),
        "every share is covered once the split is applied"
    );
    let sold: Decimal = with.iter().map(|e| e.quantity).sum();
    assert_eq!(sold, dec!(20));
    // 870 paid per pre-split share is 87 per post-split share.
    assert_eq!(with[0].purchase_price, dec!(87));
}

/// A trade dated on or after the split is already quoted post-split and must
/// not be adjusted again.
#[test]
fn split_leaves_later_purchases_alone() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2024-07-08", "USD", "108.00"),
        ("2024-08-01", "USD", "108.00"),
    ]);
    let nbs = nbs_offline(&storage, &cal);

    let txns = vec![
        make_trade("NVDA", "2024-07-08", dec!(5), dec!(129), Currency::USD),
        make_trade("NVDA", "2024-08-01", dec!(-5), dec!(130), Currency::USD),
    ];
    let entries = TaxCalculator::new(&nbs)
        .with_splits(vec![split("NVDA", "2024-06-10", dec!(10), dec!(1))])
        .process_trades(&txns)
        .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].purchase_price,
        dec!(129),
        "bought after the split"
    );
    assert_eq!(entries[0].quantity, dec!(5));
}

/// GSAT's 1-for-15 shrinks the position instead of growing it.
#[test]
fn reverse_split_shrinks_the_position() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2025-01-10", "USD", "108.00"),
        ("2025-03-01", "USD", "108.00"),
    ]);
    let nbs = nbs_offline(&storage, &cal);

    let txns = vec![
        make_trade("GSAT", "2025-01-10", dec!(15), dec!(2), Currency::USD),
        make_trade("GSAT", "2025-03-01", dec!(-1), dec!(30), Currency::USD),
    ];
    let entries = TaxCalculator::new(&nbs)
        .with_splits(vec![split("GSAT", "2025-02-11", dec!(1), dec!(15))])
        .process_trades(&txns)
        .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].quantity, dec!(1));
    // 15 shares at $2 become 1 share at $30 — no gain, no loss.
    assert_eq!(entries[0].purchase_price, dec!(30));
}

/// A split stored under the old ticker must restate the lots after they are
/// renamed to the new ticker. Otherwise the pre-split purchase covers only a
/// tenth of the post-split sale.
#[test]
fn split_under_an_aliased_ticker_restates_the_renamed_lots() {
    use std::io::Write;

    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2024-01-10", "USD", "100.00"),
        ("2024-09-10", "USD", "100.00"),
    ]);
    let nbs = nbs_offline(&storage, &cal);
    storage
        .save_transactions(&[
            make_trade("OLD", "2024-01-10", dec!(10), dec!(100), Currency::USD),
            make_trade("NEW", "2024-09-10", dec!(-100), dec!(15), Currency::USD),
        ])
        .unwrap();
    storage
        .save_splits(&[split("OLD", "2024-06-10", dec!(10), dec!(1))])
        .unwrap();
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(br#"{"OLD": "NEW"}"#).unwrap();
    let aliases = ibkr_porez::ticker_alias::TickerAliases::load(file.path());

    let (txns, splits) = aliases.load_fifo_inputs(&storage);
    let calc = TaxCalculator::new(&nbs).with_splits(splits);
    let entries = calc.process_trades(&txns).unwrap();

    assert!(calc.warnings().is_empty(), "{:?}", calc.warnings());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].ticker, "NEW");
    assert_eq!(entries[0].quantity, dec!(100));
    assert_eq!(entries[0].purchase_price, dec!(10));
}

/// IBKR rounds the whole position after a reverse split, not each lot. Three
/// lots of 2 shares at 1-for-15 are 0.4 shares, so a sale of 0.4 is covered.
#[test]
fn reverse_split_keeps_the_position_total_across_lots() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2025-01-08", "USD", "108.00"),
        ("2025-01-09", "USD", "108.00"),
        ("2025-01-10", "USD", "108.00"),
        ("2025-03-03", "USD", "108.00"),
    ]);
    let nbs = nbs_offline(&storage, &cal);

    let txns = vec![
        make_trade("GSAT", "2025-01-08", dec!(2), dec!(2), Currency::USD),
        make_trade("GSAT", "2025-01-09", dec!(2), dec!(2), Currency::USD),
        make_trade("GSAT", "2025-01-10", dec!(2), dec!(2), Currency::USD),
        make_trade("GSAT", "2025-03-03", dec!(-0.4), dec!(30), Currency::USD),
    ];
    let calc =
        TaxCalculator::new(&nbs).with_splits(vec![split("GSAT", "2025-02-11", dec!(1), dec!(15))]);
    let entries = calc.process_trades(&txns).unwrap();

    assert!(calc.warnings().is_empty(), "{:?}", calc.warnings());
    assert_eq!(entries.len(), 3);
    assert_eq!(
        entries.iter().map(|e| e.quantity).sum::<Decimal>(),
        dec!(0.4)
    );
    assert!(entries.iter().all(|e| e.purchase_price == dec!(30)));
}

// ── commission allocation ────────────────────────────────────

/// The commission rides inside the per-share price, so a lot consumed by
/// several sales carries its share of the fee in proportion to the shares
/// sold. There is no separate allocation step that could drift or
/// double-count — this test pins that property.
#[test]
fn commission_is_allocated_pro_rata_across_partial_sales() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2024-01-10", "USD", "100.00"),
        ("2024-03-01", "USD", "100.00"),
        ("2024-04-01", "USD", "100.00"),
    ]);
    let nbs = nbs_offline(&storage, &cal);

    // Buy 10 @ 100 with a 1.00 fee: the parser books 100.10 per share.
    let txns = vec![
        make_trade("ACME", "2024-01-10", dec!(10), dec!(100.10), Currency::USD),
        make_trade("ACME", "2024-03-01", dec!(-4), dec!(120), Currency::USD),
        make_trade("ACME", "2024-04-01", dec!(-6), dec!(130), Currency::USD),
    ];
    let e = TaxCalculator::new(&nbs).process_trades(&txns).unwrap();
    assert_eq!(e.len(), 2);

    // 4/10 of the lot carries 4/10 of the fee, 6/10 carries the rest.
    assert_eq!(e[0].purchase_value_rsd, dec!(40040)); // 4 * 100.10 * 100
    assert_eq!(e[1].purchase_value_rsd, dec!(60060)); // 6 * 100.10 * 100
    assert_eq!(
        e[0].purchase_value_rsd + e[1].purchase_value_rsd,
        dec!(100100),
        "the whole lot cost, fee included, is accounted for exactly once"
    );
}

/// One sale drawing on two lots bought at different fees keeps each lot's own
/// cost — the fee must not be averaged across lots.
#[test]
fn each_lot_keeps_its_own_commission() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2024-01-10", "USD", "100.00"),
        ("2024-02-10", "USD", "100.00"),
        ("2024-05-01", "USD", "100.00"),
    ]);
    let nbs = nbs_offline(&storage, &cal);

    let txns = vec![
        // 2 @ 100 with a 1.00 fee -> 100.50
        make_trade("ACME", "2024-01-10", dec!(2), dec!(100.50), Currency::USD),
        // 5 @ 100 with a 1.00 fee -> 100.20
        make_trade("ACME", "2024-02-10", dec!(5), dec!(100.20), Currency::USD),
        make_trade("ACME", "2024-05-01", dec!(-7), dec!(150), Currency::USD),
    ];
    let e = TaxCalculator::new(&nbs).process_trades(&txns).unwrap();
    assert_eq!(e.len(), 2);
    assert_eq!(e[0].purchase_value_rsd, dec!(20100)); // 2 * 100.50 * 100
    assert_eq!(e[1].purchase_value_rsd, dec!(50100)); // 5 * 100.20 * 100
}

/// A split restates the price, and the commission is part of that price, so
/// it has to scale with it — otherwise the fee would survive at pre-split
/// magnitude and inflate the basis tenfold.
#[test]
fn commission_scales_with_a_split() {
    let (_tmp, storage, cal) = setup_with_rates(&[
        ("2024-04-16", "USD", "100.00"),
        ("2024-07-24", "USD", "100.00"),
    ]);
    let nbs = nbs_offline(&storage, &cal);

    // 4 @ 870 with a 4.00 fee -> 871.00 per share.
    let txns = vec![
        make_trade("NVDA", "2024-04-16", dec!(4), dec!(871), Currency::USD),
        make_trade("NVDA", "2024-07-24", dec!(-40), dec!(116), Currency::USD),
    ];
    let e = TaxCalculator::new(&nbs)
        .with_splits(vec![split("NVDA", "2024-06-10", dec!(10), dec!(1))])
        .process_trades(&txns)
        .unwrap();

    assert_eq!(e.len(), 1);
    assert_eq!(e[0].purchase_price, dec!(87.1), "871 / 10, fee included");
    assert_eq!(
        e[0].purchase_value_rsd,
        dec!(348400),
        "40 * 87.10 * 100 — the same total cost as 4 * 871 before the split"
    );
}
