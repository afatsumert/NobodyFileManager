pub mod server;

use crate::{
    archive, file_layout, glass,
    i18n::{self, interpolate as trf, text as tr},
    icons::{self, Icon},
    theme, web,
};
use chrono::{DateTime, Local};
use eframe::egui::{
    self, Align, Color32, ColorImage, Frame, Layout, Rect, RichText, TextureHandle,
    TextureOptions, Ui, Vec2, vec2,
};
use image::{GenericImageView, imageops::FilterType};
use resvg::{tiny_skia, usvg};
use server::{MediaKind, PreviewServer};
use std::{
    fs::{self, File},
    io::Read,
    os::windows::fs::FileTypeExt,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, SystemTime},
};
use windows_sys::Win32::Foundation::RECT;

const MAX_PREVIEW_IMAGE_SIDE: u32 = 1024;
const MAX_TEXT_PREVIEW_BYTES: usize = 48 * 1024;
const MAX_FOLDER_COUNT_SCAN: usize = 5000;
const MAX_ARCHIVE_PREVIEW_ITEMS: usize = 18;

/// Seçili dosya veya klasörün önizleme kategorisi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    Folder,
    Image,
    Video,
    Audio,
    Pdf,
    Model3D,
    Archive,
    Text,
    Other,
}

impl PreviewKind {
    fn web_kind(self) -> Option<MediaKind> {
        match self {
            Self::Pdf => Some(MediaKind::Pdf),
            Self::Video => Some(MediaKind::Video),
            Self::Audio => Some(MediaKind::Audio),
            Self::Model3D => Some(MediaKind::Model3D),
            _ => None,
        }
    }

    fn type_label(self, path: &Path) -> String {
        match self {
            Self::Folder => tr("folder").to_owned(),
            Self::Pdf => "PDF".to_owned(),
            Self::Image | Self::Video | Self::Audio | Self::Model3D | Self::Archive | Self::Text | Self::Other => {
                match path.extension().and_then(|e| e.to_str()).filter(|e| !e.is_empty()) {
                    Some(ext) => trf("file_extension", &[("0", ext.to_ascii_uppercase())]),
                    None => tr("file_2").to_owned(),
                }
            }
        }
    }
}

/// Dosya uzantısına ve klasör durumuna göre önizleme türünü belirler.
pub fn classify(path: &Path, is_dir: bool) -> PreviewKind {
    if is_dir {
        return PreviewKind::Folder;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "tif" | "tiff" | "svg") => {
            PreviewKind::Image
        }
        Some("mp4" | "webm" | "mov" | "m4v" | "mkv" | "ogv") => PreviewKind::Video,
        Some("mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" | "opus") => PreviewKind::Audio,
        Some("pdf") => PreviewKind::Pdf,
        Some("obj" | "stl" | "glb" | "gltf" | "ply") => PreviewKind::Model3D,
        Some("zip" | "rar" | "7z") => PreviewKind::Archive,
        Some(
            "txt" | "md" | "markdown" | "rs" | "py" | "js" | "mjs" | "cjs" | "ts" | "tsx"
            | "jsx" | "html" | "htm" | "css" | "scss" | "json" | "toml" | "yaml" | "yml"
            | "xml" | "ini" | "cfg" | "conf" | "log" | "csv" | "tsv" | "ps1" | "bat"
            | "cmd" | "sh" | "iss" | "c" | "h" | "cpp" | "hpp" | "cc" | "cs" | "java"
            | "kt" | "go" | "php" | "rb" | "sql" | "env" | "gitignore" | "lock",
        ) => PreviewKind::Text,
        _ => PreviewKind::Other,
    }
}

/// Sağ ayrıntılar panelinden gelen kullanıcı eylemleri.
pub enum DetailsAction {
    Open(PathBuf),
    CopyPath(PathBuf),
    Properties(PathBuf),
    ClosePane,
}

/// Ana dosya listesinden sağ panele aktarılan seçili öğe özeti.
#[derive(Clone, PartialEq, Eq)]
pub struct PreviewTarget {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
}

enum LoadedPayload {
    Image {
        image: ColorImage,
        dimensions: (u32, u32),
    },
    Text {
        preview: String,
        truncated: bool,
        binary: bool,
    },
    Archive {
        format: String,
        files: usize,
        dirs: usize,
        encrypted: bool,
        items: Vec<(String, bool)>,
    },
    Folder {
        files: usize,
        dirs: usize,
        truncated: bool,
    },
    Empty,
}

enum ReadyPreview {
    Loading,
    Image {
        texture: TextureHandle,
        dimensions: (u32, u32),
    },
    Text {
        preview: String,
        truncated: bool,
        binary: bool,
    },
    Archive {
        format: String,
        files: usize,
        dirs: usize,
        encrypted: bool,
        items: Vec<(String, bool)>,
    },
    Folder {
        files: usize,
        dirs: usize,
        truncated: bool,
    },
    Error(String),
    None,
}

/// Sağ taraftaki dosya önizleme ve ayrıntılar panelinin durumu.
pub struct DetailsPane {
    target: Option<PreviewTarget>,
    kind: PreviewKind,
    light_theme: bool,
    turkish: bool,
    pending_id: u64,
    pending: Option<(u64, Receiver<Result<LoadedPayload, String>>)>,
    ready: ReadyPreview,
    server: Option<PreviewServer>,
    server_error: Option<String>,
    web_controller: Option<web::Controller>,
    web_error: Option<String>,
    web_bounds: Option<Rect>,
    web_active: bool,
}

impl Default for DetailsPane {
    fn default() -> Self {
        Self {
            target: None,
            kind: PreviewKind::Other,
            light_theme: false,
            turkish: true,
            pending_id: 0,
            pending: None,
            ready: ReadyPreview::None,
            server: None,
            server_error: None,
            web_controller: None,
            web_error: None,
            web_bounds: None,
            web_active: false,
        }
    }
}

impl DetailsPane {
    /// Seçim veya tema değiştiğinde arka plan önizleme yükleyicisini veya WebView2 içeriğini günceller.
    pub fn sync_selection(
        &mut self,
        next: Option<PreviewTarget>,
        parent_hwnd: isize,
        profile: Option<&Path>,
        light_theme: bool,
        ctx: &egui::Context,
    ) {
        let turkish = !i18n::uses_english();
        let theme_or_lang_changed = self.light_theme != light_theme || self.turkish != turkish;
        let same_target = self.target.as_ref().map(|t| (&t.path, t.is_dir, t.modified, t.size))
            == next.as_ref().map(|t| (&t.path, t.is_dir, t.modified, t.size));

        if same_target && !theme_or_lang_changed {
            return;
        }

        self.light_theme = light_theme;
        self.turkish = turkish;

        // Yalnızca WebView2 sayfaları tema/dil değiştiğinde yeniden yüklenmeye ihtiyaç duyar.
        let need_reload = !same_target
            || self.kind.web_kind().is_some();
        if !need_reload {
            self.target = next;
            return;
        }

        self.target = next;
        let Some((target_path, target_is_dir)) =
            self.target.as_ref().map(|t| (t.path.clone(), t.is_dir))
        else {
            self.pending = None;
            self.ready = ReadyPreview::None;
            self.kind = PreviewKind::Other;
            self.deactivate_web();
            return;
        };

        let kind = classify(&target_path, target_is_dir);
        self.kind = kind;

        if let Some(media_kind) = kind.web_kind() {
            self.pending = None;
            self.ready = ReadyPreview::None;
            self.load_web_preview(target_path, media_kind, parent_hwnd, profile);
        } else {
            self.deactivate_web();
            if kind == PreviewKind::Other {
                self.pending = None;
                self.ready = ReadyPreview::None;
            } else {
                self.start_native_load(target_path, kind, ctx);
            }
        }
    }

    /// Arka plan önizleme thread'inden gelen görsel, metin veya arşiv özetini alır.
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some((id, recv)) = &self.pending else {
            return;
        };
        let task_id = *id;
        let outcome = match recv.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(tr("reading_stopped_unexpectedly").to_owned()),
        };
        if task_id != self.pending_id {
            self.pending = None;
            return;
        }
        self.pending = None;
        self.ready = match outcome {
            Ok(LoadedPayload::Image { image, dimensions }) => {
                let texture = ctx.load_texture(
                    format!("details-preview-{task_id}"),
                    image,
                    TextureOptions::LINEAR,
                );
                ReadyPreview::Image {
                    texture,
                    dimensions,
                }
            }
            Ok(LoadedPayload::Text {
                preview,
                truncated,
                binary,
            }) => ReadyPreview::Text {
                preview,
                truncated,
                binary,
            },
            Ok(LoadedPayload::Archive {
                format,
                files,
                dirs,
                encrypted,
                items,
            }) => ReadyPreview::Archive {
                format,
                files,
                dirs,
                encrypted,
                items,
            },
            Ok(LoadedPayload::Folder {
                files,
                dirs,
                truncated,
            }) => ReadyPreview::Folder {
                files,
                dirs,
                truncated,
            },
            Ok(LoadedPayload::Empty) => ReadyPreview::None,
            Err(err) => ReadyPreview::Error(err),
        };
        ctx.request_repaint();
    }

    /// Sağ taraftaki Ayrıntılar panelini çizer ve istenen kullanıcı eylemini döndürür.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        selected_count: usize,
        selected_total_size: Option<u64>,
        current_folder: Option<&Path>,
    ) -> Option<DetailsAction> {
        let mut action = None;
        self.web_bounds = None;

        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("details_pane")).size(14.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icons::button(ui, Icon::Close, tr("close_details_pane"), Some("Alt+P"), true, false)
                    .clicked()
                {
                    action = Some(DetailsAction::ClosePane);
                }
            });
        });
        ui.separator();

        if selected_count > 1 {
            ui.add_space(12.0);
            self.summary_card(
                ui,
                Icon::All,
                &trf("selected_items", &[("0", format!("{selected_count}"))]),
                selected_total_size.map(file_layout::format_size).as_deref(),
            );
            return action;
        }

        let Some(target) = self.target.clone() else {
            ui.add_space(12.0);
            let subtitle = current_folder.map(crate::folder_name);
            self.summary_card(
                ui,
                Icon::Info,
                tr("select_a_file_or_folder_to_preview"),
                subtitle.as_deref(),
            );
            return action;
        };

        let name = crate::folder_name(&target.path);
        let icon = icon_for_kind(self.kind);
        ui.horizontal(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), egui::Sense::hover());
            icons::paint(ui.painter(), icon_rect.center(), icon, 17.0, theme::muted(ui));
            ui.add(egui::Label::new(RichText::new(&name).strong()).truncate())
                .on_hover_text(target.path.display().to_string());
        });
        ui.add_space(8.0);

        egui::ScrollArea::vertical()
            .id_salt("details-pane-scroll")
            .drag_to_scroll(false)
            .show(ui, |ui| {
                self.render_preview_area(ui, &target);
                ui.add_space(10.0);
                self.render_metadata_grid(ui, &target);
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if glass::primary_button(ui, tr("open"), true).clicked() {
                        action = Some(DetailsAction::Open(target.path.clone()));
                    }
                    if glass::secondary_button(ui, tr("copy_path"), true).clicked() {
                        action = Some(DetailsAction::CopyPath(target.path.clone()));
                    }
                    if glass::secondary_button(ui, tr("properties"), true).clicked() {
                        action = Some(DetailsAction::Properties(target.path.clone()));
                    }
                });
            });

        action
    }

    fn render_preview_area(&mut self, ui: &mut Ui, target: &PreviewTarget) {
        let dark = ui.visuals().dark_mode;
        let bg = if dark {
            Color32::from_gray(30)
        } else {
            Color32::from_gray(244)
        };
        let border = egui::Stroke::new(
            1.0_f32,
            if dark {
                Color32::from_white_alpha(18)
            } else {
                Color32::from_black_alpha(18)
            },
        );
        let avail_w = ui.available_width().max(120.0);

        if self.kind.web_kind().is_some() {
            let desired_h = match self.kind {
                PreviewKind::Audio => 145.0,
                PreviewKind::Video => (avail_w * 0.62).clamp(180.0, 280.0),
                PreviewKind::Pdf | PreviewKind::Model3D => (ui.available_height() * 0.52).clamp(240.0, 420.0),
                _ => 220.0,
            };
            let (rect, _) = ui.allocate_exact_size(vec2(avail_w, desired_h), egui::Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 8, bg);
            painter.rect_stroke(rect, 8, border, egui::StrokeKind::Inside);

            if let Some(err) = self.server_error.as_ref().or(self.web_error.as_ref()) {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(12.0)));
                child.colored_label(ui.visuals().error_fg_color, err);
                return;
            }
            let status = self.web_controller.as_ref().map(web::Controller::status);
            if status == Some(0) {
                let inner = rect.shrink(1.0).intersect(ui.clip_rect());
                if inner.is_positive() {
                    self.web_bounds = Some(inner);
                }
                ui.ctx().request_repaint_after(Duration::from_millis(120));
            } else if status == Some(1) {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(12.0)));
                child.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("loading_preview"));
                });
                ui.ctx().request_repaint_after(Duration::from_millis(80));
            } else if let Some(code) = status {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(12.0)));
                child.label(trf(
                    "could_not_start_webview2_0x_check_the_microsoft_edge_webview2_runtime_installation",
                    &[("0:08X", format!("{:08X}", code as u32))],
                ));
            }
            return;
        }

        Frame::new()
            .fill(bg)
            .stroke(border)
            .corner_radius(8)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width((avail_w - 22.0).max(100.0));
                match &self.ready {
                    ReadyPreview::Loading => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("loading_preview"));
                        });
                    }
                    ReadyPreview::Image {
                        texture,
                        dimensions: (w, h),
                    } => {
                        let max_w = ui.available_width().max(64.0);
                        let max_h = 260.0_f32;
                        let aspect = (*w as f32 / (*h).max(1) as f32).max(0.05);
                        let mut draw_w = max_w;
                        let mut draw_h = draw_w / aspect;
                        if draw_h > max_h {
                            draw_h = max_h;
                            draw_w = draw_h * aspect;
                        }
                        ui.vertical_centered(|ui| {
                            ui.add(
                                egui::Image::from_texture((texture.id(), Vec2::new(draw_w, draw_h)))
                                    .corner_radius(6.0),
                            );
                        });
                    }
                    ReadyPreview::Text {
                        preview,
                        truncated,
                        binary,
                    } => {
                        if *binary {
                            ui.colored_label(theme::muted(ui), tr("binary_file_preview_unavailable"));
                        } else if preview.is_empty() {
                            ui.colored_label(theme::muted(ui), tr("empty_file"));
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("details-text-preview")
                                .max_height(240.0)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(preview).monospace().size(12.0),
                                        )
                                        .wrap(),
                                    );
                                    if *truncated {
                                        ui.add_space(4.0);
                                        ui.weak(tr("preview_truncated"));
                                    }
                                });
                        }
                    }
                    ReadyPreview::Archive {
                        format,
                        files,
                        dirs,
                        encrypted,
                        items,
                    } => {
                        ui.horizontal(|ui| {
                            ui.strong(format);
                            ui.weak("·");
                            ui.weak(trf(
                                "archive_summary_counts",
                                &[("files", files.to_string()), ("dirs", dirs.to_string())],
                            ));
                            if *encrypted {
                                ui.weak("·");
                                ui.weak(tr("encrypted"));
                            }
                        });
                        if !items.is_empty() {
                            ui.add_space(6.0);
                            for (item_name, is_dir) in items {
                                ui.horizontal(|ui| {
                                    let (rect, _) =
                                        ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                                    icons::paint(
                                        ui.painter(),
                                        rect.center(),
                                        if *is_dir { Icon::Folder } else { Icon::File },
                                        12.0,
                                        theme::muted(ui),
                                    );
                                    ui.add(egui::Label::new(RichText::new(item_name).size(12.0)).truncate());
                                });
                            }
                        }
                    }
                    ReadyPreview::Folder {
                        files,
                        dirs,
                        truncated,
                    } => {
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(28.0, 28.0), egui::Sense::hover());
                            icons::paint(ui.painter(), rect.center(), Icon::Folder, 24.0, theme::muted(ui));
                            let summary = if *truncated {
                                trf(
                                    "folder_summary_counts_more",
                                    &[("files", files.to_string()), ("dirs", dirs.to_string())],
                                )
                            } else {
                                trf(
                                    "archive_summary_counts",
                                    &[("files", files.to_string()), ("dirs", dirs.to_string())],
                                )
                            };
                            ui.label(summary);
                        });
                    }
                    ReadyPreview::Error(err) => {
                        ui.colored_label(ui.visuals().error_fg_color, err);
                    }
                    ReadyPreview::None => {
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(28.0, 28.0), egui::Sense::hover());
                            icons::paint(
                                ui.painter(),
                                rect.center(),
                                icon_for_kind(self.kind),
                                24.0,
                                theme::muted(ui),
                            );
                            ui.colored_label(theme::muted(ui), self.kind.type_label(&target.path));
                        });
                    }
                }
            });
    }

    fn render_metadata_grid(&self, ui: &mut Ui, target: &PreviewTarget) {
        egui::Grid::new("details-metadata-grid")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                ui.label(RichText::new(tr("type")).size(12.0).color(theme::muted(ui)));
                ui.add(egui::Label::new(self.kind.type_label(&target.path)).truncate());
                ui.end_row();

                if let Some(size) = target.size {
                    ui.label(RichText::new(tr("size")).size(12.0).color(theme::muted(ui)));
                    ui.label(file_layout::format_size(size));
                    ui.end_row();
                }

                if let ReadyPreview::Image {
                    dimensions: (w, h), ..
                } = &self.ready
                {
                    ui.label(RichText::new(tr("dimensions")).size(12.0).color(theme::muted(ui)));
                    ui.label(format!("{w} × {h} px"));
                    ui.end_row();
                }

                if let Some(modified) = target.modified {
                    ui.label(RichText::new(tr("date_modified")).size(12.0).color(theme::muted(ui)));
                    ui.label(format_time(modified));
                    ui.end_row();
                }

                if let Some(created) = target.created {
                    ui.label(RichText::new(tr("date_created")).size(12.0).color(theme::muted(ui)));
                    ui.label(format_time(created));
                    ui.end_row();
                }

                if let Some(parent) = target.path.parent() {
                    ui.label(RichText::new(tr("location")).size(12.0).color(theme::muted(ui)));
                    let loc = parent.display().to_string();
                    ui.add(egui::Label::new(&loc).truncate()).on_hover_text(loc);
                    ui.end_row();
                }
            });
    }

    fn summary_card(&self, ui: &mut Ui, icon: Icon, title: &str, subtitle: Option<&str>) {
        let dark = ui.visuals().dark_mode;
        let bg = if dark {
            Color32::from_gray(30)
        } else {
            Color32::from_gray(244)
        };
        Frame::new()
            .fill(bg)
            .corner_radius(8)
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.set_width((ui.available_width() - 28.0).max(80.0));
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), egui::Sense::hover());
                    icons::paint(ui.painter(), rect.center(), icon, 26.0, theme::muted(ui));
                    ui.add_space(6.0);
                    ui.label(RichText::new(title).strong());
                    if let Some(sub) = subtitle {
                        ui.add_space(2.0);
                        ui.colored_label(theme::muted(ui), sub);
                    }
                });
            });
    }

    /// Gömülü WebView2 önizleme penceresini yalnızca panel açık ve izinliyken ekrana yerleştirir.
    pub fn present(&mut self, allowed: bool, pixels_per_point: f32) {
        let bounds = self
            .web_bounds
            .take()
            .filter(|bounds| allowed && self.web_active && bounds.is_positive())
            .map(|bounds| {
                let rect = bounds * pixels_per_point;
                RECT {
                    left: rect.left().ceil() as i32,
                    top: rect.top().ceil() as i32,
                    right: rect.right().floor() as i32,
                    bottom: rect.bottom().floor() as i32,
                }
            })
            .filter(|rect| rect.right > rect.left && rect.bottom > rect.top);
        if let Some(controller) = &self.web_controller {
            controller.place(bounds);
        }
    }

    /// Panel gizlendiğinde veya WebView2 dışı bir öğeye geçildiğinde medya oynatmayı durdurur.
    pub fn deactivate_web(&mut self) {
        self.web_bounds = None;
        if let Some(server) = &self.server {
            server.set_active_file(None);
        }
        if self.web_active {
            self.web_active = false;
            if let Some(controller) = &self.web_controller {
                controller.place(None);
                let _ = controller.navigate("about:blank");
            }
        }
    }

    /// Uygulama kapanırken WebView2 denetleyicisini temizler.
    pub fn on_exit(&mut self) {
        self.deactivate_web();
        self.web_controller = None;
    }

    fn load_web_preview(
        &mut self,
        path: PathBuf,
        media_kind: MediaKind,
        parent_hwnd: isize,
        profile: Option<&Path>,
    ) {
        self.server_error = None;
        self.web_error = None;
        if self.server.is_none() {
            match PreviewServer::start() {
                Ok(server) => self.server = Some(server),
                Err(err) => {
                    self.server_error = Some(err.to_string());
                    return;
                }
            }
        }
        let Some(server) = &self.server else { return };
        let seq = server.set_active_file(Some(path.clone()));
        let url = server.url_for(media_kind, seq, self.light_theme, &path, self.turkish);
        self.web_active = true;

        match self.web_controller.as_ref() {
            Some(controller) if matches!(controller.status(), 0 | 1) => {
                let res = controller.navigate(&url);
                if res < 0 {
                    self.web_error = Some(trf(
                        "could_not_open_the_page_0x",
                        &[("0:08X", format!("{:08X}", res as u32))],
                    ));
                }
            }
            _ => {
                let Some(profile) = profile else {
                    self.web_error = Some(tr("the_webview2_profile_folder_was_not_found").to_owned());
                    return;
                };
                self.web_controller =
                    web::Controller::new(parent_hwnd, &profile.join("web-profile"), &url);
                if self.web_controller.is_none() {
                    self.web_error = Some(tr("could_not_start_webview2").to_owned());
                }
            }
        }
    }

    fn start_native_load(&mut self, path: PathBuf, kind: PreviewKind, ctx: &egui::Context) {
        self.pending_id += 1;
        let id = self.pending_id;
        self.ready = ReadyPreview::Loading;
        let (send, recv) = mpsc::channel();
        let ctx = ctx.clone();
        if thread::Builder::new()
            .name("nfm-details-load".into())
            .spawn(move || {
                let payload = load_native_payload(&path, kind);
                let _ = send.send(payload);
                ctx.request_repaint();
            })
            .is_ok()
        {
            self.pending = Some((id, recv));
        } else {
            self.ready = ReadyPreview::Error(tr("reading_stopped_unexpectedly").to_owned());
        }
    }
}

fn load_native_payload(path: &Path, kind: PreviewKind) -> Result<LoadedPayload, String> {
    match kind {
        PreviewKind::Image => load_image_payload(path),
        PreviewKind::Text => load_text_payload(path),
        PreviewKind::Archive => load_archive_payload(path),
        PreviewKind::Folder => load_folder_payload(path),
        _ => Ok(LoadedPayload::Empty),
    }
}

fn load_image_payload(path: &Path) -> Result<LoadedPayload, String> {
    let is_svg = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if is_svg {
        let svg = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default())
            .map_err(|e| e.to_string())?;
        let size = tree.size();
        let orig_w = size.width().round().max(1.0) as u32;
        let orig_h = size.height().round().max(1.0) as u32;
        let scale = (MAX_PREVIEW_IMAGE_SIDE as f32 / size.width().max(size.height()).max(1.0)).min(2.0);
        let target_w = (size.width() * scale).round().clamp(1.0, MAX_PREVIEW_IMAGE_SIDE as f32) as u32;
        let target_h = (size.height() * scale).round().clamp(1.0, MAX_PREVIEW_IMAGE_SIDE as f32) as u32;
        let mut pixmap = tiny_skia::Pixmap::new(target_w, target_h)
            .ok_or_else(|| "Pixmap olusturulamadi".to_owned())?;
        let transform = tiny_skia::Transform::from_scale(
            target_w as f32 / size.width().max(1.0),
            target_h as f32 / size.height().max(1.0),
        );
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        let color = ColorImage::from_rgba_unmultiplied(
            [target_w as usize, target_h as usize],
            pixmap.data(),
        );
        return Ok(LoadedPayload::Image {
            image: color,
            dimensions: (orig_w, orig_h),
        });
    }

    let img = image::open(path).map_err(|e| e.to_string())?;
    let dims = img.dimensions();
    let resized = if dims.0 > MAX_PREVIEW_IMAGE_SIDE || dims.1 > MAX_PREVIEW_IMAGE_SIDE {
        img.resize(MAX_PREVIEW_IMAGE_SIDE, MAX_PREVIEW_IMAGE_SIDE, FilterType::Triangle)
    } else {
        img
    };
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    let color = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
    Ok(LoadedPayload::Image {
        image: color,
        dimensions: dims,
    })
}

fn load_text_payload(path: &Path) -> Result<LoadedPayload, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let total_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut buf = vec![0u8; MAX_TEXT_PREVIEW_BYTES.min(total_len as usize + 1)];
    let mut read_total = 0;
    while read_total < buf.len() {
        let n = file.read(&mut buf[read_total..]).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        read_total += n;
    }
    buf.truncate(read_total);
    if buf.contains(&0) {
        return Ok(LoadedPayload::Text {
            preview: String::new(),
            truncated: false,
            binary: true,
        });
    }
    let truncated = total_len > read_total as u64;
    let preview = String::from_utf8_lossy(&buf).into_owned();
    Ok(LoadedPayload::Text {
        preview,
        truncated,
        binary: false,
    })
}

fn load_archive_payload(path: &Path) -> Result<LoadedPayload, String> {
    let format = archive::detect(path)
        .map(|f| f.label().to_owned())
        .unwrap_or_else(|| "Archive".to_owned());
    match archive::engine::list_entries(path, None) {
        Ok(entries) => {
            let dirs = entries.iter().filter(|e| e.is_dir).count();
            let files = entries.len().saturating_sub(dirs);
            let encrypted = entries.iter().any(|e| e.encrypted);
            let items = archive::engine::children_at(&entries, "")
                .into_iter()
                .take(MAX_ARCHIVE_PREVIEW_ITEMS)
                .map(|e| (e.name, e.is_dir))
                .collect();
            Ok(LoadedPayload::Archive {
                format,
                files,
                dirs,
                encrypted,
                items,
            })
        }
        Err(archive::engine::ArchiveError::PasswordRequired)
        | Err(archive::engine::ArchiveError::InvalidPassword) => Ok(LoadedPayload::Archive {
            format,
            files: 0,
            dirs: 0,
            encrypted: true,
            items: Vec::new(),
        }),
        Err(err) => Err(err.to_message()),
    }
}

fn load_folder_payload(path: &Path) -> Result<LoadedPayload, String> {
    let iter = fs::read_dir(path).map_err(|e| e.to_string())?;
    let mut files = 0usize;
    let mut dirs = 0usize;
    let mut truncated = false;
    for (idx, item) in iter.enumerate() {
        if idx >= MAX_FOLDER_COUNT_SCAN {
            truncated = true;
            break;
        }
        if let Ok(entry) = item
            && let Ok(kind) = entry.file_type()
        {
            if kind.is_dir() || kind.is_symlink_dir() {
                dirs += 1;
            } else {
                files += 1;
            }
        }
    }
    Ok(LoadedPayload::Folder {
        files,
        dirs,
        truncated,
    })
}

fn format_time(time: SystemTime) -> String {
    DateTime::<Local>::from(time).format("%d.%m.%Y %H:%M").to_string()
}

fn icon_for_kind(kind: PreviewKind) -> Icon {
    match kind {
        PreviewKind::Folder => Icon::Folder,
        PreviewKind::Image => Icon::Picture,
        PreviewKind::Video => Icon::Film,
        PreviewKind::Audio => Icon::Music,
        PreviewKind::Pdf | PreviewKind::Text => Icon::FileText,
        PreviewKind::Archive => Icon::Archive,
        PreviewKind::Model3D | PreviewKind::Other => Icon::File,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_detects_images_media_pdf_3d_archives_and_text() {
        assert_eq!(classify(Path::new("klasor"), true), PreviewKind::Folder);
        assert_eq!(classify(Path::new("foto.PNG"), false), PreviewKind::Image);
        assert_eq!(classify(Path::new("vektor.svg"), false), PreviewKind::Image);
        assert_eq!(classify(Path::new("sarki.mp3"), false), PreviewKind::Audio);
        assert_eq!(classify(Path::new("klip.mp4"), false), PreviewKind::Video);
        assert_eq!(classify(Path::new("belge.pdf"), false), PreviewKind::Pdf);
        assert_eq!(classify(Path::new("parca.stl"), false), PreviewKind::Model3D);
        assert_eq!(classify(Path::new("sahne.glb"), false), PreviewKind::Model3D);
        assert_eq!(classify(Path::new("paket.rar"), false), PreviewKind::Archive);
        assert_eq!(classify(Path::new("main.rs"), false), PreviewKind::Text);
        assert_eq!(classify(Path::new("bilinmeyen.xyz"), false), PreviewKind::Other);
    }
}
