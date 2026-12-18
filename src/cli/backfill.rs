use anyhow::Result;

use super::{init_calendar, load_config_or_exit, make_nbs, make_storage, output};
use ibkr_porez::sync::{self, SyncOptions};

/// Generates declarations for every past period the stored transactions
/// cover. The GUI has the same action behind a confirmation dialog; this is
/// the scriptable form, and the one used when re-running after a data fix.
pub fn run(force: bool) -> Result<()> {
    let cfg = load_config_or_exit();
    let storage = make_storage(&cfg);
    let cal = init_calendar(&cfg);
    let nbs = make_nbs(&storage, &cal);

    let plan = sync::backfill_plan(&storage);
    if plan.gains_periods.is_empty() && plan.income_days == 0 {
        output::warning("Nothing to backfill -- no transactions on disk.");
        return Ok(());
    }
    output::info(&format!(
        "Backfilling {} half-year(s) and {} income date(s), oldest first...",
        plan.gains_periods.len(),
        plan.income_days,
    ));

    let opts = SyncOptions {
        force,
        ..Default::default()
    };
    let result = sync::backfill(&storage, &nbs, &cfg, &cal, &opts, None)?;

    for p in &result.periods {
        if let Some(err) = &p.error {
            output::error(&format!("  {}: {err}", p.label));
        } else if p.created > 0 {
            output::success(&format!("  {}: {} declaration(s)", p.label, p.created));
        }
    }

    let errors = result.errors();
    output::bold_success(&format!(
        "Backfill complete: {} declaration(s) created.",
        result.created_count()
    ));
    if !errors.is_empty() {
        output::attention(&format!(
            "{} period(s) failed and produced nothing -- see the lines above.",
            errors.len()
        ));
    }
    Ok(())
}
