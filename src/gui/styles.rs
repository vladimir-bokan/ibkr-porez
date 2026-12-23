//! Dark theme for the GUI: palette, egui style, and the small building
//! blocks (badges, pills, cards, callouts) the windows are drawn from.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Stroke, TextStyle,
};

use crate::models::{DeclarationStatus, DeclarationType};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MessageKind {
    Success,
    Warning,
}

// ── palette ──────────────────────────────────────────────────
// Derived in oklch, then converted once: lightness and chroma are shared
// across the accents so they read as one family.

pub const BG: Color32 = Color32::from_rgb(0x10, 0x13, 0x16);
pub const SURFACE: Color32 = Color32::from_rgb(0x19, 0x1c, 0x20);
pub const RAISED: Color32 = Color32::from_rgb(0x22, 0x26, 0x2a);
pub const RAISED_HI: Color32 = Color32::from_rgb(0x2a, 0x2f, 0x34);
pub const LINE: Color32 = Color32::from_rgb(0x2e, 0x32, 0x38);
pub const LINE_STRONG: Color32 = Color32::from_rgb(0x3f, 0x44, 0x4b);

pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe8, 0xea);
pub const MUTED: Color32 = Color32::from_rgb(0x9a, 0x9f, 0xa6);
pub const FAINT: Color32 = Color32::from_rgb(0x6f, 0x75, 0x7d);

pub const TEAL: Color32 = Color32::from_rgb(0x55, 0xc7, 0xba);
pub const TEAL_DIM: Color32 = Color32::from_rgb(0x25, 0x6a, 0x63);
pub const AMBER: Color32 = Color32::from_rgb(0xde, 0xb3, 0x69);
pub const AMBER_DIM: Color32 = Color32::from_rgb(0x74, 0x59, 0x28);
pub const GREEN: Color32 = Color32::from_rgb(0x85, 0xcb, 0x94);
pub const RED: Color32 = Color32::from_rgb(0xe9, 0x78, 0x71);
pub const RED_DIM: Color32 = Color32::from_rgb(0x7a, 0x3a, 0x36);
pub const SLATE: Color32 = Color32::from_rgb(0x96, 0x9f, 0xab);

/// Tinted badge backgrounds — a dark wash of the matching accent.
const BADGE_AMBER: Color32 = Color32::from_rgb(0x2a, 0x22, 0x16);
const BADGE_GREEN: Color32 = Color32::from_rgb(0x1e, 0x2a, 0x21);
const BADGE_SLATE: Color32 = Color32::from_rgb(0x21, 0x24, 0x29);
const BADGE_RED: Color32 = Color32::from_rgb(0x26, 0x18, 0x17);
const BADGE_BLUE: Color32 = Color32::from_rgb(0x1d, 0x2a, 0x2f);
const BADGE_BLUE_FG: Color32 = Color32::from_rgb(0x7f, 0xb8, 0xc9);
const BADGE_VIOLET: Color32 = Color32::from_rgb(0x2b, 0x21, 0x30);
const BADGE_VIOLET_FG: Color32 = Color32::from_rgb(0xbd, 0x93, 0xc9);

const ROW_STRIPE: Color32 = Color32::from_rgb(0x16, 0x19, 0x1c);
/// Column separators in the declarations table.
pub const ROW_RULE: Color32 = Color32::from_rgb(0x22, 0x27, 0x2c);
pub const TABLE_BG: Color32 = Color32::from_rgb(0x14, 0x17, 0x19);
const ROW_SELECTED: Color32 = Color32::from_rgb(0x17, 0x1f, 0x22);

// ── theme ────────────────────────────────────────────────────

/// Installs the dark palette, spacing and type scale on the context.
/// Called once per app; everything below assumes it has run.
pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();

    let v = &mut style.visuals;
    v.dark_mode = true;
    v.panel_fill = BG;
    v.window_fill = SURFACE;
    v.extreme_bg_color = BG;
    v.faint_bg_color = ROW_STRIPE;
    v.code_bg_color = RAISED;
    v.hyperlink_color = TEAL;
    v.warn_fg_color = AMBER;
    v.error_fg_color = RED;
    v.window_stroke = Stroke::new(1.0_f32, LINE_STRONG);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = egui::epaint::Shadow::NONE;
    v.popup_shadow = egui::epaint::Shadow::NONE;
    v.selection.bg_fill = ROW_SELECTED;
    v.selection.stroke = Stroke::new(1.0_f32, TEAL);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = SURFACE;
    w.noninteractive.weak_bg_fill = SURFACE;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.noninteractive.corner_radius = CornerRadius::same(5);
    w.noninteractive.expansion = 0.0;

    w.inactive = w.noninteractive;
    w.inactive.bg_fill = RAISED;
    w.inactive.weak_bg_fill = RAISED;
    w.inactive.bg_stroke = Stroke::new(1.0_f32, LINE_STRONG);

    w.hovered = w.inactive;
    w.hovered.bg_fill = RAISED_HI;
    w.hovered.weak_bg_fill = RAISED_HI;
    w.hovered.bg_stroke = Stroke::new(1.0_f32, TEAL_DIM);

    w.active = w.inactive;
    w.active.bg_fill = TEAL_DIM;
    w.active.weak_bg_fill = TEAL_DIM;
    w.active.bg_stroke = Stroke::new(1.0_f32, TEAL);
    w.active.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0xea, 0xfb, 0xf8));

    w.open = w.inactive;
    w.open.bg_stroke = Stroke::new(1.0_f32, TEAL_DIM);

    let s = &mut style.spacing;
    s.item_spacing = egui::vec2(8.0, 6.0);
    s.button_padding = egui::vec2(10.0, 4.0);
    s.interact_size = egui::vec2(36.0, 24.0);
    s.window_margin = Margin::same(16);
    s.menu_margin = Margin::same(6);
    s.icon_width = 15.0;
    s.icon_width_inner = 9.0;

    style.text_styles = [
        (
            TextStyle::Small,
            FontId::new(11.0, FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(13.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Heading,
            FontId::new(15.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(12.5, FontFamily::Monospace),
        ),
    ]
    .into();

    ctx.set_style(style);
}

// ── text helpers ─────────────────────────────────────────────

/// Small uppercase section label.
pub fn eyebrow(text: &str) -> RichText {
    RichText::new(text.to_uppercase()).size(10.0).color(FAINT)
}

pub fn mono(text: impl Into<String>) -> RichText {
    RichText::new(text).monospace()
}

/// Groups the integer part of a plain decimal string (`"147320.00"`) with
/// non-breaking spaces so large tax amounts stay readable: `"147 320.00"`.
#[must_use]
pub fn group_digits(value: &str) -> String {
    let (int_part, rest) = value.split_once('.').map_or((value, ""), |(i, r)| (i, r));
    let (sign, digits) = int_part
        .strip_prefix('-')
        .map_or(("", int_part), |d| ("-", d));
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return value.to_string();
    }

    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push('\u{a0}');
        }
        grouped.push(ch);
    }
    if rest.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{rest}")
    }
}

/// `"147 320.00 RSD"` from a `rust_decimal` amount.
#[must_use]
pub fn rsd(amount: rust_decimal::Decimal) -> String {
    format!("{} RSD", group_digits(&format!("{amount:.2}")))
}

// ── building blocks ──────────────────────────────────────────

/// A tinted rounded label, optionally led by a status dot.
pub fn badge(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32, dot: bool) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.horizontal(|ui| {
                if dot {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 3.5, fg);
                }
                ui.label(RichText::new(text).size(11.0).color(fg));
            });
        });
}

#[must_use]
pub fn status_colors(status: DeclarationStatus) -> (Color32, Color32) {
    match status {
        DeclarationStatus::Draft => (BADGE_SLATE, SLATE),
        DeclarationStatus::Submitted | DeclarationStatus::Pending => (BADGE_AMBER, AMBER),
        DeclarationStatus::Finalized => (BADGE_GREEN, GREEN),
    }
}

#[must_use]
pub fn type_colors(decl_type: &DeclarationType) -> (Color32, Color32) {
    match decl_type {
        DeclarationType::Ppdg3r => (BADGE_BLUE, BADGE_BLUE_FG),
        DeclarationType::Ppo => (BADGE_VIOLET, BADGE_VIOLET_FG),
    }
}

/// Longest pill text before it is elided; the full string stays available
/// on hover.
const PILL_MAX_CHARS: usize = 46;

/// Outlined capsule used for the sync state in the header.
pub fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, dot: Option<Color32>) -> egui::Response {
    let text = if text.chars().count() > PILL_MAX_CHARS {
        let cut: String = text.chars().take(PILL_MAX_CHARS - 1).collect();
        format!("{}\u{2026}", cut.trim_end())
    } else {
        text.to_string()
    };
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, if fg == MUTED { LINE } else { fg }))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.horizontal(|ui| {
                if let Some(c) = dot {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 3.5, c);
                }
                ui.label(RichText::new(text).size(12.0).color(fg));
            });
        })
        .response
}

/// One tile of the summary row.
pub fn kpi_card(
    ui: &mut egui::Ui,
    label: &str,
    value: RichText,
    sub: RichText,
    accent: Option<Color32>,
) {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, accent.unwrap_or(LINE)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.vertical(|ui| {
                ui.label(eyebrow(label));
                ui.label(value);
                ui.label(sub);
            });
        });
}

/// Tinted, outlined notice block. `accent` drives both the wash and the rule.
pub fn callout<R>(
    ui: &mut egui::Ui,
    accent: Color32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let wash = match accent {
        AMBER => Color32::from_rgb(0x1b, 0x17, 0x12),
        RED => BADGE_RED,
        _ => SURFACE,
    };
    egui::Frame::new()
        .fill(wash)
        .stroke(Stroke::new(1.0_f32, accent))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

/// Panel frame for the header and the bottom bar.
pub fn bar_frame(top_border: bool) -> egui::Frame {
    egui::Frame::new()
        .fill(SURFACE)
        .inner_margin(Margin::symmetric(16, 0))
        .stroke(Stroke::NONE)
        .outer_margin(if top_border {
            Margin {
                top: 1,
                ..Margin::ZERO
            }
        } else {
            Margin::ZERO
        })
}

/// Frame for the central panel: side gutters, no bottom padding so the
/// table can run into the action bar.
pub fn central_frame() -> egui::Frame {
    egui::Frame::new().fill(BG).inner_margin(Margin {
        left: 16,
        right: 16,
        top: 14,
        bottom: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_thousands() {
        assert_eq!(group_digits("147320.00"), "147\u{a0}320.00");
        assert_eq!(group_digits("999.50"), "999.50");
        assert_eq!(group_digits("1234567"), "1\u{a0}234\u{a0}567");
        assert_eq!(group_digits("-1000.00"), "-1\u{a0}000.00");
    }

    #[test]
    fn leaves_non_numeric_alone() {
        assert_eq!(group_digits(""), "");
        assert_eq!(group_digits("n/a"), "n/a");
    }
}
