use std::path::PathBuf;
use std::sync::mpsc;

use chrono::{Datelike, NaiveDate};

use crate::config as app_config;
use crate::declaration_manager::DeclarationManager;
use crate::holidays::HolidayCalendar;
use crate::list::{ListOptions, list_declarations};
use crate::models::{Declaration, DeclarationStatus, UserConfig};
use crate::storage::Storage;
use eframe::egui;
use rust_decimal::Decimal;

use super::assessment_dialog::AssessmentDialog;
use super::backfill_dialog::BackfillDialog;
use super::carryforward_dialog::CarryforwardDialog;
use super::config_dialog::ConfigDialog;
use super::delete_dialog::DeleteDialog;
use super::details_dialog::DetailsDialog;
use super::import_dialog::ImportDialog;
use super::main_window;
use super::styles;
use super::submit_dialog::SubmitDialog;
use super::sync_file_dialog::SyncFileDialog;

// Must stay on the UI thread: macOS delivers through AppKit, which aborts the
// process when reached from a worker.
fn notify_new_declarations(count: u32) {
    let body = if count == 1 {
        "1 new declaration was created".to_string()
    } else {
        format!("{count} new declarations were created")
    };
    let _ = notify_rust::Notification::new()
        .summary("ibkr-porez")
        .body(&body)
        .show();
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FilterScope {
    Active,
    All,
    PendingPayment,
}

impl FilterScope {
    pub const ALL: &[Self] = &[Self::Active, Self::All, Self::PendingPayment];

    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::All => "All",
            Self::PendingPayment => "Pending payment",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BulkAction {
    Submit,
    Pay,
    Revert,
}

impl BulkAction {
    pub const ALL: &[Self] = &[Self::Submit, Self::Pay, Self::Revert];

    pub fn label(self) -> &'static str {
        match self {
            Self::Submit => "Submit",
            Self::Pay => "Pay",
            Self::Revert => "Revert to Draft",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortColumn {
    Id,
    Type,
    Period,
    Tax,
    Status,
    Created,
}

impl SortColumn {
    pub const ALL: &[Self] = &[
        Self::Id,
        Self::Type,
        Self::Period,
        Self::Tax,
        Self::Status,
        Self::Created,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Id => "ID",
            Self::Type => "Type",
            Self::Period => "Period",
            Self::Tax => "Tax",
            Self::Status => "Status",
            Self::Created => "Created",
        }
    }
}

/// Portfolio-wide totals behind the summary cards. Computed from *all*
/// declarations, not the filtered table, so switching filters never moves
/// the numbers.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    /// Declarations on disk, regardless of status or filter.
    pub total: usize,
    pub due_total: Decimal,
    pub due_count: usize,
    pub draft_count: usize,
    /// Nearest filing deadline of a declaration not filed yet, with the form
    /// it belongs to.
    pub next_due: Option<(NaiveDate, &'static str)>,
    pub year: i32,
    pub paid_total: Decimal,
    pub paid_count: usize,
}

impl Summary {
    #[must_use]
    pub fn compute(
        declarations: &[Declaration],
        holidays: &HolidayCalendar,
        today: NaiveDate,
    ) -> Self {
        let mut s = Self {
            total: declarations.len(),
            year: today.year(),
            ..Self::default()
        };

        for decl in declarations {
            let tax = decl.tax_rsd().unwrap_or(Decimal::ZERO);
            match decl.status {
                DeclarationStatus::Draft => s.draft_count += 1,
                DeclarationStatus::Submitted | DeclarationStatus::Pending => {
                    s.due_total += tax;
                    s.due_count += 1;
                }
                DeclarationStatus::Finalized => {
                    if decl.paid_at.is_some_and(|p| p.year() == s.year) {
                        s.paid_total += tax;
                        s.paid_count += 1;
                    }
                }
            }

            // Only a draft still has to be filed. A filed declaration that
            // waits for assessment or payment is counted in `due_total`, and its
            // old filing date must not hide the deadline of a draft.
            if decl.status == DeclarationStatus::Draft {
                let due = crate::due_date::next_working_day(decl.period_end, holidays);
                if s.next_due.is_none_or(|(d, _)| due < d) {
                    s.next_due = Some((due, decl.display_type()));
                }
            }
        }
        s
    }
}

pub enum BackgroundResult {
    SyncDone(Result<crate::sync::SyncResult, String>),
    ImportDone(Result<crate::import::ImportResult, String>),
    ExportDone {
        id: String,
        result: Result<String, String>,
    },
    /// Declarations built from already-stored transactions. Kept apart from
    /// `SyncDone` so it never records a successful IBKR sync.
    GenerateDone(Result<crate::sync::SyncResult, String>),
    BackfillDone(Result<crate::sync::BackfillResult, String>),
}

#[allow(clippy::struct_excessive_bools)]
pub struct App {
    pub config: UserConfig,
    pub config_file: PathBuf,
    pub storage: Storage,
    pub declarations: Vec<Declaration>,
    pub selected: std::collections::HashSet<String>,

    pub filter: FilterScope,
    pub bulk_action: BulkAction,

    pub sort_column: SortColumn,
    pub sort_ascending: bool,

    pub status_message: Option<(String, styles::MessageKind)>,
    pub warning_banner: Option<String>,

    pub bg_receiver: Option<mpsc::Receiver<BackgroundResult>>,
    pub bg_busy: bool,
    pub last_sync_success: Option<chrono::NaiveDateTime>,
    pub last_sync_issue: Option<(chrono::NaiveDateTime, String)>,
    last_sync_fatal: bool,
    pub pending_new_declarations: u32,
    ctx: egui::Context,
    auto_sync_tx: mpsc::Sender<()>,
    auto_sync_rx: mpsc::Receiver<()>,
    scheduler_started: bool,
    /// `None` in production. Pinned in tests so they depend on neither the
    /// runner's clock nor its timezone.
    pub auto_sync_window_override: Option<bool>,
    pub export_channel: Option<(
        mpsc::Sender<BackgroundResult>,
        mpsc::Receiver<BackgroundResult>,
    )>,
    pub exporting_ids: std::collections::HashSet<String>,

    pub progress_text: Option<String>,
    pub confirm_force_sync: bool,

    pub config_dialog: Option<ConfigDialog>,
    pub import_dialog: Option<ImportDialog>,
    pub sync_file_dialog: Option<SyncFileDialog>,
    pub details_dialog: Option<DetailsDialog>,
    pub assessment_dialog: Option<AssessmentDialog>,
    pub carryforward_dialog: Option<CarryforwardDialog>,
    pub backfill_dialog: Option<BackfillDialog>,
    pub delete_dialog: Option<DeleteDialog>,
    pub submit_dialog: Option<SubmitDialog>,
    pub error_dialog: Option<String>,
    pub show_import_hint: bool,
    pub confirm_discard_config: bool,

    pub summary: Summary,
    pub last_transaction_date: Option<NaiveDate>,
    pub holidays: HolidayCalendar,
    theme_applied: bool,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn new() -> Self {
        let config_file = app_config::config_file_path();
        let config = app_config::load_config_from(&config_file);
        let storage = Storage::with_config(&config);
        let declarations = load_filtered(&storage, FilterScope::Active);

        let holidays = load_holidays(&config);
        let summary = Summary::compute(
            &load_filtered(&storage, FilterScope::All),
            &holidays,
            chrono::Local::now().date_naive(),
        );
        let warning_banner = check_holiday_warning(&holidays);
        let last_transaction_date = storage.get_last_transaction_date();
        let show_import_hint = last_transaction_date.is_none();

        let last_sync_success = storage.get_last_sync_success();
        let last_sync_issue = storage.get_last_sync_issue();
        let pending_new_declarations = storage.get_pending_new_declarations();

        let (auto_sync_tx, auto_sync_rx) = mpsc::channel::<()>();
        let _ = auto_sync_tx.send(());

        Self {
            config,
            config_file,
            storage,
            declarations,
            selected: std::collections::HashSet::new(),
            filter: FilterScope::Active,
            bulk_action: BulkAction::Submit,
            sort_column: SortColumn::Created,
            sort_ascending: false,
            status_message: None,
            warning_banner,
            bg_receiver: None,
            bg_busy: false,
            last_sync_success,
            last_sync_issue,
            last_sync_fatal: false,
            pending_new_declarations,
            ctx: egui::Context::default(),
            auto_sync_tx,
            auto_sync_rx,
            scheduler_started: false,
            auto_sync_window_override: None,
            export_channel: None,
            exporting_ids: std::collections::HashSet::new(),
            progress_text: None,
            confirm_force_sync: false,
            config_dialog: None,
            import_dialog: None,
            sync_file_dialog: None,
            details_dialog: None,
            assessment_dialog: None,
            carryforward_dialog: None,
            backfill_dialog: None,
            delete_dialog: None,
            submit_dialog: None,
            error_dialog: None,
            show_import_hint,
            confirm_discard_config: false,
            summary,
            last_transaction_date,
            holidays,
            theme_applied: false,
        }
    }

    pub fn reload_config(&mut self) {
        self.config = app_config::load_config_from(&self.config_file);
    }

    pub fn reload_storage(&mut self) {
        self.storage = Storage::with_config(&self.config);
    }

    pub fn refresh_declarations(&mut self) {
        self.reload_config();
        self.reload_storage();
        self.holidays = load_holidays(&self.config);
        self.summary = Summary::compute(
            &load_filtered(&self.storage, FilterScope::All),
            &self.holidays,
            chrono::Local::now().date_naive(),
        );
        self.declarations = load_filtered(&self.storage, self.filter);
        self.sort_declarations();
        self.selected
            .retain(|id| self.declarations.iter().any(|d| &d.declaration_id == id));
        self.last_transaction_date = self.storage.get_last_transaction_date();
        self.show_import_hint = self.last_transaction_date.is_none();
    }

    pub fn sort_declarations(&mut self) {
        let col = self.sort_column;
        let asc = self.sort_ascending;
        self.declarations.sort_by(|a, b| {
            let ord = match col {
                SortColumn::Id => a.declaration_id.cmp(&b.declaration_id),
                SortColumn::Type => a.display_type().cmp(b.display_type()),
                SortColumn::Period => a.period_start.cmp(&b.period_start),
                SortColumn::Tax => a
                    .tax_rsd()
                    .unwrap_or(Decimal::ZERO)
                    .cmp(&b.tax_rsd().unwrap_or(Decimal::ZERO)),
                SortColumn::Status => a.status.to_string().cmp(&b.status.to_string()),
                SortColumn::Created => a.created_at.cmp(&b.created_at),
            };
            if asc { ord } else { ord.reverse() }
        });
    }

    pub fn set_sort(&mut self, col: SortColumn) {
        if self.sort_column == col {
            self.sort_ascending = !self.sort_ascending;
        } else {
            self.sort_column = col;
            self.sort_ascending = true;
        }
        self.sort_declarations();
    }

    pub fn set_filter(&mut self, scope: FilterScope) {
        self.filter = scope;
        self.refresh_declarations();
    }

    pub fn select_all(&mut self) {
        for d in &self.declarations {
            self.selected.insert(d.declaration_id.clone());
        }
    }

    pub fn unselect_all(&mut self) {
        self.selected.clear();
    }

    pub fn set_error(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::error!("{msg}");
        self.error_dialog = Some(msg);
    }

    pub fn apply_bulk_action(&mut self) {
        let manager = DeclarationManager::new(&self.storage);
        let ids: Vec<String> = self.selected.iter().cloned().collect();
        let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();

        let bulk_action = self.bulk_action;
        let result = manager.apply_each(&id_refs, |m, id| match bulk_action {
            BulkAction::Submit => m.submit(&[id]),
            BulkAction::Pay => m.pay(&[id]),
            BulkAction::Revert => m.revert(&[id]),
        });

        if result.ok_count > 0 {
            self.status_message = Some((
                format!(
                    "{} applied to {} declaration(s)",
                    self.bulk_action.label(),
                    result.ok_count,
                ),
                styles::MessageKind::Success,
            ));
        }
        if result.has_errors() {
            self.set_error(result.error_summary());
        }
        if !result.has_errors() {
            self.selected.clear();
        }
        self.refresh_declarations();
    }

    pub fn row_submit(&mut self, id: &str, purs_number: Option<&str>) {
        let manager = DeclarationManager::new(&self.storage);
        if let Err(e) = manager.submit_with_number(&[id], purs_number) {
            self.set_error(format!("{e:#}"));
        }
        self.refresh_declarations();
    }

    pub fn row_pay(&mut self, id: &str) {
        let manager = DeclarationManager::new(&self.storage);
        if let Err(e) = manager.pay(&[id]) {
            self.set_error(format!("{e:#}"));
        }
        self.refresh_declarations();
    }

    pub fn row_revert(&mut self, id: &str) {
        let manager = DeclarationManager::new(&self.storage);
        if let Err(e) = manager.revert(&[id]) {
            self.set_error(format!("{e:#}"));
        }
        self.refresh_declarations();
    }

    fn export_sender(&mut self) -> mpsc::Sender<BackgroundResult> {
        if let Some((ref tx, _)) = self.export_channel {
            return tx.clone();
        }
        let (tx, rx) = mpsc::channel();
        self.export_channel = Some((tx.clone(), rx));
        tx
    }

    pub fn row_export(&mut self, id: String) {
        if self.exporting_ids.contains(&id) {
            return;
        }
        self.exporting_ids.insert(id.clone());
        let config = self.config.clone();
        let tx = self.export_sender();
        let ctx = self.ctx.clone();

        std::thread::spawn(move || {
            let output_dir = app_config::get_effective_output_dir_path(&config);
            let storage = Storage::with_config(&config);
            let manager = DeclarationManager::new(&storage);
            let result = match manager.export(&id, &output_dir) {
                Ok(r) => {
                    let path = r
                        .xml_path
                        .unwrap_or_else(|| output_dir.display().to_string());
                    Ok(path)
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(BackgroundResult::ExportDone { id, result });
            ctx.request_repaint();
        });
    }

    pub fn start_sync(&mut self, force: bool) {
        if self.bg_busy {
            return;
        }
        self.reload_config();

        let issues = app_config::validate_config(&self.config);
        if !issues.is_empty() {
            self.set_error(app_config::format_config_issues(&issues));
            return;
        }

        self.holidays = load_holidays(&self.config);
        if self
            .warning_banner
            .as_deref()
            .is_some_and(|b| b.starts_with("Not configured"))
        {
            self.warning_banner = check_holiday_warning(&self.holidays);
        }

        self.bg_busy = true;
        self.status_message = None;
        self.progress_text = Some("Syncing…".into());
        let config = self.config.clone();
        let (tx, rx) = mpsc::channel();
        self.bg_receiver = Some(rx);
        let ctx = self.ctx.clone();

        std::thread::spawn(move || {
            let storage = Storage::with_config(&config);
            let mut holidays = crate::holidays::HolidayCalendar::load_embedded();
            let data_dir = app_config::get_effective_data_dir_path(&config);
            holidays.merge_file(&data_dir);
            if force {
                holidays.set_fallback(true);
            }
            let nbs = crate::nbs::NBSClient::new(&storage, &holidays);
            let ibkr = crate::ibkr_flex::IBKRClient::new(&config.ibkr_token, &config.ibkr_query_id);
            let opts = crate::sync::SyncOptions {
                force,
                ..Default::default()
            };
            let result = crate::sync::run_sync(&storage, &nbs, &config, &holidays, &opts, &ibkr)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(BackgroundResult::SyncDone(result));
            ctx.request_repaint();
        });
    }

    /// Builds declarations from transactions already on disk — the offline
    /// counterpart of `start_sync`, for data that came in via CSV import.
    pub fn start_generate(&mut self) {
        if self.bg_busy {
            return;
        }
        self.reload_config();

        let issues = app_config::validate_taxpayer(&self.config);
        if !issues.is_empty() {
            self.set_error(app_config::format_config_issues(&issues));
            return;
        }

        self.bg_busy = true;
        self.status_message = None;
        self.progress_text = Some("Generating declarations\u{2026}".into());
        let config = self.config.clone();
        let (tx, rx) = mpsc::channel();
        self.bg_receiver = Some(rx);
        let ctx = self.ctx.clone();

        std::thread::spawn(move || {
            let storage = Storage::with_config(&config);
            let mut holidays = crate::holidays::HolidayCalendar::load_embedded();
            holidays.merge_file(&app_config::get_effective_data_dir_path(&config));
            let nbs = crate::nbs::NBSClient::new(&storage, &holidays);
            let opts = crate::sync::SyncOptions::default();
            let result =
                crate::sync::generate_from_stored(&storage, &nbs, &config, &holidays, &opts)
                    .map_err(|e| format!("{e:#}"));
            let _ = tx.send(BackgroundResult::GenerateDone(result));
            ctx.request_repaint();
        });
    }

    /// Generates every past period at once. Long-running: one report pass
    /// per half-year plus one per dividend date.
    pub fn start_backfill(&mut self, force: bool) {
        if self.bg_busy {
            return;
        }
        self.reload_config();

        let issues = app_config::validate_taxpayer(&self.config);
        if !issues.is_empty() {
            self.set_error(app_config::format_config_issues(&issues));
            return;
        }

        self.bg_busy = true;
        self.status_message = None;
        self.progress_text = Some("Backfilling past periods\u{2026}".into());
        let config = self.config.clone();
        let (tx, rx) = mpsc::channel();
        self.bg_receiver = Some(rx);
        let ctx = self.ctx.clone();

        std::thread::spawn(move || {
            let storage = Storage::with_config(&config);
            let mut holidays = crate::holidays::HolidayCalendar::load_embedded();
            holidays.merge_file(&app_config::get_effective_data_dir_path(&config));
            let nbs = crate::nbs::NBSClient::new(&storage, &holidays);
            let opts = crate::sync::SyncOptions {
                force,
                ..Default::default()
            };
            let result = crate::sync::backfill(&storage, &nbs, &config, &holidays, &opts, None)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(BackgroundResult::BackfillDone(result));
            ctx.request_repaint();
        });
    }

    pub fn start_sync_from_file(&mut self, path: PathBuf) {
        self.bg_busy = true;
        self.status_message = None;
        self.progress_text = Some("Syncing from file\u{2026}".into());
        let config = self.config.clone();
        let (tx, rx) = mpsc::channel();
        self.bg_receiver = Some(rx);
        let ctx = self.ctx.clone();

        std::thread::spawn(move || {
            let storage = Storage::with_config(&config);
            let mut holidays = crate::holidays::HolidayCalendar::load_embedded();
            let data_dir = app_config::get_effective_data_dir_path(&config);
            holidays.merge_file(&data_dir);
            let nbs = crate::nbs::NBSClient::new(&storage, &holidays);
            let opts = crate::sync::SyncOptions {
                force: false,
                ..Default::default()
            };
            let result =
                crate::sync::run_sync_from_file(&path, &storage, &nbs, &config, &holidays, &opts)
                    .map_err(|e| format!("{e:#}"));
            let _ = tx.send(BackgroundResult::SyncDone(result));
            ctx.request_repaint();
        });
    }

    /// True once a sync has succeeded today — the daily auto-cycle is done
    /// for today and resumes only after local midnight.
    pub fn synced_today(&self) -> bool {
        let today = chrono::Local::now().date_naive();
        self.last_sync_success.is_some_and(|dt| dt.date() == today)
    }

    pub fn poll_background(&mut self) {
        while let Ok(()) = self.auto_sync_rx.try_recv() {
            let now = chrono::Local::now().naive_local();
            if self.synced_today() {
                continue;
            }
            if app_config::validate_config(&self.config).is_empty() {
                let already_failed_fatally_today = self.last_sync_fatal
                    && self
                        .last_sync_issue
                        .as_ref()
                        .is_some_and(|(dt, _)| dt.date() == now.date());
                let window_open = self
                    .auto_sync_window_override
                    .unwrap_or_else(|| auto_sync_window_open(chrono::Utc::now(), now.date()));
                if !self.bg_busy && !already_failed_fatally_today && window_open {
                    self.start_sync(false);
                }
            } else {
                self.warning_banner =
                    Some("Not configured \u{2014} open Config to set up IBKR token".to_string());
            }
        }

        if let Some(ref rx) = self.bg_receiver {
            match rx.try_recv() {
                Ok(BackgroundResult::SyncDone(result)) => {
                    self.bg_busy = false;
                    self.bg_receiver = None;
                    self.progress_text = None;
                    self.handle_sync_done(result);
                    self.refresh_declarations();
                }
                Ok(BackgroundResult::ImportDone(result)) => {
                    self.bg_busy = false;
                    self.bg_receiver = None;
                    self.progress_text = None;
                    match result {
                        Ok(r) => {
                            self.status_message = Some((
                                format!(
                                    "Import complete: {} inserted, {} updated ({} total)",
                                    r.inserted, r.updated, r.transaction_count
                                ),
                                styles::MessageKind::Success,
                            ));
                        }
                        Err(e) => {
                            self.set_error(e);
                            self.status_message = None;
                        }
                    }
                    self.import_dialog = None;
                    self.refresh_declarations();
                }
                Ok(BackgroundResult::GenerateDone(result)) => {
                    self.bg_busy = false;
                    self.bg_receiver = None;
                    self.progress_text = None;
                    self.handle_generate_done(result);
                    self.refresh_declarations();
                }
                Ok(BackgroundResult::BackfillDone(result)) => {
                    self.bg_busy = false;
                    self.bg_receiver = None;
                    self.progress_text = None;
                    self.handle_backfill_done(result);
                    self.refresh_declarations();
                }
                Ok(BackgroundResult::ExportDone { .. }) | Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.bg_busy = false;
                    self.bg_receiver = None;
                }
            }
        }

        if let Some((_, ref rx)) = self.export_channel {
            match rx.try_recv() {
                Ok(BackgroundResult::ExportDone { id, result }) => {
                    self.exporting_ids.remove(&id);
                    if self.exporting_ids.is_empty() {
                        self.export_channel = None;
                    }
                    match result {
                        Ok(path) => {
                            self.status_message =
                                Some((format!("Exported to {path}"), styles::MessageKind::Success));
                        }
                        Err(e) => {
                            self.set_error(e);
                        }
                    }
                }
                Ok(_) | Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.exporting_ids.clear();
                    self.export_channel = None;
                }
            }
        }
    }

    fn handle_backfill_done(&mut self, result: Result<crate::sync::BackfillResult, String>) {
        match result {
            Ok(r) => {
                let created = r.created_count();
                if created > 0 {
                    let count_u32 = u32::try_from(created).unwrap_or(u32::MAX);
                    let _ = self.storage.add_pending_new_declarations(count_u32);
                    self.pending_new_declarations = self.storage.get_pending_new_declarations();
                }

                let errors = r.errors();
                let msg = if errors.is_empty() {
                    format!("Backfill complete: {created} declaration(s) created.")
                } else {
                    // Name the periods rather than a bare count — each one is
                    // a filing the user now has to chase by hand.
                    let detail: Vec<String> = errors
                        .iter()
                        .take(3)
                        .map(|p| format!("{}: {}", p.label, p.error.as_deref().unwrap_or("failed")))
                        .collect();
                    let more = errors.len().saturating_sub(3);
                    let tail = if more > 0 {
                        format!(" (+{more} more)")
                    } else {
                        String::new()
                    };
                    format!(
                        "Backfill created {created} declaration(s); {} period(s) failed \u{2014} {}{tail}",
                        errors.len(),
                        detail.join("; ")
                    )
                };
                let kind = if errors.is_empty() {
                    styles::MessageKind::Success
                } else {
                    styles::MessageKind::Warning
                };
                self.status_message = Some((msg, kind));
            }
            Err(e) => self.set_error(e),
        }
    }

    /// Unlike a sync this touched no remote service, so it records neither
    /// success nor failure against the sync schedule.
    fn handle_generate_done(&mut self, result: Result<crate::sync::SyncResult, String>) {
        match result {
            Ok(r) => {
                let count = r.created_declarations.len();
                let msg = if count == 0 {
                    format!(
                        "No new declarations \u{2014} nothing became due in the period ending {}.",
                        r.end_period
                    )
                } else {
                    let count_u32 = u32::try_from(count).unwrap_or(u32::MAX);
                    let _ = self.storage.add_pending_new_declarations(count_u32);
                    self.pending_new_declarations = self.storage.get_pending_new_declarations();
                    format!("Generated {count} declaration(s) from imported transactions.")
                };
                self.status_message = Some((msg, styles::MessageKind::Success));
            }
            Err(e) => self.set_error(e),
        }
    }

    fn handle_sync_done(&mut self, result: Result<crate::sync::SyncResult, String>) {
        let now = chrono::Local::now().naive_local();
        match result {
            Ok(r) => {
                // Declarations were generated and persisted regardless of the
                // fetch outcome; surface them either way.
                let count = r.created_declarations.len();
                if count > 0 {
                    let count_u32 = u32::try_from(count).unwrap_or(u32::MAX);
                    let _ = self.storage.add_pending_new_declarations(count_u32);
                    self.pending_new_declarations = self.storage.get_pending_new_declarations();
                }

                if let Some(fetch_err) = &r.fetch_error {
                    // Generation ran from stored transactions, but the IBKR
                    // fetch failed — keep the daily auto-sync retrying for fresh
                    // data instead of marking today a success.
                    let (display_message, should_retry) =
                        classify_sync_error(fetch_err, self.synced_today());
                    let _ = self.storage.set_last_sync_issue(now, &display_message);
                    self.last_sync_issue = Some((now, display_message));
                    self.last_sync_fatal = !should_retry;
                } else {
                    let _ = self.storage.set_last_sync_success(now);
                    self.last_sync_success = Some(now);
                    self.last_sync_fatal = false;
                    if r.income_notices.is_empty() {
                        let _ = self.storage.clear_last_sync_issue();
                        self.last_sync_issue = None;
                    } else {
                        // One short string only: an NBS outage produces a
                        // notice per group. The detail is in the CLI.
                        let msg = income_notice_summary(r.income_notices.len());
                        let _ = self.storage.set_last_sync_issue(now, &msg);
                        self.last_sync_issue = Some((now, msg));
                    }
                }
                self.holidays = load_holidays(&self.config);
                self.warning_banner = check_holiday_warning(&self.holidays);
            }
            Err(e) => {
                let (display_message, should_retry) = classify_sync_error(&e, self.synced_today());
                let _ = self.storage.set_last_sync_issue(now, &display_message);
                self.last_sync_issue = Some((now, display_message));
                self.last_sync_fatal = !should_retry;
            }
        }
    }
}

/// Short, actionable text for the IBKR error codes we recognise. Raw codes
/// ("IBKR API Error 1020: Invalid request or unable to validate request.")
/// say nothing a user can act on and are far too long for a status pill.
/// See `ibkr_flex::FATAL_ERROR_CODES` for the codes that never retry.
const IBKR_REASONS: &[(&str, &str)] = &[
    ("1010", "Legacy Flex Query \u{2014} recreate it in IBKR"),
    ("1011", "IBKR service account is inactive"),
    ("1012", "Flex token expired \u{2014} make a new one"),
    ("1013", "Blocked by an IBKR IP restriction"),
    ("1014", "IBKR does not recognise the Query ID"),
    ("1015", "IBKR does not recognise the token"),
    ("1016", "IBKR account is invalid"),
    ("1017", "IBKR reference code expired"),
    ("1020", "Flex token or Query ID rejected"),
];
/// Hour in New York after which IBKR has finished processing the previous
/// trading day, so a Flex Query can return it.
const REPORT_READY_HOUR_ET: u32 = 1;

/// Whether the daily auto-sync may attempt yet. The cycle is keyed to the
/// local day, but the report's availability is keyed to New York, so the
/// window opens at `REPORT_READY_HOUR_ET` on `local_date` — which in Belgrade
/// lands mid-morning rather than just after local midnight.
#[must_use]
pub fn auto_sync_window_open(now: chrono::DateTime<chrono::Utc>, local_date: NaiveDate) -> bool {
    use chrono::TimeZone;

    let Some(ready_at) = local_date.and_hms_opt(REPORT_READY_HOUR_ET, 0, 0) else {
        return true;
    };
    match chrono_tz::America::New_York.from_local_datetime(&ready_at) {
        chrono::LocalResult::None => true,
        chrono::LocalResult::Single(t) => now >= t,
        chrono::LocalResult::Ambiguous(earliest, _) => now >= earliest,
    }
}

fn income_notice_summary(count: usize) -> String {
    if count == 1 {
        "1 income group pending".to_string()
    } else {
        format!("{count} income groups pending")
    }
}

/// Every error is retried automatically at least once a day, so the message
/// never claims "won't retry" — only whether it's hourly (now) or tomorrow.
fn classify_sync_error(e: &str, synced_today: bool) -> (String, bool) {
    let known = IBKR_REASONS
        .iter()
        .find(|(code, _)| e.contains(&format!("IBKR API Error {code}:")))
        .map(|(_, reason)| (*reason).to_string());

    let (reason, should_retry) = if let Some(reason) = known {
        (reason, false)
    } else if e.contains("IBKR API Error 1001:")
        || e.contains("IBKR API Error 1018:")
        || e.contains("IBKR API Error 1019:")
    {
        ("Flex Query temporarily unavailable".to_string(), true)
    } else if e.contains("IBKR API Error 1025:") {
        (
            "IBKR temporarily blocked requests after repeated failures".to_string(),
            true,
        )
    } else if e.contains("IBKR SendRequest failed")
        || e.contains("IBKR GetStatement request failed")
        || e.contains("IBKR SendRequest HTTP error")
        || e.contains("IBKR GetStatement HTTP error")
        || e.contains("GetStatement: not ready after")
    {
        ("Connection to IBKR failed".to_string(), true)
    } else {
        (e.to_string(), false)
    };

    let message = if should_retry && !synced_today {
        format!("{reason} \u{2014} retrying automatically.")
    } else {
        format!(
            "{reason} \u{2014} next automatic sync: tomorrow; click \"Sync now\" to try again sooner."
        )
    };
    (message, should_retry)
}

impl App {
    pub fn new_for_test(
        config: crate::models::UserConfig,
        config_file: std::path::PathBuf,
        storage: crate::storage::Storage,
        declarations: Vec<crate::models::Declaration>,
    ) -> Self {
        let (auto_sync_tx, auto_sync_rx) = mpsc::channel::<()>();
        let holidays = HolidayCalendar::load_embedded();
        let summary = Summary::compute(&declarations, &holidays, chrono::Local::now().date_naive());
        Self {
            config,
            config_file,
            storage,
            declarations,
            selected: std::collections::HashSet::new(),
            filter: FilterScope::Active,
            bulk_action: BulkAction::Submit,
            sort_column: SortColumn::Created,
            sort_ascending: false,
            status_message: None,
            warning_banner: None,
            bg_receiver: None,
            bg_busy: false,
            last_sync_success: None,
            last_sync_issue: None,
            last_sync_fatal: false,
            pending_new_declarations: 0,
            export_channel: None,
            exporting_ids: std::collections::HashSet::new(),
            progress_text: None,
            confirm_force_sync: false,
            config_dialog: None,
            import_dialog: None,
            sync_file_dialog: None,
            details_dialog: None,
            assessment_dialog: None,
            carryforward_dialog: None,
            backfill_dialog: None,
            delete_dialog: None,
            submit_dialog: None,
            error_dialog: None,
            show_import_hint: false,
            confirm_discard_config: false,
            summary,
            last_transaction_date: None,
            holidays,
            theme_applied: false,
            ctx: egui::Context::default(),
            auto_sync_tx,
            auto_sync_rx,
            scheduler_started: true,
            auto_sync_window_override: Some(true),
        }
    }

    pub fn trigger_sync_check(&self) {
        let _ = self.auto_sync_tx.send(());
        self.ctx.request_repaint();
    }

    pub fn dismiss_pending_new_declarations(&mut self) {
        let _ = self.storage.clear_pending_new_declarations();
        self.pending_new_declarations = 0;
    }
}

impl App {
    fn show_modal_dialogs(&mut self, ctx: &egui::Context) {
        if self.confirm_force_sync {
            let mut confirm = false;
            let mut cancel = false;
            egui::Window::new("Confirm Force Sync")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(
                        "Force sync will re-fetch all data from IBKR and NBS.\n\
                         This may overwrite locally modified declarations.\n\n\
                         Are you sure?",
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Yes, force sync").clicked() {
                            confirm = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            if confirm {
                self.confirm_force_sync = false;
                self.start_sync(true);
            } else if cancel {
                self.confirm_force_sync = false;
            }
        }

        if self.confirm_discard_config {
            let mut discard = false;
            let mut stay = false;
            egui::Window::new("Unsaved Changes")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(
                        "You have unsaved changes in the configuration.\n\
                         Discard them?",
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Discard").clicked() {
                            discard = true;
                        }
                        if ui.button("Keep editing").clicked() {
                            stay = true;
                        }
                    });
                });
            if discard {
                self.confirm_discard_config = false;
                self.config_dialog = None;
            } else if stay {
                self.confirm_discard_config = false;
            }
        }

        if let Some(msg) = self.error_dialog.clone() {
            let mut dismiss = false;
            egui::Window::new("Error")
                .collapsible(false)
                .resizable(false)
                .default_width(350.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.add_space(4.0);
                    ui.label(&msg);
                    ui.add_space(12.0);
                    if ui.button("OK").clicked() {
                        dismiss = true;
                    }
                });
            if dismiss {
                self.error_dialog = None;
            }
        }
    }

    pub fn render(&mut self, ctx: &egui::Context) {
        self.ctx = ctx.clone();

        if !self.theme_applied {
            self.theme_applied = true;
            styles::apply(ctx);
        }

        if !self.scheduler_started {
            self.scheduler_started = true;
            let tx = self.auto_sync_tx.clone();
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(std::time::Duration::from_hours(1));
                    let _ = tx.send(());
                    ctx.request_repaint();
                }
            });
        }

        let pending_before = self.pending_new_declarations;
        self.poll_background();
        if self.pending_new_declarations > pending_before {
            notify_new_declarations(self.pending_new_declarations - pending_before);
        }

        let modal_open = self.config_dialog.is_some()
            || self.import_dialog.is_some()
            || self.sync_file_dialog.is_some()
            || self.details_dialog.is_some()
            || self.assessment_dialog.is_some()
            || self.carryforward_dialog.is_some()
            || self.backfill_dialog.is_some()
            || self.delete_dialog.is_some()
            || self.submit_dialog.is_some()
            || self.error_dialog.is_some()
            || self.confirm_force_sync
            || self.confirm_discard_config;

        egui::TopBottomPanel::top("app_header")
            .exact_height(52.0)
            .frame(styles::bar_frame(false))
            .show(ctx, |ui| {
                ui.add_enabled_ui(!modal_open, |ui| {
                    main_window::header(ui, self);
                });
            });

        egui::TopBottomPanel::bottom("action_bar")
            .exact_height(main_window::action_bar_height(self))
            .frame(styles::bar_frame(true))
            .show(ctx, |ui| {
                ui.add_enabled_ui(!modal_open, |ui| {
                    main_window::action_bar(ui, self);
                });
            });

        egui::CentralPanel::default()
            .frame(styles::central_frame())
            .show(ctx, |ui| {
                ui.add_enabled_ui(!modal_open, |ui| {
                    main_window::show(ui, self);
                });
            });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.error_dialog.is_some() {
                self.error_dialog = None;
            } else if self.confirm_discard_config {
                self.confirm_discard_config = false;
            } else if self.confirm_force_sync {
                self.confirm_force_sync = false;
            } else if self.assessment_dialog.is_some() {
                self.assessment_dialog = None;
            } else if self.backfill_dialog.is_some() {
                self.backfill_dialog = None;
            } else if self.carryforward_dialog.is_some() {
                self.carryforward_dialog = None;
            } else if self.delete_dialog.is_some() {
                self.delete_dialog = None;
            } else if self.submit_dialog.is_some() {
                self.submit_dialog = None;
            } else if self.details_dialog.is_some() {
                self.details_dialog = None;
            } else if self.sync_file_dialog.is_some() {
                self.sync_file_dialog = None;
            } else if self.import_dialog.is_some() && !self.bg_busy {
                self.import_dialog = None;
            } else if let Some(ref dialog) = self.config_dialog {
                if dialog.has_changes() {
                    self.confirm_discard_config = true;
                } else {
                    self.config_dialog = None;
                }
            }
        }

        super::config_dialog::show(ctx, self);
        super::import_dialog::show(ctx, self);
        super::sync_file_dialog::show(ctx, self);
        super::details_dialog::show(ctx, self);
        super::assessment_dialog::show(ctx, self);
        super::carryforward_dialog::show(ctx, self);
        super::backfill_dialog::show(ctx, self);
        super::delete_dialog::show(ctx, self);
        super::submit_dialog::show(ctx, self);

        self.show_modal_dialogs(ctx);
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.render(ctx);
    }
}

pub fn load_filtered(storage: &Storage, scope: FilterScope) -> Vec<Declaration> {
    match scope {
        FilterScope::All => list_declarations(
            storage,
            &ListOptions {
                show_all: true,
                status: None,
            },
        ),
        FilterScope::Active => list_declarations(
            storage,
            &ListOptions {
                show_all: false,
                status: None,
            },
        ),
        FilterScope::PendingPayment => {
            let mut decls = list_declarations(
                storage,
                &ListOptions {
                    show_all: true,
                    status: None,
                },
            );
            decls.retain(|d| {
                d.status == DeclarationStatus::Submitted || d.status == DeclarationStatus::Pending
            });
            decls
        }
    }
}

fn load_holidays(config: &UserConfig) -> HolidayCalendar {
    let mut calendar = HolidayCalendar::load_embedded();
    calendar.merge_file(&app_config::get_effective_data_dir_path(config));
    calendar
}

fn check_holiday_warning(calendar: &HolidayCalendar) -> Option<String> {
    let year = chrono::Local::now().year();
    if calendar.is_year_loaded(year) {
        None
    } else {
        Some(format!(
            "Holiday calendar data does not cover {year}. \
             Exchange rate lookback near holidays may be inaccurate. \
             Click Sync or update the app."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fatal_ibkr_codes_get_an_actionable_reason() {
        let raw = "failed to fetch IBKR Flex Query report: IBKR API Error 1020: \
                   Invalid request or unable to validate request.";
        let (msg, retry) = classify_sync_error(raw, false);
        assert!(!retry, "1020 is fatal, retrying cannot help");
        assert!(
            msg.starts_with("Flex token or Query ID rejected"),
            "raw API code leaked into the UI: {msg}"
        );
    }

    #[test]
    fn transient_codes_still_retry() {
        let (msg, retry) = classify_sync_error("IBKR API Error 1018: too many requests", false);
        assert!(retry);
        assert!(msg.contains("temporarily unavailable"), "{msg}");
    }

    #[test]
    fn unknown_errors_pass_through_unchanged() {
        let (msg, retry) = classify_sync_error("disk on fire", false);
        assert!(!retry);
        assert!(msg.starts_with("disk on fire"), "{msg}");
    }

    /// The header reserves a fixed strip for its controls, so a reason that
    /// grows past the pill budget would start eliding mid-word.
    #[test]
    fn mapped_reasons_fit_the_status_pill() {
        for (code, reason) in IBKR_REASONS {
            assert!(
                reason.chars().count() <= 39,
                "reason for {code} is too long for the header pill: {reason}"
            );
        }
    }
}
