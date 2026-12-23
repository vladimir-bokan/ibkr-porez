use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};

use anyhow::{Context, Result};
use chrono::{Datelike, NaiveDate};
use rust_decimal::{Decimal, RoundingStrategy};
use tracing::{debug, warn};

use crate::models::{Currency, TaxReportEntry, Transaction, TransactionType};
use crate::nbs::NBSClient;

const FORCE_LOOKBACK_DAYS: u32 = 365;

struct Lot {
    date: NaiveDate,
    price: Decimal,
    quantity: Decimal,
    #[allow(dead_code)]
    currency: Currency,
}

/// A sale the FIFO engine could not match to a purchase lot. The cost basis was
/// defaulted to zero, so the corresponding `TaxReportEntry` overstates the gain
/// and must be reviewed before filing.
#[derive(Debug, Clone, PartialEq)]
pub struct TaxWarning {
    pub symbol: String,
    pub sale_date: NaiveDate,
    pub quantity: Decimal,
    pub message: String,
}

/// Quantities below this are rounding dust, not a position. A reverse split
/// exposes it: IBKR credits GSAT's 1-for-15 as 6.6667 shares while the exact
/// ratio gives 6.6666…, so selling the credited amount would otherwise look
/// like a 0.0000333-share uncovered sale.
const QTY_EPSILON: Decimal = Decimal::from_parts(1, 0, 0, false, 6);

/// Decimal places IBKR reports share quantities to.
const SHARE_DP: u32 = 4;

/// Restates the held lots for a `num`-for-`den` split.
///
/// Quantities are multiplied before they are divided: a reverse split's ratio
/// (1/15) has no exact decimal form, so one combined factor would leave 0.999...
/// shares at 29.999...
///
/// IBKR rounds the whole position to `SHARE_DP` decimals, not each lot. So the
/// position total is rounded once, and the lots share it. Each lot is cut down
/// to `SHARE_DP` decimals, and the units still missing from the total go to the
/// lots that lost the most. Rounding each lot alone can move the total: three
/// lots of 2 shares at 1-for-15 give 3 x 0.1333 = 0.3999, not 0.4, and the sale
/// of 0.4 then shows a phantom uncovered remainder.
fn apply_split(inventory: &mut VecDeque<Lot>, num: Decimal, den: Decimal) {
    let exact: Vec<Decimal> = inventory.iter().map(|l| l.quantity * num / den).collect();
    let target = exact.iter().copied().sum::<Decimal>().round_dp(SHARE_DP);
    let mut rounded: Vec<Decimal> = exact
        .iter()
        .map(|q| q.round_dp_with_strategy(SHARE_DP, RoundingStrategy::ToZero))
        .collect();

    let unit = Decimal::new(1, SHARE_DP);
    let mut missing = target - rounded.iter().copied().sum::<Decimal>();
    let mut by_loss: Vec<usize> = (0..exact.len()).collect();
    // Stable, so equal losses go to the oldest lot first.
    by_loss.sort_by(|&a, &b| (exact[b] - rounded[b]).cmp(&(exact[a] - rounded[a])));
    for i in by_loss {
        if missing < unit {
            break;
        }
        rounded[i] += unit;
        missing -= unit;
    }

    for (lot, quantity) in inventory.iter_mut().zip(rounded) {
        lot.quantity = quantity;
        lot.price = lot.price * den / num;
    }
}

#[must_use]
fn is_sell(t: &Transaction) -> bool {
    t.quantity.is_sign_negative()
}

pub struct TaxCalculator<'a> {
    nbs: &'a NBSClient<'a>,
    force: bool,
    /// Share splits to replay against the lots. Empty means "no adjustment",
    /// which is what every caller got before splits were supported.
    splits: Vec<crate::corporate_action::SplitEvent>,
    /// Uncovered-sale warnings collected during the most recent `process_trades`.
    warnings: RefCell<Vec<TaxWarning>>,
}

impl<'a> TaxCalculator<'a> {
    #[must_use]
    pub fn new(nbs: &'a NBSClient<'a>) -> Self {
        Self {
            nbs,
            force: false,
            splits: Vec::new(),
            warnings: RefCell::new(Vec::new()),
        }
    }

    #[must_use]
    pub fn with_force(nbs: &'a NBSClient<'a>, force: bool) -> Self {
        Self {
            nbs,
            force,
            splits: Vec::new(),
            warnings: RefCell::new(Vec::new()),
        }
    }

    /// Replays `splits` against the lots while matching. Without them a
    /// pre-split lot keeps its old share count and price, which both hides
    /// part of the position and invents a capital loss.
    #[must_use]
    pub fn with_splits(mut self, splits: Vec<crate::corporate_action::SplitEvent>) -> Self {
        self.splits = crate::corporate_action::normalize(splits);
        self
    }

    /// Warnings produced by the most recent [`Self::process_trades`] call, in
    /// the order the unmatched sales were encountered.
    #[must_use]
    pub fn warnings(&self) -> Vec<TaxWarning> {
        self.warnings.borrow().clone()
    }

    pub fn process_trades(&self, transactions: &[Transaction]) -> Result<Vec<TaxReportEntry>> {
        self.warnings.borrow_mut().clear();
        let mut trades: Vec<&Transaction> = transactions
            .iter()
            .filter(|t| t.r#type == TransactionType::Trade)
            .collect();
        // Intra-day time is dropped upstream (only the date is kept), so order
        // same-day trades deterministically: buys before sells, preserving source
        // order otherwise. `sort_by` is stable, so this never reshuffles trades
        // that already differ by date. Putting same-day buys first stops an
        // accidental same-day sell from being processed before its covering buy
        // (which would otherwise look like an uncovered sale).
        trades.sort_by(|a, b| {
            a.date
                .cmp(&b.date)
                .then_with(|| is_sell(a).cmp(&is_sell(b)))
        });

        let mut by_symbol: BTreeMap<&str, Vec<&Transaction>> = BTreeMap::new();
        for t in &trades {
            by_symbol.entry(&t.symbol).or_default().push(t);
        }

        let mut entries = Vec::new();
        for (symbol, txns) in &by_symbol {
            let splits = crate::corporate_action::for_symbol(&self.splits, symbol);
            self.process_symbol(txns, &splits, &mut entries)?;
        }
        Ok(entries)
    }

    fn process_symbol(
        &self,
        txns: &[&Transaction],
        splits: &[&crate::corporate_action::SplitEvent],
        entries: &mut Vec<TaxReportEntry>,
    ) -> Result<()> {
        let mut inventory: VecDeque<Lot> = VecDeque::new();
        let mut next_split = 0usize;

        for txn in txns {
            // Replay any split that took effect on or before this trade. Only
            // lots already held are adjusted: a trade dated on or after the
            // split is already quoted in post-split terms.
            while next_split < splits.len() && splits[next_split].date <= txn.date {
                let split = splits[next_split];
                apply_split(&mut inventory, split.numerator, split.denominator);
                next_split += 1;
            }

            if txn.quantity > Decimal::ZERO {
                inventory.push_back(Lot {
                    date: txn.date,
                    price: txn.price,
                    quantity: txn.quantity,
                    currency: txn.currency.clone(),
                });
                continue;
            }

            let mut remaining = txn.quantity.abs();
            // Drop dust left behind by a split before it can masquerade as a
            // missing lot.
            inventory.retain(|l| l.quantity > QTY_EPSILON);
            let sale_date = txn.date;
            let sale_price = txn.price;
            let sale_currency = &txn.currency;

            while remaining > QTY_EPSILON {
                if inventory.is_empty() {
                    // No matching purchase lot in the loaded data. Prefer IBKR's
                    // own opening-lot basis (origTradePrice / origTradeDate from
                    // the Flex report) when present; otherwise the cost basis is
                    // unknown — record a loud warning instead of silently treating
                    // the entire proceeds as a gain.
                    let (purchase_date, purchase_price) =
                        if let (Some(d), Some(p)) = (txn.open_date, txn.open_price) {
                            (d, p)
                        } else {
                            self.warn_uncovered(&txn.symbol, sale_date, remaining);
                            (sale_date, Decimal::ZERO)
                        };
                    entries.push(self.create_entry(
                        &txn.symbol,
                        remaining,
                        sale_date,
                        sale_price,
                        sale_currency,
                        purchase_date,
                        purchase_price,
                    )?);
                    break;
                }

                let lot = inventory.front_mut().unwrap();
                let lot_date = lot.date;
                let lot_price = lot.price;

                let matched = if lot.quantity <= remaining {
                    let m = lot.quantity;
                    inventory.pop_front();
                    m
                } else {
                    lot.quantity -= remaining;
                    remaining
                };

                entries.push(self.create_entry(
                    &txn.symbol,
                    matched,
                    sale_date,
                    sale_price,
                    sale_currency,
                    lot_date,
                    lot_price,
                )?);
                remaining -= matched;
            }
        }
        Ok(())
    }

    fn warn_uncovered(&self, symbol: &str, sale_date: NaiveDate, quantity: Decimal) {
        let message = format!(
            "No purchase lot found for {quantity} {symbol} sold on {sale_date}: cost basis \
             defaulted to 0, so the full sale is counted as a gain. This usually means the \
             purchase history was not imported, the ticker was renamed/replaced, or the \
             position was sold short. Import the full history for {symbol} and regenerate."
        );
        warn!(%symbol, %sale_date, %quantity, "uncovered sale: cost basis unknown, defaulted to 0");
        self.warnings.borrow_mut().push(TaxWarning {
            symbol: symbol.to_string(),
            sale_date,
            quantity,
            message,
        });
    }

    fn get_rate(&self, date: NaiveDate, currency: &Currency) -> Result<Decimal> {
        if *currency == Currency::RSD {
            return Ok(Decimal::ONE);
        }
        match self.nbs.get_rate(date, currency) {
            Ok(Some(rate)) => Ok(rate),
            Ok(None) if self.force => self.force_fallback_rate(date, currency),
            Ok(None) => Err(anyhow::anyhow!(
                "no NBS exchange rate found for {currency:?} on {date}"
            )),
            Err(e) if self.force => {
                warn!(%date, ?currency, error = %e, "rate fetch error in force mode, trying cache");
                self.force_fallback_rate(date, currency)
            }
            Err(e) => Err(e).context(format!(
                "failed to get NBS exchange rate for {currency:?} on {date}"
            )),
        }
    }

    fn force_fallback_rate(&self, date: NaiveDate, currency: &Currency) -> Result<Decimal> {
        if let Some(cached) =
            self.nbs
                .storage()
                .find_nearest_cached_rate(date, currency, FORCE_LOOKBACK_DAYS)
        {
            warn!(
                %date, ?currency, fallback_date = %cached.date, rate = %cached.rate,
                "force mode: using nearest cached rate"
            );
            Ok(cached.rate)
        } else {
            warn!(%date, ?currency, "force mode: no cached rate found at all");
            Err(anyhow::anyhow!(
                "no NBS exchange rate found for {currency:?} on {date} (even with force lookback)"
            ))
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn create_entry(
        &self,
        ticker: &str,
        quantity: Decimal,
        sale_date: NaiveDate,
        sale_price: Decimal,
        sale_currency: &Currency,
        purchase_date: NaiveDate,
        purchase_price: Decimal,
    ) -> Result<TaxReportEntry> {
        let rate_sale = self.get_rate(sale_date, sale_currency)?;
        let rate_purchase = self.get_rate(purchase_date, sale_currency)?;

        let sale_value_rsd = round2(quantity * sale_price * rate_sale);
        let purchase_value_rsd = round2(quantity * purchase_price * rate_purchase);
        let capital_gain_rsd = round2(sale_value_rsd - purchase_value_rsd);
        let is_exempt = is_ten_year_exempt(purchase_date, sale_date);

        debug!(
            %ticker, %quantity, %sale_date, %purchase_date,
            %sale_value_rsd, %purchase_value_rsd, %capital_gain_rsd, %is_exempt,
            "created tax entry"
        );

        Ok(TaxReportEntry {
            ticker: ticker.to_string(),
            quantity,
            sale_date,
            sale_price,
            sale_exchange_rate: round4(rate_sale),
            sale_value_rsd,
            purchase_date,
            purchase_price,
            purchase_exchange_rate: round4(rate_purchase),
            purchase_value_rsd,
            capital_gain_rsd,
            is_tax_exempt: is_exempt,
        })
    }
}

fn is_ten_year_exempt(purchase_date: NaiveDate, sale_date: NaiveDate) -> bool {
    let target_year = purchase_date.year() + 10;
    let ten_years_later = purchase_date.with_year(target_year).unwrap_or_else(|| {
        NaiveDate::from_ymd_opt(target_year, purchase_date.month(), 28)
            .expect("Feb 28 always valid")
    });
    ten_years_later <= sale_date
}

fn round2(d: Decimal) -> Decimal {
    d.round_dp(2)
}

fn round4(d: Decimal) -> Decimal {
    d.round_dp(4)
}
