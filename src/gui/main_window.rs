use crate::models::DeclarationStatus;
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use egui_extras::{Column, TableBuilder};

use super::app::{App, BulkAction, FilterScope, SortColumn};
use super::styles;

/// Width reserved in the header for Sync now + menu + Config.
const CONTROLS_WIDTH: f32 = 250.0;
const ROW_HEIGHT: f32 = 32.0;
const GROUP_HEIGHT: f32 = 26.0;

// ── header bar ───────────────────────────────────────────────

pub fn header(ui: &mut egui::Ui, app: &mut App) {
    ui.horizontal_centered(|ui| {
        ui.label(RichText::new("IBKR Porez").size(14.0));
        ui.label(
            styles::mono(env!("CARGO_PKG_VERSION"))
                .size(11.0)
                .color(styles::FAINT),
        );

        let (sep, _) = ui.allocate_exact_size(
            egui::vec2(13.0, ui.available_height()),
            egui::Sense::hover(),
        );
        ui.painter().vline(
            sep.center().x,
            egui::Rangef::new(sep.center().y - 11.0, sep.center().y + 11.0),
            Stroke::new(1.0_f32, styles::LINE),
        );

        // The sync pills get whatever is left after the controls are paid
        // for, so a long failure message can never run under them.
        let budget = (ui.available_width() - CONTROLS_WIDTH).max(0.0);
        ui.allocate_ui_with_layout(
            egui::vec2(budget, ui.available_height()),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_clip_rect(ui.max_rect());
                sync_pills(ui, app);
            },
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("\u{2699} Config"))
                        .min_size(egui::vec2(0.0, 30.0)),
                )
                .clicked()
            {
                app.config_dialog = Some(super::config_dialog::ConfigDialog::new(&app.config));
            }

            ui.add_enabled_ui(!app.bg_busy, |ui| {
                ui.menu_button(RichText::new("\u{2630}").size(15.0), |ui| {
                    menu_items(ui, app);
                });
            });

            ui.add_enabled_ui(!app.bg_busy, |ui| {
                let label = if app.bg_busy {
                    "\u{27f3} Syncing\u{2026}"
                } else {
                    "\u{27f3} Sync now"
                };
                let btn = egui::Button::new(
                    RichText::new(label).color(Color32::from_rgb(0xea, 0xfb, 0xf8)),
                )
                .fill(styles::TEAL_DIM)
                .stroke(Stroke::new(1.0_f32, styles::TEAL))
                .min_size(egui::vec2(100.0, 30.0));
                if ui.add(btn).clicked() {
                    app.start_sync(false);
                }
            });
        });
    });
}

fn menu_items(ui: &mut egui::Ui, app: &mut App) {
    if ui.button("Force full sync\u{2026}").clicked() {
        app.confirm_force_sync = true;
        ui.close_menu();
    }
    ui.separator();
    if ui.button("Import full history (CSV)\u{2026}").clicked() {
        app.import_dialog = Some(super::import_dialog::ImportDialog::new());
        ui.close_menu();
    }
    if ui.button("Sync from Flex Query XML\u{2026}").clicked() {
        app.sync_file_dialog = Some(super::sync_file_dialog::SyncFileDialog::new());
        ui.close_menu();
    }
    if ui
        .add_enabled(
            !app.show_import_hint,
            egui::Button::new("Generate declarations from stored data"),
        )
        .on_disabled_hover_text("No transactions on disk yet \u{2014} sync or import first.")
        .on_hover_text(
            "Builds the same declarations a sync would, from transactions \
             already on disk. No IBKR connection needed.",
        )
        .clicked()
    {
        app.start_generate();
        ui.close_menu();
    }
    if ui
        .add_enabled(
            !app.show_import_hint,
            egui::Button::new("Backfill all past periods\u{2026}"),
        )
        .on_disabled_hover_text("No transactions on disk yet \u{2014} sync or import first.")
        .on_hover_text(
            "Generates every period your transactions cover, oldest first \u{2014} \
             for a history imported from CSV rather than synced day by day.",
        )
        .clicked()
    {
        app.backfill_dialog = Some(super::backfill_dialog::BackfillDialog::new(app));
        ui.close_menu();
    }
    if ui.button("Refresh table from disk").clicked() {
        app.refresh_declarations();
        ui.close_menu();
    }
    ui.separator();
    if ui.button("Capital loss carryforward...").clicked() {
        app.carryforward_dialog = Some(super::carryforward_dialog::CarryforwardDialog::new(
            &app.storage,
        ));
        ui.close_menu();
    }
}

fn sync_pills(ui: &mut egui::Ui, app: &App) {
    let synced_today = app.synced_today();

    let visible_issue = app.last_sync_issue.as_ref().filter(|(issue_at, _)| {
        app.last_sync_success
            .is_none_or(|success_at| *issue_at >= success_at)
    });

    if app.last_sync_success.is_none() && visible_issue.is_none() {
        styles::pill(ui, "Never synced", styles::MUTED, Some(styles::SLATE));
        return;
    }

    if let Some(success) = app.last_sync_success {
        styles::pill(
            ui,
            &format!("Synced {}", success.format("%d %b %H:%M")),
            styles::MUTED,
            Some(styles::GREEN),
        );
    }

    if let Some((at, msg)) = visible_issue {
        let (reason, hint) = split_sync_issue(msg);
        let same_day_as_success = app
            .last_sync_success
            .is_some_and(|success| success.date() == at.date());
        let fmt = if same_day_as_success {
            "%H:%M"
        } else {
            "%d %b %H:%M"
        };
        styles::pill(
            ui,
            &format!("{}: {reason}", at.format(fmt)),
            styles::AMBER,
            Some(styles::AMBER),
        )
        .on_hover_text(msg.as_str());
        if let Some(hint) = hint {
            styles::pill(ui, hint, styles::MUTED, None);
        }
    } else if synced_today {
        styles::pill(ui, "Next sync tomorrow", styles::MUTED, None);
    }
}

/// Splits a message produced by `classify_sync_error` into the failure
/// reason and, if present, a short retry-schedule hint.
fn split_sync_issue(msg: &str) -> (&str, Option<&'static str>) {
    if let Some(idx) = msg.find(" \u{2014} retrying automatically.") {
        return (&msg[..idx], Some("Retrying automatically"));
    }
    if let Some(idx) = msg.find(" \u{2014} next automatic sync") {
        return (&msg[..idx], Some("Next sync tomorrow"));
    }
    (msg, None)
}

// ── central content ──────────────────────────────────────────

pub fn show(ui: &mut egui::Ui, app: &mut App) {
    if app.summary.total == 0 {
        notices(ui, app);
        if app.show_import_hint {
            setup_panel(ui, app);
        } else {
            no_declarations_panel(ui, app);
        }
        return;
    }

    summary_row(ui, app);
    ui.add_space(12.0);

    notices(ui, app);

    filter_bar(ui, app);
    ui.add_space(8.0);
    declaration_table(ui, app);
}

/// Transactions are on disk but nothing has turned them into declarations
/// yet — the state a CSV-only user lands in, since importing stores
/// transactions and only a sync (or the action below) creates declarations.
fn no_declarations_panel(ui: &mut egui::Ui, app: &mut App) {
    let last = app
        .last_transaction_date
        .map(|d| d.format("%Y-%m-%d").to_string());
    let mut generate = false;

    ui.vertical_centered(|ui| {
        ui.add_space(28.0);
        ui.allocate_ui(egui::vec2(560.0_f32.min(ui.available_width()), 0.0), |ui| {
            ui.vertical(|ui| {
                ui.label(styles::eyebrow("No declarations yet"));
                ui.add_space(4.0);
                ui.label(RichText::new("Your transactions are loaded").size(20.0));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(match last {
                        Some(ref d) => format!(
                            "Transaction history on disk runs up to {d}. Importing stores \
                             transactions; declarations are built from them separately \
                             \u{2014} by the daily sync, or right now from what you already have.",
                        ),
                        None => "Importing stores transactions; declarations are built from \
                                 them separately."
                            .to_string(),
                    })
                    .size(13.0)
                    .color(styles::MUTED),
                );
                ui.add_space(16.0);

                ui.horizontal(|ui| {
                    let btn = egui::Button::new(
                        RichText::new("Generate declarations")
                            .color(Color32::from_rgb(0xea, 0xfb, 0xf8)),
                    )
                    .fill(styles::TEAL_DIM)
                    .stroke(Stroke::new(1.0_f32, styles::TEAL))
                    .min_size(egui::vec2(0.0, 30.0));
                    generate = ui.add(btn).clicked();
                    ui.label(
                        RichText::new("no IBKR connection needed")
                            .size(12.0)
                            .color(styles::FAINT),
                    );
                });

                ui.add_space(14.0);
                ui.label(
                    RichText::new(
                        "This covers the periods a sync would: the last completed half-year \
                         for capital gains, and recent dividends. Earlier periods need the \
                         CLI (`ibkr-porez report`).",
                    )
                    .size(12.0)
                    .color(styles::FAINT),
                );
            });
        });
    });

    if generate {
        app.start_generate();
    }
}

/// Shown until the first declaration exists: what still has to happen
/// before a sync can produce one.
fn setup_panel(ui: &mut egui::Ui, app: &mut App) {
    let issues = crate::config::validate_config(&app.config);
    let missing = |field: &str| issues.iter().any(|i| i.field == field);
    let flex_ok = !missing("ibkr_token") && !missing("ibkr_query_id");
    let taxpayer_ok = [
        "personal_id",
        "full_name",
        "address",
        "city_code",
        "phone",
        "email",
    ]
    .iter()
    .all(|f| !missing(f));
    let history_ok = !app.show_import_hint;

    let mut open_config = false;
    let mut open_import = false;

    ui.vertical_centered(|ui| {
        ui.add_space(24.0);
        ui.allocate_ui(egui::vec2(560.0_f32.min(ui.available_width()), 0.0), |ui| {
            ui.vertical(|ui| {
                ui.label(styles::eyebrow("Setup"));
                ui.add_space(4.0);
                ui.label(RichText::new("Three things before the first sync").size(20.0));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Once these are set, IBKR Porez pulls your Flex statement once a \
                         day and prepares PPDG-3R and PP OPO declarations on its own.",
                    )
                    .size(13.0)
                    .color(styles::MUTED),
                );
                ui.add_space(18.0);

                egui::Frame::new()
                    .fill(styles::SURFACE)
                    .stroke(Stroke::new(1.0_f32, styles::LINE))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(20, 16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        open_config |= setup_step(
                            ui,
                            1,
                            flex_ok,
                            "IBKR Flex token and Query ID",
                            "Generated in Client Portal, under Performance & Reports.",
                            (!flex_ok).then_some("Enter token"),
                        );
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(10.0);
                        open_config |= setup_step(
                            ui,
                            2,
                            taxpayer_ok,
                            "Taxpayer details",
                            "JMBG, name, address and city code go into every generated XML.",
                            (!taxpayer_ok).then_some("Enter details"),
                        );
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(10.0);
                        open_import |= setup_step(
                            ui,
                            3,
                            history_ok,
                            "Full trade history",
                            "A Flex query reaches back one year. Older positions need a CSV \
                             import, otherwise the FIFO cost basis of a sale is wrong.",
                            (!history_ok).then_some("Import CSV"),
                        );
                    });
            });
        });
    });

    if open_config {
        app.config_dialog = Some(super::config_dialog::ConfigDialog::new(&app.config));
    }
    if open_import {
        app.import_dialog = Some(super::import_dialog::ImportDialog::new());
    }
}

/// One numbered row of the setup panel; returns true when its button was hit.
fn setup_step(
    ui: &mut egui::Ui,
    number: u8,
    done: bool,
    title: &str,
    detail: &str,
    button: Option<&str>,
) -> bool {
    let accent = if done { styles::GREEN } else { styles::TEAL };
    let mut clicked = false;
    let button_room = if button.is_some() { 130.0 } else { 0.0 };

    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
        let c = rect.center();
        ui.painter()
            .circle_stroke(c, 10.0, Stroke::new(1.0_f32, accent));
        if done {
            // No check glyph in the bundled proportional font — paint one.
            ui.painter().add(egui::Shape::line(
                vec![
                    egui::pos2(c.x - 3.5, c.y),
                    egui::pos2(c.x - 1.0, c.y + 2.8),
                    egui::pos2(c.x + 3.8, c.y - 3.0),
                ],
                Stroke::new(1.4_f32, accent),
            ));
        } else {
            ui.painter().text(
                c,
                egui::Align2::CENTER_CENTER,
                number.to_string(),
                egui::FontId::proportional(11.0),
                accent,
            );
        }

        let text_width = (ui.available_width() - button_room).max(120.0);
        ui.allocate_ui(egui::vec2(text_width, 0.0), |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.label(RichText::new(title).size(13.0).color(styles::TEXT));
                ui.label(RichText::new(detail).size(12.0).color(styles::MUTED));
            });
        });

        if let Some(label) = button {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                clicked = ui.button(label).clicked();
            });
        }
    });
    clicked
}

fn summary_row(ui: &mut egui::Ui, app: &mut App) {
    let s = app.summary.clone();
    let today = chrono::Local::now().date_naive();

    let sub = |text: String, color: Color32| RichText::new(text).size(11.0).color(color);
    let value = |text: String, color: Color32| styles::mono(text).size(19.0).color(color);

    ui.columns(4, |c| {
        let owed = s.due_total > rust_decimal::Decimal::ZERO;
        styles::kpi_card(
            &mut c[0],
            "Tax due now",
            value(
                styles::rsd(s.due_total),
                if owed { styles::AMBER } else { styles::TEXT },
            ),
            sub(
                format!("across {} declaration(s)", s.due_count),
                styles::FAINT,
            ),
            owed.then_some(styles::AMBER_DIM),
        );

        styles::kpi_card(
            &mut c[1],
            "Drafts",
            value(s.draft_count.to_string(), styles::TEXT),
            sub("waiting to be submitted".into(), styles::FAINT),
            None,
        );

        match s.next_due {
            Some((date, form)) => {
                let days = (date - today).num_days();
                let (word, color) = match days {
                    d if d < 0 => (format!("{} day(s) overdue", -d), styles::RED),
                    0 => ("due today".to_string(), styles::RED),
                    d if d <= 14 => (format!("in {d} day(s)"), styles::AMBER),
                    d => (format!("in {d} day(s)"), styles::FAINT),
                };
                styles::kpi_card(
                    &mut c[2],
                    "Next filing deadline",
                    value(date.format("%Y-%m-%d").to_string(), styles::TEXT),
                    sub(format!("{word} \u{b7} {form}"), color),
                    (color != styles::FAINT).then_some(styles::AMBER_DIM),
                );
            }
            None => styles::kpi_card(
                &mut c[2],
                "Next filing deadline",
                value("\u{2014}".into(), styles::FAINT),
                sub("nothing open".into(), styles::FAINT),
                None,
            ),
        }

        styles::kpi_card(
            &mut c[3],
            &format!("Paid in {}", s.year),
            value(styles::rsd(s.paid_total), styles::GREEN),
            sub(
                format!("{} declaration(s) finalized", s.paid_count),
                styles::FAINT,
            ),
            None,
        );
    });
}

/// Banners, background progress and one-off status messages, in the order
/// a user should read them.
fn notices(ui: &mut egui::Ui, app: &mut App) {
    let mut shown = config_notices(ui, app);
    shown |= progress_notice(ui, app);
    if shown {
        ui.add_space(2.0);
    }
}

/// Standing problems: missing config, missing history, unseen declarations.
fn config_notices(ui: &mut egui::Ui, app: &mut App) -> bool {
    let mut shown = false;

    if let Some(banner) = app.warning_banner.clone() {
        shown = true;
        let open_config = styles::callout(ui, styles::AMBER, |ui| {
            let mut clicked = false;
            if banner.starts_with("Not configured") {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.colored_label(styles::AMBER, "Not configured \u{2014} open ");
                    clicked = ui.link("Config").clicked();
                    ui.colored_label(
                        styles::AMBER,
                        " to set your IBKR token and taxpayer details.",
                    );
                });
            } else {
                ui.colored_label(styles::AMBER, &banner);
            }
            clicked
        });
        if open_config {
            app.config_dialog = Some(super::config_dialog::ConfigDialog::new(&app.config));
        }
        ui.add_space(8.0);
    }

    if app.show_import_hint {
        shown = true;
        let open_import = styles::callout(ui, styles::AMBER, |ui| {
            let mut clicked = false;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.colored_label(styles::AMBER, "Transaction history is empty. A Flex query reaches back one year only \u{2014} use ");
                clicked = ui.link("Import").clicked();
                ui.colored_label(
                    styles::AMBER,
                    " for older trades, otherwise the FIFO cost basis of a sale is wrong.",
                );
            });
            clicked
        });
        if open_import {
            app.import_dialog = Some(super::import_dialog::ImportDialog::new());
        }
        ui.add_space(8.0);
    }

    if app.pending_new_declarations > 0 {
        shown = true;
        let dismiss = styles::callout(ui, styles::TEAL_DIM, |ui| {
            let mut clicked = false;
            ui.horizontal(|ui| {
                ui.colored_label(
                    styles::TEAL,
                    format!(
                        "{} new declaration(s) created since you last checked",
                        app.pending_new_declarations
                    ),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    clicked = ui.small_button("Dismiss").clicked();
                });
            });
            clicked
        });
        if dismiss {
            app.dismiss_pending_new_declarations();
        }
        ui.add_space(8.0);
    }

    shown
}

/// Transient feedback from a background job, or the message it left behind.
fn progress_notice(ui: &mut egui::Ui, app: &mut App) -> bool {
    let mut shown = false;
    if let Some(ref text) = app.progress_text {
        shown = true;
        let time = ui.ctx().input(|i| i.time);
        #[allow(clippy::cast_possible_truncation)]
        let progress = (0.5 + 0.5 * (time * 2.0).sin()) as f32;
        styles::callout(ui, styles::TEAL_DIM, |ui| {
            ui.add(
                egui::ProgressBar::new(progress)
                    .text(text.as_str())
                    .fill(styles::TEAL_DIM)
                    .animate(true),
            );
        });
        ui.add_space(8.0);
    } else if let Some((ref msg, kind)) = app.status_message {
        shown = true;
        let accent = match kind {
            styles::MessageKind::Warning => styles::AMBER,
            styles::MessageKind::Success => styles::TEAL_DIM,
        };
        let fg = match kind {
            styles::MessageKind::Warning => styles::AMBER,
            styles::MessageKind::Success => styles::TEXT,
        };
        let text = msg.clone();
        styles::callout(ui, accent, |ui| {
            ui.colored_label(fg, text);
        });
        ui.add_space(8.0);
    }
    shown
}

fn filter_bar(ui: &mut egui::Ui, app: &mut App) {
    ui.horizontal(|ui| {
        egui::Frame::new()
            .fill(styles::SURFACE)
            .stroke(Stroke::new(1.0_f32, styles::LINE))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::same(2))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.horizontal(|ui| {
                    for scope in FilterScope::ALL {
                        let on = app.filter == *scope;
                        let btn = egui::Button::new(
                            RichText::new(scope.label()).size(12.0).color(if on {
                                styles::TEXT
                            } else {
                                styles::MUTED
                            }),
                        )
                        .fill(if on {
                            styles::RAISED
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(if on {
                            Stroke::new(1.0_f32, styles::LINE_STRONG)
                        } else {
                            Stroke::NONE
                        })
                        .corner_radius(CornerRadius::same(4))
                        .min_size(egui::vec2(0.0, 22.0));
                        if ui.add(btn).clicked() {
                            app.set_filter(*scope);
                        }
                    }
                });
            });

        ui.label(
            RichText::new(format!("{} declaration(s)", app.declarations.len()))
                .size(12.0)
                .color(styles::FAINT),
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("Select all").clicked() {
                app.select_all();
            }
        });
    });
}

// ── bottom bar ───────────────────────────────────────────────

#[must_use]
pub fn action_bar_height(app: &App) -> f32 {
    if app.selected.is_empty() { 26.0 } else { 42.0 }
}

pub fn action_bar(ui: &mut egui::Ui, app: &mut App) {
    if app.selected.is_empty() {
        ui.horizontal_centered(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("Double-click a row to open details, or a column header to sort")
                        .size(11.0)
                        .color(styles::FAINT),
                );
            });
        });
        return;
    }

    ui.horizontal_centered(|ui| {
        ui.label(
            styles::mono(format!("{} selected", app.selected.len()))
                .size(12.0)
                .color(styles::TEAL),
        );
        ui.label(
            RichText::new("\u{2014} apply to all selected:")
                .size(12.0)
                .color(styles::FAINT),
        );

        egui::ComboBox::from_id_salt("bulk_action")
            .selected_text(app.bulk_action.label())
            .show_ui(ui, |ui| {
                for action in BulkAction::ALL {
                    ui.selectable_value(&mut app.bulk_action, *action, action.label());
                }
            });

        let apply =
            egui::Button::new(RichText::new("Apply").color(Color32::from_rgb(0xea, 0xfb, 0xf8)))
                .fill(styles::TEAL_DIM)
                .stroke(Stroke::new(1.0_f32, styles::TEAL));
        if ui.add(apply).clicked() {
            app.apply_bulk_action();
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("Clear selection").clicked() {
                app.unselect_all();
            }
        });
    });
}

// ── table ────────────────────────────────────────────────────

/// One line of the table body: either a year separator or a declaration.
enum Line {
    /// Year separator, with the tax still owed for that year.
    Group(i32, rust_decimal::Decimal),
    Decl(usize),
}

/// Year separators only make sense while the table is in chronological
/// order; any other sort column returns a flat list.
fn build_lines(app: &App) -> Vec<Line> {
    let year_of = |d: &crate::models::Declaration| match app.sort_column {
        SortColumn::Created => Some(chrono::Datelike::year(&d.created_at)),
        SortColumn::Period => Some(chrono::Datelike::year(&d.period_end)),
        _ => None,
    };

    let mut lines = Vec::with_capacity(app.declarations.len() + 4);
    let mut current: Option<i32> = None;
    let mut group_at = 0usize;
    for (idx, decl) in app.declarations.iter().enumerate() {
        if let Some(year) = year_of(decl)
            && current != Some(year)
        {
            current = Some(year);
            group_at = lines.len();
            lines.push(Line::Group(year, rust_decimal::Decimal::ZERO));
        }
        if decl.status != DeclarationStatus::Finalized
            && let Some(tax) = decl.tax_rsd()
            && let Some(Line::Group(_, owed)) = lines.get_mut(group_at)
        {
            *owed += tax;
        }
        lines.push(Line::Decl(idx));
    }
    lines
}

#[allow(clippy::too_many_lines)]
fn declaration_table(ui: &mut egui::Ui, app: &mut App) {
    let available = ui.available_size();

    ui.spacing_mut().item_spacing.y = 2.0;
    // Column separators share the row hairline's tone so the table reads as
    // rows, not as a spreadsheet grid, while staying resizable.
    ui.style_mut().visuals.widgets.noninteractive.bg_stroke =
        Stroke::new(1.0_f32, styles::ROW_RULE);

    let table = TableBuilder::new(ui)
        .striped(true)
        .resizable(true)
        .sense(egui::Sense::click())
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .min_scrolled_height(120.0)
        .max_scroll_height(available.y)
        .column(Column::exact(26.0))
        .column(Column::exact(34.0))
        .column(Column::exact(80.0))
        .column(Column::remainder().at_least(150.0).clip(true))
        .column(Column::exact(124.0))
        .column(Column::exact(104.0))
        .column(Column::exact(88.0))
        .column(Column::exact(186.0));

    let mut clicked_sort: Option<SortColumn> = None;
    let mut double_clicked_id: Option<String> = None;
    let mut action: Option<RowAction> = None;
    let lines = build_lines(app);

    table
        .header(28.0, |mut header| {
            header.col(|_ui| {});
            for col in SortColumn::ALL {
                header.col(|ui| {
                    let sorted = app.sort_column == *col;
                    let label = styles::eyebrow(col.label()).color(if sorted {
                        styles::TEXT
                    } else {
                        styles::FAINT
                    });
                    // Tax is right-aligned, so its label and arrow are laid
                    // out in the opposite order to land the same way round.
                    let rtl = matches!(col, SortColumn::Tax);
                    let layout = if rtl {
                        egui::Layout::right_to_left(egui::Align::Center)
                    } else {
                        egui::Layout::left_to_right(egui::Align::Center)
                    };
                    ui.with_layout(layout, |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if rtl && sorted {
                            sort_arrow(ui, app.sort_ascending);
                        }
                        ui.label(label);
                        if !rtl && sorted {
                            sort_arrow(ui, app.sort_ascending);
                        }
                    });

                    let resp = ui.interact(
                        ui.max_rect(),
                        ui.make_persistent_id(("sort", col.label())),
                        egui::Sense::click(),
                    );
                    if resp.clicked() {
                        clicked_sort = Some(*col);
                    }
                    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                });
            }
            header.col(|ui| {
                ui.label(styles::eyebrow("Actions"));
            });
        })
        .body(|body| {
            let decls: Vec<_> = app.declarations.clone();
            let heights = lines.iter().map(|l| match l {
                Line::Group(..) => GROUP_HEIGHT,
                Line::Decl(_) => ROW_HEIGHT,
            });

            body.heterogeneous_rows(heights, |mut row| match lines[row.index()] {
                Line::Group(year, owed) => {
                    row.col(|_ui| {});
                    row.col(|ui| {
                        ui.label(styles::eyebrow(&year.to_string()).color(styles::MUTED));
                    });
                    for _ in 0..2 {
                        row.col(|_ui| {});
                    }
                    row.col(|ui| {
                        if owed > rust_decimal::Decimal::ZERO {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        styles::mono(styles::group_digits(&format!("{owed:.2}")))
                                            .size(11.0)
                                            .color(styles::FAINT),
                                    );
                                },
                            );
                        }
                    });
                    for _ in 0..3 {
                        row.col(|_ui| {});
                    }
                }
                Line::Decl(idx) => {
                    let decl = &decls[idx];
                    let id = &decl.declaration_id;
                    row.set_selected(app.selected.contains(id));

                    row.col(|ui| {
                        let mut checked = app.selected.contains(id);
                        if ui.checkbox(&mut checked, "").changed() {
                            if checked {
                                app.selected.insert(id.clone());
                            } else {
                                app.selected.remove(id);
                            }
                        }
                    });

                    row.col(|ui| {
                        ui.label(styles::mono(id.as_str()).size(12.0).color(styles::MUTED));
                    });
                    row.col(|ui| {
                        let (bg, fg) = styles::type_colors(&decl.r#type);
                        styles::badge(ui, decl.display_type(), bg, fg, false);
                    });
                    row.col(|ui| {
                        ui.label(
                            styles::mono(display_period(decl))
                                .size(12.0)
                                .color(styles::MUTED),
                        );
                    });
                    row.col(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (text, color) = match decl.tax_rsd() {
                                Some(v) => (styles::group_digits(&format!("{v:.2}")), styles::TEXT),
                                None => ("\u{2014}".to_string(), styles::FAINT),
                            };
                            ui.label(styles::mono(text).size(12.5).color(color));
                        });
                    });
                    row.col(|ui| {
                        let (bg, fg) = styles::status_colors(decl.status);
                        styles::badge(ui, &decl.status.to_string(), bg, fg, true);
                    });
                    row.col(|ui| {
                        ui.label(
                            styles::mono(decl.created_at.format("%Y-%m-%d").to_string())
                                .size(12.0)
                                .color(styles::FAINT),
                        );
                    });

                    row.col(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            row_actions(ui, decl, &mut action, app);
                        });
                    });

                    if row.response().double_clicked() {
                        double_clicked_id = Some(id.clone());
                    }
                }
            });
        });

    if let Some(col) = clicked_sort {
        app.set_sort(col);
    }
    if let Some(id) = double_clicked_id {
        app.details_dialog = Some(super::details_dialog::DetailsDialog::new(&id, &app.storage));
    }
    if let Some(act) = action {
        match act {
            RowAction::Submit(id) => {
                app.submit_dialog = Some(super::submit_dialog::SubmitDialog::new(id));
            }
            RowAction::Pay(id) => app.row_pay(&id),
            RowAction::Revert(id) => app.row_revert(&id),
            RowAction::SetTax(id) => {
                let decl_type = app
                    .storage
                    .get_declaration(&id)
                    .map_or(crate::models::DeclarationType::Ppdg3r, |d| d.r#type);
                app.assessment_dialog = Some(super::assessment_dialog::AssessmentDialog::new(
                    id, decl_type,
                ));
            }
            RowAction::Export(id) => app.row_export(id),
            RowAction::Delete(id) => match crate::delete::plan_deletion(&app.storage, &id) {
                Ok(plan) => {
                    app.delete_dialog = Some(super::delete_dialog::DeleteDialog::new(plan));
                }
                Err(e) => app.set_error(format!("{e:#}")),
            },
        }
    }
}

/// The bundled proportional font has no triangle glyphs, so the sort
/// indicator is painted.
fn sort_arrow(ui: &mut egui::Ui, ascending: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
    let c = rect.center();
    let (dy, tip) = if ascending { (2.5, -3.0) } else { (-2.5, 3.0) };
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(c.x - 4.0, c.y + dy),
            egui::pos2(c.x + 4.0, c.y + dy),
            egui::pos2(c.x, c.y + tip),
        ],
        styles::TEXT,
        Stroke::NONE,
    ));
}

/// Compact period: a same-year range drops the repeated year from the end.
fn display_period(decl: &crate::models::Declaration) -> String {
    use chrono::Datelike;
    if decl.period_start == decl.period_end {
        return decl.period_start.format("%Y-%m-%d").to_string();
    }
    let end = if decl.period_start.year() == decl.period_end.year() {
        decl.period_end.format("%m-%d").to_string()
    } else {
        decl.period_end.format("%Y-%m-%d").to_string()
    };
    format!("{} \u{2192} {end}", decl.period_start.format("%Y-%m-%d"))
}

enum RowAction {
    Submit(String),
    Pay(String),
    Revert(String),
    SetTax(String),
    Export(String),
    Delete(String),
}

/// Ghost button sized for a table cell; `accent` tints the primary action.
fn cell_button(ui: &mut egui::Ui, label: &str, accent: Option<(Color32, Color32)>) -> bool {
    let (fg, border) = accent.unwrap_or((styles::MUTED, styles::LINE));
    ui.add(
        egui::Button::new(RichText::new(label).size(11.0).color(fg))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0_f32, border))
            .corner_radius(CornerRadius::same(4))
            .min_size(egui::vec2(0.0, 20.0)),
    )
    .clicked()
}

fn row_actions(
    ui: &mut egui::Ui,
    decl: &crate::models::Declaration,
    action: &mut Option<RowAction>,
    app: &App,
) {
    let id = &decl.declaration_id;
    let status = decl.status;

    // Laid out right-to-left, so this reads bottom-up on screen: the
    // least important action is declared first.
    ui.add_enabled_ui(!app.bg_busy, |ui| {
        if cell_button(ui, "Delete", None) {
            *action = Some(RowAction::Delete(id.clone()));
        }
    });

    let exporting = app.exporting_ids.contains(id);
    ui.add_enabled_ui(!exporting, |ui| {
        let label = if exporting { "Exporting..." } else { "Export" };
        if cell_button(ui, label, None) {
            *action = Some(RowAction::Export(id.clone()));
        }
    });

    if status != DeclarationStatus::Draft && cell_button(ui, "Set tax", None) {
        *action = Some(RowAction::SetTax(id.clone()));
    }

    if status == DeclarationStatus::Finalized {
        if cell_button(ui, "Revert", None) {
            *action = Some(RowAction::Revert(id.clone()));
        }
    } else {
        if status == DeclarationStatus::Draft
            && cell_button(ui, "Submit", Some((styles::TEAL, styles::TEAL_DIM)))
        {
            *action = Some(RowAction::Submit(id.clone()));
        }

        if matches!(
            status,
            DeclarationStatus::Submitted | DeclarationStatus::Pending
        ) {
            let tax =
                crate::declaration_manager::DeclarationManager::new(&app.storage).tax_due_rsd(decl);
            if tax > rust_decimal::Decimal::ZERO
                && cell_button(ui, "Pay", Some((styles::AMBER, styles::AMBER_DIM)))
            {
                *action = Some(RowAction::Pay(id.clone()));
            }
        }
    }
}
