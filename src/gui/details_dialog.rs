use crate::models::Declaration;
use crate::storage::Storage;
use eframe::egui::{self, RichText};

use super::app::App;
use super::styles;

/// Metadata keys we know how to present, in reading order. Anything not
/// listed still shows up, under "Other", so nothing is silently dropped.
const KNOWN_AMOUNTS: &[(&str, &str)] = &[
    ("gross_income_rsd", "Gross income"),
    ("total_gain_rsd", "Realized capital gain"),
    ("tax_base_rsd", "Tax base"),
    ("foreign_tax_paid_rsd", "Foreign tax paid"),
    ("calculated_tax_rsd", "Calculated tax"),
    ("assessed_tax_due_rsd", "Assessed by tax office"),
];

/// Keys already surfaced elsewhere in the dialog.
const HANDLED: &[&str] = &[
    "gross_income_rsd",
    "total_gain_rsd",
    "tax_base_rsd",
    "foreign_tax_paid_rsd",
    "calculated_tax_rsd",
    "assessed_tax_due_rsd",
    "tax_due_rsd",
    "estimated_tax_rsd",
    "period_start",
    "period_end",
    "entry_count",
    "warnings",
];

pub struct DetailsDialog {
    pub declaration_id: String,
    pub text: String,
    decl: Option<Declaration>,
}

impl DetailsDialog {
    pub fn new(id: &str, storage: &Storage) -> Self {
        let decl = storage.get_declaration(id);
        let text = decl.as_ref().map_or_else(
            || format!("Declaration {id} not found."),
            format_declaration,
        );
        Self {
            declaration_id: id.to_string(),
            text,
            decl,
        }
    }
}

pub fn show(ctx: &egui::Context, app: &mut App) {
    if app.details_dialog.is_none() {
        return;
    }

    let mut dismiss = false;
    let mut open_path: Option<String> = None;
    let mut export_id: Option<String> = None;
    // Resolved before the dialog is borrowed mutably.
    let due_date = app
        .details_dialog
        .as_ref()
        .and_then(|d| d.decl.as_ref())
        .map(|d| crate::due_date::next_working_day(d.period_end, &app.holidays));

    let dialog = app.details_dialog.as_mut().unwrap();

    egui::Window::new("Declaration Details")
        .collapsible(false)
        .resizable(true)
        .default_width(700.0)
        .default_height(520.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            match dialog.decl.clone() {
                Some(decl) => {
                    header(ui, &decl);
                    ui.add_space(10.0);
                    timeline(ui, &decl, due_date);
                    ui.add_space(12.0);

                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .max_height(ui.available_height() - 44.0)
                        .show(ui, |ui| {
                            warnings_callout(ui, &decl);
                            tax_card(ui, &decl);
                            ui.add_space(10.0);
                            files_card(ui, &decl, &mut open_path);
                            ui.add_space(10.0);
                            other_metadata(ui, &decl);
                            ui.add_space(10.0);
                            ui.collapsing("Raw record", |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut dialog.text.as_str())
                                        .desired_width(f32::INFINITY)
                                        .font(egui::TextStyle::Monospace),
                                );
                            });
                        });
                }
                None => {
                    ui.colored_label(styles::AMBER, &dialog.text);
                }
            }

            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                if dialog.decl.is_some() && ui.button("Re-export XML").clicked() {
                    export_id = Some(dialog.declaration_id.clone());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        dismiss = true;
                    }
                });
            });
        });

    if let Some(path) = open_path {
        let _ = open::that(path);
    }
    if let Some(id) = export_id {
        app.row_export(id);
    }
    if dismiss {
        app.details_dialog = None;
    }
}

fn header(ui: &mut egui::Ui, decl: &Declaration) {
    ui.horizontal(|ui| {
        ui.label(
            styles::mono(format!("#{}", decl.declaration_id))
                .size(17.0)
                .color(styles::TEXT),
        );
        let (bg, fg) = styles::type_colors(&decl.r#type);
        styles::badge(ui, decl.display_type(), bg, fg, false);
        let (bg, fg) = styles::status_colors(decl.status);
        styles::badge(ui, &decl.status.to_string(), bg, fg, true);

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(name) = file_name(decl) {
                ui.label(styles::mono(name).size(11.0).color(styles::FAINT));
            }
        });
    });
}

fn file_name(decl: &Declaration) -> Option<String> {
    let path = decl.file_path.as_ref()?;
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

/// Created → Submitted → Due → Paid, with the deadline coloured by urgency.
fn timeline(ui: &mut egui::Ui, decl: &Declaration, due: Option<chrono::NaiveDate>) {
    let due = due.unwrap_or(decl.period_end);
    let days = (due - chrono::Local::now().date_naive()).num_days();
    let settled = decl.paid_at.is_some();
    let due_color = if settled {
        styles::FAINT
    } else if days < 0 {
        styles::RED
    } else if days <= 14 {
        styles::AMBER
    } else {
        styles::MUTED
    };
    let due_note = if settled {
        String::new()
    } else if days < 0 {
        format!("{} day(s) overdue", -days)
    } else {
        format!("in {days} day(s)")
    };

    ui.columns(4, |c| {
        step(
            &mut c[0],
            "Created",
            &decl.created_at.format("%Y-%m-%d %H:%M").to_string(),
            "",
            styles::GREEN,
            styles::TEXT,
        );
        step(
            &mut c[1],
            "Submitted",
            &decl.submitted_at.map_or_else(
                || "\u{2014}".to_string(),
                |d| d.format("%Y-%m-%d %H:%M").to_string(),
            ),
            "",
            if decl.submitted_at.is_some() {
                styles::GREEN
            } else {
                styles::FAINT
            },
            styles::TEXT,
        );
        step(
            &mut c[2],
            "Due",
            &due.format("%Y-%m-%d").to_string(),
            &due_note,
            due_color,
            due_color,
        );
        step(
            &mut c[3],
            "Paid",
            &decl.paid_at.map_or_else(
                || "\u{2014}".to_string(),
                |d| d.format("%Y-%m-%d %H:%M").to_string(),
            ),
            "",
            if settled {
                styles::GREEN
            } else {
                styles::FAINT
            },
            styles::TEXT,
        );
    });
}

fn step(
    ui: &mut egui::Ui,
    label: &str,
    value: &str,
    note: &str,
    label_color: egui::Color32,
    value_color: egui::Color32,
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(styles::eyebrow(label).color(label_color));
        ui.label(styles::mono(value).size(12.0).color(value_color));
        if !note.is_empty() {
            ui.label(RichText::new(note).size(11.0).color(value_color));
        }
    });
}

/// JSON scalar as the user would write it — no quotes around strings.
fn plain(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(styles::SURFACE)
        .stroke(egui::Stroke::new(1.0_f32, styles::LINE))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(styles::eyebrow(title));
            ui.add_space(6.0);
            add(ui)
        })
        .inner
}

/// Label on the left, right-aligned monospace amount on the right.
fn kv(ui: &mut egui::Ui, key: &str, value: String, value_color: egui::Color32, size: f32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).size(12.0).color(styles::MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(styles::mono(value).size(size).color(value_color));
        });
    });
}

fn tax_card(ui: &mut egui::Ui, decl: &Declaration) {
    let title = format!("Tax calculation \u{b7} {}", decl.display_period());
    card(ui, &title, |ui| {
        let mut any = false;
        if let Some(v) = decl.metadata.get("entry_count") {
            kv(ui, "Report entries", plain(v), styles::TEXT, 12.5);
            any = true;
        }
        for (key, label) in KNOWN_AMOUNTS {
            if let Some(s) = decl.metadata.get(*key).and_then(serde_json::Value::as_str) {
                kv(
                    ui,
                    label,
                    format!("{} RSD", styles::group_digits(s)),
                    styles::TEXT,
                    12.5,
                );
                any = true;
            }
        }

        if let Some(due) = decl.tax_rsd() {
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(2.0);
            kv(ui, "Tax due", styles::rsd(due), styles::AMBER, 15.0);
        } else if !any {
            ui.label(
                RichText::new("No calculation recorded for this declaration.")
                    .size(12.0)
                    .color(styles::FAINT),
            );
        }
    });
}

fn files_card(ui: &mut egui::Ui, decl: &Declaration, open_path: &mut Option<String>) {
    if decl.file_path.is_none() && decl.attached_files.is_empty() {
        return;
    }
    card(ui, "Files", |ui| {
        let mut row = |ui: &mut egui::Ui, label: &str, path: &str| {
            ui.horizontal(|ui| {
                ui.label(styles::mono(label).size(12.0).color(styles::TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Open").clicked() {
                        *open_path = Some(path.to_string());
                    }
                });
            });
        };
        if let Some(path) = &decl.file_path {
            let label = file_name(decl).unwrap_or_else(|| path.clone());
            row(ui, &label, path);
        }
        for (name, path) in &decl.attached_files {
            row(ui, name, path);
        }
    });
}

/// Sales the FIFO engine could not match to a purchase: their cost basis is 0,
/// so the declared gain is overstated until the history is fixed.
fn warnings_callout(ui: &mut egui::Ui, decl: &Declaration) {
    let Some(warnings) = decl
        .metadata
        .get("warnings")
        .and_then(serde_json::Value::as_array)
        .filter(|w| !w.is_empty())
    else {
        return;
    };
    styles::callout(ui, styles::RED, |ui| {
        ui.label(
            RichText::new("Some sales have no matching purchase (cost basis = 0)")
                .color(styles::RED)
                .strong(),
        );
        for w in warnings.iter().filter_map(serde_json::Value::as_str) {
            ui.label(format!("• {w}"));
        }
        ui.label(
            "These entries overstate your gain. Import the full purchase history \
             (and check for renamed tickers) before filing.",
        );
    });
    ui.add_space(10.0);
}

/// Everything in metadata the cards above did not already show.
fn other_metadata(ui: &mut egui::Ui, decl: &Declaration) {
    let rest: Vec<_> = decl
        .metadata
        .iter()
        .filter(|(k, _)| !HANDLED.contains(&k.as_str()))
        .collect();
    if rest.is_empty() {
        return;
    }
    card(ui, "Other", |ui| {
        for (k, v) in rest {
            kv(ui, k, plain(v), styles::TEXT, 12.0);
        }
    });
}

pub fn format_declaration(decl: &crate::models::Declaration) -> String {
    let mut lines = Vec::new();
    lines.push(format!("ID:       {}", decl.declaration_id));
    lines.push(format!("Type:     {}", decl.display_type()));
    lines.push(format!("Period:   {}", decl.display_period()));
    lines.push(format!("Status:   {}", decl.status));
    lines.push(format!("Tax:      {}", decl.display_tax()));
    lines.push(format!(
        "Created:  {}",
        decl.created_at.format("%Y-%m-%d %H:%M:%S")
    ));
    if let Some(ref dt) = decl.submitted_at {
        lines.push(format!("Submitted: {}", dt.format("%Y-%m-%d %H:%M:%S")));
    }
    if let Some(ref dt) = decl.paid_at {
        lines.push(format!("Paid:     {}", dt.format("%Y-%m-%d %H:%M:%S")));
    }

    if !decl.metadata.is_empty() {
        lines.push(String::new());
        lines.push("--- Metadata ---".to_string());
        for (k, v) in &decl.metadata {
            let val = match v {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            lines.push(format!("{k}: {val}"));
        }
    }

    if !decl.attached_files.is_empty() {
        lines.push(String::new());
        lines.push("--- Attached Files ---".to_string());
        for (name, path) in &decl.attached_files {
            lines.push(format!("{name}: {path}"));
        }
    }

    lines.join("\n")
}
