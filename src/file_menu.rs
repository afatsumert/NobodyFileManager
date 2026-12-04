use crate::i18n::{text as tr, interpolate as trf};
use crate::{
    browser::{Sort, SortField},
    file_ops::{self, Job},
    glass,
    icons::{self, Icon},
};
use eframe::egui::{self, Align, Color32, Id, Key, Layout, RichText, TextEdit, Ui, vec2};
use std::path::PathBuf;

pub enum Command {
    Open,
    NewTab,
    OpenInSplit,
    NewWindow,
    OpenPathInNewTab(PathBuf),
    OpenFtpInWeb { path: String, directory: bool },
    Copy { cut: bool },
    CopyPath,
    Properties,
    FolderColor,
    Paste { inside: bool },
    PasteShortcut { inside: bool },
    New { directory: bool },
    Rename,
    ApplyRename(Job),
    Delete,
    SelectAll,
    Refresh,
    Terminal,
    Sort(Sort),
    ExtractHere,
    ExtractToSubfolder,
    ExtractToFolder,
    CompressToZip,
}

fn choose(ui: &mut Ui, label: &str, enabled: bool, command: Command, result: &mut Option<Command>) {
    let (icon, shortcut) = match &command {
        Command::Open => (Icon::Open, ""),
        Command::NewTab => (Icon::Tab, ""),
        Command::OpenInSplit => (Icon::SplitHorizontal, ""),
        Command::NewWindow => (Icon::NewWindow, ""),
        Command::FolderColor => (Icon::Palette, ""),
        Command::Copy { cut: true } => (Icon::Cut, "Ctrl+X"),
        Command::Copy { cut: false } => (Icon::Copy, "Ctrl+C"),
        Command::CopyPath => (Icon::Link, ""),
        Command::Paste { inside: false } => (Icon::Paste, "Ctrl+V"),
        Command::Paste { inside: true } => (Icon::Paste, ""),
        Command::PasteShortcut { .. } => (Icon::Link, ""),
        Command::Rename => (Icon::Rename, "F2"),
        Command::Delete => (Icon::Delete, "Del"),
        Command::Properties => (Icon::Info, ""),
        Command::New { directory: true } => (Icon::Folder, ""),
        Command::New { directory: false } => (Icon::File, ""),
        Command::SelectAll => (Icon::All, "Ctrl+A"),
        Command::Refresh => (Icon::Refresh, "F5"),
        Command::Terminal => (Icon::Code, ""),
        Command::ExtractHere | Command::ExtractToSubfolder | Command::ExtractToFolder | Command::CompressToZip => {
            (Icon::Archive, "")
        }
        _ => (Icon::File, ""),
    };
    if icons::menu_item(ui, icon, label, shortcut, enabled).clicked() {
        *result = Some(command);
        ui.close_menu();
    }
}

pub fn context(
    ui: &mut Ui,
    submenus: &mut glass::Submenus,
    on_item: bool,
    selected: usize,
    selected_folder: bool,
    selected_shortcut: bool,
    selected_archive: bool,
    has_folder: bool,
    sort: Sort,
    busy: bool,
    result: &mut Option<Command>,
) {
    ui.set_width(248.0);
    let can_paste_shortcut = has_folder && !busy && file_ops::can_paste();
    let can_paste = can_paste_shortcut || (has_folder && !busy && file_ops::can_paste_remote());
    let can_open_target = selected_folder || selected_shortcut || selected_archive;
    if on_item && selected > 0 {
        if selected == 1 {
            choose(ui, tr("open"), true, Command::Open, result);
            if can_open_target {
                choose(ui, tr("open_in_new_tab"), true, Command::NewTab, result);
                choose(ui, tr("open_in_split_view"), true, Command::OpenInSplit, result);
                if selected_folder || selected_shortcut {
                    choose(ui, tr("open_in_new_window"), true, Command::NewWindow, result);
                }
            }
            if selected_folder {
                choose(ui, tr("change_folder_color"), !busy, Command::FolderColor, result);
            }
            if selected_archive {
                submenus.button(ui, Icon::Archive, tr("archive"), !busy, 225.0, |ui| {
                    choose(ui, tr("extract_here"), true, Command::ExtractHere, result);
                    choose(ui, tr("extract_to_subfolder"), true, Command::ExtractToSubfolder, result);
                    choose(ui, tr("extract_to_folder_ellipsis"), true, Command::ExtractToFolder, result);
                });
            }
            ui.separator();
        }
        choose(ui, tr("cut"), true, Command::Copy { cut: true }, result);
        choose(ui, tr("copy"), true, Command::Copy { cut: false }, result);
        choose(ui, tr("copy_path"), true, Command::CopyPath, result);
        choose(ui, tr("compress_to_zip"), !busy && has_folder, Command::CompressToZip, result);
        if selected == 1 && selected_folder {
            choose(ui, tr("paste_into_this_folder"), can_paste, Command::Paste { inside: true }, result);
            choose(ui, tr("paste_as_shortcut"), can_paste_shortcut, Command::PasteShortcut { inside: true }, result);
        }
        ui.separator();
        choose(ui, tr("rename"), selected == 1 && !busy, Command::Rename, result);
        choose(ui, tr("delete"), !busy, Command::Delete, result);
        if selected == 1 {
            choose(ui, tr("properties"), true, Command::Properties, result);
        }
        ui.separator();
    } else {
        choose(ui, tr("paste"), can_paste,
            Command::Paste { inside: false }, result);
        choose(ui, tr("paste_as_shortcut"), can_paste_shortcut, Command::PasteShortcut { inside: false }, result);
        submenus.button(ui, Icon::Add, tr("new"), has_folder && !busy, 235.0, |ui| {
            choose(ui, tr("folder"), true, Command::New { directory: true }, result);
            choose(ui, tr("empty_file"), true, Command::New { directory: false }, result);
        });
        choose(ui, tr("select_all"), has_folder, Command::SelectAll, result);
        choose(ui, tr("refresh"), has_folder, Command::Refresh, result);
        choose(ui, tr("open_terminal"), has_folder, Command::Terminal, result);
        ui.separator();
    }
    submenus.button(ui, Icon::Sort, tr("sort"), true, 175.0, |ui| {
        sort_options(ui, sort, result);
    });
}

pub fn sort_options(ui: &mut Ui, sort: Sort, result: &mut Option<Command>) {
    for (field, label) in [
        (SortField::Name, tr("name")),
        (SortField::Modified, tr("date_modified")),
        (SortField::Created, tr("date_created")),
        (SortField::Type, tr("type")),
        (SortField::Size, tr("size")),
    ] {
        if ui.selectable_label(sort.field == field, label).clicked() {
            *result = Some(Command::Sort(Sort { field, ..sort }));
            ui.close_menu();
        }
    }
    ui.separator();
    for (descending, label) in [(false, tr("ascending")), (true, tr("descending"))] {
        if ui.selectable_label(sort.descending == descending, label).clicked() {
            *result = Some(Command::Sort(Sort { descending, ..sort }));
            ui.close_menu();
        }
    }
}

pub enum PromptKind {
    New { folder: PathBuf, directory: bool },
    Delete(Vec<PathBuf>),
}

pub struct Prompt {
    kind: PromptKind,
    text: String,
    focus: bool,
}

pub enum PromptResult {
    Pending,
    Cancel,
    Submit(Job),
}

impl Prompt {
    pub fn new(kind: PromptKind) -> Self {
        let text = match &kind {
            PromptKind::New { directory: true, .. } => tr("new_folder").into(),
            PromptKind::New { .. } => tr("new_file_txt").into(),
            PromptKind::Delete(_) => String::new(),
        };
        Self { kind, text, focus: true }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> PromptResult {
        let dark = ctx.style().visuals.dark_mode;
        let (inner, should_close) = glass::modal(ctx, Id::new("file-operation-prompt"), 360.0, |ui| {
            if let PromptKind::Delete(paths) = &self.kind {
                let danger_accent = if dark {
                    Color32::from_rgb(248, 92, 104)
                } else {
                    Color32::from_rgb(212, 42, 58)
                };
                let badge_bg = Color32::from_rgba_unmultiplied(danger_accent.r(), danger_accent.g(), danger_accent.b(), 36);
                ui.horizontal(|ui| {
                    let (badge, _) = ui.allocate_exact_size(vec2(36.0, 36.0), egui::Sense::hover());
                    ui.painter().circle_filled(badge.center(), 18.0, badge_bg);
                    icons::paint(ui.painter(), badge.center(), Icon::Delete, 18.0, danger_accent);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        let title = if paths.len() == 1 { tr("delete_item") } else { tr("delete_items") };
                        ui.label(RichText::new(title).size(16.0).strong());
                        let subtitle = if let [path] = paths.as_slice() {
                            super::folder_name(path)
                        } else {
                            trf("selected_items", &[("0", format!("{}", paths.len()))])
                        };
                        ui.label(RichText::new(subtitle).color(crate::theme::muted(ui)));
                    });
                });
                ui.add_space(10.0);
                let info_bg = if dark {
                    Color32::from_white_alpha(12)
                } else {
                    Color32::from_black_alpha(10)
                };
                egui::Frame::new()
                    .fill(info_bg)
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width() - 4.0).max(1.0));
                        ui.label(
                            RichText::new(tr("windows_moves_items_to_the_recycle_bin_when_possible"))
                                .size(12.5)
                                .color(crate::theme::muted(ui)),
                        );
                    });
                ui.add_space(14.0);
                let enter = ui.input(|input| input.key_pressed(Key::Enter));
                return ui
                    .with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if glass::danger_button(ui, tr("delete"), true).clicked() || enter {
                            PromptResult::Submit(Job::Delete(paths.clone()))
                        } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                            PromptResult::Cancel
                        } else {
                            PromptResult::Pending
                        }
                    })
                    .inner;
            }

            let (title, icon) = match &self.kind {
                PromptKind::New { directory: true, .. } => (tr("new_folder"), Icon::Folder),
                PromptKind::New { .. } => (tr("new_empty_file"), Icon::File),
                PromptKind::Delete(_) => unreachable!(),
            };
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
                ui.label(RichText::new(title).size(16.0).strong());
            });
            ui.add_space(10.0);
            let id = Id::new("file-operation-name");
            let mut input = TextEdit::singleline(&mut self.text)
                .id(id)
                .desired_width(ui.available_width())
                .min_size(vec2(ui.available_width(), 30.0))
                .show(ui);
            let focus = std::mem::take(&mut self.focus);
            if focus {
                use egui::text::{CCursor, CCursorRange};
                input.response.request_focus();
                let end = self.text.chars().count();
                input.state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(end))));
                input.state.store(ctx, id);
            }

            let validation = file_ops::validate_name(&self.text);
            if let Err(error) = &validation {
                ui.add_space(4.0);
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
            ui.add_space(12.0);
            let (apply, cancel) = ui
                .with_layout(Layout::right_to_left(Align::Center), |ui| {
                    (
                        glass::primary_button(ui, tr("create"), validation.is_ok()).clicked(),
                        glass::secondary_button(ui, tr("cancel"), true).clicked(),
                    )
                })
                .inner;
            if cancel {
                PromptResult::Cancel
            } else if validation.is_ok()
                && (apply || (!focus && input.response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))))
            {
                let name = self.text.clone();
                match &self.kind {
                    PromptKind::New { folder, directory } => PromptResult::Submit(Job::Create {
                        folder: folder.clone(),
                        name,
                        directory: *directory,
                    }),
                    PromptKind::Delete(_) => unreachable!(),
                }
            } else {
                PromptResult::Pending
            }
        });
        if should_close { PromptResult::Cancel } else { inner }
    }
}
