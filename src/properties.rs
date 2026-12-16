mod windows_details;

use crate::{
    chrome, file_art, file_ops, folder_art, glass, theme,
    file_layout::format_size,
    folder_previews::FileKind,
    i18n::{interpolate as trf, text as tr},
};
use chrono::{DateTime, Local};
use eframe::egui::{self, ViewportBuilder, ViewportClass, ViewportId};
use std::{
    ffi::OsString,
    fs::{self, Metadata, OpenOptions},
    io,
    os::windows::{ffi::OsStrExt, fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::SystemTime,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_STANDARD_INFO,
        FileStandardInfo, GetFileInformationByHandleEx, SetFileAttributesW,
    },
    UI::Shell::{ASSOCSTR, ASSOCSTR_FRIENDLYAPPNAME, ASSOCSTR_FRIENDLYDOCNAME, AssocQueryStringW},
};

pub struct Properties {
    path: PathBuf,
    metadata: Metadata,
    kind: String,
    app: Option<String>,
    allocated: Option<u64>,
    attributes: u32,
    error: Option<String>,
    page: Page,
    details: Query,
    security: Query,
    signatures: Query,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
enum Page {
    #[default]
    General,
    Details,
    Security,
    Signatures,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::General => tr("properties_general"),
            Self::Details => tr("properties_details"),
            Self::Security => tr("properties_security"),
            Self::Signatures => tr("properties_signatures"),
        }
    }
}

#[derive(Default)]
enum Query {
    #[default]
    Idle,
    Loading(Receiver<io::Result<windows_details::Rows>>),
    Ready(io::Result<windows_details::Rows>),
}

impl Query {
    fn read(&mut self, path: &Path, load: fn(&Path) -> io::Result<windows_details::Rows>) {
        if matches!(self, Self::Idle) {
            let path = path.to_path_buf();
            let (tx, rx) = mpsc::channel();
            *self = match thread::Builder::new().name("nfm-properties".into()).spawn(move || {
                let _ = tx.send(load(&path));
            }) {
                Ok(_) => Self::Loading(rx),
                Err(error) => Self::Ready(Err(error)),
            };
        }
        if let Self::Loading(receiver) = self {
            match receiver.try_recv() {
                Ok(result) => *self = Self::Ready(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => *self = Self::Ready(Err(io::Error::other(tr("properties_unavailable")))),
            }
        }
    }
}

pub enum Outcome {
    Open,
    Closed,
    Changed(PathBuf),
}

#[derive(PartialEq)]
enum Action {
    None,
    Close,
    Apply,
    Windows,
}

impl Properties {
    pub fn load(path: PathBuf) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(&path)?;
        let attributes = metadata.file_attributes();
        let (kind, app) = if metadata.is_dir() {
            (tr("folder").to_owned(), None)
        } else if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 && metadata.file_type().is_symlink() {
            (tr("properties_symbolic_link").to_owned(), None)
        } else {
            let kind = association(&path, ASSOCSTR_FRIENDLYDOCNAME).unwrap_or_else(|| {
                path.extension().map_or_else(|| tr("file").to_owned(), |extension| {
                    trf("file_2", &[("0", extension.to_string_lossy().to_uppercase())])
                })
            });
            (kind, association(&path, ASSOCSTR_FRIENDLYAPPNAME))
        };
        let allocated = if metadata.is_file() && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            allocated_size(&path)
        } else {
            None
        };
        Ok(Self {
            path, metadata, kind, app, allocated, attributes, error: None, page: Page::General,
            details: Query::Idle, security: Query::Idle, signatures: Query::Idle,
        })
    }

    pub fn show(&mut self, ctx: &egui::Context, light: bool, owner: isize) -> Outcome {
        let builder = ViewportBuilder::default()
            .with_title(tr("properties"))
            .with_inner_size([520.0, 480.0])
            .with_min_inner_size([440.0, 370.0])
            .with_decorations(false)
            .with_icon(glass::application_icon());
        let action = ctx.show_viewport_immediate(viewport_id(), builder, |ctx, class| {
            if class == ViewportClass::Embedded {
                return egui::Window::new(tr("properties")).show(ctx, |ui| {
                    self.contents(ui);
                    self.buttons(ui)
                }).and_then(|result| result.inner).unwrap_or(Action::None);
            }
            if ctx.input(|input| input.viewport().close_requested() || input.key_pressed(egui::Key::Escape)) {
                return Action::Close;
            }
            let surfaces = theme::surfaces(light);
            chrome::title_bar(ctx, tr("properties"), surfaces.window);
            let action = egui::TopBottomPanel::bottom("properties-buttons")
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(surfaces.window).inner_margin(egui::Margin::symmetric(16, 10)))
                .show(ctx, |ui| self.buttons(ui)).inner;
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(surfaces.window).inner_margin(egui::Margin::symmetric(16, 8)))
                .show(ctx, |ui| self.contents(ui));
            chrome::resize_border(ctx);
            action
        });
        let result = match action {
            Action::None => return Outcome::Open,
            Action::Close => return Outcome::Closed,
            Action::Windows => file_ops::show_properties(owner, &self.path).map(|()| Outcome::Closed),
            Action::Apply => self.apply_attributes().map(|()| {
                self.path.parent().map_or(Outcome::Open, |folder| Outcome::Changed(folder.to_path_buf()))
            }),
        };
        match result {
            Ok(outcome) => outcome,
            Err(error) => {
                let key = if action == Action::Apply { "properties_apply_error" } else { "could_not_open_properties" };
                self.error = Some(trf(key, &[("error", error.to_string())]));
                ctx.request_repaint();
                Outcome::Open
            }
        }
    }

    fn contents(&mut self, ui: &mut egui::Ui) {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str()).to_string_lossy();
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(42.0, 38.0), egui::Sense::hover());
            if self.metadata.is_dir() {
                folder_art::paint(ui.painter(), rect.center(), 37.0, None, None, 0.0);
            } else {
                file_art::paint(ui.painter(), rect.center(), 35.0, FileKind::for_path(&self.path), None);
            }
            ui.add(egui::Label::new(egui::RichText::new(name.as_ref()).size(18.0).strong()).truncate())
                .on_hover_text(name.as_ref());
        });
        ui.add_space(8.0);
        let pages = [Page::General, Page::Details, Page::Security, Page::Signatures];
        let pages = if self.metadata.is_dir() { &pages[..3] } else { &pages[..] };
        ui.horizontal(|ui| {
            let gaps = ui.spacing().item_spacing.x * (pages.len() - 1) as f32;
            let width = (ui.available_width() - gaps) / pages.len() as f32;
            for &page in pages {
                if glass::segment_button(ui, page.label(), page == self.page, width).clicked() {
                    self.page = page;
                }
            }
        });
        ui.add_space(10.0);
        egui::ScrollArea::vertical().id_salt(self.page).auto_shrink([false, false]).show(ui, |ui| {
            match self.page {
                Page::General => self.general(ui),
                Page::Details => {
                    self.details.read(&self.path, windows_details::details);
                    query_rows(ui, &self.details, tr("properties_no_details"));
                }
                Page::Security => {
                    self.security.read(&self.path, windows_details::security);
                    ui.label(egui::RichText::new(tr("properties_security_note")).color(theme::muted(ui)));
                    ui.add_space(6.0);
                    query_rows(ui, &self.security, tr("properties_no_details"));
                }
                Page::Signatures => {
                    self.signatures.read(&self.path, windows_details::signatures);
                    ui.label(egui::RichText::new(tr("properties_signature_note")).color(theme::muted(ui)));
                    ui.add_space(6.0);
                    query_rows(ui, &self.signatures, tr("properties_no_signature"));
                }
            }
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        });
    }

    fn general(&mut self, ui: &mut egui::Ui) {
        let location = self.path.parent().unwrap_or(&self.path).to_string_lossy();
        let fill = theme::surfaces(!ui.visuals().dark_mode).files;
        egui::Frame::new().fill(fill).corner_radius(10).inner_margin(12).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::Grid::new("file-properties").num_columns(2).min_col_width(112.0).spacing([8.0, 8.0])
                .show(ui, |ui| {
                    row(ui, tr("properties_type"), &self.kind);
                    if let Some(app) = &self.app {
                        row(ui, tr("properties_opens_with"), app);
                    }
                    row(ui, tr("location"), location.as_ref());
                    if self.metadata.is_file() {
                        row(ui, tr("size"), &size(self.metadata.len()));
                    }
                    if let Some(bytes) = self.allocated {
                        row(ui, tr("properties_size_on_disk"), &size(bytes));
                    }
                    date_row(ui, tr("date_created"), self.metadata.created());
                    date_row(ui, tr("date_modified"), self.metadata.modified());
                    date_row(ui, tr("properties_accessed"), self.metadata.accessed());
                });
        });
        let editable = self.metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && self.path.parent().is_some();
        ui.add_space(8.0);
        ui.add_enabled_ui(editable, |ui| {
            let border = egui::Stroke::new(1.0_f32, theme::gray(ui, 123, 126));
            ui.visuals_mut().widgets.inactive.bg_stroke = border;
            ui.horizontal(|ui| {
                if self.metadata.is_file() {
                    self.attribute(ui, tr("properties_read_only"), FILE_ATTRIBUTE_READONLY);
                }
                self.attribute(ui, tr("properties_hidden"), FILE_ATTRIBUTE_HIDDEN);
            });
        });
    }

    fn attribute(&mut self, ui: &mut egui::Ui, label: &str, flag: u32) {
        let mut enabled = self.attributes & flag != 0;
        if ui.checkbox(&mut enabled, label).changed() {
            self.attributes ^= flag;
        }
    }

    fn buttons(&self, ui: &mut egui::Ui) -> Action {
        let mut action = Action::None;
        ui.horizontal(|ui| {
            if glass::secondary_button(ui, tr("properties_windows"), true).clicked() {
                action = Action::Windows;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if glass::secondary_button(ui, tr("close"), true).clicked() {
                    action = Action::Close;
                }
                let changed = self.attributes != self.metadata.file_attributes();
                if changed {
                    if glass::primary_button(ui, tr("apply"), true).clicked() {
                        action = Action::Apply;
                    }
                } else {
                    glass::secondary_button(ui, tr("apply"), false);
                }
            });
        });
        action
    }

    fn apply_attributes(&mut self) -> io::Result<()> {
        let changed = self.metadata.file_attributes() ^ self.attributes;
        let updated = fs::symlink_metadata(&self.path)?.file_attributes();
        if updated & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other(tr("properties_symbolic_link")));
        }
        let flags = ((updated & !changed) | (self.attributes & changed)) & !FILE_ATTRIBUTE_NORMAL;
        let flags = if flags == 0 { FILE_ATTRIBUTE_NORMAL } else { flags };
        let path: Vec<u16> = self.path.as_os_str().encode_wide().chain([0]).collect();
        if unsafe { SetFileAttributesW(path.as_ptr(), flags) } == 0 {
            return Err(io::Error::last_os_error());
        }
        self.metadata = fs::symlink_metadata(&self.path)?;
        self.attributes = self.metadata.file_attributes();
        self.error = None;
        Ok(())
    }
}

fn query_rows(ui: &mut egui::Ui, query: &Query, empty: &str) {
    match query {
        Query::Idle | Query::Loading(_) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("properties_loading"));
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        Query::Ready(Err(error)) => {
            ui.label(trf("properties_read_error", &[("error", error.to_string())]));
        }
        Query::Ready(Ok(rows)) if rows.is_empty() => {
            ui.label(empty);
        }
        Query::Ready(Ok(rows)) => {
            let fill = theme::surfaces(!ui.visuals().dark_mode).files;
            egui::Frame::new().fill(fill).corner_radius(10).inner_margin(12).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let width = ui.available_width() * 0.39;
                for (index, (label, value)) in rows.iter().enumerate() {
                    if index > 0 {
                        ui.separator();
                    }
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(egui::vec2(width, 0.0),
                            egui::Layout::top_down(egui::Align::Min), |ui| {
                                ui.set_width(width);
                                ui.add(egui::Label::new(
                                    egui::RichText::new(label).color(theme::muted(ui))).wrap());
                            });
                        let value = egui::RichText::new(value).color(theme::gray(ui, 220, 49));
                        ui.add(egui::Label::new(value).wrap().selectable(true));
                    });
                }
            });
        }
    }
}

pub fn viewport_id() -> ViewportId {
    ViewportId::from_hash_of("nfm-properties")
}

fn row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(egui::RichText::new(label).color(theme::muted(ui)));
    let value = egui::RichText::new(value).color(theme::gray(ui, 220, 49));
    ui.add(egui::Label::new(value).wrap().selectable(true));
    ui.end_row();
}

fn date_row(ui: &mut egui::Ui, label: &str, time: io::Result<SystemTime>) {
    if let Ok(time) = time {
        let time = DateTime::<Local>::from(time);
        row(ui, label, &time.format("%d.%m.%Y  %H:%M:%S").to_string());
    }
}

fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return format_size(bytes);
    }
    trf("properties_exact_size", &[("size", format_size(bytes)), ("bytes", bytes.to_string())])
}

fn association(path: &Path, kind: ASSOCSTR) -> Option<String> {
    let mut extension = OsString::from(".");
    extension.push(path.extension()?);
    let extension: Vec<u16> = extension.encode_wide().chain([0]).collect();
    let mut len = 0;
    let null = std::ptr::null();
    unsafe { AssocQueryStringW(0, kind, extension.as_ptr(), null, std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return None;
    }
    let mut text = vec![0; len as usize];
    let result = unsafe { AssocQueryStringW(0, kind, extension.as_ptr(), null, text.as_mut_ptr(), &mut len) };
    (result == 0).then(|| String::from_utf16_lossy(&text[..len.saturating_sub(1) as usize]))
}

fn allocated_size(path: &Path) -> Option<u64> {
    let file = OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).open(path).ok()?;
    let mut info: FILE_STANDARD_INFO = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(), FileStandardInfo, (&mut info as *mut FILE_STANDARD_INFO).cast(),
            std::mem::size_of::<FILE_STANDARD_INFO>() as u32,
        )
    };
    (ok != 0).then(|| u64::try_from(info.AllocationSize).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

    #[test]
    fn saving_properties_preserves_unrelated_attributes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("example.txt");
        fs::write(&path, b"example").unwrap();
        let mut properties = Properties::load(path.clone()).unwrap();
        assert_eq!(properties.metadata.len(), 7);
        assert!(properties.allocated.is_some());

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_NORMAL) }, 0);
        properties.attributes |= FILE_ATTRIBUTE_HIDDEN;
        properties.apply_attributes().unwrap();
        let flags = fs::metadata(path).unwrap().file_attributes();
        assert_ne!(flags & FILE_ATTRIBUTE_HIDDEN, 0);
        assert_eq!(flags & FILE_ATTRIBUTE_ARCHIVE, 0);
    }
}
