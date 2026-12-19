use anyhow::{Result, bail};
use chrono::{Datelike, Local, NaiveDate};
use rust_decimal::Decimal;

use ibkr_porez::models::{CarryforwardVintage, sort_oldest_origin_first};

use super::{load_config_or_exit, make_storage, output, tables};

#[allow(clippy::unnecessary_wraps)]
pub fn run() -> Result<()> {
    let cfg = load_config_or_exit();
    let storage = make_storage(&cfg);

    let mut vintages = storage.get_carryforward_vintages();
    if vintages.is_empty() {
        output::info("No carryforward vintages recorded.");
        return Ok(());
    }
    sort_oldest_origin_first(&mut vintages);

    let current_year = Local::now().year();
    println!(
        "{}",
        tables::render_carryforward_table(&vintages, current_year)
    );
    Ok(())
}

/// Records a loss the tax office recognised before this app was keeping the
/// books — an opening balance.
///
/// Every other vintage is born from an assessment on a declaration the app
/// itself generated (`assess --loss`), which is no help for a credit that
/// predates the history you imported.
#[allow(clippy::too_many_arguments)]
pub fn add(
    amount: Decimal,
    period_end: NaiveDate,
    period_start: Option<NaiveDate>,
    expires: Option<i32>,
    reference: Option<String>,
    id: Option<String>,
    notes: Option<String>,
) -> Result<()> {
    if amount <= Decimal::ZERO {
        bail!("amount must be positive -- it is a loss to carry forward");
    }
    let period_start = period_start.unwrap_or(period_end);
    if period_start > period_end {
        bail!("period start {period_start} is after period end {period_end}");
    }

    let origin_year = period_end.year();
    // Same window the generator applies: usable in the five tax years after
    // the one the loss arose in.
    let expiration_tax_year = expires.unwrap_or(origin_year + 5);
    if expiration_tax_year <= origin_year {
        bail!("expiry year {expiration_tax_year} must be after the origin year {origin_year}");
    }

    let cfg = load_config_or_exit();
    let storage = make_storage(&cfg);
    let id = id.unwrap_or_else(|| format!("CF-opening-{origin_year}"));
    if storage.find_carryforward_vintage(&id).is_some() {
        bail!(
            "a carryforward vintage with id {id} already exists; pass --id to name a different one"
        );
    }

    storage.upsert_carryforward_vintage(CarryforwardVintage {
        id: id.clone(),
        // No declaration produced this one; the marker keeps that visible.
        origin_declaration_id: String::new(),
        assessment_reference: reference,
        origin_period_start: period_start,
        origin_period_end: period_end,
        recognized_loss_rsd: amount,
        remaining_loss_rsd: amount,
        created_at: Local::now().naive_local(),
        expiration_tax_year,
        notes,
    })?;

    output::success(&format!(
        "Recorded carryforward {id}: {amount} RSD from {period_end}, usable through tax year {expiration_tax_year}."
    ));
    output::info("It is consumed oldest-first the next time a PPDG-3R is generated.");
    Ok(())
}
