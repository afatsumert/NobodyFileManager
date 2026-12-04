pub mod engine;

pub use engine::{Format, detect, is_archive};

use crate::{
    browser::{self, Entry, Sort},
    display::{DisplayOptions, View},
    file_layout::{FileLayout, FileVisuals},
    file_menu::{self, Command},
    glass,
    i18n::{interpolate as trf, text as tr},
    icons::{self, Icon},
    search, theme, web,
};
use eframe::egui::{
    self, Align, Button, Color32, Id, Key, Layout, Modifiers, RichText, Sense, TextEdit, Ui,
    vec2,
};
use engine::{ArchiveEntry, ArchiveError};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

/// Arşiv sekmesinden ana uygulama kuyruğuna iletilen çıkarma isteği.
pub struct ArchiveExtractRequest {
    pub archive: PathBuf,
    pub selected: Option<Vec<String>>,
    pub password: Option<String>,
    pub default_subfolder: bool,
}

/// Arka plan arşiv görevinin türü.
#[derive(Clone)]
pub enum ArchiveJobKind {
    Extract {
        archive: PathBuf,
        dest: PathBuf,
        selected: Option<Vec<String>>,
        password: Option<String>,
    },
    Compress {
        sources: Vec<PathBuf>,
        output_zip: PathBuf,
        password: Option<String>,
    },
}

/// Başarıyla tamamlanan arşiv görevinin sonucu.
pub enum ArchiveOpDone {
    Extracted {
        dest: PathBuf,
    },
    Compressed {
        output_zip: PathBuf,
    },
}

/// Arka planda çalışan arşiv çıkarma veya sıkıştırma işlemi.
pub struct PendingArchiveOp {
    pub kind: ArchiveJobKind,
    pub label: String,
    result: Receiver<Result<ArchiveOpDone, ArchiveError>>,
}

pub enum PendingPoll {
    Running,
    Done(ArchiveOpDone),
    NeedPassword {
        archive: PathBuf,
        dest: PathBuf,
        selected: Option<Vec<String>>,
        invalid_previous: bool,
    },
    Error(String),
}

impl PendingArchiveOp {
    /// Arka plan thread'i üzerinde çıkarma veya ZIP oluşturma görevini başlatır.
    pub fn start(kind: ArchiveJobKind) -> Self {
        let label = match &kind {
            ArchiveJobKind::Extract { archive, .. } => trf(
                "extracting_archive",
                &[("name", crate::folder_name(archive))],
            ),
            ArchiveJobKind::Compress { output_zip, .. } => trf(
                "creating_zip_archive",
                &[("name", crate::folder_name(output_zip))],
            ),
        };
        let (send, result) = mpsc::channel();
        let worker_kind = kind.clone();
        if thread::Builder::new()
            .name("nfm-archive-op".into())
            .spawn(move || {
                let res = match worker_kind {
                    ArchiveJobKind::Extract {
                        archive,
                        dest,
                        selected,
                        password,
                    } => engine::extract(&archive, &dest, selected.as_deref(), password.as_deref())
                        .map(|_| ArchiveOpDone::Extracted { dest }),
                    ArchiveJobKind::Compress {
                        sources,
                        output_zip,
                        password,
                    } => engine::create_zip(&sources, &output_zip, password.as_deref())
                        .map(|_| ArchiveOpDone::Compressed { output_zip }),
                };
                let _ = send.send(res);
            })
            .is_err()
        {
            let (err_send, err_recv) = mpsc::channel();
            let _ = err_send.send(Err(ArchiveError::Other(
                tr("could_not_start_archive_operation").to_owned(),
            )));
            return Self {
                kind,
                label,
                result: err_recv,
            };
        }

        Self {
            kind,
            label,
            result,
        }
    }

    /// Görevin tamamlanıp tamamlanmadığını veya parola gerekip gerekmediğini kontrol eder.
    pub fn poll(&self) -> PendingPoll {
        let outcome = match self.result.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return PendingPoll::Running,
            Err(TryRecvError::Disconnected) => {
                return PendingPoll::Error(tr("archive_operation_stopped_unexpectedly").to_owned());
            }
        };
        match outcome {
            Ok(done) => PendingPoll::Done(done),
            Err(ArchiveError::PasswordRequired) => match &self.kind {
                ArchiveJobKind::Extract {
                    archive,
                    dest,
                    selected,
                    ..
                } => PendingPoll::NeedPassword {
                    archive: archive.clone(),
                    dest: dest.clone(),
                    selected: selected.clone(),
                    invalid_previous: false,
                },
                ArchiveJobKind::Compress { .. } => {
                    PendingPoll::Error(ArchiveError::PasswordRequired.to_message())
                }
            },
            Err(ArchiveError::InvalidPassword) => match &self.kind {
                ArchiveJobKind::Extract {
                    archive,
                    dest,
                    selected,
                    ..
                } => PendingPoll::NeedPassword {
                    archive: archive.clone(),
                    dest: dest.clone(),
                    selected: selected.clone(),
                    invalid_previous: true,
                },
                ArchiveJobKind::Compress { .. } => {
                    PendingPoll::Error(ArchiveError::InvalidPassword.to_message())
                }
            },
            Err(err) => PendingPoll::Error(err.to_message()),
        }
    }
}

/// "Konuma çıkart..." penceresinin durumu ve kullanıcı seçimleri.
pub struct ExtractDialog {
    archive: PathBuf,
    selected: Option<Vec<String>>,
    base_dir: PathBuf,
    subfolder_name: String,
    dest_text: String,
    into_subfolder: bool,
    password: String,
    show_password: bool,
    focus: bool,
}

impl ExtractDialog {
    pub fn new(
        archive: PathBuf,
        selected: Option<Vec<String>>,
        default_into_subfolder: bool,
        initial_password: Option<String>,
    ) -> Self {
        let base_dir = archive
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let stem = archive
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Archive")
            .to_owned();
        let dest_path = if default_into_subfolder {
            base_dir.join(&stem)
        } else {
            base_dir.clone()
        };
        Self {
            archive,
            selected,
            base_dir,
            subfolder_name: stem,
            dest_text: dest_path.display().to_string(),
            into_subfolder: default_into_subfolder,
            password: initial_password.unwrap_or_default(),
            show_password: false,
            focus: true,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> DialogOutcome<ArchiveJobKind> {
        let dark = ctx.style().visuals.dark_mode;
        let (inner, should_close) = glass::modal(ctx, Id::new("archive-extract-dialog"), 410.0, |ui| {
            modal_header(
                ui,
                dark,
                Icon::Archive,
                tr("extract_archive_title"),
                &crate::folder_name(&self.archive),
            );
            ui.add_space(10.0);

            ui.label(
                RichText::new(tr("destination_folder"))
                    .size(12.0)
                    .color(theme::muted(ui)),
            );
            let input = TextEdit::singleline(&mut self.dest_text)
                .id(Id::new("archive-extract-dest"))
                .desired_width(ui.available_width())
                .min_size(vec2(ui.available_width(), 30.0))
                .show(ui);
            if std::mem::take(&mut self.focus) {
                input.response.request_focus();
            }

            ui.add_space(6.0);
            let before = self.into_subfolder;
            ui.checkbox(&mut self.into_subfolder, tr("extract_into_subfolder"));
            if self.into_subfolder != before {
                let target = if self.into_subfolder {
                    self.base_dir.join(&self.subfolder_name)
                } else {
                    self.base_dir.clone()
                };
                self.dest_text = target.display().to_string();
            }

            ui.add_space(8.0);
            password_field_row(
                ui,
                Id::new("archive-extract-password"),
                tr("password_optional"),
                &mut self.password,
                &mut self.show_password,
            );

            ui.add_space(14.0);
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            let trimmed = self.dest_text.trim();
            let valid = !trimmed.is_empty();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if glass::primary_button(ui, tr("extract"), valid).clicked() || (valid && enter) {
                    let pw = (!self.password.is_empty()).then(|| self.password.clone());
                    DialogOutcome::Submit(ArchiveJobKind::Extract {
                        archive: self.archive.clone(),
                        dest: PathBuf::from(trimmed),
                        selected: self.selected.clone(),
                        password: pw,
                    })
                } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                    DialogOutcome::Cancel
                } else {
                    DialogOutcome::Pending
                }
            })
            .inner
        });
        if should_close {
            DialogOutcome::Cancel
        } else {
            inner
        }
    }
}

/// "ZIP olarak sıkıştır..." penceresinin durumu ve kullanıcı girişi.
pub struct CompressDialog {
    sources: Vec<PathBuf>,
    folder: PathBuf,
    file_name: String,
    password: String,
    show_password: bool,
    error: Option<String>,
    focus: bool,
}

impl CompressDialog {
    pub fn new(folder: PathBuf, sources: Vec<PathBuf>) -> Self {
        let base_name = if let [single] = sources.as_slice() {
            single
                .file_stem()
                .or_else(|| single.file_name())
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Archive")
                .to_owned()
        } else {
            folder
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Archive")
                .to_owned()
        };
        let default_zip = unique_zip_name(&folder, &base_name);
        Self {
            sources,
            folder,
            file_name: default_zip,
            password: String::new(),
            show_password: false,
            error: None,
            focus: true,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> DialogOutcome<ArchiveJobKind> {
        let dark = ctx.style().visuals.dark_mode;
        let (inner, should_close) = glass::modal(ctx, Id::new("archive-compress-dialog"), 390.0, |ui| {
            let subtitle = if let [single] = self.sources.as_slice() {
                crate::folder_name(single)
            } else {
                trf(
                    "selected_items",
                    &[("0", format!("{}", self.sources.len()))],
                )
            };
            modal_header(ui, dark, Icon::Archive, tr("compress_to_zip"), &subtitle);
            ui.add_space(10.0);

            ui.label(
                RichText::new(tr("zip_file_name"))
                    .size(12.0)
                    .color(theme::muted(ui)),
            );
            let input = TextEdit::singleline(&mut self.file_name)
                .id(Id::new("archive-compress-name"))
                .desired_width(ui.available_width())
                .min_size(vec2(ui.available_width(), 30.0))
                .show(ui);
            if std::mem::take(&mut self.focus) {
                input.response.request_focus();
            }

            ui.add_space(8.0);
            password_field_row(
                ui,
                Id::new("archive-compress-password"),
                tr("password_optional_aes"),
                &mut self.password,
                &mut self.show_password,
            );

            if let Some(err) = &self.error {
                ui.add_space(6.0);
                ui.colored_label(ui.visuals().error_fg_color, err);
            }

            ui.add_space(14.0);
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            let trimmed = self.file_name.trim();
            let valid = !trimmed.is_empty();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if glass::primary_button(ui, tr("create"), valid).clicked() || (valid && enter) {
                    let final_name = if trimmed.to_ascii_lowercase().ends_with(".zip") {
                        trimmed.to_owned()
                    } else {
                        format!("{trimmed}.zip")
                    };
                    if let Err(err) = crate::file_ops::validate_name(&final_name) {
                        self.error = Some(err.to_string());
                        DialogOutcome::Pending
                    } else {
                        let pw = (!self.password.is_empty()).then(|| self.password.clone());
                        DialogOutcome::Submit(ArchiveJobKind::Compress {
                            sources: self.sources.clone(),
                            output_zip: self.folder.join(final_name),
                            password: pw,
                        })
                    }
                } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                    DialogOutcome::Cancel
                } else {
                    DialogOutcome::Pending
                }
            })
            .inner
        });
        if should_close {
            DialogOutcome::Cancel
        } else {
            inner
        }
    }
}

/// Çıkarma işlemi parola gerektirdiğinde açılan modal pencere.
pub struct PasswordDialog {
    archive: PathBuf,
    dest: PathBuf,
    selected: Option<Vec<String>>,
    password: String,
    show_password: bool,
    invalid_previous: bool,
    focus: bool,
}

impl PasswordDialog {
    pub fn new(
        archive: PathBuf,
        dest: PathBuf,
        selected: Option<Vec<String>>,
        invalid_previous: bool,
    ) -> Self {
        Self {
            archive,
            dest,
            selected,
            password: String::new(),
            show_password: false,
            invalid_previous,
            focus: true,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> DialogOutcome<ArchiveJobKind> {
        let dark = ctx.style().visuals.dark_mode;
        let (inner, should_close) = glass::modal(ctx, Id::new("archive-password-dialog"), 370.0, |ui| {
            modal_header(
                ui,
                dark,
                Icon::Archive,
                tr("archive_password_title"),
                &crate::folder_name(&self.archive),
            );
            ui.add_space(8.0);
            if self.invalid_previous {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    tr("archive_invalid_password"),
                );
                ui.add_space(4.0);
            } else {
                ui.label(
                    RichText::new(tr("enter_password_to_open_or_extract_archive"))
                        .color(theme::muted(ui)),
                );
                ui.add_space(6.0);
            }
            password_field_row(
                ui,
                Id::new("archive-op-password-input"),
                tr("password"),
                &mut self.password,
                &mut self.show_password,
            );
            if std::mem::take(&mut self.focus) {
                ui.ctx().memory_mut(|m| m.request_focus(Id::new("archive-op-password-input")));
            }
            ui.add_space(14.0);
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            let valid = !self.password.is_empty();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if glass::primary_button(ui, tr("continue"), valid).clicked() || (valid && enter) {
                    DialogOutcome::Submit(ArchiveJobKind::Extract {
                        archive: self.archive.clone(),
                        dest: self.dest.clone(),
                        selected: self.selected.clone(),
                        password: Some(self.password.clone()),
                    })
                } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                    DialogOutcome::Cancel
                } else {
                    DialogOutcome::Pending
                }
            })
            .inner
        });
        if should_close {
            DialogOutcome::Cancel
        } else {
            inner
        }
    }
}

pub enum DialogOutcome<T> {
    Pending,
    Cancel,
    Submit(T),
}

enum PreviewPurpose {
    OpenExternal,
}

enum TabPasswordPurpose {
    ListArchive,
    PreviewEntry(String),
}

struct TabPasswordPrompt {
    purpose: TabPasswordPurpose,
    password: String,
    show_password: bool,
    invalid_previous: bool,
    focus: bool,
}

/// Bir `.zip`, `.rar` veya `.7z` dosyasını sekme içinde klasör gibi gezinilebilir halde tutar.
pub struct ArchiveTab {
    archive_path: PathBuf,
    format: Format,
    all_entries: Vec<ArchiveEntry>,
    current_dir: String,
    history: Vec<String>,
    history_pos: usize,
    sort: Sort,
    query: String,
    entries: Vec<Entry>,
    meta: Vec<ArchiveEntry>,
    filtered: Option<Vec<usize>>,
    selected: BTreeSet<usize>,
    selection_anchor: Option<usize>,
    item_context: bool,
    context_popup: glass::ContextPopup,
    reset_scroll: bool,
    dragging_column: Option<usize>,
    password: Option<String>,
    loading: Option<Receiver<Result<Vec<ArchiveEntry>, ArchiveError>>>,
    preview_task: Option<(PreviewPurpose, Receiver<Result<PathBuf, ArchiveError>>)>,
    error: Option<String>,
    notice: Option<String>,
    password_prompt: Option<TabPasswordPrompt>,
    exit_requested: bool,
    extract_request: Option<ArchiveExtractRequest>,
}

impl ArchiveTab {
    /// Arşiv sekmesi açar ve arka planda arşiv içeriğini listeler.
    pub fn new(archive_path: PathBuf, ctx: &egui::Context) -> Self {
        let format = detect(&archive_path).unwrap_or(Format::Zip);
        let mut tab = Self {
            archive_path,
            format,
            all_entries: Vec::new(),
            current_dir: String::new(),
            history: vec![String::new()],
            history_pos: 0,
            sort: Sort::default(),
            query: String::new(),
            entries: Vec::new(),
            meta: Vec::new(),
            filtered: None,
            selected: BTreeSet::new(),
            selection_anchor: None,
            item_context: false,
            context_popup: glass::ContextPopup::default(),
            reset_scroll: false,
            dragging_column: None,
            password: None,
            loading: None,
            preview_task: None,
            error: None,
            notice: None,
            password_prompt: None,
            exit_requested: false,
            extract_request: None,
        };
        tab.start_listing(ctx);
        tab
    }

    pub fn title(&self) -> String {
        let archive_name = crate::folder_name(&self.archive_path);
        if self.current_dir.is_empty() {
            archive_name
        } else {
            let folder = self
                .current_dir
                .rsplit('/')
                .next()
                .unwrap_or(&self.current_dir);
            format!("{folder} · {archive_name}")
        }
    }

    pub fn tooltip(&self) -> String {
        if self.current_dir.is_empty() {
            self.archive_path.display().to_string()
        } else {
            format!("{} / {}", self.archive_path.display(), self.current_dir)
        }
    }

    pub fn is_busy(&self) -> bool {
        self.loading.is_some() || self.preview_task.is_some()
    }

    pub fn context_open(&self) -> bool {
        self.context_popup.is_open()
    }

    pub fn has_prompt(&self) -> bool {
        self.password_prompt.is_some()
    }

    // Oturum kaydı için açık arşiv dosyasının tam yolunu döndürür.
    pub fn archive_path(&self) -> &Path {
        &self.archive_path
    }

    pub fn cancel_address(&mut self) {
        self.context_popup.close();
    }

    pub fn reset_scroll(&mut self) {
        self.reset_scroll = true;
    }

    /// Kökteyken "Yukarı" veya "Arşivden çık" tetiklenirse yerel üst klasörü döndürür.
    pub fn take_exit(&mut self) -> Option<PathBuf> {
        if !self.exit_requested {
            return None;
        }
        self.exit_requested = false;
        self.archive_path
            .parent()
            .map(Path::to_path_buf)
            .or_else(|| Some(PathBuf::from(".")))
    }

    /// Kullanıcının başlattığı çıkarma isteğini ana uygulamaya teslim eder.
    pub fn take_extract_request(&mut self) -> Option<ArchiveExtractRequest> {
        self.extract_request.take()
    }

    /// Arka plan arşiv listeleme ve tek dosya çıkarma görevlerini yoklar.
    pub fn poll(&mut self, open_preview: impl FnOnce(&Path)) {
        if let Some(recv) = &self.loading {
            match recv.try_recv() {
                Ok(Ok(entries)) => {
                    self.loading = None;
                    self.error = None;
                    self.all_entries = entries;
                    self.rebuild_visible_entries();
                }
                Ok(Err(ArchiveError::PasswordRequired)) => {
                    self.loading = None;
                    self.open_password_prompt(TabPasswordPurpose::ListArchive, false);
                }
                Ok(Err(ArchiveError::InvalidPassword)) => {
                    self.loading = None;
                    self.open_password_prompt(TabPasswordPurpose::ListArchive, true);
                }
                Ok(Err(err)) => {
                    self.loading = None;
                    self.error = Some(err.to_message());
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.loading = None;
                    self.error = Some(tr("reading_stopped_unexpectedly").to_owned());
                }
            }
        }

        if let Some((purpose, recv)) = &self.preview_task {
            let result = match recv.try_recv() {
                Ok(res) => Some(res),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err(ArchiveError::Other(tr("reading_stopped_unexpectedly").to_owned())))
                }
            };
            if let Some(res) = result {
                let purpose_kind = match purpose {
                    PreviewPurpose::OpenExternal => PreviewPurpose::OpenExternal,
                };
                self.preview_task = None;
                match res {
                    Ok(path) => match purpose_kind {
                        PreviewPurpose::OpenExternal => open_preview(&path),
                    },
                    Err(ArchiveError::PasswordRequired) => {
                        if let Some(inner) = self.last_selected_file_inner_path() {
                            self.open_password_prompt(TabPasswordPurpose::PreviewEntry(inner), false);
                        } else {
                            self.error = Some(ArchiveError::PasswordRequired.to_message());
                        }
                    }
                    Err(ArchiveError::InvalidPassword) => {
                        if let Some(inner) = self.last_selected_file_inner_path() {
                            self.open_password_prompt(TabPasswordPurpose::PreviewEntry(inner), true);
                        } else {
                            self.error = Some(ArchiveError::InvalidPassword.to_message());
                        }
                    }
                    Err(err) => self.error = Some(err.to_message()),
                }
            }
        }
    }

    pub fn toolbar(&mut self, ui: &mut Ui, tab_id: u64, blocked: bool) {
        ui.add_space(web::TOOLBAR_PADDING);
        ui.horizontal(|ui| {
            let ready = !self.is_busy() && !blocked;
            let alt = ui.input(|i| i.modifiers.alt);
            let ctx = ui.ctx().clone();

            let can_back = ready && self.history_pos > 0;
            if icons::button(ui, Icon::Back, tr("back"), Some(tr("alt_left_arrow")), can_back, false).clicked()
                || (can_back && ctx.input_mut(|i| alt && i.consume_key(Modifiers::NONE, Key::ArrowLeft)))
            {
                self.history_pos -= 1;
                let dir = self.history[self.history_pos].clone();
                self.navigate_internal(dir, false);
            }

            let can_forward = ready && self.history_pos + 1 < self.history.len();
            if icons::button(ui, Icon::Forward, tr("forward"), Some(tr("alt_right_arrow")), can_forward, false).clicked()
                || (can_forward && ctx.input_mut(|i| alt && i.consume_key(Modifiers::NONE, Key::ArrowRight)))
            {
                self.history_pos += 1;
                let dir = self.history[self.history_pos].clone();
                self.navigate_internal(dir, false);
            }

            if icons::button(ui, Icon::Up, tr("up"), Some(tr("alt_up_arrow")), ready, false).clicked()
                || (ready && ctx.input_mut(|i| alt && i.consume_key(Modifiers::NONE, Key::ArrowUp)))
            {
                if self.current_dir.is_empty() {
                    self.exit_requested = true;
                } else {
                    let parent = self
                        .current_dir
                        .rsplit_once('/')
                        .map(|(p, _)| p.to_owned())
                        .unwrap_or_default();
                    self.navigate_internal(parent, true);
                }
            }

            if icons::button(ui, Icon::Refresh, tr("refresh"), Some("F5"), ready, false).clicked()
                || (ready && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)))
            {
                self.start_listing(&ctx);
            }

            let available = ui.available_width();
            let search_width = (available * 0.28).clamp(145.0, 260.0);
            let address_width = (available - search_width - ui.spacing().item_spacing.x).max(1.0);
            let (_, rect) = ui.allocate_space(vec2(address_width, web::ADDRESS_HEIGHT));
            let mut address = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("archive-address", tab_id))
                    .max_rect(rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            address.set_clip_rect(ui.clip_rect().intersect(rect));
            self.breadcrumb_bar(&mut address, ready);

            if search::field(
                ui,
                Id::new(("archive-filter", tab_id)),
                &mut self.query,
                search_width,
                !blocked,
            ) {
                self.update_filter();
            }
        });
        ui.add_space(web::TOOLBAR_PADDING);
    }

    fn breadcrumb_bar(&mut self, ui: &mut Ui, ready: bool) {
        let dark = ui.visuals().dark_mode;
        let fill = if dark {
            Color32::from_gray(38)
        } else {
            Color32::from_gray(244)
        };
        let stroke = egui::Stroke::new(
            1.0_f32,
            if dark {
                Color32::from_white_alpha(18)
            } else {
                Color32::from_black_alpha(20)
            },
        );
        let width = ui.available_width().max(1.0);
        let mut next_dir: Option<String> = None;
        let mut exit_now = false;

        egui::Frame::new()
            .fill(fill)
            .stroke(stroke)
            .corner_radius(5)
            .inner_margin(egui::Margin::symmetric(6, 2))
            .show(ui, |ui| {
                ui.set_width((width - 12.0).max(1.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    if let Some(parent) = self.archive_path.parent() {
                        let parent_label = crate::folder_name(parent);
                        if ui
                            .add(Button::new(RichText::new(&parent_label).color(theme::muted(ui))).frame(false))
                            .on_hover_text(tr("exit_archive_to_folder"))
                            .clicked()
                            && ready
                        {
                            exit_now = true;
                        }
                        ui.weak("›");
                    }

                    let archive_name = crate::folder_name(&self.archive_path);
                    let root_text = if self.current_dir.is_empty() {
                        RichText::new(&archive_name).strong()
                    } else {
                        RichText::new(&archive_name)
                    };
                    if ui.add(Button::new(root_text).frame(false)).clicked()
                        && ready
                        && !self.current_dir.is_empty()
                    {
                        next_dir = Some(String::new());
                    }

                    if !self.current_dir.is_empty() {
                        let segments: Vec<&str> = self.current_dir.split('/').collect();
                        for (idx, seg) in segments.iter().enumerate() {
                            ui.weak("›");
                            let is_last = idx + 1 == segments.len();
                            let prefix = segments[..=idx].join("/");
                            let label = if is_last {
                                RichText::new(*seg).strong()
                            } else {
                                RichText::new(*seg)
                            };
                            if ui.add(Button::new(label).frame(false)).clicked() && ready && !is_last {
                                next_dir = Some(prefix);
                            }
                        }
                    }
                });
            });

        if exit_now {
            self.exit_requested = true;
        } else if let Some(dir) = next_dir {
            self.navigate_internal(dir, true);
        }
    }

    pub fn files(
        &mut self,
        ui: &mut Ui,
        tab_id: u64,
        view: &mut View,
        display: &mut DisplayOptions,
        visuals: &mut FileVisuals<'_>,
        busy: bool,
    ) {
        let ready = !self.is_busy() && !busy;
        let previous_display = display.clone();
        let previous_view = *view;

        ui.horizontal(|ui| {
            ui.weak(trf(
                "archive_mode_badge",
                &[("format", self.format.label().to_owned())],
            ));
            if !self.query.trim().is_empty() {
                ui.weak(trf("results_2", &[("0", format!("{}", self.visible_count()))]));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                view.picker(ui);
                let mut sort_cmd = None;
                let sort_id = format!("archive-quick-sort-{tab_id}");
                icons::popup_button(ui, &sort_id, Icon::Sort, tr("sort"), |ui| {
                    ui.set_min_width(175.0);
                    file_menu::sort_options(ui, self.sort, &mut sort_cmd);
                });
                if let Some(Command::Sort(sort)) = sort_cmd {
                    self.sort = sort;
                    self.rebuild_visible_entries();
                }

                if ui
                    .add_enabled(ready && !self.all_entries.is_empty(), Button::new(tr("extract_all")))
                    .clicked()
                {
                    self.request_extract(false);
                }
                if !self.selected.is_empty()
                    && ui
                        .add_enabled(ready, Button::new(tr("extract_selected")))
                        .clicked()
                {
                    self.request_extract(true);
                }
            });
        });

        if previous_display != *display || previous_view != *view {
            self.reset_scroll = true;
        }

        ui.add_space(6.0);
        let layout = FileLayout::new(ui, *view, display);
        if let Some(sort) = layout.header(ui, self.sort, display, &mut self.dragging_column) {
            self.sort = sort;
            self.rebuild_visible_entries();
        }

        let viewport = ui.available_rect_before_wrap();
        let menu_id = ui.id().with(("archive-context", tab_id));
        let mut menu_response = ui.interact(viewport, menu_id, Sense::click());
        let mut item_right_clicked = false;
        let mut open_index: Option<usize> = None;

        let count = self.visible_count();
        if count == 0 {
            ui.add_space(14.0);
            if self.loading.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.colored_label(theme::muted(ui), tr("reading_archive"));
                });
            } else {
                let text = if self.query.trim().is_empty() {
                    tr("this_folder_is_empty")
                } else {
                    tr("no_items_match_the_filter")
                };
                ui.colored_label(theme::muted(ui), text);
            }
        } else {
            let columns = layout.columns;
            let height = layout.height;
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(("archive-items", tab_id))
                .drag_to_scroll(false);
            if std::mem::take(&mut self.reset_scroll) {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll.show_rows(ui, height, count.div_ceil(columns), |ui, rows| {
                let blank = ui.interact(
                    ui.clip_rect(),
                    menu_id.with("scroll-background"),
                    Sense::click(),
                );
                menu_response = menu_response.clone().union(blank);
                for row in rows {
                    ui.horizontal(|ui| {
                        let first = row * columns;
                        for visible_index in first..(first + columns).min(count) {
                            let index = self.entry_index(visible_index);
                            let entry = &self.entries[index];
                            let name = Some(entry.display_name(display.show_extensions));
                            let (response, _) =
                                layout.item(ui, entry, name, visuals, self.selected.contains(&index));
                            if response.clicked() {
                                let modifiers = ui.input(|i| i.modifiers);
                                self.select(index, modifiers);
                                if response.double_clicked() && ready && self.single_selection() == Some(index) {
                                    open_index = Some(index);
                                }
                            }
                            if response.secondary_clicked() {
                                if !self.selected.contains(&index) {
                                    self.select(index, Modifiers::NONE);
                                }
                                item_right_clicked = true;
                                menu_response = menu_response.union(response);
                            }
                        }
                    });
                }
            });
        }

        if menu_response.secondary_clicked() {
            self.item_context = item_right_clicked;
        } else if menu_response.clicked() {
            self.selected.clear();
            self.selection_anchor = None;
        }

        if let Some(index) = open_index {
            let ctx = ui.ctx().clone();
            self.open_item(index, &ctx);
        }

        enum ContextAction {
            Open(usize),
            ExtractSelected,
            ExtractAll,
            SelectAll,
            Refresh,
            Exit,
            Sort(Sort),
        }

        let item_context = self.item_context;
        let selected_count = self.selected.len();
        let single_idx = self.single_selection();
        let has_any = !self.all_entries.is_empty();
        let has_visible = !self.entries.is_empty();
        let sort_now = self.sort;
        let mut menu_action: Option<ContextAction> = None;

        self.context_popup.show(&menu_response, |ui, submenus| {
            ui.set_width(235.0);
            if item_context && selected_count > 0 {
                if selected_count == 1
                    && let Some(index) = single_idx
                    && icons::menu_item(ui, Icon::Open, tr("open"), "", ready).clicked()
                {
                    menu_action = Some(ContextAction::Open(index));
                }
                if icons::menu_item(ui, Icon::Archive, tr("extract_selected_ellipsis"), "", ready).clicked() {
                    menu_action = Some(ContextAction::ExtractSelected);
                }
                ui.separator();
            }
            if icons::menu_item(
                ui,
                Icon::Archive,
                tr("extract_all_ellipsis"),
                "",
                ready && has_any,
            )
            .clicked()
            {
                menu_action = Some(ContextAction::ExtractAll);
            }
            if icons::menu_item(ui, Icon::All, tr("select_all"), "", has_visible).clicked() {
                menu_action = Some(ContextAction::SelectAll);
            }
            if icons::menu_item(ui, Icon::Refresh, tr("refresh"), "F5", ready).clicked() {
                menu_action = Some(ContextAction::Refresh);
            }
            if icons::menu_item(ui, Icon::Back, tr("exit_archive"), "", ready).clicked() {
                menu_action = Some(ContextAction::Exit);
            }
            ui.separator();
            let mut sort_cmd = None;
            submenus.button(ui, Icon::Sort, tr("sort"), true, 175.0, |ui| {
                file_menu::sort_options(ui, sort_now, &mut sort_cmd);
            });
            if let Some(Command::Sort(sort)) = sort_cmd {
                menu_action = Some(ContextAction::Sort(sort));
            }
            menu_action.is_some()
        });

        let ctx = ui.ctx().clone();
        if let Some(action) = menu_action {
            match action {
                ContextAction::Open(index) => self.open_item(index, &ctx),
                ContextAction::ExtractSelected => self.request_extract(true),
                ContextAction::ExtractAll => self.request_extract(false),
                ContextAction::SelectAll => self.select_all(),
                ContextAction::Refresh => self.start_listing(&ctx),
                ContextAction::Exit => self.exit_requested = true,
                ContextAction::Sort(sort) => {
                    self.sort = sort;
                    self.rebuild_visible_entries();
                }
            }
        }
    }

    pub fn show_modals(&mut self, ctx: &egui::Context) {
        let Some(prompt) = &mut self.password_prompt else {
            return;
        };
        let dark = ctx.style().visuals.dark_mode;
        let archive_name = crate::folder_name(&self.archive_path);
        let (action, should_close) =
            glass::modal(ctx, Id::new("archive-tab-password"), 370.0, |ui| {
                modal_header(
                    ui,
                    dark,
                    Icon::Archive,
                    tr("archive_password_title"),
                    &archive_name,
                );
                ui.add_space(8.0);
                if prompt.invalid_previous {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        tr("archive_invalid_password"),
                    );
                    ui.add_space(4.0);
                } else {
                    ui.label(
                        RichText::new(tr("enter_password_to_open_or_extract_archive"))
                            .color(theme::muted(ui)),
                    );
                    ui.add_space(6.0);
                }
                password_field_row(
                    ui,
                    Id::new("archive-tab-password-input"),
                    tr("password"),
                    &mut prompt.password,
                    &mut prompt.show_password,
                );
                if std::mem::take(&mut prompt.focus) {
                    ui.ctx()
                        .memory_mut(|m| m.request_focus(Id::new("archive-tab-password-input")));
                }
                ui.add_space(14.0);
                let enter = ui.input(|i| i.key_pressed(Key::Enter));
                let valid = !prompt.password.is_empty();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if glass::primary_button(ui, tr("continue"), valid).clicked()
                        || (valid && enter)
                    {
                        DialogOutcome::Submit(prompt.password.clone())
                    } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                        DialogOutcome::Cancel
                    } else {
                        DialogOutcome::Pending
                    }
                })
                .inner
            });

        if should_close || matches!(action, DialogOutcome::Cancel) {
            let prompt = self.password_prompt.take();
            if self.all_entries.is_empty()
                && matches!(
                    prompt.as_ref().map(|p| &p.purpose),
                    Some(TabPasswordPurpose::ListArchive)
                )
            {
                self.exit_requested = true;
            }
        } else if let DialogOutcome::Submit(pw) = action {
            self.password = Some(pw);
            if let Some(prompt) = self.password_prompt.take() {
                match prompt.purpose {
                    TabPasswordPurpose::ListArchive => self.start_listing(ctx),
                    TabPasswordPurpose::PreviewEntry(inner) => self.start_preview(inner, ctx),
                }
            }
        }
    }

    pub fn status(&mut self, ui: &mut Ui) {
        if let Some(err) = self.error.clone() {
            ui.horizontal(|ui| {
                if ui.small_button(tr("close")).clicked() {
                    self.error = None;
                }
                ui.colored_label(ui.visuals().error_fg_color, err);
            });
            return;
        }
        if let Some(notice) = self.notice.clone() {
            ui.horizontal(|ui| {
                if ui.small_button(tr("close")).clicked() {
                    self.notice = None;
                }
                ui.label(notice);
            });
            return;
        }
        if self.loading.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("reading_archive"));
            });
            return;
        }
        if self.preview_task.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("opening_archive_item"));
            });
            return;
        }
        let mut text = trf("items_3", &[("0", format!("{}", self.visible_count()))]);
        if !self.selected.is_empty() {
            text.push_str(&trf(
                "selected_2",
                &[("0", format!("{}", self.selected.len()))],
            ));
        }
        ui.label(text);
    }

    fn start_listing(&mut self, ctx: &egui::Context) {
        self.error = None;
        let path = self.archive_path.clone();
        let password = self.password.clone();
        let ctx = ctx.clone();
        let (send, recv) = mpsc::channel();
        if thread::Builder::new()
            .name("nfm-archive-list".into())
            .spawn(move || {
                let _ = send.send(engine::list_entries(&path, password.as_deref()));
                ctx.request_repaint();
            })
            .is_ok()
        {
            self.loading = Some(recv);
        }
    }

    fn start_preview(&mut self, inner_path: String, ctx: &egui::Context) {
        self.error = None;
        let archive = self.archive_path.clone();
        let password = self.password.clone();
        let ctx = ctx.clone();
        let (send, recv) = mpsc::channel();
        if thread::Builder::new()
            .name("nfm-archive-open".into())
            .spawn(move || {
                let _ = send.send(engine::extract_single_to_temp(
                    &archive,
                    &inner_path,
                    password.as_deref(),
                ));
                ctx.request_repaint();
            })
            .is_ok()
        {
            self.preview_task = Some((PreviewPurpose::OpenExternal, recv));
        }
    }

    fn open_password_prompt(&mut self, purpose: TabPasswordPurpose, invalid_previous: bool) {
        self.password_prompt = Some(TabPasswordPrompt {
            purpose,
            password: String::new(),
            show_password: false,
            invalid_previous,
            focus: true,
        });
    }

    fn navigate_internal(&mut self, dir: String, push_history: bool) {
        if push_history && dir != self.current_dir {
            self.history.truncate(self.history_pos + 1);
            self.history.push(dir.clone());
            self.history_pos = self.history.len() - 1;
        }
        self.current_dir = dir;
        self.reset_scroll = true;
        self.rebuild_visible_entries();
    }

    fn rebuild_visible_entries(&mut self) {
        let mut children = engine::children_at(&self.all_entries, &self.current_dir);
        let mut browser_entries: Vec<Entry> = children
            .iter()
            .map(|item| {
                // Sanal yol ile dosya adının uzantı/tür görünümü korunur, disk erişimi tetiklenmez.
                let vpath = PathBuf::from(format!("nfm-archive://{}", item.inner_path));
                Entry::virtual_entry(
                    item.name.clone(),
                    vpath,
                    item.is_dir,
                    (!item.is_dir).then_some(item.size),
                    item.modified,
                )
            })
            .collect();
        browser::sort_entries(&mut browser_entries, self.sort);

        // Sıralanmış `browser_entries` ile `meta` dizisini senkron tut.
        let mut sorted_meta = Vec::with_capacity(browser_entries.len());
        for be in &browser_entries {
            if let Some(pos) = children
                .iter()
                .position(|c| format!("nfm-archive://{}", c.inner_path) == be.path.to_string_lossy())
            {
                sorted_meta.push(children.swap_remove(pos));
            }
        }
        self.entries = browser_entries;
        self.meta = sorted_meta;
        self.update_filter();
    }

    fn update_filter(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.filtered = (!query.is_empty()).then(|| {
            self.entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.matches(&query))
                .map(|(idx, _)| idx)
                .collect()
        });
        self.selected.clear();
        self.selection_anchor = None;
        self.item_context = false;
        self.context_popup.close();
        self.reset_scroll = true;
    }

    fn visible_count(&self) -> usize {
        self.filtered.as_ref().map_or(self.entries.len(), Vec::len)
    }

    fn entry_index(&self, visible: usize) -> usize {
        self.filtered.as_ref().map_or(visible, |f| f[visible])
    }

    fn single_selection(&self) -> Option<usize> {
        (self.selected.len() == 1)
            .then(|| self.selected.first().copied())
            .flatten()
    }

    fn last_selected_file_inner_path(&self) -> Option<String> {
        self.single_selection()
            .and_then(|idx| self.meta.get(idx))
            .filter(|meta| !meta.is_dir)
            .map(|meta| meta.inner_path.clone())
    }

    fn select_all(&mut self) {
        self.selected = (0..self.visible_count())
            .map(|vis| self.entry_index(vis))
            .collect();
        self.selection_anchor = self.selected.first().copied();
    }

    fn select(&mut self, index: usize, modifiers: Modifiers) {
        if modifiers.shift && let Some(anchor) = self.selection_anchor {
            if !modifiers.ctrl {
                self.selected.clear();
            }
            let first = anchor.min(index);
            let last = anchor.max(index);
            if let Some(filtered) = &self.filtered {
                let start = filtered.partition_point(|&item| item < first);
                let end = filtered.partition_point(|&item| item <= last);
                self.selected.extend(filtered[start..end].iter().copied());
            } else {
                self.selected.extend(first..=last);
            }
            return;
        }
        if modifiers.ctrl {
            if !self.selected.remove(&index) {
                self.selected.insert(index);
            }
        } else {
            self.selected.clear();
            self.selected.insert(index);
        }
        self.selection_anchor = Some(index);
    }

    fn open_item(&mut self, index: usize, ctx: &egui::Context) {
        let Some(meta) = self.meta.get(index).cloned() else {
            return;
        };
        if meta.is_dir {
            self.navigate_internal(meta.inner_path, true);
        } else if meta.encrypted && self.password.is_none() {
            self.open_password_prompt(TabPasswordPurpose::PreviewEntry(meta.inner_path), false);
        } else {
            self.start_preview(meta.inner_path, ctx);
        }
    }

    fn request_extract(&mut self, only_selected: bool) {
        let selected = if only_selected {
            let paths: Vec<String> = self
                .selected
                .iter()
                .filter_map(|&idx| self.meta.get(idx))
                .map(|m| m.inner_path.clone())
                .collect();
            if paths.is_empty() {
                return;
            }
            Some(paths)
        } else {
            None
        };
        self.extract_request = Some(ArchiveExtractRequest {
            archive: self.archive_path.clone(),
            selected,
            password: self.password.clone(),
            default_subfolder: !only_selected,
        });
    }
}

fn unique_zip_name(folder: &Path, stem: &str) -> String {
    let candidate = format!("{stem}.zip");
    if !folder.join(&candidate).exists() {
        return candidate;
    }
    for index in 2..=999 {
        let numbered = format!("{stem} ({index}).zip");
        if !folder.join(&numbered).exists() {
            return numbered;
        }
    }
    candidate
}

fn modal_header(ui: &mut Ui, dark: bool, icon: Icon, title: &str, subtitle: &str) {
    let accent = if dark {
        Color32::from_rgb(103, 168, 224)
    } else {
        Color32::from_rgb(47, 106, 156)
    };
    let badge_bg = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 34);
    ui.horizontal(|ui| {
        let (badge, _) = ui.allocate_exact_size(vec2(34.0, 34.0), egui::Sense::hover());
        ui.painter().circle_filled(badge.center(), 17.0, badge_bg);
        icons::paint(ui.painter(), badge.center(), icon, 17.0, accent);
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(16.0).strong());
            ui.label(RichText::new(subtitle).size(12.0).color(theme::muted(ui)));
        });
    });
}

fn password_field_row(
    ui: &mut Ui,
    id: Id,
    label: &str,
    password: &mut String,
    show_password: &mut bool,
) {
    ui.label(RichText::new(label).size(12.0).color(theme::muted(ui)));
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 95.0).max(120.0);
        ui.add(
            TextEdit::singleline(password)
                .id(id)
                .password(!*show_password)
                .desired_width(width)
                .min_size(vec2(width, 28.0)),
        );
        ui.checkbox(show_password, tr("show"));
    });
}
