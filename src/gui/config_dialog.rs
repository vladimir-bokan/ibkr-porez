use eframe::egui::{self, RichText};

use crate::config as app_config;
use crate::models::UserConfig;

use super::app::App;
use super::styles;

pub struct ConfigDialog {
    pub config: UserConfig,
    pub data_dir_str: String,
    pub output_folder_str: String,
    original: UserConfig,
    original_data_dir: String,
    original_output_folder: String,
}

impl ConfigDialog {
    pub fn new(current: &UserConfig) -> Self {
        Self {
            config: current.clone(),
            data_dir_str: current.data_dir.clone().unwrap_or_default(),
            output_folder_str: current.output_folder.clone().unwrap_or_default(),
            original: current.clone(),
            original_data_dir: current.data_dir.clone().unwrap_or_default(),
            original_output_folder: current.output_folder.clone().unwrap_or_default(),
        }
    }

    pub fn has_changes(&self) -> bool {
        self.config != self.original
            || self.data_dir_str != self.original_data_dir
            || self.output_folder_str != self.original_output_folder
    }
}

pub fn show(ctx: &egui::Context, app: &mut App) {
    if app.config_dialog.is_none() {
        return;
    }

    let mut cancel = false;
    let mut save = false;

    let dialog = app.config_dialog.as_mut().unwrap();

    egui::Window::new("Configuration")
        .collapsible(false)
        .resizable(true)
        .default_width(660.0)
        .default_height(600.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            render_form(ui, dialog, &mut save, &mut cancel);
        });

    if save {
        let dialog = app.config_dialog.take().unwrap();
        let mut cfg = dialog.config;
        cfg.data_dir = if dialog.data_dir_str.is_empty() {
            None
        } else {
            Some(dialog.data_dir_str)
        };
        cfg.output_folder = if dialog.output_folder_str.is_empty() {
            None
        } else {
            Some(dialog.output_folder_str)
        };
        if let Err(e) = app_config::save_config(&cfg) {
            app.error_dialog = Some(e.to_string());
        } else {
            app.config = cfg;
            app.refresh_declarations();
        }
    } else if cancel {
        if app
            .config_dialog
            .as_ref()
            .is_some_and(ConfigDialog::has_changes)
        {
            app.confirm_discard_config = true;
        } else {
            app.config_dialog = None;
        }
    }
}

fn render_form(ui: &mut egui::Ui, dialog: &mut ConfigDialog, save: &mut bool, cancel: &mut bool) {
    let issues = app_config::validate_config(&dialog.config);
    let err_for = |field_name: &str| -> Option<&str> {
        issues
            .iter()
            .find(|i| i.field == field_name)
            .map(|i| i.message)
    };

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height(ui.available_height() - 46.0)
        .show(ui, |ui| {
            taxpayer_section(ui, dialog, &err_for);
            ui.add_space(12.0);
            flex_section(ui, dialog, &err_for);
            ui.add_space(12.0);
            folders_section(ui, dialog);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Version").size(12.0).color(styles::MUTED));
                ui.label(
                    styles::mono(env!("CARGO_PKG_VERSION"))
                        .size(12.0)
                        .color(styles::FAINT),
                );
            });
        });

    ui.separator();
    ui.horizontal(|ui| {
        match issues.len() {
            0 => ui.label(
                RichText::new("Ready to sync")
                    .size(12.0)
                    .color(styles::GREEN),
            ),
            n => ui.label(
                RichText::new(format!("{n} field(s) need fixing before syncing"))
                    .size(12.0)
                    .color(styles::AMBER),
            ),
        };

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let btn = egui::Button::new(
                RichText::new("Save").color(egui::Color32::from_rgb(0xea, 0xfb, 0xf8)),
            )
            .fill(styles::TEAL_DIM)
            .stroke(egui::Stroke::new(1.0_f32, styles::TEAL));
            if ui.add(btn).clicked() {
                *save = true;
            }
            if ui.button("Cancel").clicked() {
                *cancel = true;
            }
        });
    });
}

type ErrLookup<'a> = dyn Fn(&str) -> Option<&'a str> + 'a;

fn taxpayer_section(ui: &mut egui::Ui, dialog: &mut ConfigDialog, err_for: &ErrLookup<'_>) {
    section(ui, "Taxpayer", |ui| {
        ui.columns(2, |c| {
            field(
                &mut c[0],
                "Personal ID (JMBG)",
                &mut dialog.config.personal_id,
                err_for("personal_id"),
            );
            field(
                &mut c[1],
                "Full name",
                &mut dialog.config.full_name,
                err_for("full_name"),
            );
        });
        field(
            ui,
            "Address",
            &mut dialog.config.address,
            err_for("address"),
        );
        ui.columns(3, |c| {
            field(
                &mut c[0],
                "City code",
                &mut dialog.config.city_code,
                err_for("city_code"),
            );
            field(
                &mut c[1],
                "Phone",
                &mut dialog.config.phone,
                err_for("phone"),
            );
            field(
                &mut c[2],
                "Email",
                &mut dialog.config.email,
                err_for("email"),
            );
        });
    });
}

fn flex_section(ui: &mut egui::Ui, dialog: &mut ConfigDialog, err_for: &ErrLookup<'_>) {
    section(ui, "IBKR Flex", |ui| {
        ui.columns(2, |c| {
            field(
                &mut c[0],
                "Flex token",
                &mut dialog.config.ibkr_token,
                err_for("ibkr_token"),
            );
            field(
                &mut c[1],
                "Flex query ID",
                &mut dialog.config.ibkr_query_id,
                err_for("ibkr_query_id"),
            );
        });
        ui.add_space(2.0);
        ui.hyperlink_to(
            RichText::new("Where to find these in IBKR").size(12.0),
            "https://andgineer.github.io/ibkr-porez/en/ibkr.html",
        );
    });
}

fn folders_section(ui: &mut egui::Ui, dialog: &mut ConfigDialog) {
    section(ui, "Folders", |ui| {
        dir_field(ui, "Data directory", &mut dialog.data_dir_str);
        dir_field(
            ui,
            "Output folder for generated XML",
            &mut dialog.output_folder_str,
        );

        let config_dir = app_config::config_dir();
        label(ui, "Config & logs");
        ui.horizontal(|ui| {
            ui.label(
                styles::mono(config_dir.display().to_string())
                    .size(12.0)
                    .color(styles::MUTED),
            );
            if ui.small_button("Open").clicked() {
                let _ = open::that(&config_dir);
            }
        });
    });
}

fn section<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.label(styles::eyebrow(title));
    ui.add_space(6.0);
    egui::Frame::new()
        .fill(styles::SURFACE)
        .stroke(egui::Stroke::new(1.0_f32, styles::LINE))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui)
        })
        .inner
}

fn label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(styles::MUTED));
}

/// Label above the input, error underneath — keeps long values readable
/// and leaves room for the validation message without shifting the grid.
fn field(ui: &mut egui::Ui, text: &str, value: &mut String, error: Option<&str>) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        label(ui, text);
        let edit = egui::TextEdit::singleline(value)
            .desired_width(f32::INFINITY)
            .font(egui::TextStyle::Monospace);
        if error.is_some() {
            ui.add(edit.text_color(styles::RED));
        } else {
            ui.add(edit);
        }
        if let Some(msg) = error {
            ui.label(RichText::new(msg).size(11.0).color(styles::RED));
        }
    });
}

/// `rfd` opens a folder picker through xdg-desktop-portal, falling back to
/// zenity/kdialog. Minimal desktops (WSL, bare X sessions, containers) have
/// none of them, and `pick_folder()` then just returns `None` — which is
/// indistinguishable from the user cancelling, so the button looks dead.
/// Probe once and disable it instead; the field itself is still typeable.
#[cfg(target_os = "linux")]
fn folder_picker_available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let on_path = |bin: &str| {
            std::env::var_os("PATH").is_some_and(|paths| {
                std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file())
            })
        };
        on_path("zenity")
            || on_path("kdialog")
            || std::path::Path::new(
                "/usr/share/dbus-1/services/org.freedesktop.portal.Desktop.service",
            )
            .exists()
    })
}

#[cfg(not(target_os = "linux"))]
fn folder_picker_available() -> bool {
    true
}

fn dir_field(ui: &mut egui::Ui, text: &str, value: &mut String) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        label(ui, text);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let can_browse = folder_picker_available();
                let browse = ui
                    .add_enabled(can_browse, egui::Button::new("Browse...").small())
                    .on_disabled_hover_text(
                        "No folder picker on this system \u{2014} install zenity, \
                         or type the path into the field.",
                    );
                if browse.clicked()
                    && let Some(path) = rfd::FileDialog::new().pick_folder()
                {
                    *value = path.display().to_string();
                }
                if !value.is_empty() && ui.small_button("Open").clicked() {
                    let _ = open::that(value.as_str());
                }
                ui.add(
                    egui::TextEdit::singleline(value)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace),
                );
            });
        });
    });
}
