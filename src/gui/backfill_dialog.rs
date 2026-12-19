//! Confirmation for [`crate::sync::backfill`] — it writes a declaration and
//! two XML files per past period and nothing in the app can undo that, so the
//! numbers and the destination are stated before it runs.

use eframe::egui::{self, RichText};

use crate::config as app_config;

use super::app::App;
use super::styles;

pub struct BackfillDialog {
    /// Half-years that will be attempted for PPDG-3R.
    pub gains_periods: Vec<String>,
    /// Payment dates that will be attempted for PP OPO.
    pub income_days: usize,
    pub first_transaction: Option<chrono::NaiveDate>,
    pub output_dir: String,
    /// Generate income even where no foreign withholding tax was recorded.
    pub force: bool,
}

impl BackfillDialog {
    pub fn new(app: &App) -> Self {
        let plan = crate::sync::backfill_plan(&app.storage);
        Self {
            gains_periods: plan.gains_periods,
            income_days: plan.income_days,
            first_transaction: plan.first_transaction,
            output_dir: app_config::get_effective_output_dir_path(&app.config)
                .display()
                .to_string(),
            force: true,
        }
    }
}

pub fn show(ctx: &egui::Context, app: &mut App) {
    if app.backfill_dialog.is_none() {
        return;
    }

    let mut run = false;
    let mut cancel = false;
    let dialog = app.backfill_dialog.as_mut().unwrap();

    egui::Window::new("Backfill past periods")
        .collapsible(false)
        .resizable(false)
        .default_width(560.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(
                RichText::new(
                    "Generates the declarations a daily sync would have produced, \
                     for every period your transactions cover — oldest first.",
                )
                .color(styles::MUTED),
            );
            ui.add_space(12.0);

            egui::Frame::new()
                .fill(styles::SURFACE)
                .stroke(egui::Stroke::new(1.0_f32, styles::LINE))
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    row(
                        ui,
                        "Capital gains (PPDG-3R)",
                        &if dialog.gains_periods.is_empty() {
                            "nothing to do".to_string()
                        } else {
                            format!(
                                "{} half-year(s): {}",
                                dialog.gains_periods.len(),
                                dialog.gains_periods.join(", ")
                            )
                        },
                    );
                    row(
                        ui,
                        "Dividends (PP OPO)",
                        &format!("{} payment date(s)", dialog.income_days),
                    );
                    if let Some(first) = dialog.first_transaction {
                        row(ui, "From", &first.format("%Y-%m-%d").to_string());
                    }
                    row(ui, "XML written to", &dialog.output_dir);
                });

            ui.add_space(10.0);
            ui.checkbox(
                &mut dialog.force,
                "Generate income even with no foreign withholding tax recorded",
            );
            ui.label(
                RichText::new(
                    "Off, a single dividend with no withholding tax stops that date \
                     from being generated. On, it is declared as 0 tax paid abroad, \
                     so the full 15% is owed here.",
                )
                .size(11.0)
                .color(styles::FAINT),
            );

            ui.add_space(10.0);
            styles::callout(ui, styles::AMBER, |ui| {
                ui.label(
                    RichText::new(
                        "Declarations cannot be deleted from this app. Re-running is \
                         safe — existing periods are skipped — but undoing means \
                         editing declarations.json by hand.",
                    )
                    .size(12.0)
                    .color(styles::AMBER),
                );
            });

            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn = egui::Button::new(
                        RichText::new("Generate").color(egui::Color32::from_rgb(0xea, 0xfb, 0xf8)),
                    )
                    .fill(styles::TEAL_DIM)
                    .stroke(egui::Stroke::new(1.0_f32, styles::TEAL));
                    run = ui.add(btn).clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        });

    if run {
        let force = dialog.force;
        app.backfill_dialog = None;
        app.start_backfill(force);
    } else if cancel {
        app.backfill_dialog = None;
    }
}

fn row(ui: &mut egui::Ui, key: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).size(12.0).color(styles::MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(styles::mono(value).size(12.0).color(styles::TEXT));
        });
    });
}
