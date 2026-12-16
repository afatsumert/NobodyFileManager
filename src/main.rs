#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod address_bar;
mod archive;
mod backdrop;
mod browser;
mod chrome;
mod clipboard_center;
mod computer;
mod devices;
mod details_pane;
mod display;
mod drive_art;
mod file_art;
mod favorites;
mod file_layout;
mod file_menu;
mod file_ops;
mod properties;
mod transfer;
mod folder_art;
mod folder_default;
mod folder_colors;
mod folder_previews;
mod folder_sorts;
mod open_with;
mod ftp;
mod glass;
mod icons;
mod i18n;
mod image_previews;
mod inline_rename;
mod python_runtime;
mod search;
mod session;
mod shortcuts;
mod terminal;
mod theme;
mod type_ahead;
mod web;
mod updates;

use crate::i18n::{text as tr, interpolate as trf};
use address_bar::AddressBar;
use browser::{Browser, Location};
use display::{DisplayOptions, View};
use file_layout::{FileLayout, FileVisuals};
use file_menu::{Command, Prompt, PromptKind, PromptResult};
use folder_colors::{ColorAction, ColorDialog, FolderColors};
use folder_previews::FolderPreviews;
use folder_sorts::FolderSorts;
use image_previews::ImagePreviews;
use eframe::egui::{
    self, Align, Color32, Id, Key, Layout, Rect, Response, RichText, Sense,
    TextStyle, TextWrapMode, Ui, WidgetInfo, WidgetText, WidgetType, pos2, vec2,
};
use icons::Icon;
use inline_rename::{InlineRename, RenameResult};
use shortcuts::PendingShortcut;
use std::{
    cell::Cell,
    collections::BTreeSet,
    env, fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::null,
    rc::Rc,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::POINT,
    Graphics::Gdi::ScreenToClient,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VK_CONTROL, VK_LBUTTON, VK_RBUTTON},
        Shell::ShellExecuteW,
        WindowsAndMessaging::{
            GetCursorPos, GetSystemMetrics, MSG, SM_SWAPBUTTON, SW_SHOWNORMAL, WM_KEYDOWN,
        },
    },
};
use winit::platform::windows::EventLoopBuilderExtWindows;

fn panel_surface(fill: Color32, margin: egui::Margin, left_radius: u8) -> egui::Frame {
    egui::Frame::new().fill(fill).inner_margin(margin).corner_radius(egui::CornerRadius {
        nw: left_radius,
        ne: 0,
        sw: left_radius,
        se: 0,
    })
}

fn toolbar_area<T>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> T) -> T {
    let height = web::ADDRESS_HEIGHT + 2.0 * (web::TOOLBAR_PADDING + ui.spacing().item_spacing.y);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let mut toolbar = ui.new_child(egui::UiBuilder::new()
        .max_rect(rect).layout(Layout::top_down(Align::Min)));
    toolbar.set_clip_rect(ui.clip_rect().intersect(rect));
    content(&mut toolbar)
}

struct FtpHoverPopup {
    server_name: String,
    trigger: Rect,
    popup_rect: Rect,
}

// Sol panelde daraltılmış bölüm başlığına gelindiğinde sağda açılan liste türleri.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarHoverSection {
    QuickAccess,
    Locations,
    WebBookmarks,
    FtpServers,
}

// Daraltılmış sol panel bölümü için sağda açılan cam liste penceresinin durumu.
struct SidebarHoverPopup {
    section: SidebarHoverSection,
    trigger: Rect,
    popup_rect: Rect,
}

enum BookmarkTarget {
    Local(PathBuf),
    Remote { server: String, path: String },
    Web(web::Bookmark),
}

enum DragReorder {
    Tab(u64),
    Favorite { index: usize, moved: bool },
    FtpServer { index: usize, moved: bool },
    FtpBookmark { server: String, index: usize, moved: bool },
}

struct SelectionBox {
    origin_content: egui::Pos2,
    current_content: egui::Pos2,
    base: BTreeSet<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileDragButton {
    Primary,
    Secondary,
}

// Sürüklenen dosyaların bırakılacağı hazır WebView2 hedef bölme bilgisi.
#[derive(Clone)]
struct WebDropTarget {
    pane_id: u64,
    title: String,
    css_x: f32,
    css_y: f32,
    skipped_dirs: bool,
}

// Yerel sürükleme WebView2 üzerindeyken gönderilen canlı CDP dragEnter/dragOver durumunu izler.
#[derive(Clone)]
struct ActiveWebDrag {
    pane_id: u64,
    css_x: f32,
    css_y: f32,
    entered_at: Instant,
    last_over: Instant,
}

// FTP'den geçici klasöre indirildikten sonra web sayfasına bırakılacak aktarım görevi.
struct PendingWebDrop {
    pane_id: u64,
    title: String,
    css_x: f32,
    css_y: f32,
    summary: String,
    skipped_dirs: bool,
    temp_dir: PathBuf,
    rx: mpsc::Receiver<io::Result<Vec<PathBuf>>>,
}

// dragEnter sonrasında sayfanın drop olayını kabul etmesi için kısa gecikmeyle gönderilen bırakma.
struct ScheduledWebDrop {
    pane_id: u64,
    title: String,
    css_x: f32,
    css_y: f32,
    summary: String,
    skipped_dirs: bool,
    paths: Vec<PathBuf>,
    fire_at: Instant,
}

struct FileDrag {
    paths: Vec<PathBuf>,
    // WebView2 bırakmaları için başlangıçta bir kez filtrelenen yerel dosya yolları.
    local_files: Vec<PathBuf>,
    local_has_dirs: bool,
    button: FileDragButton,
    source_pane: u64,
    cross_pane: bool,
    target: Option<PathBuf>,
    target_label: Option<String>,
    ftp_source: Option<file_ops::RemoteCopy>,
    ftp_target: Option<(u64, String)>,
    web_target: Option<WebDropTarget>,
    active_web_drag: Option<ActiveWebDrag>,
}

struct DropMenu {
    pos: egui::Pos2,
    drag: FileDrag,
    rect: Rect,
}

enum DropChoice {
    Move,
    Copy,
    Shortcut,
    Cancel,
}

fn file_drag_button(response: &Response) -> Option<FileDragButton> {
    if response.drag_started_by(egui::PointerButton::Primary) { Some(FileDragButton::Primary) }
    else if response.drag_started_by(egui::PointerButton::Secondary) { Some(FileDragButton::Secondary) }
    else { None }
}

// Yerel yollardan yalnızca WebView2'ye bırakılabilen normal dosyaları ayırır.
fn filter_local_files_for_web(paths: &[PathBuf]) -> (Vec<PathBuf>, bool) {
    let mut files = Vec::with_capacity(paths.len());
    let mut has_dirs = false;
    for path in paths {
        if path.is_file() {
            files.push(path.clone());
        } else {
            has_dirs = true;
        }
    }
    (files, has_dirs)
}

// FTP seçiminden yalnızca WebView2'ye yüklenebilecek dosyaları ayırır.
fn filter_ftp_items_for_web(source: &file_ops::RemoteCopy) -> (Vec<file_ops::RemoteItem>, bool) {
    let mut files = Vec::with_capacity(source.items.len());
    let mut has_dirs = false;
    for item in &source.items {
        if item.directory {
            has_dirs = true;
        } else {
            files.push(item.clone());
        }
    }
    (files, has_dirs)
}

fn summarize_web_drop_names<'a>(names: impl IntoIterator<Item = &'a str>, count: usize) -> String {
    let mut iter = names.into_iter();
    if count == 1 && let Some(first) = iter.next() {
        first.to_owned()
    } else {
        trf("items_3", &[("0", format!("{count}"))])
    }
}

impl FileDrag {
    // Yerel dosya listesinden yeni bir sürükleme oturumu oluşturur.
    fn from_local(paths: Vec<PathBuf>, source_pane: u64, button: FileDragButton) -> Self {
        let (local_files, local_has_dirs) = filter_local_files_for_web(&paths);
        Self {
            paths,
            local_files,
            local_has_dirs,
            button,
            source_pane,
            cross_pane: false,
            target: None,
            target_label: None,
            ftp_source: None,
            ftp_target: None,
            web_target: None,
            active_web_drag: None,
        }
    }

    fn from_ftp(source: file_ops::RemoteCopy, source_pane: u64, button: FileDragButton) -> Self {
        Self {
            paths: Vec::new(),
            local_files: Vec::new(),
            local_has_dirs: false,
            button,
            source_pane,
            cross_pane: false,
            target: None,
            target_label: None,
            ftp_source: Some(source),
            ftp_target: None,
            web_target: None,
            active_web_drag: None,
        }
    }

    fn is_local(&self) -> bool { self.ftp_source.is_none() }
    fn crosses_ftp(&self) -> bool { !self.is_local() || self.ftp_target.is_some() }

    // Web sayfasına bırakılabilecek dosya sayısını ve atlanan klasör olup olmadığını döndürür.
    fn web_has_skipped_dirs(&self) -> bool {
        if self.is_local() {
            self.local_has_dirs
        } else {
            self.ftp_source
                .as_ref()
                .is_some_and(|source| source.items.iter().any(|item| item.directory))
        }
    }

    // Web sayfasına bırakılacak dosyalar için kısa özet metni üretir.
    fn web_summary(&self) -> String {
        if let Some(source) = &self.ftp_source {
            let count = source.items.iter().filter(|item| !item.directory).count();
            if count == 0 {
                return self.summary();
            }
            return summarize_web_drop_names(
                source.items.iter().filter(|item| !item.directory).map(|item| item.name.as_str()),
                count,
            );
        }
        if self.local_files.is_empty() {
            self.summary()
        } else {
            drag_summary(&self.local_files)
        }
    }

    fn set_ftp_target(&mut self, pane: u64, path: String, label: String) {
        self.target = None;
        self.ftp_target = Some((pane, path));
        self.target_label = Some(label);
    }

    fn can_drop_local(&self, path: &Path, ctrl: bool, shift: bool, cross_pane: bool) -> bool {
        self.ftp_source.is_some() || can_drop_into(&self.paths, path, self.button, ctrl, shift, cross_pane)
    }

    fn summary(&self) -> String {
        self.ftp_source.as_ref().map_or_else(|| drag_summary(&self.paths), |source| {
            if let [item] = source.items.as_slice() { item.name.clone() } else { trf("items_3", &[("0", format!("{}", source.items.len()))]) }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SplitDirection {
    Horizontal,
    Vertical,
}

impl SplitDirection {
    fn toggle(&mut self) {
        *self = match *self {
            Self::Horizontal => Self::Vertical,
            Self::Vertical => Self::Horizontal,
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActivePane {
    Primary,
    Secondary,
}

struct SplitState {
    secondary: Box<Tab>,
    direction: SplitDirection,
    ratio: f32,
    active: ActivePane,
    last_rects: Option<(Rect, Rect)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShortcutMode {
    CurrentPane,
    NewTab,
    OpenInSplit,
    NewWindow,
}

enum PendingShortcutAction {
    NewTab(PathBuf),
    OpenInSplit(PathBuf),
    NewWindow(PathBuf),
}

// Bölünmüş boş alanda gösterilen seçici bölümlerinin açılma/daraltılma durumunu tutar.
#[derive(Default)]
struct SplitPickerSections {
    tabs_collapsed: bool,
    favorites_collapsed: bool,
    places_collapsed: bool,
    ftp_collapsed: bool,
}

struct Nfm {
    tabs: Vec<Tab>,
    active: usize,
    next_tab_id: u64,
    revealed_tab: Option<u64>,
    home: Option<PathBuf>,
    places: Vec<(String, PathBuf)>,
    drive_mask: u32,
    favorites: Vec<PathBuf>,
    web_bookmarks: Vec<web::Bookmark>,
    ftp_servers: Vec<ftp::Profile>,
    ftp_editor: Option<ftp::Editor>,
    ftp_hover_popup: Option<FtpHoverPopup>,
    sidebar_hover_popup: Option<SidebarHoverPopup>,
    drag_reorder: Option<DragReorder>,
    file_drag: Option<FileDrag>,
    drop_menu: Option<DropMenu>,
    web_drop: Option<PendingWebDrop>,
    scheduled_web_drop: Option<ScheduledWebDrop>,
    web_drop_seq: u64,
    web_tab_hover: Option<(usize, Instant)>,
    settings: Option<PathBuf>,
    settings_error: Option<String>,
    settings_open: bool,
    settings_window_pos: Option<egui::Pos2>,
    view: View,
    display: DisplayOptions,
    zoom_wheel: f32,
    folder_previews: FolderPreviews,
    image_previews: ImagePreviews,
    updates: updates::Checker,
    folder_colors: FolderColors,
    folder_sorts: FolderSorts,
    color_dialog: Option<ColorDialog>,
    properties: Option<properties::Properties>,
    operation: Option<file_ops::Pending>,
    completed_transfer: Option<std::sync::Arc<transfer::Transfer>>,
    operation_notice: Option<String>,
    file_prompt: Option<Prompt>,
    archive_op: Option<archive::PendingArchiveOp>,
    extract_dialog: Option<archive::ExtractDialog>,
    compress_dialog: Option<archive::CompressDialog>,
    archive_password_dialog: Option<archive::PasswordDialog>,
    details_pane: details_pane::DetailsPane,
    clipboard_center: clipboard_center::ClipboardCenter,
    clipboard_button_rect: Option<Rect>,
    paste_dialog: Option<clipboard_center::PasteDialog>,
    terminal: terminal::Pane,
    window: Rc<Cell<isize>>,
    window_corners: chrome::WindowCorners,
    window_tracker: chrome::WindowTracker,
    backdrop: backdrop::Backdrop,
    paste_pressed: Rc<Cell<bool>>,
    picker_sections: SplitPickerSections,
    close_confirm: bool,
    remember_session_on_close: bool,
    allow_close: bool,
    restore_session_prompt: Option<session::SavedSession>,
}

struct Tab {
    id: u64,
    remote: Option<ftp::RemoteTab>,
    web: Option<web::Tab>,
    archive: Option<archive::ArchiveTab>,
    browser: Browser,
    drives: computer::List,
    address: AddressBar,
    query: String,
    filtered: Option<Vec<usize>>,
    type_ahead: type_ahead::Prefix,
    reveal_selection: bool,
    show_hidden: bool,
    selected: BTreeSet<usize>,
    selection_anchor: Option<usize>,
    item_context: bool,
    context_popup: glass::ContextPopup,
    reset_scroll: bool,
    message: Option<String>,
    shortcut: Option<(PendingShortcut, ShortcutMode)>,
    pending_rename: Option<(usize, f64)>,
    rename: Option<InlineRename>,
    selection_box: Option<SelectionBox>,
    dragging_column: Option<usize>,
    view: Option<View>,
    icon_size: Option<u16>,
    picker: bool,
    split: Option<SplitState>,
}

fn settings_directory() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("NobodyFileManager"))
}

impl Nfm {
    fn new(
        cc: &eframe::CreationContext<'_>,
        window: Rc<Cell<isize>>,
        paste_pressed: Rc<Cell<bool>>,
        cli_start: Option<PathBuf>,
        initial_window: Option<chrome::WindowPlacement>,
    ) -> Self {
        display::install_fonts(&cc.egui_ctx);
        cc.egui_ctx.options_mut(|options| options.zoom_with_keyboard = false);
        if let Ok(handle) = cc.window_handle()
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            window.set(handle.hwnd.get());
        }

        let settings = settings_directory();
        let preferences = settings.as_ref().map(|path| path.join("view.txt"));
        let view = View::read(preferences.as_deref());
        let mut settings_error = None;
        let display = match settings.as_ref() {
            Some(directory) => DisplayOptions::read(&directory.join("display.json"))
                .unwrap_or_else(|error| {
                    settings_error = Some(trf("could_not_read_display_settings", &[("error", format!("{}", error))]));
                    DisplayOptions::default()
                }),
            None => DisplayOptions::default(),
        };
        i18n::set_language(display.language);
        if let Some(directory) = &settings && let Err(error) = i18n::load_overrides(directory) {
            settings_error = Some(trf("could_not_read_custom_translations", &[("error", error.to_string())]));
        }

        let ftp_servers = settings.as_deref().map(ftp::read).transpose().unwrap_or_else(|error| {
            settings_error = Some(trf("could_not_read_ftp_servers", &[("error", format!("{}", error))]));
            None
        }).unwrap_or_default();
        theme::apply(&cc.egui_ctx, display.light_theme);
        let favorites = match settings.as_ref().map(|path| favorites::read(&path.join("favorites.json"))) {
            Some(Ok(favorites)) => favorites,
            Some(Err(error)) => {
                settings_error = Some(trf("could_not_read_favorites", &[("error", format!("{}", error))]));
                Vec::new()
            }
            None => Vec::new(),
        };
        let folder_colors = settings.as_deref().map_or_else(
            FolderColors::default,
            |directory| FolderColors::read(directory).unwrap_or_else(|error| {
                settings_error = Some(trf("could_not_read_folder_colors", &[("error", format!("{}", error))]));
                FolderColors::default()
            }),
        );
        let folder_sorts = settings.as_deref().map_or_else(
            FolderSorts::default,
            |directory| FolderSorts::read(directory).unwrap_or_else(|error| {
                settings_error = Some(trf("could_not_read_folder_sorts", &[("error", format!("{}", error))]));
                FolderSorts::default()
            }),
        );
        let home = env::var_os("USERPROFILE").map(PathBuf::from);
        let mut places = Vec::new();
        if let Some(home) = &home {
            places.push((tr("home_folder").into(), home.clone()));
        }

        let drive_mask = computer::mask();
        places.extend(computer::roots(drive_mask).map(|(letter, path)| (format!("{letter}:"), path)));

        let start = cli_start
            .clone()
            .or_else(|| display.startup_folder().filter(|path| path.is_dir()))
            .or_else(|| home.clone())
            .or_else(|| env::current_dir().ok());
        // Belirli bir klasör argümanıyla açılmadıysa önceki oturum sorusunu hazırlar.
        let restore_session_prompt = if cli_start.is_none() {
            settings
                .as_deref()
                .and_then(|directory| session::SavedSession::read(directory).ok().flatten())
        } else {
            None
        };

        if let Some(directory) = settings.as_deref()
            && let Err(error) = web::load_devices(&cc.egui_ctx, directory)
        {
            settings_error = Some(trf("responsive_devices_load_error", &[("error", error.to_string())]));
        }
        let web_bookmarks = match settings.as_deref().map(web::Bookmark::read).transpose() {
            Ok(bookmarks) => bookmarks.unwrap_or_default(),
            Err(error) => {
                settings_error = Some(trf("could_not_read_web_bookmarks", &[("error", format!("{}", error))]));
                Vec::new()
            }
        };
        // Önceki oturumlardan kalan eski web sürükleme geçici klasörlerini arka planda temizler.
        thread::spawn(|| {
            cleanup_stale_web_drop_dirs(Duration::from_secs(12 * 3600));
        });
        Self {
            tabs: vec![Tab::new(0, start, display.show_hidden)],
            active: 0,
            next_tab_id: 1,
            revealed_tab: None,
            home,
            places,
            drive_mask,
            favorites,
            web_bookmarks,
            ftp_servers,
            ftp_editor: None,
            ftp_hover_popup: None,
            sidebar_hover_popup: None,
            drag_reorder: None,
            file_drag: None,
            drop_menu: None,
            web_drop: None,
            scheduled_web_drop: None,
            web_drop_seq: 0,
            web_tab_hover: None,
            settings,
            settings_error,
            settings_open: false,
            settings_window_pos: None,
            view,
            display,
            zoom_wheel: 0.0,
            folder_previews: FolderPreviews::new(&cc.egui_ctx),
            image_previews: ImagePreviews::new(&cc.egui_ctx),
            updates: updates::Checker::default(),
            folder_colors,
            folder_sorts,
            color_dialog: None,
            properties: None,
            operation: None,
            completed_transfer: None,
            operation_notice: None,
            file_prompt: None,
            archive_op: None,
            extract_dialog: None,
            compress_dialog: None,
            archive_password_dialog: None,
            details_pane: details_pane::DetailsPane::default(),
            clipboard_center: clipboard_center::ClipboardCenter::default(),
            clipboard_button_rect: None,
            paste_dialog: None,
            terminal: terminal::Pane::default(),
            window,
            window_corners: chrome::WindowCorners::default(),
            window_tracker: chrome::WindowTracker::new(initial_window),
            backdrop: backdrop::Backdrop::install(&cc.egui_ctx),
            paste_pressed,
            picker_sections: SplitPickerSections::default(),
            close_confirm: false,
            remember_session_on_close: true,
            allow_close: false,
            restore_session_prompt,
        }
    }

    fn default_start_folder(&self) -> Option<PathBuf> {
        let browser = &self.tabs[self.active].active_pane().browser;
        let active_folder = browser
            .path()
            .or_else(|| browser.loading())
            .map(Path::to_path_buf);
        resolve_new_tab_folder(self.display.startup_folder(), active_folder, self.home.clone())
    }

    fn new_tab(&mut self) {
        let start = self.default_start_folder();
        self.add_tab(start);
    }

    fn add_tab(&mut self, start: Option<PathBuf>) {
        self.tabs.push(Tab::new(self.next_tab_id, start, self.display.show_hidden));
        self.next_tab_id += 1;
        self.active = self.tabs.len() - 1;
    }

    // Arşiv dosyasını yeni bir dahili sekmede açar.
    fn add_archive_tab(&mut self, archive_path: PathBuf, ctx: &egui::Context) {
        self.add_tab(None);
        self.tabs[self.active].open_archive(archive_path, ctx);
    }

    fn new_web_tab(&mut self) {
        self.add_tab(None);
        self.tabs[self.active].web = Some(web::Tab::new());
    }

    fn open_ftp_web(&mut self, profile: &ftp::Profile, path: &str, directory: bool) {
        let address = match profile.file_web_url(path, directory) {
            Ok(address) => address,
            Err(error) => {
                self.settings_error = Some(error.to_string());
                return;
            }
        };
        self.new_web_tab();
        if let Some(web) = &mut self.tabs[self.active].web {
            web.open_url(self.window.get(), self.settings.as_deref(), &address);
        }
    }

    fn open_in_split(&mut self, path: Option<PathBuf>) {
        let active_tab = &mut self.tabs[self.active];
        if let Some(mut split) = active_tab.split.take() {
            // Sekme zaten bölünmüşse yeni klasör karşı bölmede açılır ve o bölme etkinleştirilir.
            if let Some(folder) = path {
                match split.active {
                    ActivePane::Primary => {
                        if split.secondary.remote.is_none() {
                            split.secondary.visit(folder);
                        } else {
                            split.secondary = Box::new(Tab::new(
                                self.next_tab_id,
                                Some(folder),
                                self.display.show_hidden,
                            ));
                            self.next_tab_id += 1;
                        }
                        split.active = ActivePane::Secondary;
                    }
                    ActivePane::Secondary => {
                        if active_tab.remote.is_none() {
                            active_tab.visit(folder);
                        }
                        split.active = ActivePane::Primary;
                    }
                }
            }
            active_tab.split = Some(split);
            return;
        }
        let secondary = match path {
            Some(folder) => Tab::new(self.next_tab_id, Some(folder), self.display.show_hidden),
            None => Tab::new_picker(self.next_tab_id, self.display.show_hidden),
        };
        self.next_tab_id += 1;
        self.tabs[self.active].open_split_with(secondary);
    }

    // Arşiv dosyasını yan bölmede (bölünmüş görünümde) açar.
    fn open_archive_in_split(&mut self, archive_path: PathBuf, ctx: &egui::Context) {
        let active_tab = &mut self.tabs[self.active];
        if let Some(mut split) = active_tab.split.take() {
            match split.active {
                ActivePane::Primary => {
                    if split.secondary.remote.is_none() && split.secondary.web.is_none() {
                        split.secondary.open_archive(archive_path, ctx);
                    } else {
                        let mut pane = Tab::new(self.next_tab_id, None, self.display.show_hidden);
                        self.next_tab_id += 1;
                        pane.open_archive(archive_path, ctx);
                        split.secondary = Box::new(pane);
                    }
                    split.active = ActivePane::Secondary;
                }
                ActivePane::Secondary => {
                    if active_tab.remote.is_none() && active_tab.web.is_none() {
                        active_tab.open_archive(archive_path, ctx);
                    }
                    split.active = ActivePane::Primary;
                }
            }
            active_tab.split = Some(split);
            return;
        }
        let mut secondary = Tab::new(self.next_tab_id, None, self.display.show_hidden);
        self.next_tab_id += 1;
        secondary.open_archive(archive_path, ctx);
        self.tabs[self.active].open_split_with(secondary);
    }

    fn toggle_split(&mut self) {
        if self.tabs[self.active].split.is_some() {
            self.tabs[self.active].close_pane(ActivePane::Secondary);
        } else {
            let secondary = Tab::new_picker(self.next_tab_id, self.display.show_hidden);
            self.next_tab_id += 1;
            self.tabs[self.active].open_split_with(secondary);
        }
    }

    fn toggle_split_direction(&mut self) {
        if let Some(split) = &mut self.tabs[self.active].split {
            split.direction.toggle();
        }
    }

    fn merge_with_other_tab(&mut self, index: usize) {
        let Some(other_idx) = (0..self.tabs.len()).find(|&i| i != index) else {
            self.active = index;
            self.open_in_split(None);
            return;
        };
        let mut other = self.tabs.remove(other_idx);
        let detached = other.detach_split();
        if other_idx < index {
            self.active = index - 1;
        } else {
            self.active = index;
        }
        if let Some(extra) = detached {
            self.tabs.insert(self.active + 1, extra);
        }
        if self.tabs[self.active].split.is_some() {
            self.tabs.insert(self.active + 1, other);
        } else {
            self.tabs[self.active].open_split_with(other);
        }
    }

    // Açık bir sekmeyi bölünmüş görünümdeki hedef bölmeye taşır ve etkinleştirir.
    fn merge_tab_into_pane(&mut self, source_idx: usize, target_pane: ActivePane) {
        if source_idx >= self.tabs.len() || source_idx == self.active {
            return;
        }
        let mut incoming = self.tabs.remove(source_idx);
        let detached = incoming.detach_split();
        if source_idx < self.active {
            self.active -= 1;
        }
        if let Some(extra) = detached {
            self.tabs.insert(self.active + 1, extra);
        }
        incoming.picker = false;
        let current = &mut self.tabs[self.active];
        if let Some(mut split) = current.split.take() {
            match target_pane {
                ActivePane::Primary => {
                    swap_tab_contents(current, &mut incoming);
                    split.active = ActivePane::Primary;
                }
                ActivePane::Secondary => {
                    split.secondary = Box::new(incoming);
                    split.active = ActivePane::Secondary;
                }
            }
            current.split = Some(split);
        } else {
            current.open_split_with(incoming);
        }
    }

    fn detach_split_at(&mut self, index: usize) {
        if let Some(detached) = self.tabs[index].detach_split() {
            self.tabs.insert(index + 1, detached);
            self.active = index + 1;
        }
    }

    // Birleşik sekmeden yalnızca istenen bölmeyi ayrı bir sekme olarak çıkarır.
    fn detach_pane(&mut self, index: usize, pane: ActivePane) {
        if index >= self.tabs.len() || self.tabs[index].split.is_none() {
            return;
        }
        if pane == ActivePane::Primary {
            self.tabs[index].swap_split_panes();
        }
        self.detach_split_at(index);
    }

    fn open_new_window(&mut self, path: Option<PathBuf>) {
        if let Err(error) = spawn_new_window(path.as_deref()) {
            self.operation_notice = Some(trf("could_not_open_a_new_window", &[("error", format!("{}", error))]));
        }
    }

    fn close_tab(&mut self, index: usize) {
        if self.tabs.len() == 1 {
            if self.tabs[index].remote.is_some()
                || self.tabs[index].web.is_some()
                || self.tabs[index].archive.is_some()
            {
                self.new_tab();
                self.close_tab(index);
            }
            return;
        }
        self.tabs.remove(index);
        if index < self.active || self.active == self.tabs.len() {
            self.active -= 1;
        }
    }

    // Tek bir bölmenin açık konumunu kalıcı oturum kaydına dönüştürür.
    fn capture_pane(pane: &Tab) -> Option<session::SavedPane> {
        if let Some(web) = &pane.web {
            return web.current_url().map(|url| session::SavedPane::Web {
                url,
                title: web.title().to_owned(),
            });
        }
        if let Some(remote) = &pane.remote {
            return Some(session::SavedPane::Ftp {
                server: remote.profile.name.clone(),
                path: remote.current_path(),
            });
        }
        if let Some(archive) = &pane.archive {
            return Some(session::SavedPane::Archive {
                archive_path: archive.archive_path().to_path_buf(),
            });
        }
        if pane.browser.is_computer() {
            return Some(session::SavedPane::Computer);
        }
        pane.browser
            .path()
            .or_else(|| pane.browser.loading())
            .map(|path| session::SavedPane::Local {
                path: path.to_path_buf(),
            })
    }

    // Tüm açık sekmeleri ve bölünmüş düzenleri oturum yapısına aktarır.
    fn capture_session(&self) -> session::SavedSession {
        let mut tabs = Vec::with_capacity(self.tabs.len());
        let mut active = 0_usize;
        for (index, tab) in self.tabs.iter().enumerate() {
            let primary = Self::capture_pane(tab);
            let split = tab.split.as_ref().and_then(|split| {
                Self::capture_pane(&split.secondary).map(|secondary| session::SavedSplit {
                    secondary,
                    direction: match split.direction {
                        SplitDirection::Horizontal => session::SavedSplitDirection::Horizontal,
                        SplitDirection::Vertical => session::SavedSplitDirection::Vertical,
                    },
                    ratio: split.ratio,
                    active: match split.active {
                        ActivePane::Primary => session::SavedActivePane::Primary,
                        ActivePane::Secondary => session::SavedActivePane::Secondary,
                    },
                })
            });
            let saved_tab = match (primary, split) {
                (Some(primary), split) => Some(session::SavedTab { primary, split }),
                (None, Some(split)) => Some(session::SavedTab {
                    primary: split.secondary,
                    split: None,
                }),
                (None, None) => None,
            };
            if let Some(saved_tab) = saved_tab {
                if index == self.active {
                    active = tabs.len();
                }
                tabs.push(saved_tab);
            }
        }
        session::SavedSession { tabs, active }
    }

    // Kullanıcı tercihine göre son oturumu diske kaydeder veya mevcut oturum kaydını temizler.
    fn save_session(&mut self) {
        let Some(directory) = self.settings.as_deref() else { return };
        if self.remember_session_on_close {
            if let Err(error) = self.capture_session().save(directory) {
                self.settings_error = Some(error.to_string());
            }
        } else {
            session::SavedSession::clear(directory);
        }
    }

    // Kaydedilmiş bölme bilgisinden yeni bir Tab örneği oluşturur.
    fn build_pane_from_saved(
        &mut self,
        saved: session::SavedPane,
        ctx: &egui::Context,
    ) -> Option<Tab> {
        let id = self.next_tab_id;
        let show_hidden = self.display.show_hidden;
        match saved {
            session::SavedPane::Computer => {
                self.next_tab_id += 1;
                let mut tab = Tab::new(id, None, show_hidden);
                tab.visit_computer();
                Some(tab)
            }
            session::SavedPane::Local { path } => {
                if !path.is_dir() {
                    return None;
                }
                self.next_tab_id += 1;
                Some(Tab::new(id, Some(path), show_hidden))
            }
            session::SavedPane::Web { url, .. } => {
                self.next_tab_id += 1;
                let mut tab = Tab::new(id, None, show_hidden);
                let mut web_tab = web::Tab::new();
                web_tab.open_url(self.window.get(), self.settings.as_deref(), &url);
                tab.web = Some(web_tab);
                Some(tab)
            }
            session::SavedPane::Ftp { server, path } => {
                let profile = self
                    .ftp_servers
                    .iter()
                    .find(|profile| profile.name == server)
                    .cloned()?;
                self.next_tab_id += 1;
                let mut tab = Tab::new(id, None, show_hidden);
                tab.remote = Some(ftp::RemoteTab::new_at(profile, path, ctx));
                Some(tab)
            }
            session::SavedPane::Archive { archive_path } => {
                if archive_path.is_file() {
                    self.next_tab_id += 1;
                    let mut tab = Tab::new(id, None, show_hidden);
                    tab.open_archive(archive_path, ctx);
                    Some(tab)
                } else {
                    let parent = archive_path.parent().filter(|path| path.is_dir())?;
                    self.next_tab_id += 1;
                    Some(Tab::new(id, Some(parent.to_path_buf()), show_hidden))
                }
            }
        }
    }

    // Önceki oturumda kaydedilmiş tüm geçerli sekmeleri geri yükler.
    fn apply_saved_session(&mut self, saved: session::SavedSession, ctx: &egui::Context) {
        let mut restored = Vec::with_capacity(saved.tabs.len());
        let mut restored_active = 0_usize;
        for (index, saved_tab) in saved.tabs.into_iter().enumerate() {
            let primary = self.build_pane_from_saved(saved_tab.primary, ctx);
            let split = saved_tab.split.and_then(|saved_split| {
                self.build_pane_from_saved(saved_split.secondary, ctx).map(|secondary| {
                    SplitState {
                        secondary: Box::new(secondary),
                        direction: match saved_split.direction {
                            session::SavedSplitDirection::Horizontal => SplitDirection::Horizontal,
                            session::SavedSplitDirection::Vertical => SplitDirection::Vertical,
                        },
                        ratio: saved_split.ratio.clamp(0.15, 0.85),
                        active: match saved_split.active {
                            session::SavedActivePane::Primary => ActivePane::Primary,
                            session::SavedActivePane::Secondary => ActivePane::Secondary,
                        },
                        last_rects: None,
                    }
                })
            });
            let tab = match (primary, split) {
                (Some(mut tab), split) => {
                    tab.split = split;
                    Some(tab)
                }
                (None, Some(split)) => Some(*split.secondary),
                (None, None) => None,
            };
            if let Some(tab) = tab {
                if index == saved.active {
                    restored_active = restored.len();
                }
                restored.push(tab);
            }
        }
        if !restored.is_empty() {
            self.tabs = restored;
            self.active = restored_active.min(self.tabs.len() - 1);
            self.revealed_tab = Some(self.tabs[self.active].id);
        }
    }

    // Birden fazla sekme açıkken pencere kapatılmak istendiğinde onay penceresi gösterir.
    fn show_close_confirm_modal(&mut self, ctx: &egui::Context) {
        if !self.close_confirm {
            return;
        }
        let tab_count = self.tabs.len();
        let (action, should_close) = glass::modal(ctx, Id::new("close-confirm-modal"), 430.0, |ui| {
            ui.heading(tr("close_tabs_title"));
            ui.add_space(6.0);
            ui.label(trf("close_tabs_message", &[("0", format!("{tab_count}"))]));
            ui.add_space(8.0);
            ui.checkbox(
                &mut self.remember_session_on_close,
                tr("remember_session_on_reopen"),
            );
            ui.add_space(12.0);
            let mut choice = None;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if glass::danger_button(ui, tr("close_all_tabs"), true).clicked() {
                    choice = Some(1_u8);
                }
                if glass::primary_button(ui, tr("close_current_tab_only"), true).clicked() {
                    choice = Some(2_u8);
                }
                if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                    choice = Some(0_u8);
                }
            });
            choice
        });
        match action {
            Some(1) => {
                self.save_session();
                self.close_confirm = false;
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(2) => {
                self.close_confirm = false;
                self.close_tab(self.active);
            }
            Some(0) => {
                self.close_confirm = false;
            }
            _ if should_close => {
                self.close_confirm = false;
            }
            _ => {}
        }
    }

    // Açılışta önceki oturumdan kalan sekmeleri geri yüklemek isteyip istemediğini sorar.
    fn show_restore_session_modal(&mut self, ctx: &egui::Context) {
        let Some(saved) = self.restore_session_prompt.clone() else { return };
        let tab_count = saved.tabs.len();
        let (action, should_close) = glass::modal(ctx, Id::new("restore-session-modal"), 440.0, |ui| {
            ui.heading(tr("restore_session_title"));
            ui.add_space(6.0);
            ui.label(trf("restore_session_message", &[("0", format!("{tab_count}"))]));
            ui.add_space(8.0);
            for tab in saved.tabs.iter().take(5) {
                ui.label(format!("• {}", tab.display_label()));
            }
            if tab_count > 5 {
                ui.weak(trf("restore_session_more", &[("0", format!("{}", tab_count - 5))]));
            }
            ui.add_space(12.0);
            let mut choice = None;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if glass::primary_button(ui, tr("restore_tabs"), true).clicked() {
                    choice = Some(true);
                }
                if glass::secondary_button(ui, tr("start_fresh"), true).clicked() {
                    choice = Some(false);
                }
            });
            choice
        });
        match action {
            Some(true) => {
                self.restore_session_prompt = None;
                self.apply_saved_session(saved, ctx);
            }
            Some(false) => {
                self.restore_session_prompt = None;
            }
            None if should_close => {
                self.restore_session_prompt = None;
            }
            None => {}
        }
    }

    fn connect_ftp(&mut self, profile: ftp::Profile, ctx: &egui::Context) {
        self.connect_ftp_path(profile, None, ctx);
    }

    fn ftp_download_job(&self, source: file_ops::RemoteCopy, folder: PathBuf) -> io::Result<file_ops::Job> {
        let profile = self.ftp_servers.iter().find(|profile| {
            profile.name == source.server && profile.user == source.user && profile.endpoint() == source.endpoint
        }).cloned().ok_or_else(|| io::Error::other(tr("the_ftp_server_for_the_copied_item_is_missing_or_has_changed")))?;
        Ok(file_ops::Job::FtpDownload { profile, source, folder })
    }

    // Orta tık gibi durumlarda mevcut bağlantıyı bozmadan yeni sekmede FTP bağlantısı açar.
    fn open_ftp_in_new_tab(&mut self, profile: ftp::Profile, path: Option<String>, ctx: &egui::Context) {
        self.add_tab(None);
        self.tabs[self.active].remote = Some(ftp::RemoteTab::new_at(profile, path, ctx));
        ctx.request_repaint();
    }

    fn connect_ftp_path(&mut self, profile: ftp::Profile, path: Option<String>, ctx: &egui::Context) {
        if self.tabs[self.active].active_pane().picker {
            let pane = self.tabs[self.active].active_pane_mut();
            pane.web = None;
            pane.remote = Some(ftp::RemoteTab::new_at(profile, path, ctx));
            pane.picker = false;
            ctx.request_repaint();
            return;
        }
        if let Some((index, tab)) = self.tabs.iter_mut().enumerate().find(|(_, tab)| {
            tab.remote.as_ref().is_some_and(|remote| remote.profile.name == profile.name)
        }) {
            self.active = index;
            let remote = tab.remote.as_mut().unwrap();
            remote.sync_profile(profile);
            if let Some(target) = path {
                remote.navigate(target, ctx);
            } else {
                remote.retry(ctx);
            }
        } else {
            self.add_tab(None);
            self.tabs[self.active].remote = Some(ftp::RemoteTab::new_at(profile, path, ctx));
        }
        ctx.request_repaint();
    }

    fn toggle_ftp_bookmark(&mut self, server_name: &str, path: &str) {
        let Some(directory) = self.settings.as_deref() else {
            self.settings_error = Some(tr("could_not_save_the_ftp_bookmark_the_settings_folder_was_not_found").into());
            return;
        };
        match ftp::toggle_bookmark(directory, server_name, path) {
            Ok(servers) => {
                if let Some(updated) = servers.iter().find(|profile| profile.name == server_name).cloned() {
                    for tab in &mut self.tabs {
                        tab.sync_ftp_profile_all(&updated);
                    }
                }
                self.ftp_servers = servers;
                self.settings_error = None;
            }
            Err(error) => self.settings_error = Some(trf("could_not_save_the_ftp_bookmark", &[("error", format!("{}", error))])),
        }
    }

    fn update_ftp(&mut self, old: Option<&ftp::Profile>, new: Option<ftp::Profile>) -> io::Result<()> {
        let directory = self.settings.as_deref().ok_or_else(|| io::Error::other(tr("the_settings_folder_was_not_found")))?;
        self.ftp_servers = ftp::update(directory, old, new)?;
        Ok(())
    }

    fn replace_or_connect_ftp(&mut self, old: Option<&ftp::Profile>, profile: ftp::Profile, ctx: &egui::Context) {
        if let Some(old) = old
            && let Some((index, tab)) = self.tabs.iter_mut().enumerate().find(|(_, tab)| {
                tab.remote.as_ref().is_some_and(|remote| &remote.profile == old)
            })
        {
            self.active = index;
            tab.remote = Some(ftp::RemoteTab::new(profile, ctx));
            ctx.request_repaint();
            return;
        }
        self.connect_ftp(profile, ctx);
    }

    fn visit_local(&mut self, path: PathBuf) {
        let pane = self.tabs[self.active].active_pane_mut();
        if (pane.remote.is_some() || pane.web.is_some()) && !pane.picker {
            self.add_tab(Some(path));
        } else {
            pane.visit(path);
        }
    }

    fn visit_computer(&mut self, new_tab: bool) {
        let pane = self.tabs[self.active].active_pane();
        if new_tab || (!pane.picker && (pane.remote.is_some() || pane.web.is_some())) {
            let mut tab = Tab::new(self.next_tab_id, None, self.display.show_hidden);
            self.next_tab_id += 1;
            tab.visit_computer();
            self.tabs.push(tab);
            self.active = self.tabs.len() - 1;
        } else {
            self.tabs[self.active].active_pane_mut().visit_computer();
        }
    }

    fn tab_shortcuts(&mut self, ctx: &egui::Context) {
        let ctrl = egui::Modifiers::CTRL;
        let ctrl_shift = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        if ctx.input_mut(|input| input.consume_key(ctrl, Key::T)) {
            self.new_tab();
        }
        if ctx.input_mut(|input| input.consume_key(ctrl_shift, Key::T)) {
            self.new_web_tab();
        }
        if ctx.input_mut(|input| input.consume_key(ctrl, Key::N)) {
            let folder = self.default_start_folder();
            self.open_new_window(folder);
        }
        if ctx.input_mut(|input| input.consume_key(ctrl_shift, Key::D)) {
            self.toggle_split();
        }
        let alt = egui::Modifiers::ALT;
        let alt_shift = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
        if ctx.input_mut(|input| input.consume_key(alt, Key::P) || input.consume_key(alt_shift, Key::P)) {
            self.display.details_pane = !self.display.details_pane;
        }
        if ctx.input_mut(|input| input.consume_key(ctrl, Key::W)) {
            self.close_tab(self.active);
        }
        if ctx.input_mut(|input| input.consume_key(ctrl_shift, Key::Tab)) {
            self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
        } else if ctx.input_mut(|input| input.consume_key(ctrl, Key::Tab)) {
            self.active = (self.active + 1) % self.tabs.len();
        }
    }

    fn tab_bar(&mut self, ui: &mut Ui) {
        enum TabMenuAction {
            Split(usize),
            MergeOther(usize),
            ToggleDirection(usize),
            Swap(usize),
            Detach(usize),
            ClosePane(usize, ActivePane),
            CloseAll(usize),
            NewWindow(Option<PathBuf>),
        }

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let active_is_split = self.tabs[self.active].split.is_some();
            let controls_count = if active_is_split { 4.0 } else { 3.0 };
            let controls_width = 34.0 * controls_count + ui.spacing().item_spacing.x * (controls_count - 1.0);
            let width = (ui.available_width() - controls_width - ui.spacing().item_spacing.x).max(1.0);
            let mut close = None;
            let mut close_pane = None;
            let mut select_pane = None;
            let can_close = self.tabs.len() > 1;
            let active_id = self.tabs[self.active].id;
            let reveal = self.revealed_tab.replace(active_id) != Some(active_id);
            let dragging_tab_id = match self.drag_reorder {
                Some(DragReorder::Tab(id)) => Some(id),
                _ => None,
            };
            let mut tab_rects = Vec::with_capacity(self.tabs.len());
            let mut start_drag = None;
            let mut menu_action = None;
            let tab_count = self.tabs.len();
            egui::ScrollArea::horizontal()
                .id_salt("tabs")
                .drag_to_scroll(false)
                .max_width(width)
                .max_height(42.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (index, tab) in self.tabs.iter().enumerate() {
                            ui.push_id(tab.id, |ui| {
                                let active = self.active == index;
                                let dragging = dragging_tab_id == Some(tab.id);
                                if let Some(split) = &tab.split {
                                    let first_title = tab.title();
                                    let second_title = split.secondary.title();
                                    let first_icon = tab.pane_icon();
                                    let second_icon = split.secondary.pane_icon();
                                    let out = split_tab_button(
                                        ui,
                                        (&first_title, first_icon, &tab.pane_tooltip()),
                                        (&second_title, second_icon, &split.secondary.pane_tooltip()),
                                        active,
                                        split.active,
                                        dragging,
                                    );
                                    tab_rects.push(out.area);
                                    for body in [&out.first_body, &out.second_body] {
                                        if body.drag_started_by(egui::PointerButton::Primary) {
                                            start_drag = Some((index, tab.id));
                                        }
                                        glass::context_menu(body, |ui| {
                                            ui.set_width(245.0);
                                            let (dir_icon, dir_label) = match split.direction {
                                                SplitDirection::Horizontal => (Icon::SplitVertical, tr("stack_panes_vertically")),
                                                SplitDirection::Vertical => (Icon::SplitHorizontal, tr("arrange_panes_side_by_side")),
                                            };
                                            if icons::menu_item(ui, dir_icon, dir_label, "", true).clicked() {
                                                menu_action = Some(TabMenuAction::ToggleDirection(index));
                                                ui.close_menu();
                                            }
                                            if icons::menu_item(ui, Icon::Refresh, tr("swap_panes"), "", true).clicked() {
                                                menu_action = Some(TabMenuAction::Swap(index));
                                                ui.close_menu();
                                            }
                                            if icons::menu_item(ui, Icon::Tab, tr("separate_into_tabs"), "", true).clicked() {
                                                menu_action = Some(TabMenuAction::Detach(index));
                                                ui.close_menu();
                                            }
                                            ui.separator();
                                            let (first_label, second_label) = match split.direction {
                                                SplitDirection::Horizontal => (
                                                    trf("close_left_pane", &[("first_title", format!("{}", first_title))]),
                                                    trf("close_right_pane", &[("second_title", format!("{}", second_title))]),
                                                ),
                                                SplitDirection::Vertical => (
                                                    trf("close_top_pane", &[("first_title", format!("{}", first_title))]),
                                                    trf("close_bottom_pane", &[("second_title", format!("{}", second_title))]),
                                                ),
                                            };
                                            if icons::menu_item(ui, Icon::Close, &first_label, "", true).clicked() {
                                                menu_action = Some(TabMenuAction::ClosePane(index, ActivePane::Primary));
                                                ui.close_menu();
                                            }
                                            if icons::menu_item(ui, Icon::Close, &second_label, "", true).clicked() {
                                                menu_action = Some(TabMenuAction::ClosePane(index, ActivePane::Secondary));
                                                ui.close_menu();
                                            }
                                            if tab_count > 1
                                                && icons::menu_item(ui, Icon::Delete, tr("close_entire_tab"), "", true).clicked()
                                            {
                                                menu_action = Some(TabMenuAction::CloseAll(index));
                                                ui.close_menu();
                                            }
                                            let active_folder = tab.active_pane().browser.path().map(Path::to_path_buf);
                                            if active_folder.is_some() {
                                                ui.separator();
                                                if icons::menu_item(ui, Icon::NewWindow, tr("open_in_new_window"), "", true).clicked() {
                                                    menu_action = Some(TabMenuAction::NewWindow(active_folder));
                                                    ui.close_menu();
                                                }
                                            }
                                        });
                                    }
                                    if dragging_tab_id.is_none() {
                                        if out.first_body.clicked() {
                                            select_pane = Some((index, ActivePane::Primary));
                                        } else if out.second_body.clicked() {
                                            select_pane = Some((index, ActivePane::Secondary));
                                        }
                                    }
                                    if reveal && tab.id == active_id {
                                        out.first_body.scroll_to_me(Some(Align::Center));
                                    }
                                    if out.first_close.clicked() || out.first_close.middle_clicked() || out.first_body.middle_clicked() {
                                        close_pane = Some((index, ActivePane::Primary));
                                    } else if out.second_close.clicked() || out.second_close.middle_clicked() || out.second_body.middle_clicked() {
                                        close_pane = Some((index, ActivePane::Secondary));
                                    }
                                } else {
                                    let title = tab.title();
                                    let icon = tab.pane_icon();
                                    let (response, cross, area) = tab_button(
                                        ui, &title, icon, active,
                                        can_close || tab.remote.is_some() || tab.web.is_some() || tab.archive.is_some(),
                                        dragging, 166.0,
                                    );
                                    tab_rects.push(area);
                                    let tip = tab.tab_bar_tooltip();
                                    let response = response.on_hover_text(tip);
                                    glass::context_menu(&response, |ui| {
                                        ui.set_width(228.0);
                                        if icons::menu_item(ui, Icon::SplitHorizontal, tr("split_this_tab"), "", true).clicked() {
                                            menu_action = Some(TabMenuAction::Split(index));
                                            ui.close_menu();
                                        }
                                        if tab_count > 1
                                            && icons::menu_item(ui, Icon::Tab, tr("merge_with_another_tab"), "", true).clicked()
                                        {
                                            menu_action = Some(TabMenuAction::MergeOther(index));
                                            ui.close_menu();
                                        }
                                        let active_folder = tab.active_pane().browser.path().map(Path::to_path_buf);
                                        if active_folder.is_some() {
                                            ui.separator();
                                            if icons::menu_item(ui, Icon::NewWindow, tr("open_in_new_window"), "", true).clicked() {
                                                menu_action = Some(TabMenuAction::NewWindow(active_folder));
                                                ui.close_menu();
                                            }
                                        }
                                    });
                                    if response.drag_started_by(egui::PointerButton::Primary) {
                                        start_drag = Some((index, tab.id));
                                    }
                                    if response.clicked() && dragging_tab_id.is_none() {
                                        self.active = index;
                                    }
                                    if reveal && tab.id == active_id {
                                        response.scroll_to_me(Some(Align::Center));
                                    }
                                    if let Some(cross) = cross
                                        && (cross.clicked() || cross.middle_clicked() || response.middle_clicked())
                                    {
                                        close = Some(index);
                                    }
                                }
                            });
                        }
                    });
                });
            if let Some((index, pane_kind)) = select_pane {
                self.active = index;
                if let Some(split) = &mut self.tabs[index].split {
                    split.active = pane_kind;
                }
            }
            if let Some((index, id)) = start_drag {
                self.active = index;
                self.drag_reorder = Some(DragReorder::Tab(id));
            }
            let mut hovered_web_tab = None;
            if let Some(drag) = &mut self.file_drag
                && let Some(pointer) = live_drag_pointer(ui.ctx(), self.window.get(), drag.button).1
            {
                let (ctrl, shift) = ui.input(|input| (input.modifiers.ctrl, input.modifiers.shift));
                for (index, area) in tab_rects.iter().enumerate() {
                    let pane = self.tabs[index].active_pane();
                    if area.contains(pointer) && drag.is_local()
                        && let Some(path) = pane.remote.as_ref().and_then(ftp::RemoteTab::drop_directory)
                    {
                        drag.set_ftp_target(pane.id, path.to_owned(), pane.title());
                        paint_drop_highlight(ui.painter(), *area, 10, ui);
                        break;
                    }
                    if index != self.active
                        && area.contains(pointer)
                        && self.tabs[index].active_pane().remote.is_none()
                        && let Some(folder) = self.tabs[index].active_pane().browser.path()
                        && drag.can_drop_local(folder, ctrl, shift, false)
                    {
                        drag.target = Some(folder.to_path_buf());
                        drag.target_label = Some(self.tabs[index].active_pane().title());
                        paint_drop_highlight(ui.painter(), *area, 10, ui);
                        break;
                    }
                    // Dosya sürüklerken başka bir web sekmesi başlığının üzerinde beklenirse sekmeyi öne getirir.
                    if index != self.active
                        && area.contains(pointer)
                        && drag.button == FileDragButton::Primary
                        && self.tabs[index].has_web_pane()
                    {
                        hovered_web_tab = Some(index);
                        paint_drop_highlight(ui.painter(), *area, 10, ui);
                        break;
                    }
                }
            }
            if let Some(index) = hovered_web_tab {
                let now = Instant::now();
                match self.web_tab_hover {
                    Some((prev, started)) if prev == index => {
                        if now.duration_since(started) >= Duration::from_millis(450) {
                            self.active = index;
                            self.web_tab_hover = None;
                            ui.ctx().request_repaint();
                        } else {
                            ui.ctx().request_repaint_after(Duration::from_millis(50));
                        }
                    }
                    _ => {
                        self.web_tab_hover = Some((index, now));
                        ui.ctx().request_repaint_after(Duration::from_millis(50));
                    }
                }
            } else {
                self.web_tab_hover = None;
            }
            if let Some(DragReorder::Tab(drag_id)) = self.drag_reorder
                && ui.input(|input| input.pointer.primary_down())
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                if let Some(pointer) = ui.input(|input| input.pointer.interact_pos())
                    && let Some(drag_idx) = self.tabs.iter().position(|tab| tab.id == drag_id)
                {
                    let mut next_idx = drag_idx;
                    if drag_idx > 0 && pointer.x < tab_rects[drag_idx - 1].center().x {
                        next_idx = drag_idx - 1;
                    } else if drag_idx + 1 < self.tabs.len() && pointer.x > tab_rects[drag_idx + 1].center().x {
                        next_idx = drag_idx + 1;
                    }
                    if next_idx != drag_idx {
                        self.tabs.swap(drag_idx, next_idx);
                        if self.active == drag_idx {
                            self.active = next_idx;
                        } else if self.active == next_idx {
                            self.active = drag_idx;
                        }
                        ui.ctx().request_repaint();
                    }
                }
            }
            if let Some((index, pane_kind)) = close_pane {
                self.tabs[index].close_pane(pane_kind);
            }
            if let Some(index) = close {
                self.close_tab(index);
            }
            match menu_action {
                Some(TabMenuAction::Split(index)) => {
                    self.active = index;
                    self.open_in_split(None);
                }
                Some(TabMenuAction::MergeOther(index)) => self.merge_with_other_tab(index),
                Some(TabMenuAction::ToggleDirection(index)) => {
                    if let Some(split) = &mut self.tabs[index].split {
                        split.direction.toggle();
                    }
                }
                Some(TabMenuAction::Swap(index)) => self.tabs[index].swap_split_panes(),
                Some(TabMenuAction::Detach(index)) => self.detach_split_at(index),
                Some(TabMenuAction::ClosePane(index, pane_kind)) => {
                    self.tabs[index].close_pane(pane_kind);
                }
                Some(TabMenuAction::CloseAll(index)) => self.close_tab(index),
                Some(TabMenuAction::NewWindow(folder)) => self.open_new_window(folder),
                None => {}
            }
            let (rect, add) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
            paint_tab_action(ui, rect, &add, Icon::Add, theme::muted(ui), 18.0);
            add.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, tr("new_tab")));
            if add.on_hover_text(tr("new_tab_ctrl_t")).clicked() {
                self.new_tab();
            }

            let (area, web_button) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
            paint_tab_action(ui, area, &web_button, Icon::Link, theme::muted(ui), 17.0);
            web_button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, tr("new_web_tab")));
            if web_button.on_hover_text(tr("new_web_tab_ctrl_shift_t")).clicked() {
                self.new_web_tab();
            }

            let split_active = self.tabs[self.active].split.is_some();
            let (split_rect, split_btn) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
            if split_active {
                let dark = ui.visuals().dark_mode;
                let fill = if dark {
                    Color32::from_rgba_unmultiplied(74, 138, 198, 52)
                } else {
                    Color32::from_rgba_unmultiplied(42, 108, 174, 34)
                };
                ui.painter().rect_filled(split_rect.shrink(2.0), 8, fill);
            }
            let split_color = if split_active {
                ui.visuals().selection.stroke.color
            } else {
                theme::muted(ui)
            };
            paint_tab_action(ui, split_rect, &split_btn, Icon::SplitHorizontal, split_color, 17.0);
            let split_tip = if split_active {
                tr("close_split_view_ctrl_shift_d")
            } else {
                tr("split_view_ctrl_shift_d")
            };
            split_btn.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, split_tip));
            if split_btn.on_hover_text(split_tip).clicked() {
                self.toggle_split();
            }

            if let Some(split) = &self.tabs[self.active].split {
                let (dir_icon, dir_tip) = match split.direction {
                    SplitDirection::Horizontal => (Icon::SplitVertical, tr("stack_panes_vertically_2")),
                    SplitDirection::Vertical => (Icon::SplitHorizontal, tr("arrange_panes_side_by_side_2")),
                };
                let (dir_rect, dir_btn) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
                paint_tab_action(ui, dir_rect, &dir_btn, dir_icon, theme::muted(ui), 17.0);
                dir_btn.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, dir_tip));
                if dir_btn.on_hover_text(dir_tip).clicked() {
                    self.toggle_split_direction();
                }
            }

            let clip_active = self.clipboard_center.is_open();
            let (clip_rect, clip_btn) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
            self.clipboard_button_rect = Some(clip_rect);
            if clip_active {
                let dark = ui.visuals().dark_mode;
                let fill = if dark {
                    Color32::from_rgba_unmultiplied(74, 138, 198, 52)
                } else {
                    Color32::from_rgba_unmultiplied(42, 108, 174, 34)
                };
                ui.painter().rect_filled(clip_rect.shrink(2.0), 8, fill);
            }
            let clip_color = if clip_active {
                ui.visuals().selection.stroke.color
            } else {
                theme::muted(ui)
            };
            paint_tab_action(ui, clip_rect, &clip_btn, Icon::Clipboard, clip_color, 17.0);
            let clip_tip = if self.clipboard_center.count() > 0 {
                format!("{} ({})", tr("clipboard_history"), self.clipboard_center.count())
            } else {
                tr("clipboard_history").to_owned()
            };
            clip_btn.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &clip_tip));
            if clip_btn.on_hover_text(&clip_tip).clicked() {
                self.clipboard_center.toggle_open();
            }

            let details_active = self.display.details_pane;
            let (details_rect, details_btn) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
            if details_active {
                let dark = ui.visuals().dark_mode;
                let fill = if dark {
                    Color32::from_rgba_unmultiplied(74, 138, 198, 52)
                } else {
                    Color32::from_rgba_unmultiplied(42, 108, 174, 34)
                };
                ui.painter().rect_filled(details_rect.shrink(2.0), 8, fill);
            }
            let details_color = if details_active {
                ui.visuals().selection.stroke.color
            } else {
                theme::muted(ui)
            };
            paint_tab_action(ui, details_rect, &details_btn, Icon::DockRight, details_color, 17.0);
            let details_tip = if details_active {
                tr("close_details_pane")
            } else {
                tr("open_details_pane")
            };
            details_btn.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, details_tip));
            if details_btn.on_hover_text(details_tip).clicked() {
                self.display.details_pane = !self.display.details_pane;
            }
        });
    }

    fn update_favorite(&mut self, path: &Path, add: bool) {
        let Some(directory) = &self.settings else {
            self.settings_error = Some(tr("could_not_save_favorites_the_settings_folder_was_not_found").into());
            return;
        };
        match favorites::update(&directory.join("favorites.json"), path, add) {
            Ok(paths) => {
                self.favorites = paths;
                self.settings_error = None;
            }
            Err(error) => self.settings_error = Some(trf("could_not_save_favorites", &[("error", format!("{}", error))])),
        }
    }

    fn toggle_web_bookmark(&mut self, bookmark: web::Bookmark) {
        let result = self.settings.as_deref()
            .ok_or_else(|| io::Error::other(tr("the_settings_folder_was_not_found")))
            .and_then(|directory| web::Bookmark::toggle(directory, bookmark));
        match result {
            Ok(bookmarks) => {
                self.web_bookmarks = bookmarks;
                self.settings_error = None;
            }
            Err(error) => self.settings_error = Some(trf("could_not_save_the_web_bookmark", &[("error", format!("{}", error))])),
        }
    }

    // Web yer imini mevcut web bölmesinde ya da yeni bir web sekmesinde açar.
    fn open_web_bookmark(&mut self, address: String, new_tab: bool) {
        if new_tab {
            self.new_web_tab();
            if let Some(web) = &mut self.tabs[self.active].web {
                web.open_url(self.window.get(), self.settings.as_deref(), &address);
            }
            return;
        }
        if let Some(target_id) = active_web_bookmark_target(&self.tabs[self.active]) {
            let tab = &mut self.tabs[self.active];
            let web = if tab.id == target_id {
                if let Some(split) = &mut tab.split { split.active = ActivePane::Primary; }
                tab.web.as_mut()
            } else {
                tab.split.as_mut().and_then(|split| {
                    split.active = ActivePane::Secondary;
                    split.secondary.web.as_mut()
                })
            };
            if let Some(web) = web {
                web.open_url(self.window.get(), self.settings.as_deref(), &address);
            }
        } else {
            // Dosya sekmesi açıkken yer imine tıklanınca bağlantı yeni web sekmesinde açılır.
            self.new_web_tab();
            if let Some(web) = &mut self.tabs[self.active].web {
                web.open_url(self.window.get(), self.settings.as_deref(), &address);
            }
        }
    }

    // Daraltılmış sol panel bölüm başlığının üzerine gelindiğinde sağda liste penceresini tetikler.
    fn trigger_sidebar_hover(
        &mut self,
        section: SidebarHoverSection,
        response: &Response,
        collapsed: bool,
        has_items: bool,
        dragging_any: bool,
    ) {
        if !collapsed || !has_items {
            if self.sidebar_hover_popup.as_ref().is_some_and(|popup| popup.section == section) {
                self.sidebar_hover_popup = None;
            }
            return;
        }
        if !dragging_any && response.hovered() && !response.context_menu_opened() {
            let existing_rect = self
                .sidebar_hover_popup
                .as_ref()
                .filter(|popup| popup.section == section)
                .map_or(Rect::NOTHING, |popup| popup.popup_rect);
            self.ftp_hover_popup = None;
            self.sidebar_hover_popup = Some(SidebarHoverPopup {
                section,
                trigger: response.rect,
                popup_rect: existing_rect,
            });
        }
    }

    fn web_bookmarks_sidebar(&mut self, ui: &mut Ui, compact: bool) {
        let dragging_any = self.drag_reorder.is_some() || self.file_drag.is_some();
        if !compact {
            let header = section_header(ui, tr("web_bookmarks"), &mut self.display.web_bookmarks_collapsed);
            let collapsed = self.display.web_bookmarks_collapsed;
            let has_items = !self.web_bookmarks.is_empty();
            self.trigger_sidebar_hover(SidebarHoverSection::WebBookmarks, &header, collapsed, has_items, dragging_any);
            if collapsed {
                ui.add_space(6.0);
                return;
            }
            if self.web_bookmarks.is_empty() {
                ui.weak(tr("use_the_bookmark_button_by_the_web_address_bar_to_save_a_page"));
            }
        }
        let mut open = None;
        let mut open_new_tab = None;
        let mut remove = None;
        for bookmark in &self.web_bookmarks {
            ui.push_id(&bookmark.url, |ui| {
                let row = icons::bookmark(ui, &bookmark.title, compact, &bookmark.url, ui.available_width(), false);
                if row.clicked() { open = Some(bookmark.url.clone()); }
                if row.middle_clicked() { open_new_tab = Some(bookmark.url.clone()); }
                glass::context_menu(&row, |ui| {
                    if icons::menu_item(ui, Icon::Tab, tr("open_in_new_tab"), "", true).clicked() {
                        open_new_tab = Some(bookmark.url.clone());
                        ui.close_menu();
                    }
                    if icons::menu_item(ui, Icon::Delete, tr("remove_web_bookmark"), "", true).clicked() {
                        remove = Some(bookmark.clone());
                        ui.close_menu();
                    }
                });
            });
        }
        if let Some(bookmark) = remove { self.toggle_web_bookmark(bookmark); }
        if let Some(address) = open_new_tab {
            self.open_web_bookmark(address, true);
        } else if let Some(address) = open {
            self.open_web_bookmark(address, false);
        }
        if !compact || !self.web_bookmarks.is_empty() {
            ui.add_space(6.0);
        }
    }

    // Ayarlar penceresini açar; zaten açıksa simge durumundan çıkarıp öne getirir.
    fn open_settings_window(&mut self, ctx: &egui::Context) {
        let viewport_id = display::settings_viewport_id();
        if self.settings_open {
            ctx.send_viewport_cmd_to(viewport_id, egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(viewport_id, egui::ViewportCommand::Focus);
            ctx.request_repaint_of(viewport_id);
            return;
        }
        // İlk açılışta ayarlar penceresini ana pencerenin ortasına hizala.
        self.settings_window_pos = ctx.input(|input| input.viewport().outer_rect).map(|outer| {
            let size = display::SETTINGS_WINDOW_SIZE;
            egui::pos2(
                outer.center().x - size[0] * 0.5,
                outer.center().y - size[1] * 0.5,
            )
        });
        self.settings_open = true;
        ctx.request_repaint();
    }

    // Ayarları ayrı bir işletim sistemi penceresinde çizer ve bölme/görünüm tercihlerini eşitler.
    fn show_settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            self.settings_window_pos = None;
            return;
        }
        let current_folder = self.tabs[self.active]
            .active_pane()
            .browser
            .path()
            .map(Path::to_path_buf);
        let mut open = self.settings_open;
        if self.tabs[self.active].split.is_some() {
            // Bölünmüş görünümdeyken Ayarlar yalnızca etkin bölmenin görünümünü ve simge boyutunu değiştirir.
            let pane_view_before = self.tabs[self.active].active_pane().effective_view(self.view);
            let pane_size_before = self.tabs[self.active]
                .active_pane()
                .effective_icon_size(self.display.icon_size);
            let mut pane_view = pane_view_before;
            let saved_global_size = self.display.icon_size;
            self.display.icon_size = pane_size_before;
            self.display.show_window(ctx, &mut open, self.settings_window_pos, &mut pane_view, current_folder.as_deref());
            let pane_size_after = self.display.icon_size;
            self.display.icon_size = saved_global_size;
            if pane_view != pane_view_before {
                let pane = self.tabs[self.active].active_pane_mut();
                pane.view = Some(pane_view);
                pane.reset_scroll = true;
                ctx.request_repaint();
            }
            if pane_size_after != pane_size_before {
                let pane = self.tabs[self.active].active_pane_mut();
                pane.icon_size = Some(pane_size_after);
                ctx.request_repaint();
            }
        } else {
            let mut pane_view = self.tabs[self.active].effective_view(self.view);
            let view_before = pane_view;
            let size_before = self.display.icon_size;
            self.display.icon_size = self.tabs[self.active].effective_icon_size(size_before);
            self.display.show_window(ctx, &mut open, self.settings_window_pos, &mut pane_view, current_folder.as_deref());
            if pane_view != view_before {
                self.tabs[self.active].view = Some(pane_view);
                self.view = pane_view;
                ctx.request_repaint();
            }
            if self.display.icon_size != size_before {
                self.tabs[self.active].icon_size = Some(self.display.icon_size);
                ctx.request_repaint();
            }
        }
        self.settings_open = open;
        if !self.settings_open {
            self.settings_window_pos = None;
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let compact = self.display.sidebar_collapsed;
        ui.spacing_mut().item_spacing.y = 7.0;
        egui::TopBottomPanel::bottom("places-footer")
            .exact_height(if compact { 96.0 } else { 66.0 })
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show_inside(ui, |ui| {
                let mut open_terminal_clicked = false;
                if compact {
                    ui.with_layout(Layout::top_down(Align::Center), |ui| {
                        let settings = icons::toggle(ui, Icon::Settings, tr("settings"), true, self.settings_open, 17.0);
                        if settings.clicked() {
                            self.open_settings_window(ui.ctx());
                        }
                        let term = icons::toggle(ui, Icon::Code, tr("open_terminal"), true, self.terminal.visible(), 17.0);
                        if term.clicked() {
                            open_terminal_clicked = true;
                        }
                        let toggle = tr("expand_sidebar");
                        if icons::button(ui, Icon::SidebarOpen, toggle, None, true, false).clicked() {
                            self.display.sidebar_collapsed = false;
                            ui.ctx().request_repaint();
                        }
                    });
                } else {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            let settings = icons::toggle(ui, Icon::Settings, tr("settings"), true, self.settings_open, 17.0);
                            if settings.clicked() {
                                self.open_settings_window(ui.ctx());
                            }
                            ui.add_space((ui.available_width() - 28.0 - ui.spacing().item_spacing.x).max(0.0));
                            if icons::button(ui, Icon::SidebarClose, tr("collapse_sidebar"), None, true, false).clicked() {
                                self.display.sidebar_collapsed = true;
                                ui.ctx().request_repaint();
                            }
                        });
                        ui.horizontal(|ui| {
                            // Ayarlar ikonunun hemen altında Terminal Aç kısayolu.
                            let term = icons::toggle(ui, Icon::Code, tr("open_terminal"), true, self.terminal.visible(), 17.0);
                            if term.clicked() {
                                open_terminal_clicked = true;
                            }
                        });
                    });
                }
                if open_terminal_clicked {
                    let folder = self.tabs[self.active]
                        .active_pane()
                        .browser
                        .path()
                        .map(Path::to_path_buf)
                        .or_else(|| self.home.clone())
                        .unwrap_or_else(|| PathBuf::from(r"C:\"));
                    if let Err(error) = self.terminal.open(ui.ctx(), folder) {
                        self.operation_notice = Some(trf("could_not_open_the_terminal", &[("error", format!("{}", error))]));
                    }
                }
            });
        egui::ScrollArea::vertical().id_salt("places-scroll").drag_to_scroll(false).show(ui, |ui| {
            let dragging_any = self.drag_reorder.is_some() || self.file_drag.is_some();
            if compact {
                // Daraltılmış sol panelde her kategori tek ikonla gösterilir; üzerine gelince içeriği sağda açılır.
                let active_section = self.sidebar_hover_popup.as_ref().map(|popup| popup.section);
                let width = ui.available_width();

                let web_btn = icons::navigation(
                    ui,
                    Icon::Link,
                    None,
                    tr("web_bookmarks"),
                    width,
                    active_section == Some(SidebarHoverSection::WebBookmarks),
                );
                self.trigger_sidebar_hover(
                    SidebarHoverSection::WebBookmarks,
                    &web_btn,
                    true,
                    !self.web_bookmarks.is_empty(),
                    dragging_any,
                );

                let fav_btn = icons::navigation(
                    ui,
                    Icon::Bookmark,
                    None,
                    tr("quick_access"),
                    width,
                    active_section == Some(SidebarHoverSection::QuickAccess),
                );
                self.trigger_sidebar_hover(
                    SidebarHoverSection::QuickAccess,
                    &fav_btn,
                    true,
                    !self.favorites.is_empty(),
                    dragging_any,
                );

                let loc_btn = icons::navigation(
                    ui,
                    Icon::Computer,
                    None,
                    tr("locations"),
                    width,
                    active_section == Some(SidebarHoverSection::Locations)
                        || self.tabs[self.active].active_pane().is_computer(),
                );
                self.trigger_sidebar_hover(
                    SidebarHoverSection::Locations,
                    &loc_btn,
                    true,
                    true,
                    dragging_any,
                );
                if !dragging_any && (loc_btn.clicked() || loc_btn.middle_clicked()) {
                    self.sidebar_hover_popup = None;
                    self.visit_computer(loc_btn.middle_clicked());
                }

                let ftp_btn = icons::navigation(
                    ui,
                    Icon::Server,
                    None,
                    tr("ftp_servers"),
                    width,
                    active_section == Some(SidebarHoverSection::FtpServers)
                        || self.tabs[self.active].active_pane().remote.is_some(),
                );
                self.trigger_sidebar_hover(
                    SidebarHoverSection::FtpServers,
                    &ftp_btn,
                    true,
                    true,
                    dragging_any,
                );
                if !dragging_any && ftp_btn.clicked() && self.ftp_servers.is_empty() {
                    self.sidebar_hover_popup = None;
                    self.ftp_editor = Some(ftp::Editor::new(None));
                }
                return;
            }

            self.web_bookmarks_sidebar(ui, compact);
            let current = self.tabs[self.active]
                .active_pane()
                .browser
                .path()
                .map(Path::to_path_buf);
            let mut open_local = None;
            let mut remove = None;
            let mut open_tab = None;
            let mut open_split = None;
            let mut open_window = None;
            let mut open_ftp_tab: Option<(ftp::Profile, Option<String>)> = None;
            let pointer_pos = ui.input(|input| input.pointer.interact_pos().or_else(|| input.pointer.hover_pos()));
            let (ctrl_mod, shift_mod) = ui.input(|input| (input.modifiers.ctrl, input.modifiers.shift));

            if !compact {
                let header = section_header(ui, tr("quick_access"), &mut self.display.favorites_collapsed);
                let collapsed = self.display.favorites_collapsed;
                let has_items = !self.favorites.is_empty();
                self.trigger_sidebar_hover(SidebarHoverSection::QuickAccess, &header, collapsed, has_items, dragging_any);
            }
            if compact || !self.display.favorites_collapsed {
                let dragging_fav = match self.drag_reorder {
                    Some(DragReorder::Favorite { index, .. }) => Some(index),
                    _ => None,
                };
                let mut fav_rects = Vec::with_capacity(self.favorites.len());
                let mut start_fav_drag = None;
                for (index, path) in self.favorites.iter().enumerate() {
                    ui.push_id(path, |ui| {
                        ui.horizontal(|ui| {
                            let name = folder_name(path);
                            let tip = format!("{name}\n{}", path.display());
                            let row = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 29.0));
                            fav_rects.push(row);
                            let width = if compact { ui.available_width() }
                                else { (ui.available_width() - 28.0 - ui.spacing().item_spacing.x).max(1.0) };
                            let response = icons::bookmark(ui, &name, compact,
                                &tip, width, current.as_ref() == Some(path));
                            if let Some(drag) = self.file_drag.as_mut()
                                && pointer_pos.is_some_and(|point| row.contains(point))
                                && drag.can_drop_local(path, ctrl_mod, shift_mod, false)
                            {
                                drag.target = Some(path.clone());
                                drag.target_label = Some(name.clone());
                                paint_drop_highlight(ui.painter(), row.shrink(1.0), 8, ui);
                            }
                            if dragging_fav == Some(index) {
                                ui.painter().rect_stroke(
                                    row.shrink(1.0),
                                    8,
                                    egui::Stroke::new(1.5_f32, ui.visuals().selection.stroke.color),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            if self.file_drag.is_none() && response.drag_started_by(egui::PointerButton::Primary) {
                                start_fav_drag = Some(index);
                            }
                            if response.middle_clicked() && !dragging_any {
                                open_tab = Some(path.clone());
                            } else if response.clicked() && !dragging_any {
                                open_local = Some(path.clone());
                            }
                            glass::context_menu(&response, |ui| {
                                ui.set_width(220.0);
                                if icons::menu_item(ui, Icon::Tab, tr("open_in_new_tab"), "", true).clicked() {
                                    open_tab = Some(path.clone());
                                    ui.close_menu();
                                }
                                if icons::menu_item(ui, Icon::SplitHorizontal, tr("open_in_split_view"), "", true).clicked() {
                                    open_split = Some(path.clone());
                                    ui.close_menu();
                                }
                                if icons::menu_item(ui, Icon::NewWindow, tr("open_in_new_window"), "", true).clicked() {
                                    open_window = Some(path.clone());
                                    ui.close_menu();
                                }
                                ui.separator();
                                if icons::menu_item(ui, Icon::Delete, tr("remove_from_favorites"), "", true).clicked() {
                                    remove = Some(path.clone());
                                    ui.close_menu();
                                }
                            });
                            if !compact {
                                let show_delete = !dragging_any && (ui.rect_contains_pointer(row) || response.has_focus());
                                if show_delete {
                                    if icons::button(ui, Icon::Delete, tr("remove_from_favorites"), None, true, false).clicked() {
                                        remove = Some(path.clone());
                                    }
                                } else {
                                    ui.allocate_space(vec2(28.0, 27.0));
                                }
                            }
                        });
                    });
                }
                if let Some(index) = start_fav_drag {
                    self.drag_reorder = Some(DragReorder::Favorite { index, moved: false });
                }
                if let Some(DragReorder::Favorite { index: drag_idx, moved }) = &mut self.drag_reorder
                    && ui.input(|input| input.pointer.primary_down())
                    && *drag_idx < self.favorites.len()
                {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    if let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) {
                        let idx = *drag_idx;
                        let mut next_idx = idx;
                        if idx > 0 && pointer.y < fav_rects[idx - 1].center().y {
                            next_idx = idx - 1;
                        } else if idx + 1 < self.favorites.len() && pointer.y > fav_rects[idx + 1].center().y {
                            next_idx = idx + 1;
                        }
                        if next_idx != idx {
                            self.favorites.swap(idx, next_idx);
                            *drag_idx = next_idx;
                            *moved = true;
                            ui.ctx().request_repaint();
                        }
                    }
                }
            }
            if let Some(path) = remove {
                self.update_favorite(&path, false);
                ui.ctx().request_repaint();
            }
            if let Some(path) = open_tab.take() {
                self.add_tab(Some(path));
                ui.ctx().request_repaint();
            }
            if let Some(path) = open_split.take() {
                self.open_in_split(Some(path));
                ui.ctx().request_repaint();
            }
            if let Some(path) = open_window.take() {
                self.open_new_window(Some(path));
                ui.ctx().request_repaint();
            }

            ui.add_space(10.0);
            if !compact {
                let header = section_header(ui, tr("locations"), &mut self.display.places_collapsed);
                let collapsed = self.display.places_collapsed;
                self.trigger_sidebar_hover(SidebarHoverSection::Locations, &header, collapsed, true, dragging_any);
            }
            if compact || !self.display.places_collapsed {
                let label = tr("this_pc");
                let response = icons::navigation(ui, Icon::Computer, (!compact).then_some(label), label,
                    ui.available_width(), self.tabs[self.active].active_pane().is_computer());
                if !dragging_any && (response.clicked() || response.middle_clicked()) {
                    self.visit_computer(response.middle_clicked());
                }
                for (name, path) in &self.places {
                    let selected = current.as_ref() == Some(path);
                    let icon = if self.home.as_ref() == Some(path) { Icon::Home } else { Icon::Drive };
                    let width = ui.available_width();
                    let response = icons::navigation(ui, icon, (!compact).then_some(name.as_str()),
                        &format!("{name}\n{}", path.display()), width, selected);
                    if let Some(drag) = self.file_drag.as_mut()
                        && pointer_pos.is_some_and(|point| response.rect.contains(point))
                        && drag.can_drop_local(path, ctrl_mod, shift_mod, false)
                    {
                        drag.target = Some(path.clone());
                        drag.target_label = Some(name.clone());
                        paint_drop_highlight(ui.painter(), response.rect.shrink(1.0), 8, ui);
                    }
                    if response.middle_clicked() && !dragging_any {
                        open_tab = Some(path.clone());
                    } else if response.clicked() && !dragging_any {
                        open_local = Some(path.clone());
                    }
                    glass::context_menu(&response, |ui| {
                        ui.set_width(220.0);
                        if icons::menu_item(ui, Icon::Tab, tr("open_in_new_tab"), "", true).clicked() {
                            open_tab = Some(path.clone());
                            ui.close_menu();
                        }
                        if icons::menu_item(ui, Icon::SplitHorizontal, tr("open_in_split_view"), "", true).clicked() {
                            open_split = Some(path.clone());
                            ui.close_menu();
                        }
                        if icons::menu_item(ui, Icon::NewWindow, tr("open_in_new_window"), "", true).clicked() {
                            open_window = Some(path.clone());
                            ui.close_menu();
                        }
                    });
                }
            }
            if let Some(path) = open_local { self.visit_local(path); }
            if let Some(path) = open_tab.take() {
                self.add_tab(Some(path));
                ui.ctx().request_repaint();
            }
            if let Some(path) = open_split.take() {
                self.open_in_split(Some(path));
                ui.ctx().request_repaint();
            }
            if let Some(path) = open_window.take() {
                self.open_new_window(Some(path));
                ui.ctx().request_repaint();
            }

            ui.add_space(10.0);
            if !compact {
                let (header_rect, _, add_clicked) = ftp_header_row(ui, &mut self.display.ftp_collapsed);
                if add_clicked {
                    self.ftp_editor = Some(ftp::Editor::new(None));
                }
                let collapsed = self.display.ftp_collapsed;
                let has_items = !self.ftp_servers.is_empty();
                if !collapsed || !has_items {
                    if self
                        .sidebar_hover_popup
                        .as_ref()
                        .is_some_and(|popup| popup.section == SidebarHoverSection::FtpServers)
                    {
                        self.sidebar_hover_popup = None;
                    }
                } else if !dragging_any && ui.rect_contains_pointer(header_rect) {
                    let existing_rect = self
                        .sidebar_hover_popup
                        .as_ref()
                        .filter(|popup| popup.section == SidebarHoverSection::FtpServers)
                        .map_or(Rect::NOTHING, |popup| popup.popup_rect);
                    self.ftp_hover_popup = None;
                    self.sidebar_hover_popup = Some(SidebarHoverPopup {
                        section: SidebarHoverSection::FtpServers,
                        trigger: header_rect,
                        popup_rect: existing_rect,
                    });
                }
            }
            let mut connect = None;
            let mut remove = None;
            if compact || !self.display.ftp_collapsed {
                let dragging_ftp = match self.drag_reorder {
                    Some(DragReorder::FtpServer { index, .. }) => Some(index),
                    _ => None,
                };
                let mut ftp_rects = Vec::with_capacity(self.ftp_servers.len());
                let mut start_ftp_drag = None;
                for (index, profile) in self.ftp_servers.iter().enumerate() {
                    ui.push_id((&profile.name, "ftp"), |ui| {
                        let active = self.tabs[self.active]
                            .active_pane()
                            .remote
                            .as_ref()
                            .is_some_and(|remote| remote.profile.name == profile.name);
                        let has_bookmarks = !profile.bookmarks.is_empty();
                        let tip = if has_bookmarks {
                            String::new()
                        } else {
                            format!("{}\n{}", profile.name, profile.endpoint())
                        };
                        let button = icons::navigation_draggable(
                            ui,
                            Icon::Server,
                            (!compact).then_some(profile.name.as_str()),
                            &tip,
                            ui.available_width(),
                            active,
                        );
                        ftp_rects.push(button.rect);
                        if dragging_ftp == Some(index) {
                            ui.painter().rect_stroke(
                                button.rect.shrink(1.0),
                                8,
                                egui::Stroke::new(1.5_f32, ui.visuals().selection.stroke.color),
                                egui::StrokeKind::Inside,
                            );
                        }
                        if button.drag_started_by(egui::PointerButton::Primary) {
                            self.ftp_hover_popup = None;
                            start_ftp_drag = Some(index);
                        }
                        if !dragging_any && has_bookmarks && button.hovered() && !button.context_menu_opened() {
                            let existing_rect = self
                                .ftp_hover_popup
                                .as_ref()
                                .filter(|popup| popup.server_name == profile.name)
                                .map_or(Rect::NOTHING, |popup| popup.popup_rect);
                            self.sidebar_hover_popup = None;
                            self.ftp_hover_popup = Some(FtpHoverPopup {
                                server_name: profile.name.clone(),
                                trigger: button.rect,
                                popup_rect: existing_rect,
                            });
                        }
                        if button.middle_clicked() && !dragging_any {
                            self.ftp_hover_popup = None;
                            open_ftp_tab = Some((profile.clone(), None));
                        } else if button.clicked() && !dragging_any {
                            self.ftp_hover_popup = None;
                            connect = Some(profile.clone());
                        }
                        if button.secondary_clicked() {
                            self.ftp_hover_popup = None;
                        }
                        glass::context_menu(&button, |ui| {
                            ui.set_width(190.0);
                            if icons::menu_item(ui, Icon::Open, tr("connect"), "", true).clicked() {
                                connect = Some(profile.clone());
                                ui.close_menu();
                            }
                            if icons::menu_item(ui, Icon::Rename, tr("edit"), "", true).clicked() {
                                self.ftp_editor = Some(ftp::Editor::new(Some(profile.clone())));
                                ui.close_menu();
                            }
                            if icons::menu_item(ui, Icon::Delete, tr("remove_entry"), "", true).clicked() {
                                remove = Some(profile.clone());
                                ui.close_menu();
                            }
                        });
                    });
                }
                if let Some(index) = start_ftp_drag {
                    self.drag_reorder = Some(DragReorder::FtpServer { index, moved: false });
                }
                if let Some(DragReorder::FtpServer { index: drag_idx, moved }) = &mut self.drag_reorder
                    && ui.input(|input| input.pointer.primary_down())
                    && *drag_idx < self.ftp_servers.len()
                {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    if let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) {
                        let idx = *drag_idx;
                        let mut next_idx = idx;
                        if idx > 0 && pointer.y < ftp_rects[idx - 1].center().y {
                            next_idx = idx - 1;
                        } else if idx + 1 < self.ftp_servers.len() && pointer.y > ftp_rects[idx + 1].center().y {
                            next_idx = idx + 1;
                        }
                        if next_idx != idx {
                            self.ftp_servers.swap(idx, next_idx);
                            *drag_idx = next_idx;
                            *moved = true;
                            ui.ctx().request_repaint();
                        }
                    }
                }
            }
            if let Some(profile) = remove {
                if self.ftp_hover_popup.as_ref().is_some_and(|popup| popup.server_name == profile.name) {
                    self.ftp_hover_popup = None;
                }
                match self.update_ftp(Some(&profile), None) {
                    Ok(()) => self.settings_error = None,
                    Err(error) => self.settings_error = Some(trf("could_not_remove_the_ftp_entry", &[("error", format!("{}", error))])),
                }
            }
            if let Some(profile) = connect { self.connect_ftp(profile, ui.ctx()); }
            if let Some((profile, path)) = open_ftp_tab {
                self.open_ftp_in_new_tab(profile, path, ui.ctx());
            }
        });
    }

    fn show_ftp_hover_popup(&mut self, ctx: &egui::Context, modal_open: bool) {
        if modal_open || matches!(self.drag_reorder, Some(DragReorder::FtpServer { .. })) {
            self.ftp_hover_popup = None;
            return;
        }
        let Some(popup) = self.ftp_hover_popup.as_ref() else { return };
        let Some(profile) = self
            .ftp_servers
            .iter()
            .find(|server| server.name == popup.server_name)
            .cloned()
        else {
            self.ftp_hover_popup = None;
            return;
        };
        if profile.bookmarks.is_empty() {
            self.ftp_hover_popup = None;
            return;
        }
        let dragging_bookmark = match &self.drag_reorder {
            Some(DragReorder::FtpBookmark { server, index, .. }) if server == &profile.name => Some(*index),
            _ => None,
        };
        let trigger = popup.trigger;
        let previous_rect = popup.popup_rect;
        if previous_rect != Rect::NOTHING && dragging_bookmark.is_none() {
            let hover_pos = ctx.input(|input| input.pointer.hover_pos());
            // Fare tetikleyici, açılır menü ve aralarındaki geçiş köprüsü dışında ise menüyü kapat.
            let bridge = Rect::from_min_max(
                pos2(trigger.left(), trigger.top().min(previous_rect.top()) - 4.0),
                pos2(previous_rect.right() + 2.0, trigger.bottom().max(previous_rect.bottom()) + 4.0),
            );
            let inside = hover_pos.is_some_and(|point| {
                trigger.expand(2.0).contains(point)
                    || previous_rect.expand(4.0).contains(point)
                    || bridge.contains(point)
            });
            if !inside {
                self.ftp_hover_popup = None;
                return;
            }
        }

        let pos = pos2(
            trigger.right() + 6.0,
            trigger.top().clamp(8.0, (ctx.screen_rect().bottom() - 120.0).max(8.0)),
        );
        let mut open = None;
        let mut open_new_tab = None;
        let mut remove = None;
        let mut bm_rects = Vec::with_capacity(profile.bookmarks.len());
        let mut start_bm_drag = None;
        let area = egui::Area::new(Id::new("ftp-bookmark-popup"))
            .kind(egui::UiKind::Menu)
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                ui.set_style(ctx.style());
                egui::Frame::new().inner_margin(ui.spacing().menu_margin).show(ui, |ui| {
                    glass::menu(ui, |ui| {
                        ui.set_width(240.0);
                        ui.colored_label(
                            theme::muted(ui),
                            trf("bookmarks", &[("0", format!("{}", profile.name))]),
                        )
                        .on_hover_text(profile.endpoint());
                        ui.separator();
                        for (index, path) in profile.bookmarks.iter().enumerate() {
                            ui.push_id(path, |ui| {
                                let row = ui.horizontal(|ui| {
                                    let label = remote_bookmark_label(path);
                                    let item_width = (ui.available_width() - 28.0 - ui.spacing().item_spacing.x).max(1.0);
                                    let resp = ui
                                        .allocate_ui_with_layout(
                                            vec2(item_width, 27.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                icons::menu_item_draggable(ui, Icon::Bookmark, &label, "", true)
                                                    .on_hover_text(path)
                                            },
                                        )
                                        .inner;
                                    if resp.drag_started_by(egui::PointerButton::Primary) {
                                        start_bm_drag = Some(index);
                                    }
                                    if resp.middle_clicked() && dragging_bookmark.is_none() {
                                        open_new_tab = Some((profile.clone(), path.clone()));
                                    } else if resp.clicked() && dragging_bookmark.is_none() {
                                        open = Some((profile.clone(), path.clone()));
                                    }
                                    if icons::button(ui, Icon::Delete, tr("remove_bookmark"), None, true, false).clicked() {
                                        remove = Some((profile.name.clone(), path.clone()));
                                    }
                                    resp.rect
                                }).inner;
                                bm_rects.push(row);
                                if dragging_bookmark == Some(index) {
                                    ui.painter().rect_stroke(
                                        row.shrink(1.0),
                                        6,
                                        egui::Stroke::new(1.5_f32, ui.visuals().selection.stroke.color),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                            });
                        }
                    });
                });
            });

        if let Some(popup) = self.ftp_hover_popup.as_mut() {
            popup.popup_rect = area.response.rect;
        }
        if let Some(index) = start_bm_drag {
            self.drag_reorder = Some(DragReorder::FtpBookmark {
                server: profile.name.clone(),
                index,
                moved: false,
            });
        }
        if let Some(DragReorder::FtpBookmark { server, index: drag_idx, moved }) = &mut self.drag_reorder
            && server == &profile.name
            && ctx.input(|input| input.pointer.primary_down())
            && let Some(server_profile) = self.ftp_servers.iter_mut().find(|s| &s.name == server)
            && *drag_idx < server_profile.bookmarks.len()
        {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            if let Some(pointer) = ctx.input(|input| input.pointer.interact_pos()) {
                let idx = *drag_idx;
                let mut next_idx = idx;
                if idx > 0 && pointer.y < bm_rects[idx - 1].center().y {
                    next_idx = idx - 1;
                } else if idx + 1 < server_profile.bookmarks.len() && pointer.y > bm_rects[idx + 1].center().y {
                    next_idx = idx + 1;
                }
                if next_idx != idx {
                    server_profile.bookmarks.swap(idx, next_idx);
                    let synced = server_profile.clone();
                    for tab in &mut self.tabs {
                        tab.sync_ftp_profile_all(&synced);
                    }
                    *drag_idx = next_idx;
                    *moved = true;
                    ctx.request_repaint();
                }
            }
        }
        if let Some((profile, path)) = open_new_tab {
            self.ftp_hover_popup = None;
            self.open_ftp_in_new_tab(profile, Some(path), ctx);
        } else if let Some((profile, path)) = open {
            self.ftp_hover_popup = None;
            self.connect_ftp_path(profile, Some(path), ctx);
        } else if let Some((server, path)) = remove {
            self.toggle_ftp_bookmark(&server, &path);
            ctx.request_repaint();
        }
    }

    // Daraltılmış Hızlı Erişim, Konumlar veya Web Yer İmleri başlığının sağında liste açar.
    fn show_sidebar_hover_popup(&mut self, ctx: &egui::Context, modal_open: bool) {
        if modal_open || self.drag_reorder.is_some() || self.file_drag.is_some() {
            self.sidebar_hover_popup = None;
            return;
        }
        let Some(popup) = self.sidebar_hover_popup.as_ref() else { return };
        let section = popup.section;
        let compact = self.display.sidebar_collapsed;
        let still_valid = match section {
            SidebarHoverSection::QuickAccess => {
                (compact || self.display.favorites_collapsed) && !self.favorites.is_empty()
            }
            SidebarHoverSection::Locations => compact || self.display.places_collapsed,
            SidebarHoverSection::WebBookmarks => {
                (compact || self.display.web_bookmarks_collapsed) && !self.web_bookmarks.is_empty()
            }
            SidebarHoverSection::FtpServers => {
                compact || (self.display.ftp_collapsed && !self.ftp_servers.is_empty())
            }
        };
        if !still_valid {
            self.sidebar_hover_popup = None;
            return;
        }
        let trigger = popup.trigger;
        let previous_rect = popup.popup_rect;
        if previous_rect != Rect::NOTHING {
            let hover_pos = ctx.input(|input| input.pointer.hover_pos());
            // Fare tetikleyici başlık, açılır liste ve aralarındaki köprü dışına çıkarsa kapatılır.
            let bridge = Rect::from_min_max(
                pos2(trigger.left(), trigger.top().min(previous_rect.top()) - 4.0),
                pos2(
                    previous_rect.right() + 2.0,
                    trigger.bottom().max(previous_rect.bottom()) + 4.0,
                ),
            );
            let inside = hover_pos.is_some_and(|point| {
                trigger.expand(2.0).contains(point)
                    || previous_rect.expand(4.0).contains(point)
                    || bridge.contains(point)
            });
            if !inside {
                self.sidebar_hover_popup = None;
                return;
            }
        }

        let screen = ctx.screen_rect();
        let pos = pos2(
            trigger.right() + 6.0,
            trigger.top().clamp(8.0, (screen.bottom() - 160.0).max(8.0)),
        );
        let max_height = (screen.bottom() - pos.y - 24.0).max(120.0);

        let mut open_local = None;
        let mut open_tab = None;
        let mut open_computer: Option<bool> = None;
        let mut remove_favorite = None;
        let mut open_web = None;
        let mut open_web_tab = None;
        let mut remove_web = None;
        let mut open_ftp: Option<(ftp::Profile, Option<String>)> = None;
        let mut open_ftp_tab: Option<(ftp::Profile, Option<String>)> = None;
        let mut add_ftp = false;

        let area = egui::Area::new(Id::new("sidebar-section-hover-popup"))
            .kind(egui::UiKind::Menu)
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                ui.set_style(ctx.style());
                egui::Frame::new().inner_margin(ui.spacing().menu_margin).show(ui, |ui| {
                    glass::menu(ui, |ui| {
                        ui.set_width(240.0);
                        let heading = match section {
                            SidebarHoverSection::QuickAccess => tr("quick_access"),
                            SidebarHoverSection::Locations => tr("locations"),
                            SidebarHoverSection::WebBookmarks => tr("web_bookmarks"),
                            SidebarHoverSection::FtpServers => tr("ftp_servers"),
                        };
                        if section == SidebarHoverSection::FtpServers {
                            ui.horizontal(|ui| {
                                ui.colored_label(theme::muted(ui), heading);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if icons::button(ui, Icon::Add, tr("add_ftp_server"), None, true, false).clicked() {
                                        add_ftp = true;
                                    }
                                });
                            });
                        } else {
                            ui.colored_label(theme::muted(ui), heading);
                        }
                        ui.separator();
                        egui::ScrollArea::vertical()
                            .id_salt(("sidebar-hover-scroll", section as u8))
                            .max_height(max_height)
                            .show(ui, |ui| match section {
                                SidebarHoverSection::QuickAccess => {
                                    for path in &self.favorites {
                                        ui.push_id(path, |ui| {
                                            ui.horizontal(|ui| {
                                                let name = folder_name(path);
                                                let tip = format!("{name}\n{}", path.display());
                                                let item_width = (ui.available_width()
                                                    - 28.0
                                                    - ui.spacing().item_spacing.x)
                                                    .max(1.0);
                                                let resp = ui
                                                    .allocate_ui_with_layout(
                                                        vec2(item_width, 27.0),
                                                        Layout::left_to_right(Align::Center),
                                                        |ui| {
                                                            icons::menu_item(ui, Icon::Bookmark, &name, "", true)
                                                                .on_hover_text(tip)
                                                        },
                                                    )
                                                    .inner;
                                                if resp.middle_clicked() {
                                                    open_tab = Some(path.clone());
                                                } else if resp.clicked() {
                                                    open_local = Some(path.clone());
                                                }
                                                if icons::button(
                                                    ui,
                                                    Icon::Delete,
                                                    tr("remove_from_favorites"),
                                                    None,
                                                    true,
                                                    false,
                                                )
                                                .clicked()
                                                {
                                                    remove_favorite = Some(path.clone());
                                                }
                                            });
                                        });
                                    }
                                }
                                SidebarHoverSection::Locations => {
                                    let comp_label = tr("this_pc");
                                    let comp_resp = icons::menu_item(ui, Icon::Computer, comp_label, "", true);
                                    if comp_resp.middle_clicked() {
                                        open_computer = Some(true);
                                    } else if comp_resp.clicked() {
                                        open_computer = Some(false);
                                    }
                                    for (name, path) in &self.places {
                                        let icon = if self.home.as_ref() == Some(path) {
                                            Icon::Home
                                        } else {
                                            Icon::Drive
                                        };
                                        let resp = icons::menu_item(ui, icon, name, "", true)
                                            .on_hover_text(format!("{name}\n{}", path.display()));
                                        if resp.middle_clicked() {
                                            open_tab = Some(path.clone());
                                        } else if resp.clicked() {
                                            open_local = Some(path.clone());
                                        }
                                    }
                                }
                                SidebarHoverSection::WebBookmarks => {
                                    for bookmark in &self.web_bookmarks {
                                        ui.push_id(&bookmark.url, |ui| {
                                            ui.horizontal(|ui| {
                                                let item_width = (ui.available_width()
                                                    - 28.0
                                                    - ui.spacing().item_spacing.x)
                                                    .max(1.0);
                                                let resp = ui
                                                    .allocate_ui_with_layout(
                                                        vec2(item_width, 27.0),
                                                        Layout::left_to_right(Align::Center),
                                                        |ui| {
                                                            icons::menu_item(
                                                                ui,
                                                                Icon::Bookmark,
                                                                &bookmark.title,
                                                                "",
                                                                true,
                                                            )
                                                            .on_hover_text(&bookmark.url)
                                                        },
                                                    )
                                                    .inner;
                                                if resp.middle_clicked() {
                                                    open_web_tab = Some(bookmark.url.clone());
                                                } else if resp.clicked() {
                                                    open_web = Some(bookmark.url.clone());
                                                }
                                                if icons::button(
                                                    ui,
                                                    Icon::Delete,
                                                    tr("remove_web_bookmark"),
                                                    None,
                                                    true,
                                                    false,
                                                )
                                                .clicked()
                                                {
                                                    remove_web = Some(bookmark.clone());
                                                }
                                            });
                                        });
                                    }
                                }
                                SidebarHoverSection::FtpServers => {
                                    if self.ftp_servers.is_empty() {
                                        if icons::menu_item(ui, Icon::Add, tr("add_ftp_server"), "", true).clicked() {
                                            add_ftp = true;
                                        }
                                    } else {
                                        for profile in &self.ftp_servers {
                                            ui.push_id((&profile.name, "ftp-hover"), |ui| {
                                                let resp = icons::menu_item(ui, Icon::Server, &profile.name, "", true)
                                                    .on_hover_text(profile.endpoint());
                                                if resp.middle_clicked() {
                                                    open_ftp_tab = Some((profile.clone(), None));
                                                } else if resp.clicked() {
                                                    open_ftp = Some((profile.clone(), None));
                                                }
                                                for path in &profile.bookmarks {
                                                    let label = format!("  {}", remote_bookmark_label(path));
                                                    let bm = icons::menu_item(ui, Icon::Bookmark, &label, "", true)
                                                        .on_hover_text(path);
                                                    if bm.middle_clicked() {
                                                        open_ftp_tab = Some((profile.clone(), Some(path.clone())));
                                                    } else if bm.clicked() {
                                                        open_ftp = Some((profile.clone(), Some(path.clone())));
                                                    }
                                                }
                                            });
                                        }
                                    }
                                }
                            });
                    });
                });
            });

        if let Some(popup) = self.sidebar_hover_popup.as_mut() {
            popup.popup_rect = area.response.rect;
        }
        if let Some(path) = remove_favorite {
            self.update_favorite(&path, false);
            ctx.request_repaint();
        }
        if let Some(bookmark) = remove_web {
            self.toggle_web_bookmark(bookmark);
            ctx.request_repaint();
        }
        if add_ftp {
            self.sidebar_hover_popup = None;
            self.ftp_editor = Some(ftp::Editor::new(None));
            ctx.request_repaint();
        } else if let Some((profile, path)) = open_ftp_tab {
            self.sidebar_hover_popup = None;
            self.open_ftp_in_new_tab(profile, path, ctx);
            ctx.request_repaint();
        } else if let Some((profile, path)) = open_ftp {
            self.sidebar_hover_popup = None;
            self.connect_ftp_path(profile, path, ctx);
            ctx.request_repaint();
        } else if let Some(new_tab) = open_computer {
            self.sidebar_hover_popup = None;
            self.visit_computer(new_tab);
            ctx.request_repaint();
        } else if let Some(path) = open_tab {
            self.sidebar_hover_popup = None;
            self.add_tab(Some(path));
            ctx.request_repaint();
        } else if let Some(path) = open_local {
            self.sidebar_hover_popup = None;
            self.visit_local(path);
            ctx.request_repaint();
        } else if let Some(url) = open_web_tab {
            self.sidebar_hover_popup = None;
            self.open_web_bookmark(url, true);
            ctx.request_repaint();
        } else if let Some(url) = open_web {
            self.sidebar_hover_popup = None;
            self.open_web_bookmark(url, false);
            ctx.request_repaint();
        }
    }

    fn finish_drag_reorder(&mut self, ctx: &egui::Context) {
        if self.drag_reorder.is_none() || ctx.input(|input| input.pointer.primary_down()) {
            return;
        }
        match self.drag_reorder.take() {
            Some(DragReorder::Favorite { moved: true, .. }) => {
                if let Some(directory) = &self.settings {
                    match favorites::save(&directory.join("favorites.json"), &self.favorites) {
                        Ok(paths) => {
                            self.favorites = paths;
                            self.settings_error = None;
                        }
                        Err(error) => {
                            self.settings_error = Some(trf("could_not_save_the_favorites_order", &[("error", format!("{}", error))]));
                        }
                    }
                }
            }
            Some(DragReorder::FtpServer { moved: true, .. }) => {
                if let Some(directory) = &self.settings {
                    let ordered: Vec<String> = self.ftp_servers.iter().map(|p| p.name.clone()).collect();
                    match ftp::reorder(directory, &ordered) {
                        Ok(servers) => {
                            self.ftp_servers = servers;
                            self.settings_error = None;
                        }
                        Err(error) => {
                            self.settings_error = Some(trf("could_not_save_the_ftp_server_order", &[("error", format!("{}", error))]));
                        }
                    }
                }
            }
            Some(DragReorder::FtpBookmark { server, moved: true, .. }) => {
                if let Some(directory) = &self.settings
                    && let Some(ordered) = self
                        .ftp_servers
                        .iter()
                        .find(|p| p.name == server)
                        .map(|p| p.bookmarks.clone())
                {
                    match ftp::reorder_bookmarks(directory, &server, &ordered) {
                        Ok(servers) => {
                            if let Some(updated) = servers.iter().find(|p| p.name == server).cloned() {
                                for tab in &mut self.tabs {
                                    if let Some(remote) = &mut tab.remote
                                        && remote.profile.name == server
                                    {
                                        remote.sync_profile(updated.clone());
                                    }
                                }
                            }
                            self.ftp_servers = servers;
                            self.settings_error = None;
                        }
                        Err(error) => {
                            self.settings_error = Some(trf("could_not_save_the_ftp_bookmark_order", &[("error", format!("{}", error))]));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn file_command(&mut self, ctx: &egui::Context, command: Command) {
        let busy = self.operation.is_some()
            || self.archive_op.is_some()
            || self.file_prompt.is_some()
            || self.color_dialog.is_some()
            || self.extract_dialog.is_some()
            || self.compress_dialog.is_some()
            || self.archive_password_dialog.is_some();
        if let Command::OpenFtpInWeb { path, directory } = command {
            let pane = self.tabs[self.active].active_pane();
            if !busy && let Some(remote) = &pane.remote {
                let profile = remote.profile.clone();
                self.open_ftp_web(&profile, &path, directory);
                ctx.request_repaint();
            }
            return;
        }
        let tab = self.tabs[self.active].active_pane_mut();
        if let Some(remote) = &mut tab.remote {
            if !busy { remote.transfer_command(self.window.get(), ctx, command); }
            return;
        }
        if tab.archive.is_some() {
            return;
        }
        let path = tab.browser.path().map(Path::to_path_buf);
        let sole_index = tab.single_selection();
        let selected = sole_index.and_then(|index| tab.browser.entries().get(index));
        match command {
            Command::Open => {
                if let Some(index) = sole_index {
                    tab.open_entry(index, ctx);
                }
            }
            Command::OpenWith { handler_name } => {
                if let Some(entry) = selected {
                    let target = entry.path.clone();
                    if let Err(error) = open_with::invoke_handler(&target, &handler_name) {
                        self.operation_notice = Some(trf(
                            "could_not_open_file",
                            &[("0", folder_name(&target)), ("error", error)],
                        ));
                    }
                }
            }
            Command::OpenWithDialog => {
                if let Some(entry) = selected {
                    let target = entry.path.clone();
                    if let Err(error) = open_with::open_with_dialog(&target) {
                        self.operation_notice = Some(trf(
                            "could_not_open_file",
                            &[("0", folder_name(&target)), ("error", error)],
                        ));
                    }
                }
            }
            Command::NewTab => {
                if let Some(entry) = selected {
                    let target = entry.path.clone();
                    if entry.is_dir {
                        self.add_tab(Some(target));
                    } else if shortcuts::is_shortcut(&target) {
                        tab.open_shortcut(target, ShortcutMode::NewTab);
                    } else if archive::is_archive(&target) {
                        self.add_archive_tab(target, ctx);
                    }
                }
            }
            Command::OpenInSplit => {
                if let Some(entry) = selected {
                    let target = entry.path.clone();
                    if entry.is_dir {
                        self.open_in_split(Some(target));
                    } else if shortcuts::is_shortcut(&target) {
                        tab.open_shortcut(target, ShortcutMode::OpenInSplit);
                    } else if archive::is_archive(&target) {
                        self.open_archive_in_split(target, ctx);
                    }
                }
            }
            Command::NewWindow => {
                if let Some(entry) = selected {
                    let target = entry.path.clone();
                    if entry.is_dir {
                        self.open_new_window(Some(target));
                    } else if shortcuts::is_shortcut(&target) {
                        tab.open_shortcut(target, ShortcutMode::NewWindow);
                    }
                }
            }
            Command::OpenPathInNewTab(target) => {
                if target.is_dir() {
                    self.add_tab(Some(target));
                } else if shortcuts::is_shortcut(&target) {
                    tab.open_shortcut(target, ShortcutMode::NewTab);
                } else if archive::is_archive(&target) {
                    self.add_archive_tab(target, ctx);
                }
            }
            Command::ExtractHere if !busy => {
                if let Some(entry) = selected.filter(|e| !e.is_dir && archive::is_archive(&e.path)) {
                    let archive_path = entry.path.clone();
                    if let Some(dest) = archive_path.parent().map(Path::to_path_buf) {
                        self.start_archive_op(archive::ArchiveJobKind::Extract {
                            archive: archive_path,
                            dest,
                            selected: None,
                            password: None,
                        });
                    }
                }
            }
            Command::ExtractToSubfolder if !busy => {
                if let Some(entry) = selected.filter(|e| !e.is_dir && archive::is_archive(&e.path)) {
                    let archive_path = entry.path.clone();
                    if let Some(parent) = archive_path.parent() {
                        let stem = archive_path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Archive");
                        self.start_archive_op(archive::ArchiveJobKind::Extract {
                            archive: archive_path.clone(),
                            dest: parent.join(stem),
                            selected: None,
                            password: None,
                        });
                    }
                }
            }
            Command::ExtractToFolder if !busy => {
                if let Some(entry) = selected.filter(|e| !e.is_dir && archive::is_archive(&e.path)) {
                    self.extract_dialog = Some(archive::ExtractDialog::new(
                        entry.path.clone(),
                        None,
                        true,
                        None,
                    ));
                }
            }
            Command::CompressToZip if !busy => {
                let paths = tab.selected_paths();
                if let (Some(folder), false) = (path, paths.is_empty()) {
                    self.compress_dialog = Some(archive::CompressDialog::new(folder, paths));
                }
            }
            Command::Copy { cut } => {
                let paths = tab.selected_paths();
                if !paths.is_empty() {
                    self.operation_notice = Some(match file_ops::copy(self.window.get(), &paths, cut) {
                        Ok(()) if cut => trf("items_cut_for_move", &[("0", format!("{}", paths.len()))]),
                        Ok(()) => trf("copied_items", &[("0", format!("{}", paths.len()))]),
                        Err(error) => trf("could_not_write_to_the_clipboard", &[("error", format!("{}", error))]),
                    });
                }
            }
            Command::CopyPath => {
                let paths = tab.selected_paths().iter()
                    .map(|path| path.display().to_string()).collect::<Vec<_>>();
                if !paths.is_empty() {
                    ctx.copy_text(paths.join("\r\n"));
                    self.operation_notice = Some(tr("path_copied_to_the_clipboard").into());
                }
            }
            Command::Properties => {
                let path = selected.map(|entry| entry.path.clone());
                if let Some(path) = path {
                    self.open_properties(ctx, path);
                }
            }
            Command::FolderColor if !busy => {
                if let Some(entry) = selected.filter(|entry| entry.is_dir) {
                    self.color_dialog = Some(ColorDialog::new(entry.path.clone(), self.folder_colors.get(&entry.path)));
                }
            }
            Command::Paste { inside } | Command::PasteShortcut { inside } if !busy => {
                let folder = if inside {
                    selected.filter(|entry| entry.is_dir).map(|entry| entry.path.clone())
                } else {
                    path
                };
                if let Some(folder) = folder {
                    let shortcut = matches!(command, Command::PasteShortcut { .. });
                    let job = if !shortcut && file_ops::can_paste_remote() {
                        file_ops::remote_copy(self.window.get()).and_then(|source| self.ftp_download_job(source, folder))
                    } else { file_ops::paste(self.window.get(), folder, shortcut) };
                    match job {
                        Ok(job) => self.start_operation(job),
                        Err(error) => self.operation_notice = Some(trf("could_not_paste", &[("error", format!("{}", error))])),
                    }
                }
            }
            Command::PasteImage { inside } if !busy => {
                let folder = if inside {
                    selected.filter(|entry| entry.is_dir).map(|entry| entry.path.clone())
                } else {
                    path
                };
                if let Some(folder) = folder {
                    match clipboard_center::read_clipboard_image_png(self.window.get()) {
                        Ok((png, _, _)) => self.save_clipboard_image(ctx, folder, std::sync::Arc::new(png)),
                        Err(error) => {
                            self.operation_notice = Some(trf("could_not_paste", &[("error", error.to_string())]));
                        }
                    }
                }
            }
            Command::PasteText { format, inside } if !busy => {
                let folder = if inside {
                    selected.filter(|entry| entry.is_dir).map(|entry| entry.path.clone())
                } else {
                    path
                };
                if let Some(folder) = folder {
                    match clipboard_center::read_clipboard_text(self.window.get()) {
                        Ok(text) if !text.is_empty() => self.save_clipboard_text(ctx, folder, text, format),
                        Ok(_) => {}
                        Err(error) => {
                            self.operation_notice = Some(trf("could_not_paste", &[("error", error.to_string())]));
                        }
                    }
                }
            }
            Command::New { directory } if !busy => {
                if let Some(folder) = path {
                    self.file_prompt = Some(Prompt::new(PromptKind::New { folder, directory }));
                }
            }
            Command::Rename if !busy => {
                if let Some(index) = sole_index {
                    tab.begin_rename(index, self.display.show_extensions);
                }
            }
            Command::ApplyRename(job) if !busy => self.start_operation(job),
            Command::Delete if !busy => {
                let paths = tab.selected_paths();
                if !paths.is_empty() {
                    self.file_prompt = Some(Prompt::new(PromptKind::Delete(paths)));
                }
            }
            Command::SelectAll => tab.select_all(),
            Command::Refresh => tab.refresh(&mut self.folder_previews),
            Command::Terminal => {
                if let Some(folder) = path
                    && let Err(error) = self.terminal.open(ctx, folder)
                {
                    self.operation_notice = Some(trf("could_not_open_the_terminal", &[("error", format!("{}", error))]));
                }
            }
            Command::Sort(sort) => {
                tab.browser.set_sort(sort);
                tab.update_filter();
                let current_folder = tab
                    .browser
                    .path()
                    .or_else(|| tab.browser.loading())
                    .map(Path::to_path_buf);
                if let Some(folder) = current_folder {
                    let mut sorts = self.folder_sorts.clone();
                    sorts.set(&folder, sort);
                    self.save_folder_sorts(sorts);
                    // Aynı klasörü açık tutan diğer sekmelerdeki sıralamayı da eşzamanlı günceller.
                    for tab in &mut self.tabs {
                        if tab.browser.path().is_some_and(|p| same_path_ci(p, &folder)) {
                            tab.browser.apply_sort_in_memory(sort);
                            tab.update_filter();
                        }
                        if let Some(split) = &mut tab.split
                            && split.secondary.browser.path().is_some_and(|p| same_path_ci(p, &folder))
                        {
                            split.secondary.browser.apply_sort_in_memory(sort);
                            split.secondary.update_filter();
                        }
                    }
                }
            }
            _ => {}
        }
        ctx.request_repaint();
    }

    fn open_properties(&mut self, ctx: &egui::Context, path: PathBuf) {
        match properties::Properties::load(path) {
            Ok(properties) => {
                if self.properties.is_some() {
                    ctx.send_viewport_cmd_to(properties::viewport_id(), egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd_to(properties::viewport_id(), egui::ViewportCommand::Focus);
                }
                self.properties = Some(properties);
                ctx.request_repaint();
            }
            Err(error) => {
                self.operation_notice = Some(trf("could_not_open_properties", &[("error", error.to_string())]));
            }
        }
    }

    fn show_properties(&mut self, ctx: &egui::Context) {
        let Some(properties) = &mut self.properties else { return };
        match properties.show(ctx, self.display.light_theme, self.window.get()) {
            properties::Outcome::Open => {}
            properties::Outcome::Closed => self.properties = None,
            properties::Outcome::Changed(folder) => {
                self.folder_previews.invalidate(&folder, false);
                for tab in &mut self.tabs {
                    tab.refresh_changed_all(std::slice::from_ref(&folder));
                }
                ctx.request_repaint();
            }
        }
    }

    // Panodaki görseli hedef klasöre kaydeder; aynı isimde dosya varsa çakışma uyarı modalı açar.
    fn save_clipboard_image(&mut self, ctx: &egui::Context, folder: PathBuf, png: std::sync::Arc<Vec<u8>>) {
        match clipboard_center::save_image_or_conflict(folder.clone(), png) {
            Ok(Ok(file_name)) => {
                self.refresh_folder_across_tabs(&folder);
                self.operation_notice = Some(trf("clipboard_saved_file", &[("name", file_name)]));
                ctx.request_repaint();
            }
            Ok(Err(dialog)) => {
                self.paste_dialog = Some(dialog);
                ctx.request_repaint();
            }
            Err(error) => {
                self.operation_notice = Some(trf("could_not_paste", &[("error", error)]));
            }
        }
    }

    // Panodaki metni hedef klasöre kaydeder; biçim seçilmemişse veya çakışma varsa kaydetme modalı açar.
    fn save_clipboard_text(
        &mut self,
        ctx: &egui::Context,
        folder: PathBuf,
        text: String,
        format: Option<clipboard_center::TextExportFormat>,
    ) {
        match clipboard_center::save_text_or_prompt(folder.clone(), text, format) {
            Ok(Ok(file_name)) => {
                self.refresh_folder_across_tabs(&folder);
                self.operation_notice = Some(trf("clipboard_saved_file", &[("name", file_name)]));
                ctx.request_repaint();
            }
            Ok(Err(dialog)) => {
                self.paste_dialog = Some(dialog);
                ctx.request_repaint();
            }
            Err(error) => {
                self.operation_notice = Some(trf("could_not_paste", &[("error", error)]));
            }
        }
    }

    fn refresh_folder_across_tabs(&mut self, folder: &Path) {
        let changed = [folder.to_path_buf()];
        self.folder_previews.invalidate(folder, false);
        for tab in &mut self.tabs {
            tab.refresh_changed_all(&changed);
        }
    }

    fn start_operation(&mut self, job: file_ops::Job) {
        if self.operation.is_some() {
            return;
        }
        self.completed_transfer = None;
        self.operation_notice = None;
        match file_ops::Pending::start(self.window.get(), job) {
            Ok(operation) => self.operation = Some(operation),
            Err(error) => self.operation_notice = Some(trf("could_not_start_the_file_operation", &[("error", format!("{}", error))])),
        }
    }

    // Arka plan arşiv çıkarma veya ZIP oluşturma görevini başlatır.
    fn start_archive_op(&mut self, kind: archive::ArchiveJobKind) {
        self.operation_notice = None;
        self.archive_op = Some(archive::PendingArchiveOp::start(kind));
    }

    // Arka plan arşiv görevinin tamamlanmasını veya parola isteğini yoklar.
    fn poll_archive_op(&mut self) {
        let Some(poll) = self.archive_op.as_ref().map(archive::PendingArchiveOp::poll) else {
            return;
        };
        match poll {
            archive::PendingPoll::Running => {}
            archive::PendingPoll::Done(done) => {
                let op = self.archive_op.take().expect("archive_op mevcut");
                let folder = match &done {
                    archive::ArchiveOpDone::Extracted { dest, .. } => dest.clone(),
                    archive::ArchiveOpDone::Compressed { output_zip, .. } => output_zip
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| PathBuf::from(".")),
                };
                let folders = vec![folder.clone()];
                self.folder_previews.invalidate(&folder, false);
                for tab in &mut self.tabs {
                    tab.refresh_changed_all(&folders);
                }
                self.operation_notice = Some(trf("completed", &[("0", op.label)]));
            }
            archive::PendingPoll::NeedPassword {
                archive,
                dest,
                selected,
                invalid_previous,
            } => {
                self.archive_op = None;
                self.archive_password_dialog = Some(archive::PasswordDialog::new(
                    archive,
                    dest,
                    selected,
                    invalid_previous,
                ));
            }
            archive::PendingPoll::Error(error) => {
                let op = self.archive_op.take().expect("archive_op mevcut");
                self.operation_notice = Some(trf(
                    "could_not_complete",
                    &[("0", op.label), ("error", error)],
                ));
            }
        }
    }

    fn poll_operation(&mut self) {
        if let Some(result) = self.operation.as_ref().and_then(file_ops::Pending::poll)
            && let Some(operation) = self.operation.take()
        {
            for folder in &operation.folders {
                self.folder_previews.invalidate(folder, false);
            }
            for tab in &mut self.tabs {
                tab.refresh_changed_all(&operation.folders);
            }
            self.operation_notice = Some(match result {
                Ok(true) => {
                    if let Some(transfer) = operation.transfer {
                        transfer.complete();
                        self.completed_transfer = Some(transfer);
                    }
                    if let Some(sequence) = operation.sequence {
                        file_ops::clear_cut(self.window.get(), sequence);
                    }
                    if let Some((from, to)) = operation.renamed_path {
                        if let Some(colors) = self.folder_colors.after_rename(&from, &to) {
                            self.save_folder_colors(colors);
                        }
                        if let Some(sorts) = self.folder_sorts.after_rename(&from, &to) {
                            self.save_folder_sorts(sorts);
                        }
                    }
                    trf("completed", &[("0", format!("{}", operation.label))])
                }
                Ok(false) => trf("stopped_before_completion", &[("0", format!("{}", operation.label))]),
                Err(error) => trf("could_not_complete", &[("0", format!("{}", operation.label)), ("error", format!("{}", error))]),
            });
        }
    }

    fn save_folder_colors(&mut self, colors: FolderColors) {
        if let Some(directory) = &self.settings && let Err(error) = colors.save(directory) {
            self.settings_error = Some(trf("could_not_save_the_folder_color", &[("error", format!("{}", error))]));
        } else {
            self.folder_colors = colors;
        }
    }

    // Klasör bazlı sıralama ayarlarını diske kaydeder.
    fn save_folder_sorts(&mut self, sorts: FolderSorts) {
        if let Some(directory) = &self.settings && let Err(error) = sorts.save(directory) {
            self.settings_error = Some(trf("could_not_save_folder_sorts", &[("error", format!("{}", error))]));
        } else {
            self.folder_sorts = sorts;
        }
    }
}

impl Tab {
    fn new(id: u64, start: Option<PathBuf>, show_hidden: bool) -> Self {
        let mut browser = Browser::default();
        if let Some(start) = start {
            browser.visit(start);
        }
        Self {
            id,
            remote: None,
            web: None,
            archive: None,
            browser,
            drives: computer::List::default(),
            address: AddressBar::default(),
            query: String::new(),
            filtered: None,
            show_hidden,
            selected: BTreeSet::new(),
            selection_anchor: None,
            type_ahead: type_ahead::Prefix::default(),
            reveal_selection: false,
            item_context: false,
            context_popup: glass::ContextPopup::default(),
            reset_scroll: true,
            message: None,
            shortcut: None,
            pending_rename: None,
            rename: None,
            selection_box: None,
            dragging_column: None,
            view: None,
            icon_size: None,
            picker: false,
            split: None,
        }
    }

    fn new_picker(id: u64, show_hidden: bool) -> Self {
        let mut tab = Self::new(id, None, show_hidden);
        tab.picker = true;
        tab
    }

    fn is_computer(&self) -> bool {
        !self.picker && self.web.is_none() && self.remote.is_none() && self.archive.is_none()
            && self.browser.is_computer()
    }

    fn pane_icon(&self) -> Icon {
        if self.picker { Icon::Grid }
        else if self.web.is_some() { Icon::Link }
        else if self.remote.is_some() { Icon::Server }
        else if self.archive.is_some() { Icon::Archive }
        else if self.is_computer() { Icon::Computer }
        else { Icon::Folder }
    }

    fn title(&self) -> String {
        if self.picker {
            return tr("choose_pane_content").into();
        }
        if let Some(web) = &self.web { return web.title().into(); }
        if let Some(remote) = &self.remote { return remote.title(); }
        if let Some(archive) = &self.archive { return archive.title(); }
        if self.is_computer() && self.browser.loading().is_none() {
            return tr("this_pc").into();
        }
        self.browser.path().or_else(|| self.browser.loading()).map(folder_name)
            .unwrap_or_else(|| tr("new_tab").into())
    }

    fn tab_bar_title(&self) -> String {
        if let Some(split) = &self.split {
            format!("{} | {}", self.title(), split.secondary.title())
        } else {
            self.title()
        }
    }

    fn pane_tooltip(&self) -> String {
        if self.picker {
            return tr("choose_a_tab_or_location_to_open").into();
        }
        if let Some(web) = &self.web { return web.tooltip().into(); }
        if let Some(remote) = &self.remote {
            remote.tooltip()
        } else if let Some(archive) = &self.archive {
            archive.tooltip()
        } else {
            self.browser
                .path()
                .or_else(|| self.browser.loading())
                .map_or_else(|| self.title(), |path| path.display().to_string())
        }
    }

    fn tab_bar_tooltip(&self) -> String {
        if let Some(split) = &self.split {
            format!("{}\n{}", self.pane_tooltip(), split.secondary.pane_tooltip())
        } else {
            self.pane_tooltip()
        }
    }

    fn effective_view(&self, default_view: View) -> View {
        self.view.unwrap_or(default_view)
    }

    fn effective_icon_size(&self, default_size: u16) -> u16 {
        self.icon_size.unwrap_or(default_size)
    }

    fn active_pane(&self) -> &Tab {
        match &self.split {
            Some(split) if split.active == ActivePane::Secondary => &split.secondary,
            _ => self,
        }
    }

    fn active_pane_mut(&mut self) -> &mut Tab {
        if self
            .split
            .as_ref()
            .is_some_and(|split| split.active == ActivePane::Secondary)
        {
            &mut self.split.as_mut().unwrap().secondary
        } else {
            self
        }
    }

    fn open_split_with(&mut self, secondary: Tab) {
        self.split = Some(SplitState {
            secondary: Box::new(secondary),
            direction: SplitDirection::Horizontal,
            ratio: 0.5,
            active: ActivePane::Secondary,
            last_rects: None,
        });
    }

    fn swap_split_panes(&mut self) {
        if let Some(mut split) = self.split.take() {
            swap_tab_contents(self, &mut split.secondary);
            split.active = match split.active {
                ActivePane::Primary => ActivePane::Secondary,
                ActivePane::Secondary => ActivePane::Primary,
            };
            self.split = Some(split);
        }
    }

    fn close_pane(&mut self, pane: ActivePane) -> bool {
        let Some(mut split) = self.split.take() else {
            return false;
        };
        if pane == ActivePane::Primary {
            swap_tab_contents(self, &mut split.secondary);
        }
        true
    }

    fn detach_split(&mut self) -> Option<Tab> {
        self.split.take().map(|split| *split.secondary)
    }

    fn refresh_changed_all(&mut self, folders: &[PathBuf]) {
        self.browser.refresh_changed(folders);
        if let Some(split) = &mut self.split {
            split.secondary.browser.refresh_changed(folders);
        }
    }

    fn set_show_hidden_all(&mut self, show_hidden: bool) {
        if self.show_hidden != show_hidden {
            self.show_hidden = show_hidden;
            self.update_filter();
        }
        if let Some(split) = &mut self.split
            && split.secondary.show_hidden != show_hidden
        {
            split.secondary.show_hidden = show_hidden;
            split.secondary.update_filter();
        }
    }

    fn reset_scroll_all(&mut self) {
        self.reset_scroll = true;
        if let Some(remote) = &mut self.remote {
            remote.reset_scroll();
        }
        if let Some(archive) = &mut self.archive {
            archive.reset_scroll();
        }
        if let Some(split) = &mut self.split {
            split.secondary.reset_scroll = true;
            if let Some(remote) = &mut split.secondary.remote {
                remote.reset_scroll();
            }
            if let Some(archive) = &mut split.secondary.archive {
                archive.reset_scroll();
            }
        }
    }

    fn sync_ftp_profile_all(&mut self, updated: &ftp::Profile) {
        if let Some(remote) = &mut self.remote
            && remote.profile.name == updated.name
        {
            remote.sync_profile(updated.clone());
        }
        if let Some(split) = &mut self.split
            && let Some(remote) = &mut split.secondary.remote
            && remote.profile.name == updated.name
        {
            remote.sync_profile(updated.clone());
        }
    }

    fn is_busy_all(&self) -> bool {
        let primary_busy = self.browser.loading().is_some()
            || self.shortcut.is_some()
            || self.remote.as_ref().is_some_and(ftp::RemoteTab::is_busy)
            || self.archive.as_ref().is_some_and(archive::ArchiveTab::is_busy);
        let secondary_busy = self.split.as_ref().is_some_and(|split| {
            split.secondary.browser.loading().is_some()
                || split.secondary.shortcut.is_some()
                || split.secondary.remote.as_ref().is_some_and(ftp::RemoteTab::is_busy)
                || split.secondary.archive.as_ref().is_some_and(archive::ArchiveTab::is_busy)
        });
        primary_busy || secondary_busy
    }

    fn cancel_inactive_all(&mut self) {
        self.address.cancel();
        self.cancel_rename();
        self.context_popup.close();
        self.selection_box = None;
        if let Some(remote) = &mut self.remote {
            remote.cancel_address();
        }
        if let Some(archive) = &mut self.archive {
            archive.cancel_address();
        }
        if let Some(split) = &mut self.split {
            split.secondary.cancel_inactive_all();
        }
    }

    fn has_prompt_all(&self) -> bool {
        self.remote.as_ref().is_some_and(ftp::RemoteTab::has_prompt)
            || self.archive.as_ref().is_some_and(archive::ArchiveTab::has_prompt)
            || self
                .split
                .as_ref()
                .is_some_and(|split| {
                    split.secondary.remote.as_ref().is_some_and(ftp::RemoteTab::has_prompt)
                        || split.secondary.archive.as_ref().is_some_and(archive::ArchiveTab::has_prompt)
                })
    }

    fn show_archive_modals_all(&mut self, ctx: &egui::Context) {
        if let Some(archive) = &mut self.archive {
            archive.show_modals(ctx);
        }
        if let Some(split) = &mut self.split
            && let Some(archive) = &mut split.secondary.archive
        {
            archive.show_modals(ctx);
        }
    }

    fn take_archive_extract_all(&mut self) -> Option<archive::ArchiveExtractRequest> {
        self.archive
            .as_mut()
            .and_then(archive::ArchiveTab::take_extract_request)
            .or_else(|| {
                self.split.as_mut().and_then(|split| {
                    split
                        .secondary
                        .archive
                        .as_mut()
                        .and_then(archive::ArchiveTab::take_extract_request)
                })
            })
    }

    fn take_bookmark_toggle_all(&mut self) -> Option<(String, String)> {
        self.remote
            .as_mut()
            .and_then(ftp::RemoteTab::take_bookmark_toggle)
            .or_else(|| {
                self.split
                    .as_mut()
                    .and_then(|split| split.secondary.remote.as_mut().and_then(ftp::RemoteTab::take_bookmark_toggle))
            })
    }

    #[cfg(test)]
    fn poll(&mut self) {
        let mut ignored = Vec::new();
        self.poll_one(&mut ignored, &FolderSorts::default());
    }

    fn poll_all(&mut self, folder_sorts: &FolderSorts) -> Vec<PendingShortcutAction> {
        let mut actions = Vec::new();
        self.poll_one(&mut actions, folder_sorts);
        if let Some(split) = &mut self.split {
            split.secondary.poll_one(&mut actions, folder_sorts);
        }
        actions
    }

    fn poll_one(&mut self, actions: &mut Vec<PendingShortcutAction>, folder_sorts: &FolderSorts) {
        if let Some(remote) = &mut self.remote { remote.poll(); return; }
        if let Some(archive) = &mut self.archive {
            archive.poll(|extracted| {
                let _ = open_file(extracted);
            });
            if let Some(parent) = archive.take_exit() {
                self.archive = None;
                self.visit(parent);
            }
            return;
        }
        if self.browser.poll() {
            if let Some(path) = self.browser.path().map(Path::to_path_buf) {
                self.address.set_path(&path);
                // Açılan klasöre ait kayıtlı sıralama ayarı varsa anında uygulanır.
                let expected = folder_sorts.effective(&path);
                self.browser.apply_sort_in_memory(expected);
            } else if self.browser.is_computer() {
                self.address.set_computer();
            }
            self.update_filter();
            self.message = None;
        }
        if let Some(result) = self.shortcut.as_ref().and_then(|(shortcut, _)| shortcut.poll())
            && let Some((shortcut, mode)) = self.shortcut.take()
        {
            match result {
                Ok(Some(path)) => match mode {
                    ShortcutMode::CurrentPane => self.visit(path),
                    ShortcutMode::NewTab => actions.push(PendingShortcutAction::NewTab(path)),
                    ShortcutMode::OpenInSplit => actions.push(PendingShortcutAction::OpenInSplit(path)),
                    ShortcutMode::NewWindow => actions.push(PendingShortcutAction::NewWindow(path)),
                },
                Ok(None) => {
                    if mode == ShortcutMode::CurrentPane {
                        self.launch_file(&shortcut.path);
                    } else {
                        self.message = Some(tr("this_shortcut_does_not_point_to_a_folder").into());
                    }
                }
                Err(error) => self.message = Some(trf("could_not_open_shortcut", &[("0", format!("{}", folder_name(&shortcut.path))), ("error", format!("{}", error))])),
            }
        }
    }

    fn update_filter(&mut self) {
        self.type_ahead.clear();
        self.reveal_selection = false;
        let query = self.query.trim().to_lowercase();
        self.filtered = (!query.is_empty() ||
            (!self.show_hidden && self.browser.entries().iter().any(|entry| entry.is_hidden)))
            .then(|| self.browser.entries().iter().enumerate()
                .filter(|(_, entry)| (self.show_hidden || !entry.is_hidden) && entry.matches(&query))
                .map(|(index, _)| index).collect());
        self.selected.clear();
        self.selection_anchor = None;
        self.item_context = false;
        self.context_popup.close();
        self.reset_scroll = true;
        self.selection_box = None;
        self.cancel_rename();
    }

    fn cancel_rename(&mut self) {
        self.pending_rename = None;
        if self.rename.take().is_some() {
            self.message = None;
        }
    }

    fn begin_rename(&mut self, index: usize, show_extensions: bool) {
        self.pending_rename = None;
        if self.browser.loading().is_none() && let Some(entry) = self.browser.entries().get(index) {
            self.message = None;
            self.rename = Some(InlineRename::new(index, entry, show_extensions));
        }
    }

    fn schedule_rename(&mut self, index: usize, ctx: &egui::Context) {
        let delay = ctx.options(|options| options.input_options.max_double_click_delay);
        let now = ctx.input(|input| input.time);
        self.pending_rename = Some((index, now + delay));
        ctx.request_repaint_after(Duration::from_secs_f64(delay));
    }

    fn poll_rename_click(&mut self, ctx: &egui::Context, show_extensions: bool) {
        if let Some((index, deadline)) = self.pending_rename {
            let (now, held) = ctx.input(|input| (input.time, input.pointer.primary_down()));
            if self.single_selection() != Some(index) {
                self.pending_rename = None;
            } else if now < deadline {
                ctx.request_repaint_after(Duration::from_secs_f64(deadline - now));
            } else if !held {
                self.begin_rename(index, show_extensions);
                ctx.request_repaint();
            }
        }
    }

    fn visible_count(&self) -> usize {
        self.filtered.as_ref().map_or(self.browser.entries().len(), Vec::len)
    }

    fn entry_index(&self, visible: usize) -> usize {
        self.filtered.as_ref().map_or(visible, |filtered| filtered[visible])
    }

    fn single_selection(&self) -> Option<usize> {
        (self.selected.len() == 1).then(|| self.selected.first().copied()).flatten()
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected.iter().filter_map(|&index| self.browser.entries().get(index))
            .map(|entry| entry.path.clone()).collect()
    }

    fn select_all(&mut self) {
        self.cancel_rename();
        self.selected = (0..self.visible_count()).map(|visible| self.entry_index(visible)).collect();
        self.selection_anchor = self.selected.first().copied();
    }

    fn select(&mut self, index: usize, modifiers: egui::Modifiers) {
        self.cancel_rename();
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

    fn visible_position(&self, index: usize) -> Option<usize> {
        self.filtered.as_ref().map_or(Some(index), |indices| indices.binary_search(&index).ok())
    }

    fn folder_keyboard(&mut self, ctx: &egui::Context) -> Option<Command> {
        let blocked = self.web.is_some() || self.remote.is_some() || self.archive.is_some()
            || self.picker || self.is_computer() || self.browser.loading().is_some() || self.rename.is_some()
            || self.address.is_editing() || self.selection_box.is_some() || self.context_popup.is_open()
            || ctx.memory(|memory| memory.has_focus(self.filter_id()) || memory.any_popup_open())
            || ctx.output(|output| output.ime.is_some());
        if blocked {
            self.type_ahead.clear();
            return None;
        }
        let count = self.visible_count();
        let selected = self.single_selection().and_then(|index| self.visible_position(index));
        let (time, text, reset) = ctx.input(|input| {
            let reset = input.pointer.any_pressed() || input.key_pressed(Key::Escape)
                || input.modifiers.ctrl || input.modifiers.alt || input.modifiers.mac_cmd;
            let text = if reset { String::new() } else {
                input.events.iter().filter_map(|event| match event {
                    egui::Event::Text(text) => Some(text.as_str()),
                    egui::Event::Ime(egui::ImeEvent::Commit(text)) => Some(text.as_str()),
                    _ => None,
                }).collect()
            };
            (input.time, text, reset)
        });
        if reset {
            self.type_ahead.clear();
        }
        let entries = self.browser.entries();
        let filtered = self.filtered.as_deref();
        if let Some(position) = self.type_ahead.find(&text, time, count, selected, |position, prefix| {
            let index = filtered.map_or(position, |indices| indices[position]);
            entries[index].starts_with(prefix)
        }) {
            self.select(self.entry_index(position), egui::Modifiers::NONE);
            self.reveal_selection = true;
            ctx.request_repaint();
        }
        if self.single_selection().is_some()
            && !ctx.wants_keyboard_input()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Enter))
        {
            return Some(Command::Open);
        }
        None
    }

    fn filter_id(&self) -> Id {
        Id::new(("file-filter", self.id))
    }

    fn file_shortcut(&self, ctx: &egui::Context, paste: bool) -> Option<Command> {
        if self.web.is_some() || self.archive.is_some() || self.is_computer() { return None; }
        if let Some(remote) = &self.remote { return remote.transfer_shortcut(ctx, self.id, paste); }
        if self.rename.is_some()
            || self.address.is_editing()
            || ctx.memory(|memory| memory.has_focus(self.filter_id()))
        {
            return None;
        }
        if paste && !ctx.wants_keyboard_input() {
            if file_ops::can_paste() || file_ops::can_paste_remote() {
                return Some(Command::Paste { inside: false });
            }
            if clipboard_center::can_paste_image() {
                return Some(Command::PasteImage { inside: false });
            }
            if clipboard_center::can_paste_text() {
                // Açılacak metin kaydetme modalındaki dosya adı kutusuna panodaki metnin yapışmasını önler.
                ctx.input_mut(|input| input.events.retain(|e| !matches!(e, egui::Event::Paste(_))));
                return Some(Command::PasteText { format: None, inside: false });
            }
        }
        ctx.input_mut(|input| {
            let command = input.events.iter().find_map(|event| match event {
                egui::Event::Copy => Some(Command::Copy { cut: false }),
                egui::Event::Cut => Some(Command::Copy { cut: true }),
                _ => None,
            });
            command.or_else(|| {
                if input.consume_key(egui::Modifiers::CTRL, Key::A) {
                    Some(Command::SelectAll)
                } else if input.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, Key::N) {
                    Some(Command::New { directory: true })
                } else if input.consume_key(egui::Modifiers::NONE, Key::F2) {
                    Some(Command::Rename)
                } else if input.consume_key(egui::Modifiers::NONE, Key::Delete) {
                    Some(Command::Delete)
                } else {
                    None
                }
            })
        })
    }

    fn visit_computer(&mut self) {
        self.web = None;
        self.remote = None;
        self.archive = None;
        self.picker = false;
        self.address.cancel();
        self.address.set_computer();
        self.shortcut = None;
        self.message = None;
        self.query.clear();
        self.browser.visit_computer();
        self.drives.refresh();
        self.update_filter();
    }

    fn visit(&mut self, path: PathBuf) {
        self.web = None;
        self.archive = None;
        self.picker = false;
        self.cancel_rename();
        self.address.cancel();
        self.shortcut = None;
        self.message = None;
        self.browser.visit(path);
    }

    // Seçilen arşivi mevcut bölmede klasör gibi açar.
    fn open_archive(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.web = None;
        self.remote = None;
        self.picker = false;
        self.cancel_rename();
        self.address.cancel();
        self.shortcut = None;
        self.message = None;
        self.archive = Some(archive::ArchiveTab::new(path, ctx));
    }

    fn open_shortcut(&mut self, path: PathBuf, mode: ShortcutMode) {
        self.cancel_rename();
        self.shortcut = None;
        self.message = None;
        match PendingShortcut::start(path) {
            Ok(shortcut) => self.shortcut = Some((shortcut, mode)),
            Err(error) => self.message = Some(trf("could_not_start_reading_the_shortcut", &[("error", format!("{}", error))])),
        }
    }

    fn open_entry(&mut self, index: usize, ctx: &egui::Context) {
        let Some(entry) = self.browser.entries().get(index) else {
            return;
        };
        let path = entry.path.clone();
        let is_dir = entry.is_dir;
        self.cancel_rename();
        self.shortcut = None;
        self.message = None;
        if is_dir {
            self.visit(path);
        } else if shortcuts::is_shortcut(&path) {
            self.open_shortcut(path, ShortcutMode::CurrentPane);
        } else if archive::is_archive(&path) {
            self.open_archive(path, ctx);
        } else {
            self.launch_file(&path);
        }
    }

    fn launch_file(&mut self, path: &Path) {
        if let Err(error) = open_file(path) {
            self.message = Some(trf("could_not_open_file", &[("0", format!("{}", folder_name(path))), ("error", format!("{}", error))]));
        }
    }

    fn refresh(&mut self, previews: &mut FolderPreviews) {
        if self.is_computer() {
            self.drives.refresh();
            return;
        }
        if let Some(path) = self.browser.path() {
            previews.invalidate(path, true);
        }
        self.browser.refresh();
    }

    fn toolbar(&mut self, ui: &mut Ui, previews: &mut FolderPreviews, busy: bool, favorites: &[PathBuf]) -> Option<BookmarkTarget> {
        if self.picker {
            ui.add_space(web::TOOLBAR_PADDING);
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(tr("choose_a_tab_or_location_to_open_in_this_pane"))
                        .color(theme::muted(ui)),
                );
            });
            ui.add_space(web::TOOLBAR_PADDING);
            return None;
        }
        if let Some(remote) = &mut self.remote {
            return remote
                .toolbar(ui, self.id, busy)
                .map(|(server, path)| BookmarkTarget::Remote { server, path });
        }
        if let Some(archive) = &mut self.archive {
            archive.toolbar(ui, self.id, busy);
            return None;
        }
        ui.add_space(web::TOOLBAR_PADDING);
        let mut bookmark = None;
        ui.horizontal(|ui| {
            let ctx = ui.ctx().clone();
            let key = |key| ctx.input(|input| input.key_pressed(key));
            let alt = ui.input(|input| input.modifiers.alt);
            let can_go_back = self.browser.can_go_back();
            if icons::button(ui, Icon::Back, tr("back"), Some(tr("alt_left_arrow")), can_go_back, false).clicked()
                || (can_go_back && alt && key(Key::ArrowLeft))
            {
                self.cancel_rename();
                self.address.cancel();
                self.shortcut = None;
                self.browser.back();
            }
            let can_go_forward = self.browser.can_go_forward();
            if icons::button(ui, Icon::Forward, tr("forward"), Some(tr("alt_right_arrow")), can_go_forward, false).clicked()
                || (can_go_forward && alt && key(Key::ArrowRight))
            {
                self.cancel_rename();
                self.address.cancel();
                self.shortcut = None;
                self.browser.forward();
            }
            let has_parent = self.browser.can_go_up();
            if icons::button(ui, Icon::Up, tr("up"), Some(tr("alt_up_arrow")), has_parent, false).clicked()
                || (has_parent && alt && key(Key::ArrowUp))
            {
                self.cancel_rename();
                self.address.cancel();
                self.shortcut = None;
                self.browser.up();
            }
            if icons::button(ui, Icon::Refresh, tr("refresh"), Some("F5"), true, false).clicked()
                || key(Key::F5)
            {
                self.cancel_rename();
                self.address.cancel();
                self.shortcut = None;
                self.refresh(previews);
            }
            if self.is_computer() && !self.address.is_computer() {
                self.address.set_computer();
                ui.ctx().request_repaint();
            }
            let directory = self.browser.path();
            let saved = directory.is_some_and(|path| favorites.iter().any(|favorite| favorite == path));
            let (icon, tip) = if saved { (Icon::BookmarkSaved, tr("remove_from_quick_access")) }
                else { (Icon::Bookmark, tr("add_to_quick_access")) };
            if icons::button(ui, icon, tip, None, directory.is_some(), false).clicked() {
                bookmark = directory.map(Path::to_path_buf);
            }
            let available = ui.available_width();
            let search_width = (available * 0.30).clamp(165.0, 280.0);
            let address_width = if self.is_computer() {
                available.max(1.0)
            } else {
                (available - search_width - ui.spacing().item_spacing.x).max(1.0)
            };
            let (_, address_rect) = ui.allocate_space(vec2(address_width, web::ADDRESS_HEIGHT));
            let mut address_ui = ui.new_child(egui::UiBuilder::new()
                .id_salt("toolbar-address").max_rect(address_rect).layout(Layout::left_to_right(Align::Center)));
            address_ui.set_clip_rect(ui.clip_rect().intersect(address_rect));
            match self.address.show(&mut address_ui, self.id, self.browser.loading()) {
                Some(Location::Computer) => self.visit_computer(),
                Some(Location::Folder(path)) => {
                    let path = match self.browser.path() {
                        Some(parent) if !path.is_absolute() => parent.join(path),
                        _ => path,
                    };
                    self.visit(path);
                }
                None => {}
            }
            let filter_id = self.filter_id();
            if !self.is_computer() && search::field(ui, filter_id, &mut self.query, search_width, !busy) {
                self.update_filter();
            }
        });
        ui.add_space(web::TOOLBAR_PADDING);
        bookmark.map(BookmarkTarget::Local)
    }

    fn files(
        &mut self, ui: &mut Ui, view: &mut View, display: &mut DisplayOptions,
        visuals: &mut FileVisuals<'_>, busy: bool, file_drag: &mut Option<FileDrag>,
    ) -> Option<Command> {
        if let Some(web) = &mut self.web {
            web.show(ui);
            return None;
        }
        if let Some(remote) = &mut self.remote {
            return remote.files(ui, self.id, view, display, busy, file_drag);
        }
        if let Some(archive) = &mut self.archive {
            archive.files(ui, self.id, view, display, visuals, busy);
            return None;
        }
        if self.is_computer() {
            if let Some((path, new_tab)) = self.drives.show(ui, view, display, busy || file_drag.is_some()) {
                if new_tab {
                    return Some(Command::OpenPathInNewTab(path));
                }
                self.visit(path);
            }
            return None;
        }
        let mut command = None;
        let previous_display = display.clone();
        let previous_view = *view;
        ui.horizontal(|ui| {
            if !self.query.trim().is_empty() {
                ui.weak(trf("results_2", &[("0", format!("{}", self.visible_count()))]));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                view.picker(ui);
                icons::popup_button(ui, "quick-sort", Icon::Sort, tr("sort"), |ui| {
                    ui.set_min_width(175.0);
                    file_menu::sort_options(ui, self.browser.sort, &mut command);
                });
                if self.single_selection().is_some()
                    && icons::button(ui, Icon::Open, tr("open"), None, true, false).clicked()
                {
                    command = Some(Command::Open);
                }
            });
        });
        if previous_display != *display || previous_view != *view || busy {
            self.cancel_rename();
            self.selection_box = None;
        }
        if previous_display != *display || previous_view != *view {
            self.reset_scroll = true;
        }
        if self.show_hidden != display.show_hidden {
            self.show_hidden = display.show_hidden;
            self.update_filter();
        }
        ui.add_space(6.0);
        let layout = FileLayout::new(ui, *view, display);
        if let Some(sort) = layout.header(ui, self.browser.sort, display, &mut self.dragging_column) {
            command = Some(Command::Sort(sort));
        }
        let viewport = ui.available_rect_before_wrap();
        let scroll_left = viewport.left();
        let item_spacing = ui.spacing().item_spacing;
        let menu_id = ui.id().with("folder-context");
        let mut menu_response = ui.interact(viewport, menu_id, Sense::click_and_drag());
        let mut item_right_clicked = false;
        let mut content_origin_y = viewport.top();
        let pointer_pos = ui.input(|input| input.pointer.interact_pos().or_else(|| input.pointer.hover_pos()));
        let (ctrl_mod, shift_mod) = ui.input(|input| (input.modifiers.ctrl, input.modifiers.shift));

        let count = self.visible_count();
        if count == 0 {
            let empty = if self.browser.loading().is_some() {
                tr("reading_folder")
            } else if self.browser.path().is_none() {
                tr("select_a_folder_or_enter_a_path_in_the_address_bar")
            } else if self.query.trim().is_empty() {
                tr("this_folder_is_empty")
            } else {
                tr("no_items_match_the_filter")
            };
            ui.add_space(14.0);
            ui.colored_label(theme::muted(ui), empty);
        } else {
            let columns = layout.columns;
            let height = layout.height;
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(("folder-items", self.id))
                .drag_to_scroll(false);
            if std::mem::take(&mut self.reset_scroll) {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            if std::mem::take(&mut self.reveal_selection)
                && let Some(position) = self.single_selection().and_then(|index| self.visible_position(index))
            {
                let stride = height + item_spacing.y;
                let row_top = (position / columns) as f32 * stride;
                let scroll_id = ui.make_persistent_id(Id::new(("folder-items", self.id)));
                let current = egui::scroll_area::State::load(ui.ctx(), scroll_id)
                    .map_or(0.0, |state| state.offset.y);
                if row_top < current || row_top + height > current + viewport.height() {
                    let centered = (row_top - (viewport.height() - height) * 0.5).max(0.0);
                    scroll = scroll.vertical_scroll_offset(centered);
                }
            }
            if let Some(offset) = self.rename.as_mut().and_then(|rename| rename.scroll_offset.take()) {
                scroll = scroll.vertical_scroll_offset(offset);
            }
            let mut editor_visible = false;
            scroll.show_rows(ui, height, count.div_ceil(columns), |ui, rows| {
                content_origin_y = ui.min_rect().top();
                // Kaydırma alanındaki boş yüzeyi dosya öğelerinin arkasında kaydet.
                let blank = ui.interact(ui.clip_rect(), menu_id.with("scroll-background"), Sense::click_and_drag());
                menu_response = menu_response.clone().union(blank);
                for row in rows {
                    ui.horizontal(|ui| {
                        let first = row * columns;
                        for visible_index in first..(first + columns).min(count) {
                            let index = self.entry_index(visible_index);
                            let entry = &self.browser.entries()[index];
                            let editing = self.rename.as_ref().is_some_and(|rename| rename.index == index);
                            let name = (!editing).then(|| entry.display_name(display.show_extensions));
                            let (response, label) = layout.item(
                                ui, entry, name, visuals, self.selected.contains(&index),
                            );
                            let drop_dir = entry.is_dir.then(|| (entry.path.clone(), entry.name.clone()));
                            let middle_target = (entry.is_dir || shortcuts::is_shortcut(&entry.path) || archive::is_archive(&entry.path))
                                .then(|| entry.path.clone());
                            if editing && let Some(rename) = &mut self.rename {
                                let rect = layout.rename_rect(response.rect);
                                if ui.is_rect_visible(rect) {
                                    editor_visible = true;
                                    let id = Id::new(("inline-rename", self.id));
                                    match rename.show(ui, rect, id, layout.font.clone()) {
                                        RenameResult::Editing => {}
                                        RenameResult::Invalid(error) => self.message = Some(error),
                                        RenameResult::Cancel => {
                                            self.cancel_rename();
                                        }
                                        RenameResult::Submit(job) => {
                                            self.cancel_rename();
                                            command = Some(Command::ApplyRename(job));
                                        }
                                    }
                                }
                            }
                            if !editing && !busy {
                                let drag_button = file_drag_button(&response);
                                if let Some(button) = drag_button {
                                    self.cancel_rename();
                                    self.context_popup.close();
                                    self.selection_box = None;
                                    if !self.selected.contains(&index) {
                                        self.select(index, egui::Modifiers::NONE);
                                    }
                                    let paths = self.selected_paths();
                                    if !paths.is_empty() {
                                        *file_drag = Some(FileDrag::from_local(paths, self.id, button));
                                        ui.ctx().request_repaint();
                                    }
                                }
                                if let Some(drag) = file_drag.as_mut()
                                    && let Some((dir_path, dir_name)) = &drop_dir
                                    && pointer_pos.is_some_and(|point| response.rect.contains(point))
                                {
                                    let cross_pane = drag.source_pane != self.id;
                                    if drag.can_drop_local(dir_path, ctrl_mod, shift_mod, cross_pane) {
                                        drag.cross_pane = cross_pane;
                                        drag.target = Some(dir_path.clone());
                                        drag.target_label = Some(dir_name.clone());
                                        paint_drop_highlight(ui.painter(), response.rect.shrink(1.0), 6, ui);
                                    }
                                }
                            }
                            if file_drag.is_none()
                                && !editing
                                && response.middle_clicked()
                                && let Some(target_path) = middle_target
                            {
                                self.cancel_rename();
                                self.context_popup.close();
                                command = Some(Command::OpenPathInNewTab(target_path));
                            }
                            if file_drag.is_none() && response.clicked() && !editing {
                                let modifiers = ui.input(|input| input.modifiers);
                                let already_selected = self.single_selection() == Some(index);
                                self.select(index, modifiers);
                                if response.double_clicked() && self.single_selection() == Some(index) {
                                    command = Some(Command::Open);
                                } else if !busy && already_selected && modifiers.is_none()
                                    && response.interact_pointer_pos().is_some_and(|pos| label.contains(pos))
                                {
                                    self.schedule_rename(index, ui.ctx());
                                }
                            }
                            if file_drag.is_none() && response.secondary_clicked() {
                                self.cancel_rename();
                                if !self.selected.contains(&index) {
                                    self.select(index, egui::Modifiers::NONE);
                                }
                                item_right_clicked = true;
                                menu_response = menu_response.union(response);
                            }
                        }
                    });
                }
            });
            if !editor_visible && let Some(rename) = &mut self.rename {
                if rename.needs_focus {
                    let visible = self.filtered.as_ref()
                        .map_or(Some(rename.index), |indices| indices.binary_search(&rename.index).ok());
                    if let Some(visible) = visible {
                        rename.scroll_offset = Some((visible / columns) as f32 *
                            (height + ui.spacing().item_spacing.y));
                        ui.ctx().request_repaint();
                    }
                } else {
                    self.cancel_rename();
                }
            }
        }
        if !busy && pointer_pos.is_some_and(|point| viewport.intersect(ui.clip_rect()).contains(point))
            && let Some(drag) = file_drag.as_mut().filter(|drag| drag.ftp_source.is_some() && drag.target.is_none())
            && let Some(path) = self.browser.path()
        {
            drag.target = Some(path.to_path_buf());
            drag.target_label = Some(self.title());
            paint_drop_highlight(ui.painter(), viewport.shrink(1.0), 8, ui);
        }
        // Boş alanda sol tık sürüklemesiyle kare çoklu seçim kutusunu başlat.
        if file_drag.is_none()
            && self.rename.is_none()
            && !busy
            && self.selection_box.is_none()
            && menu_response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin_screen) = ui.input(|input| input.pointer.press_origin().or_else(|| input.pointer.interact_pos()))
        {
            let additive = ui.input(|input| input.modifiers.ctrl || input.modifiers.shift);
            let origin_content = pos2(origin_screen.x, origin_screen.y - content_origin_y);
            self.selection_box = Some(SelectionBox {
                origin_content,
                current_content: origin_content,
                base: if additive { self.selected.clone() } else { BTreeSet::new() },
            });
            self.cancel_rename();
            self.context_popup.close();
        }
        let mut marquee_active_or_finished = false;
        if let Some(mut box_sel) = self.selection_box.take() {
            marquee_active_or_finished = true;
            if ui.input(|input| input.pointer.primary_down()) {
                if let Some(pointer) = ui.input(|input| input.pointer.interact_pos().or_else(|| input.pointer.hover_pos())) {
                    let clamped = pos2(
                        pointer.x.clamp(viewport.left(), viewport.right()),
                        pointer.y.clamp(viewport.top(), viewport.bottom()),
                    );
                    box_sel.current_content = pos2(clamped.x, clamped.y - content_origin_y);
                }
                let rect_content = Rect::from_two_pos(box_sel.origin_content, box_sel.current_content);
                let mut next_selected = box_sel.base.clone();
                let mut last_selected = None;
                for visible_index in 0..count {
                    let item_rect = layout.item_rect(visible_index, scroll_left, item_spacing);
                    if rect_content.intersects(item_rect) {
                        let entry_index = self.entry_index(visible_index);
                        next_selected.insert(entry_index);
                        last_selected = Some(entry_index);
                    }
                }
                self.selected = next_selected;
                if let Some(last) = last_selected {
                    self.selection_anchor = Some(last);
                }
                let screen_rect = Rect::from_two_pos(
                    pos2(box_sel.origin_content.x, box_sel.origin_content.y + content_origin_y),
                    pos2(box_sel.current_content.x, box_sel.current_content.y + content_origin_y),
                );
                let painter = ui.painter().with_clip_rect(viewport);
                painter.rect_filled(screen_rect, 2, Color32::from_rgba_unmultiplied(76, 152, 232, 46));
                painter.rect_stroke(
                    screen_rect,
                    2,
                    egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(92, 168, 245, 210)),
                    egui::StrokeKind::Inside,
                );
                self.selection_box = Some(box_sel);
                ui.ctx().request_repaint();
            }
        }
        if file_drag.is_none() && menu_response.secondary_clicked() {
            self.pending_rename = None;
            self.item_context = item_right_clicked;
        } else if file_drag.is_none() && menu_response.clicked() && !marquee_active_or_finished {
            self.cancel_rename();
            self.selected.clear();
            self.selection_anchor = None;
        }
        let selected_entry = self.single_selection().and_then(|index| self.browser.entries().get(index));
        let selected_folder = selected_entry.is_some_and(|entry| entry.is_dir);
        let selected_shortcut = selected_entry.is_some_and(|entry| !entry.is_dir && shortcuts::is_shortcut(&entry.path));
        let selected_archive = selected_entry.is_some_and(|entry| !entry.is_dir && archive::is_archive(&entry.path));
        let selected_file_path = selected_entry
            .filter(|entry| !entry.is_dir)
            .map(|entry| entry.path.as_path());
        if file_drag.is_none() {
            self.context_popup.show(&menu_response, |ui, submenus| {
                file_menu::context(
                    ui,
                    submenus,
                    self.item_context,
                    self.selected.len(),
                    selected_folder,
                    selected_shortcut,
                    selected_archive,
                    selected_file_path,
                    self.browser.path().is_some(),
                    self.browser.sort,
                    busy,
                    &mut command,
                );
                command.is_some()
            });
        }
        if command.is_none() && file_drag.is_none() && self.selection_box.is_none() {
            self.poll_rename_click(ui.ctx(), display.show_extensions);
        }
        command
    }

    fn status(
        &mut self, ui: &mut Ui, settings_error: &mut Option<String>,
        operation: Option<&file_ops::Pending>,
        archive_op: Option<&archive::PendingArchiveOp>,
        operation_notice: &mut Option<String>,
    ) {
        if let Some(error) = settings_error.as_ref() {
            let dismiss = ui.horizontal(|ui| {
                let dismiss = icons::button(ui, Icon::Close, tr("close"), None, true, false).clicked();
                ui.add(egui::Label::new(RichText::new(error).color(ui.visuals().error_fg_color))
                    .truncate()).on_hover_text(error);
                dismiss
            }).inner;
            if dismiss {
                *settings_error = None;
            }
            return;
        }
        if let Some(archive_op) = archive_op {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(trf("in_progress", &[("0", archive_op.label.clone())]));
            });
            return;
        }
        if self.picker {
            ui.label(RichText::new(tr("waiting_for_pane_content")).color(theme::muted(ui)));
            return;
        }
        if let Some(web) = &self.web {
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(web.tooltip()).truncate());
                if let Some(notice) = operation_notice.as_ref() {
                    ui.add_space(10.0);
                    if icons::button(ui, Icon::Close, tr("close"), None, true, false).clicked() {
                        *operation_notice = None;
                    } else {
                        ui.add(egui::Label::new(notice.as_str()).truncate()).on_hover_text(notice);
                    }
                }
            });
            return;
        }
        if let Some(remote) = &mut self.remote {
            remote.status(ui);
            return;
        }
        if let Some(archive) = &mut self.archive {
            archive.status(ui);
            return;
        }
        if let Some(error) = self.browser.error.as_ref().or(self.message.as_ref()) {
            let dismiss = ui.horizontal(|ui| {
                let dismiss = icons::button(ui, Icon::Close, tr("close"), None, true, false).clicked();
                ui.add(egui::Label::new(RichText::new(error).color(ui.visuals().error_fg_color))
                    .truncate()).on_hover_text(error);
                dismiss
            }).inner;
            if dismiss {
                self.browser.error = None;
                self.message = None;
            }
        } else if let Some(operation) = operation {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(trf("in_progress", &[("0", format!("{}", operation.label))]));
            });
        } else if let Some(path) = self.browser.loading() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(trf("reading", &[("0", format!("{}", path.display()))]));
            });
        } else if let Some(shortcut) = &self.shortcut {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(trf("reading_shortcut", &[("0", format!("{}", folder_name(&shortcut.0.path)))]));
            });
        } else {
            let mut status = if self.is_computer() {
                trf("drive_count", &[("count", computer::roots(computer::mask()).count().to_string())])
            } else {
                trf("items_3", &[("0", self.visible_count().to_string())])
            };
            if !self.selected.is_empty() {
                status.push_str(&trf("selected_2", &[("0", format!("{}", self.selected.len()))]));
            }
            if !self.query.trim().is_empty() {
                status.push_str(&trf("total", &[("0", format!("{}", self.browser.entries().len()))]));
            }
            if self.browser.skipped() > 0 {
                status.push_str(&trf("unreadable_items", &[("0", format!("{}", self.browser.skipped()))]));
            }
            ui.horizontal(|ui| {
                ui.colored_label(theme::muted(ui), status);
                if let Some(notice) = operation_notice.as_ref() {
                    ui.add_space(8.0);
                    if icons::button(ui, Icon::Close, tr("close"), None, true, false).clicked() {
                        *operation_notice = None;
                    } else {
                        ui.add(egui::Label::new(notice.as_str()).truncate()).on_hover_text(notice);
                    }
                }
            });
        }
    }
}

// Etkin sekmede veya bölünmüş bölmede açık bir web görünümü varsa hedef bölme kimliğini döndürür.
fn active_web_bookmark_target(tab: &Tab) -> Option<u64> {
    let is_web = |pane: &Tab| pane.web.is_some() && !pane.picker;
    if is_web(tab.active_pane()) {
        Some(tab.active_pane().id)
    } else if is_web(tab) {
        Some(tab.id)
    } else {
        tab.split.as_ref().filter(|split| is_web(&split.secondary)).map(|split| split.secondary.id)
    }
}

// Başlık yazısı ile sağdaki "+" butonunun aynı dikey merkezde hizalanması için sabit satır yüksekliği kullanır.
fn ftp_header_row(ui: &mut Ui, collapsed: &mut bool) -> (Rect, Rect, bool) {
    let mut header_rect = Rect::NOTHING;
    let mut button_rect = Rect::NOTHING;
    let mut add_clicked = false;
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 27.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            header_rect = ui.scope(|ui| section_header(ui, tr("ftp_servers"), collapsed)).response.rect;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = icons::button(ui, Icon::Add, tr("add_ftp_server"), None, true, false);
                button_rect = button.rect;
                add_clicked = button.clicked();
            });
        },
    );
    (header_rect, button_rect, add_clicked)
}

// Sol panel bölüm başlıklarını açık/kapalı duruma göre ayrı vektör ikonlarla çizer.
fn section_header(ui: &mut Ui, title: &str, collapsed: &mut bool) -> Response {
    let icon = if *collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
    let tip = if *collapsed { tr("expand_section") } else { tr("collapse_section") };
    let font = egui::FontId::proportional(13.0);
    let galley = ui.fonts(|fonts| fonts.layout_no_wrap(title.to_owned(), font, theme::muted(ui)));
    let desired = vec2(ui.available_width().max(18.0 + galley.size().x + 4.0), galley.size().y.max(20.0));
    let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::click());
    let color = if response.hovered() {
        ui.visuals().text_color()
    } else {
        theme::muted(ui)
    };
    icons::paint(ui.painter(), pos2(rect.left() + 7.0, rect.center().y), icon, 13.0, color);
    let text_pos = pos2(rect.left() + 18.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().text(text_pos, egui::Align2::LEFT_TOP, title, egui::FontId::proportional(13.0), color);
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip);
    if response.clicked() {
        *collapsed = !*collapsed;
        ui.ctx().request_repaint();
    }
    response
}

fn tab_button(
    ui: &mut Ui,
    title: &str,
    icon: Icon,
    active: bool,
    can_close: bool,
    dragging: bool,
    width: f32,
) -> (Response, Option<Response>, Rect) {
    let (_, area) = ui.allocate_space(vec2(width, 34.0));
    let mut body = area;
    let close = can_close.then(|| {
        body.max.x -= 34.0;
        let target = Rect::from_min_max(pos2(body.right(), area.top()), area.right_bottom());
        let response = ui.interact(target, ui.id().with("close"), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, trf("close_tab", &[("title", format!("{}", title))])));
        response.on_hover_text(tr("close_tab_ctrl_w"))
    });
    let response = ui.interact(body, ui.id().with("select"), Sense::click_and_drag());
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, active, title));
    let highlighted = response.hovered() || response.has_focus()
        || close.as_ref().is_some_and(|cross| cross.hovered() || cross.has_focus());
    let hover = ui.ctx().animate_bool_with_time(response.id.with("hover"), highlighted, 0.14);
    let dark = ui.visuals().dark_mode;
    let (rest, highlight) = if active && dark {
        (Color32::from_rgb(65, 68, 72), Color32::from_rgb(75, 79, 84))
    } else if active {
        (Color32::from_rgb(248, 250, 253), Color32::from_rgb(237, 244, 252))
    } else {
        (theme::surfaces(!dark).tabs, theme::gray(ui, 55, 218))
    };
    let pressed = response.is_pointer_button_down_on();
    let fill = rest.lerp_to_gamma(highlight, if pressed { 0.55 } else { hover });
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 10, fill);
    if dragging {
        painter.rect_stroke(
            area.shrink(1.0),
            10,
            egui::Stroke::new(1.5_f32, ui.visuals().selection.stroke.color),
            egui::StrokeKind::Inside,
        );
    }

    let ink = theme::gray(ui, 239, 37);
    let text = if active { ink } else { theme::muted(ui).lerp_to_gamma(ink, hover) };
    let folder = if active && dark { Color32::from_rgb(175, 205, 220) }
        else if active { Color32::from_rgb(53, 102, 142) } else { text };
    icons::paint(&painter, pos2(area.left() + 18.0, area.center().y), icon, 16.0, folder);
    let label_left = area.left() + 33.0;
    let title = WidgetText::from(title).into_galley(
        ui, Some(TextWrapMode::Truncate), body.right() - label_left - 8.0, TextStyle::Button,
    );
    let title_top = area.center().y - title.size().y * 0.5;
    painter.galley(pos2(label_left, title_top), title, text);

    if let Some(cross) = &close {
        let face = Rect::from_center_size(cross.rect.center(), vec2(24.0, 24.0));
        let color = Color32::from_gray(131).lerp_to_gamma(text, if active { 0.65 } else { hover });
        paint_tab_action(ui, face, cross, Icon::Close, color, 14.0);
    }
    (response, close, area)
}

struct SplitTabOutput {
    first_body: Response,
    first_close: Response,
    second_body: Response,
    second_close: Response,
    area: Rect,
}

// Bölünmüş sekmeyi tek kapsül içinde iki ayrı seçilebilir ve kapatılabilir yarı olarak çizer.
fn split_tab_button(
    ui: &mut Ui,
    first: (&str, Icon, &str),
    second: (&str, Icon, &str),
    active: bool,
    active_pane: ActivePane,
    dragging: bool,
) -> SplitTabOutput {
    let (_, area) = ui.allocate_space(vec2(264.0, 34.0));
    let mid_x = area.center().x;
    let first_rect = Rect::from_min_max(area.min, pos2(mid_x - 0.5, area.bottom()));
    let second_rect = Rect::from_min_max(pos2(mid_x + 0.5, area.top()), area.max);

    let close_w = 24.0;
    let first_body_rect = Rect::from_min_max(first_rect.min, pos2(first_rect.right() - close_w, first_rect.bottom()));
    let first_close_rect = Rect::from_min_max(pos2(first_body_rect.right(), first_rect.top()), first_rect.max);
    let second_body_rect = Rect::from_min_max(second_rect.min, pos2(second_rect.right() - close_w, second_rect.bottom()));
    let second_close_rect = Rect::from_min_max(pos2(second_body_rect.right(), second_rect.top()), second_rect.max);

    let first_close = ui
        .interact(first_close_rect, ui.id().with("close-primary"), Sense::click())
        .on_hover_text(trf("close_pane", &[("0", format!("{}", first.0))]));
    let second_close = ui
        .interact(second_close_rect, ui.id().with("close-secondary"), Sense::click())
        .on_hover_text(trf("close_pane", &[("0", format!("{}", second.0))]));
    let first_body = ui
        .interact(first_body_rect, ui.id().with("select-primary"), Sense::click_and_drag())
        .on_hover_text(first.2);
    let second_body = ui
        .interact(second_body_rect, ui.id().with("select-secondary"), Sense::click_and_drag())
        .on_hover_text(second.2);

    let highlighted = first_body.hovered()
        || second_body.hovered()
        || first_close.hovered()
        || second_close.hovered();
    let hover = ui
        .ctx()
        .animate_bool_with_time(ui.id().with("split-hover"), highlighted, 0.14);
    let dark = ui.visuals().dark_mode;
    let (rest, highlight) = if active && dark {
        (Color32::from_rgb(65, 68, 72), Color32::from_rgb(75, 79, 84))
    } else if active {
        (Color32::from_rgb(248, 250, 253), Color32::from_rgb(237, 244, 252))
    } else {
        (theme::surfaces(!dark).tabs, theme::gray(ui, 55, 218))
    };
    let pressed = first_body.is_pointer_button_down_on() || second_body.is_pointer_button_down_on();
    let fill = rest.lerp_to_gamma(highlight, if pressed { 0.55 } else { hover });
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 10, fill);
    if dragging {
        painter.rect_stroke(
            area.shrink(1.0),
            10,
            egui::Stroke::new(1.5_f32, ui.visuals().selection.stroke.color),
            egui::StrokeKind::Inside,
        );
    }

    // İki yarım arasındaki ince ayırıcı çizgi.
    painter.line_segment(
        [pos2(mid_x, area.top() + 7.0), pos2(mid_x, area.bottom() - 7.0)],
        egui::Stroke::new(1.0_f32, theme::gray(ui, 92, 198)),
    );

    let ink = theme::gray(ui, 239, 37);
    let accent = ui.visuals().selection.stroke.color;
    for (pane_kind, title, icon, body_rect, body_resp, close_resp) in [
        (ActivePane::Primary, first.0, first.1, first_body_rect, &first_body, &first_close),
        (ActivePane::Secondary, second.0, second.1, second_body_rect, &second_body, &second_close),
    ] {
        let pane_active = active && active_pane == pane_kind;
        let half_rect = if pane_kind == ActivePane::Primary { first_rect } else { second_rect };
        if pane_active {
            let bar = Rect::from_min_max(
                pos2(half_rect.left() + 10.0, area.bottom() - 2.5),
                pos2(half_rect.right() - 10.0, area.bottom() - 0.5),
            );
            painter.rect_filled(bar, 1, accent);
        }
        let local_hover = if body_resp.hovered() || close_resp.hovered() { 1.0 } else { hover };
        let text_color = if pane_active {
            ink
        } else {
            theme::muted(ui).lerp_to_gamma(ink, local_hover * 0.75)
        };
        let icon_color = if pane_active { accent } else { text_color };
        icons::paint(&painter, pos2(body_rect.left() + 13.0, area.center().y), icon, 13.5, icon_color);
        let label_left = body_rect.left() + 24.0;
        let galley = WidgetText::from(title).into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            (body_rect.right() - label_left - 2.0).max(1.0),
            TextStyle::Small,
        );
        painter.galley(
            pos2(label_left, area.center().y - galley.size().y * 0.5),
            galley,
            text_color,
        );
        let face = Rect::from_center_size(close_resp.rect.center(), vec2(20.0, 20.0));
        let cross_color = Color32::from_gray(131).lerp_to_gamma(text_color, if pane_active { 0.7 } else { local_hover });
        paint_tab_action(ui, face, close_resp, Icon::Close, cross_color, 11.5);
    }

    SplitTabOutput {
        first_body,
        first_close,
        second_body,
        second_close,
        area,
    }
}

fn paint_tab_action(ui: &Ui, face: Rect, response: &Response, icon: Icon, color: Color32, size: f32) {
    let hover = ui.ctx().animate_bool_with_time(
        response.id.with("hover"), response.hovered() || response.has_focus(), 0.14,
    );
    let painter = ui.painter_at(face);
    let alpha = if response.is_pointer_button_down_on() { 46 } else { (hover * 32.0).round() as u8 };
    let ink = theme::gray(ui, 255, 0);
    painter.rect_filled(face, 8, if ui.visuals().dark_mode { Color32::from_white_alpha(alpha) }
        else { Color32::from_black_alpha(alpha) });
    icons::paint(&painter, face.center(), icon, size, color.lerp_to_gamma(ink, hover));
}

// Geçici web bırakma klasöründeki eski oturumlardan kalan klasörleri temizler.
fn cleanup_stale_web_drop_dirs(max_age: Duration) {
    let root = env::temp_dir().join("nfm-web-drop");
    let Ok(entries) = fs::read_dir(root) else { return };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= max_age);
        if stale {
            let _ = fs::remove_dir_all(path);
        }
    }
}

// Sürükleme sırasında WebView2 alt penceresinin üzerinde de doğru fare durumu ve konumunu okur.
fn live_drag_pointer(
    ctx: &egui::Context,
    hwnd: isize,
    button: FileDragButton,
) -> (bool, Option<egui::Pos2>) {
    let egui_held = ctx.input(|input| match button {
        FileDragButton::Primary => input.pointer.primary_down(),
        FileDragButton::Secondary => input.pointer.secondary_down(),
    });
    let egui_pos = ctx.input(|input| input.pointer.interact_pos().or_else(|| input.pointer.hover_pos()));
    if hwnd == 0 {
        return (egui_held, egui_pos);
    }
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) != 0 };
    let vk = match (button, swapped) {
        (FileDragButton::Primary, false) | (FileDragButton::Secondary, true) => VK_LBUTTON,
        (FileDragButton::Primary, true) | (FileDragButton::Secondary, false) => VK_RBUTTON,
    };
    let os_held = (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000) != 0;
    let mut pt = POINT { x: 0, y: 0 };
    let os_pos = if unsafe { GetCursorPos(&mut pt) != 0 && ScreenToClient(hwnd as _, &mut pt) != 0 } {
        let scale = ctx.pixels_per_point().max(0.1);
        Some(pos2(pt.x as f32 / scale, pt.y as f32 / scale))
    } else {
        None
    };
    (egui_held && os_held, os_pos.or(egui_pos))
}

impl Tab {
    // Bu sekmenin birincil veya ikincil bölmesinde WebView2 sekmesi bulunup bulunmadığını döndürür.
    fn has_web_pane(&self) -> bool {
        self.web.is_some()
            || self
                .split
                .as_ref()
                .is_some_and(|split| split.secondary.web.is_some())
    }
}

impl Nfm {
    // Bölme kimliğine göre açık WebView2 sekmesini bulur.
    fn find_web_pane_mut(&mut self, pane_id: u64) -> Option<&mut web::Tab> {
        for tab in &mut self.tabs {
            if tab.id == pane_id {
                return tab.web.as_mut();
            }
            if let Some(split) = &mut tab.split
                && split.secondary.id == pane_id
            {
                return split.secondary.web.as_mut();
            }
        }
        None
    }

    // Aktif web bırakma durumu veya FTP indirme göstergesini alt durum çubuğunda çizer.
    fn show_web_drop_status(&mut self, ui: &mut Ui) -> bool {
        if let Some(drag) = &self.file_drag
            && let Some(target) = &drag.web_target
        {
            let summary = drag.web_summary();
            let text = if drag.is_local() {
                trf("web_drop_hint", &[("0", summary), ("1", target.title.clone())])
            } else {
                trf("web_drop_ftp_hint", &[("0", summary), ("1", target.title.clone())])
            };
            ui.horizontal(|ui| {
                ui.colored_label(ui.visuals().selection.stroke.color, text);
            });
            return true;
        }
        if let Some(pending) = &self.web_drop {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(trf("web_drop_downloading", &[("0", pending.title.clone())]));
            });
            return true;
        }
        false
    }

    // Yerel sürüklemede imleç WebView2 üzerinden ayrıldığında sayfadaki sürükleme durumunu iptal eder.
    fn cancel_active_web_drag(&mut self, active: Option<ActiveWebDrag>) {
        let Some(active) = active else { return };
        if let Some(web) = self.find_web_pane_mut(active.pane_id) {
            let _ = web.dispatch_drag_event(web::DragEventKind::Cancel, active.css_x, active.css_y, &[]);
        }
    }

    // Bırakma onayından sonra sayfadaki hedefe CDP over+drop gönderir ve kullanıcıyı bilgilendirir.
    fn finish_web_drop_now(
        &mut self,
        pane_id: u64,
        title: &str,
        css_x: f32,
        css_y: f32,
        summary: &str,
        skipped_dirs: bool,
        paths: &[PathBuf],
    ) {
        let Some(web) = self.find_web_pane_mut(pane_id) else {
            self.operation_notice = Some(tr("web_drop_target_closed").into());
            return;
        };
        if !web.is_ready() {
            self.operation_notice = Some(tr("web_drop_failed").into());
            return;
        }
        let _ = web.focus_content();
        let over_ok = web.dispatch_drag_event(web::DragEventKind::Over, css_x, css_y, paths);
        let drop_ok = web.dispatch_drag_event(web::DragEventKind::Drop, css_x, css_y, paths);
        if over_ok && drop_ok {
            let key = if skipped_dirs { "web_drop_sent_skipped_dirs" } else { "web_drop_sent" };
            self.operation_notice = Some(trf(key, &[("0", summary.to_owned()), ("1", title.to_owned())]));
        } else {
            self.operation_notice = Some(tr("web_drop_failed").into());
        }
    }

    fn handle_file_drag(&mut self, ctx: &egui::Context) {
        if self.file_drag.is_some()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape))
        {
            if let Some(drag) = self.file_drag.take() {
                self.cancel_active_web_drag(drag.active_web_drag);
            }
            self.web_tab_hover = None;
            ctx.request_repaint();
            return;
        }
        let Some(button) = self.file_drag.as_ref().map(|drag| drag.button) else { return };
        let (held, pointer) = live_drag_pointer(ctx, self.window.get(), button);
        let (ctrl, shift) = ctx.input(|input| (input.modifiers.ctrl, input.modifiers.shift));
        if held {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            // Yerel dosya WebView2 bölmesi üzerindeyken canlı CDP dragEnter / dragOver olaylarını senkronize eder.
            let mut cancel_old = None;
            if let Some(drag) = self.file_drag.as_mut()
                && drag.is_local()
                && drag.button == FileDragButton::Primary
            {
                let web_target = drag.web_target.clone();
                if let Some(target) = web_target
                    && !drag.local_files.is_empty()
                {
                    let now = Instant::now();
                    let need_enter = drag
                        .active_web_drag
                        .as_ref()
                        .is_none_or(|active| active.pane_id != target.pane_id);
                    if need_enter {
                        cancel_old = drag.active_web_drag.take();
                    } else if let Some(active) = drag.active_web_drag.as_mut() {
                        let moved = (target.css_x - active.css_x).hypot(target.css_y - active.css_y);
                        if moved >= 4.0 || now.duration_since(active.last_over) >= Duration::from_millis(40) {
                            let files = drag.local_files.clone();
                            active.css_x = target.css_x;
                            active.css_y = target.css_y;
                            active.last_over = now;
                            if let Some(web) = self.find_web_pane_mut(target.pane_id) {
                                let _ = web.dispatch_drag_event(web::DragEventKind::Over, target.css_x, target.css_y, &files);
                            }
                        }
                    }
                    if need_enter {
                        if let Some(old) = cancel_old.take() {
                            self.cancel_active_web_drag(Some(old));
                        }
                        if let Some(drag) = self.file_drag.as_mut() {
                            let files = drag.local_files.clone();
                            drag.active_web_drag = Some(ActiveWebDrag {
                                pane_id: target.pane_id,
                                css_x: target.css_x,
                                css_y: target.css_y,
                                entered_at: now,
                                last_over: now,
                            });
                            if let Some(web) = self.find_web_pane_mut(target.pane_id) {
                                let _ = web.dispatch_drag_event(web::DragEventKind::Enter, target.css_x, target.css_y, &files);
                                let _ = web.dispatch_drag_event(web::DragEventKind::Over, target.css_x, target.css_y, &files);
                            }
                        }
                    }
                } else if let Some(old) = drag.active_web_drag.take() {
                    self.cancel_active_web_drag(Some(old));
                }
            }
            if let Some(drag) = &self.file_drag
                && let Some(pos) = pointer
            {
                let summary = if drag.web_target.is_some() { drag.web_summary() } else { drag.summary() };
                let action = match (&drag.target, &drag.target_label, drag.button) {
                    _ if drag.web_target.is_some() && drag.button == FileDragButton::Primary => {
                        let title = drag.web_target.as_ref().map(|target| target.title.as_str()).unwrap_or("");
                        if drag.is_local() {
                            Some(format!("→ {title}"))
                        } else {
                            Some(trf("copy_3", &[("label", title.to_owned())]))
                        }
                    }
                    (_, Some(label), FileDragButton::Primary) if drag.crosses_ftp() => Some(trf("copy_3", &[("label", format!("{}", label))])),
                    (Some(folder), Some(label), FileDragButton::Primary) => {
                        let cut = resolve_primary_drag_cut(&drag.paths, folder, ctrl, shift, drag.cross_pane);
                        let verb = if cut { tr("move_2") } else { tr("copy") };
                        Some(format!("→ {label} · {verb}"))
                    }
                    (_, Some(label), FileDragButton::Secondary) => {
                        Some(trf("options", &[("label", format!("{}", label))]))
                    }
                    _ => None,
                };
                egui::Area::new(Id::new("file-drag-badge"))
                    .order(egui::Order::Tooltip)
                    .interactable(false)
                    .fixed_pos(pos + vec2(14.0, 14.0))
                    .show(ctx, |ui| {
                        ui.set_style(ctx.style());
                        egui::Frame::new().inner_margin(ui.spacing().menu_margin).show(ui, |ui| {
                            glass::menu(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.strong(&summary);
                                    if let Some(action) = &action {
                                        ui.weak(action);
                                    }
                                });
                            });
                        });
                    });
            }
            return;
        }
        let mut drag = self.file_drag.take().unwrap();
        self.web_tab_hover = None;
        if let Some(web_target) = drag.web_target.take()
            && drag.button == FileDragButton::Primary
        {
            self.commit_web_drop(drag, web_target, ctx);
        } else {
            let active = drag.active_web_drag.take();
            self.cancel_active_web_drag(active);
            if drag.target.is_some() || drag.ftp_target.is_some() {
                match drag.button {
                    FileDragButton::Primary => self.commit_drop(drag, ctx, ctrl, shift),
                    FileDragButton::Secondary => {
                        let pos = pointer.unwrap_or_else(|| ctx.screen_rect().center());
                        self.drop_menu = Some(DropMenu { pos, drag, rect: Rect::NOTHING });
                    }
                }
            }
        }
        ctx.request_repaint();
    }

    // Yerel veya FTP sürüklemesini hedef WebView2 sayfasına bırakma işlemine dönüştürür.
    fn commit_web_drop(&mut self, mut drag: FileDrag, target: WebDropTarget, ctx: &egui::Context) {
        self.operation_notice = None;
        let active_web = drag.active_web_drag.take();
        if drag.is_local() {
            if drag.local_files.is_empty() {
                self.cancel_active_web_drag(active_web);
                self.operation_notice = Some(tr("web_drop_files_only").into());
                return;
            }
            let summary = drag.web_summary();
            let files = drag.local_files;
            let now = Instant::now();
            let enter_elapsed = active_web
                .as_ref()
                .filter(|active| active.pane_id == target.pane_id)
                .map(|active| now.duration_since(active.entered_at));
            if let Some(elapsed) = enter_elapsed
                && elapsed >= Duration::from_millis(80)
            {
                self.finish_web_drop_now(
                    target.pane_id,
                    &target.title,
                    target.css_x,
                    target.css_y,
                    &summary,
                    target.skipped_dirs,
                    &files,
                );
                return;
            }
            let Some(web) = self.find_web_pane_mut(target.pane_id) else {
                self.operation_notice = Some(tr("web_drop_target_closed").into());
                return;
            };
            if !web.is_ready() {
                self.operation_notice = Some(tr("web_drop_failed").into());
                return;
            }
            let _ = web.focus_content();
            if enter_elapsed.is_none() {
                let _ = web.dispatch_drag_event(web::DragEventKind::Enter, target.css_x, target.css_y, &files);
                let _ = web.dispatch_drag_event(web::DragEventKind::Over, target.css_x, target.css_y, &files);
            }
            let wait = enter_elapsed
                .map(|elapsed| Duration::from_millis(80).saturating_sub(elapsed))
                .unwrap_or_else(|| Duration::from_millis(80));
            self.scheduled_web_drop = Some(ScheduledWebDrop {
                pane_id: target.pane_id,
                title: target.title,
                css_x: target.css_x,
                css_y: target.css_y,
                summary,
                skipped_dirs: target.skipped_dirs,
                paths: files,
                fire_at: now + wait,
            });
            ctx.request_repaint_after(wait);
            return;
        }

        let Some(source) = drag.ftp_source else { return };
        let (files, skipped_dirs) = filter_ftp_items_for_web(&source);
        if files.is_empty() {
            self.operation_notice = Some(tr("web_drop_files_only").into());
            return;
        }
        let Some(profile) = self
            .ftp_servers
            .iter()
            .find(|profile| {
                profile.name == source.server
                    && profile.user == source.user
                    && profile.endpoint() == source.endpoint
            })
            .cloned()
        else {
            self.operation_notice = Some(tr("the_ftp_server_for_the_copied_item_is_missing_or_has_changed").into());
            return;
        };
        let summary = summarize_web_drop_names(files.iter().map(|item| item.name.as_str()), files.len());
        let filtered_source = file_ops::RemoteCopy {
            server: source.server,
            endpoint: source.endpoint,
            user: source.user,
            items: files.clone(),
        };
        self.web_drop_seq += 1;
        let temp_dir = env::temp_dir()
            .join("nfm-web-drop")
            .join(format!("{}-{}", std::process::id(), self.web_drop_seq));
        if let Err(error) = fs::create_dir_all(&temp_dir) {
            self.operation_notice = Some(trf("could_not_copy", &[("error", format!("{error}"))]));
            return;
        }
        let (tx, rx) = mpsc::channel();
        let thread_dir = temp_dir.clone();
        let names: Vec<String> = files.into_iter().map(|item| item.name).collect();
        let repaint_ctx = ctx.clone();
        thread::spawn(move || {
            let result = ftp::copy_to_local(profile, &filtered_source, thread_dir.clone()).map(|()| {
                names
                    .into_iter()
                    .map(|name| thread_dir.join(name))
                    .filter(|path| path.is_file())
                    .collect::<Vec<_>>()
            });
            if result.is_err() {
                let _ = fs::remove_dir_all(&thread_dir);
            }
            let _ = tx.send(result);
            repaint_ctx.request_repaint();
        });
        self.web_drop = Some(PendingWebDrop {
            pane_id: target.pane_id,
            title: target.title,
            css_x: target.css_x,
            css_y: target.css_y,
            summary,
            skipped_dirs,
            temp_dir,
            rx,
        });
        ctx.request_repaint();
    }

    // Bekleyen FTP web indirme görevini ve zamanlanmış CDP bırakmasını yoklar.
    fn poll_web_drop(&mut self, ctx: &egui::Context) {
        if let Some(pending) = self.web_drop.as_ref() {
            match pending.rx.try_recv() {
                Ok(result) => {
                    let pending = self.web_drop.take().expect("web_drop mevcut");
                    match result {
                        Ok(paths) if paths.is_empty() => {
                            let _ = fs::remove_dir_all(&pending.temp_dir);
                            self.operation_notice = Some(tr("web_drop_failed").into());
                        }
                        Ok(paths) => {
                            let Some(web) = self.find_web_pane_mut(pending.pane_id) else {
                                let _ = fs::remove_dir_all(&pending.temp_dir);
                                self.operation_notice = Some(tr("web_drop_target_closed").into());
                                return;
                            };
                            if !web.is_ready() {
                                let _ = fs::remove_dir_all(&pending.temp_dir);
                                self.operation_notice = Some(tr("web_drop_failed").into());
                                return;
                            }
                            let _ = web.focus_content();
                            let _ = web.dispatch_drag_event(
                                web::DragEventKind::Enter,
                                pending.css_x,
                                pending.css_y,
                                &paths,
                            );
                            let _ = web.dispatch_drag_event(
                                web::DragEventKind::Over,
                                pending.css_x,
                                pending.css_y,
                                &paths,
                            );
                            let wait = Duration::from_millis(80);
                            self.scheduled_web_drop = Some(ScheduledWebDrop {
                                pane_id: pending.pane_id,
                                title: pending.title,
                                css_x: pending.css_x,
                                css_y: pending.css_y,
                                summary: pending.summary,
                                skipped_dirs: pending.skipped_dirs,
                                paths,
                                fire_at: Instant::now() + wait,
                            });
                            ctx.request_repaint_after(wait);
                        }
                        Err(error) => {
                            let _ = fs::remove_dir_all(&pending.temp_dir);
                            self.operation_notice =
                                Some(trf("could_not_copy", &[("error", format!("{error}"))]));
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    let pending = self.web_drop.take().expect("web_drop mevcut");
                    let _ = fs::remove_dir_all(&pending.temp_dir);
                    self.operation_notice = Some(tr("web_drop_failed").into());
                }
            }
        }
        if let Some(scheduled) = self.scheduled_web_drop.as_ref()
            && Instant::now() >= scheduled.fire_at
        {
            let scheduled = self.scheduled_web_drop.take().expect("scheduled_web_drop mevcut");
            self.finish_web_drop_now(
                scheduled.pane_id,
                &scheduled.title,
                scheduled.css_x,
                scheduled.css_y,
                &scheduled.summary,
                scheduled.skipped_dirs,
                &scheduled.paths,
            );
            ctx.request_repaint();
        }
    }

    fn commit_drop(&mut self, drag: FileDrag, ctx: &egui::Context, ctrl: bool, shift: bool) {
        if let Some((id, directory)) = drag.ftp_target {
            for (index, tab) in self.tabs.iter_mut().enumerate() {
                let (remote, side) = if tab.id == id { (tab.remote.as_mut(), ActivePane::Primary) }
                    else { (tab.split.as_mut().filter(|split| split.secondary.id == id)
                        .and_then(|split| split.secondary.remote.as_mut()), ActivePane::Secondary) };
                if let Some(remote) = remote {
                    remote.upload_from(directory, drag.paths, ctx);
                    self.active = index;
                    if let Some(split) = &mut tab.split { split.active = side; }
                    return;
                }
            }
        } else if let Some(folder) = drag.target {
            if let Some(source) = drag.ftp_source {
                match self.ftp_download_job(source, folder) {
                    Ok(job) => self.start_operation(job),
                    Err(error) => self.operation_notice = Some(trf("could_not_copy", &[("error", format!("{}", error))])),
                }
            } else {
                let cut = resolve_primary_drag_cut(&drag.paths, &folder, ctrl, shift, drag.cross_pane);
                self.start_operation(file_ops::Job::Transfer { paths: drag.paths, folder, cut, sequence: None });
            }
        }
    }

    fn show_drop_menu(&mut self, ctx: &egui::Context) {
        let Some(menu) = self.drop_menu.as_ref() else { return };
        let outside = menu.rect != Rect::NOTHING && ctx.input(|input| {
            input.pointer.any_pressed() && input.pointer.interact_pos().is_some_and(|p| !menu.rect.contains(p))
        });
        if outside || ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            self.drop_menu = None;
            return;
        }
        let screen = ctx.screen_rect();
        let pos = pos2(menu.pos.x.clamp(8.0, (screen.right() - 250.0).max(8.0)),
            menu.pos.y.clamp(8.0, (screen.bottom() - 165.0).max(8.0)));
        let drag = &menu.drag;
        let summary = drag.summary();
        let target = drag.target_label.as_deref().unwrap_or("");
        let mut action = None;
        let area = egui::Area::new(Id::new("file-drop-menu"))
            .kind(egui::UiKind::Menu).order(egui::Order::Foreground).fixed_pos(pos).show(ctx, |ui| {
                ui.set_style(ctx.style());
                egui::Frame::new().inner_margin(ui.spacing().menu_margin).show(ui, |ui| {
                    glass::menu(ui, |ui| {
                        ui.set_width(235.0);
                        ui.colored_label(theme::muted(ui), format!("{summary} → {target}"));
                        ui.separator();
                        if !drag.crosses_ftp() && let Some(folder) = &drag.target
                            && icons::menu_item(ui, Icon::Cut, tr("move_here"), "", !all_in_folder(&drag.paths, folder)).clicked()
                        { action = Some(DropChoice::Move); }
                        if icons::menu_item(ui, Icon::Copy, tr("copy_here"), "", true).clicked() { action = Some(DropChoice::Copy); }
                        if !drag.crosses_ftp() && icons::menu_item(ui, Icon::Link, tr("create_shortcut_here"), "", true).clicked() {
                            action = Some(DropChoice::Shortcut);
                        }
                        ui.separator();
                        if icons::menu_item(ui, Icon::Close, tr("cancel"), "", true).clicked() { action = Some(DropChoice::Cancel); }
                    });
                });
            });
        if let Some(menu) = self.drop_menu.as_mut() { menu.rect = area.response.rect; }
        if let Some(action) = action {
            let drag = self.drop_menu.take().unwrap().drag;
            match action {
                DropChoice::Move => self.commit_drop(drag, ctx, false, true),
                DropChoice::Copy => self.commit_drop(drag, ctx, true, false),
                DropChoice::Shortcut => if let Some(folder) = drag.target { self.start_operation(file_ops::Job::CreateShortcuts { paths: drag.paths, folder }); },
                DropChoice::Cancel => {}
            }
            ctx.request_repaint();
        }
    }

    fn handle_zoom_wheel(&mut self, ctx: &egui::Context) {
        let ctrl_down = ctx.input(|input| input.modifiers.ctrl && !input.modifiers.alt);
        if !ctrl_down {
            self.zoom_wheel = 0.0;
            return;
        }
        let mut wheel_steps = 0_i32;
        let mut had_mouse_wheel = false;
        let mut zoom_steps = 0_i32;
        let mut reset_zoom = false;
        let typing = ctx.wants_keyboard_input();
        ctx.input_mut(|input| {
            let mut consumed = false;
            input.events.retain(|event| match event {
                egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                } if (modifiers.ctrl || ctrl_down) && !modifiers.alt => {
                    had_mouse_wheel = true;
                    match unit {
                        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                            if delta.y.abs() > 0.0 {
                                wheel_steps += delta.y.signum() as i32;
                            }
                        }
                        egui::MouseWheelUnit::Point => {
                            self.zoom_wheel += delta.y;
                            while self.zoom_wheel >= 24.0 {
                                wheel_steps += 1;
                                self.zoom_wheel -= 24.0;
                            }
                            while self.zoom_wheel <= -24.0 {
                                wheel_steps -= 1;
                                self.zoom_wheel += 24.0;
                            }
                        }
                    }
                    consumed = true;
                    false
                }
                // egui-winit 0.31 Ctrl + Fare Tekerleği olayını doğrudan Event::Zoom(factor) olarak iletir.
                egui::Event::Zoom(factor) => {
                    if *factor > 1.001 {
                        zoom_steps += 1;
                    } else if *factor < 0.999 {
                        zoom_steps -= 1;
                    }
                    consumed = true;
                    false
                }
                // Klavye kısayolları (Ctrl++ / Ctrl+= büyüt, Ctrl+- küçült, Ctrl+0 varsayılan boyut).
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if !typing && (modifiers.ctrl || ctrl_down) && !modifiers.alt => match key {
                    egui::Key::Plus | egui::Key::Equals => {
                        wheel_steps += 1;
                        false
                    }
                    egui::Key::Minus => {
                        wheel_steps -= 1;
                        false
                    }
                    egui::Key::Num0 => {
                        reset_zoom = true;
                        false
                    }
                    _ => true,
                },
                _ => true,
            });
            if consumed {
                input.smooth_scroll_delta = egui::Vec2::ZERO;
                input.raw_scroll_delta = egui::Vec2::ZERO;
            }
        });
        if !had_mouse_wheel {
            wheel_steps += zoom_steps;
        }
        if wheel_steps != 0 || reset_zoom {
            let pointer = ctx.input(|input| input.pointer.hover_pos().or_else(|| input.pointer.interact_pos()));
            let tab = &mut self.tabs[self.active];
            if let Some(split) = &mut tab.split {
                let target_pane = match (split.last_rects, pointer) {
                    (Some((first, _)), Some(pos)) if first.contains(pos) => ActivePane::Primary,
                    (Some((_, second)), Some(pos)) if second.contains(pos) => ActivePane::Secondary,
                    _ => split.active,
                };
                let default_view = self.view;
                let default_icon = self.display.icon_size;
                let pane = match target_pane {
                    ActivePane::Primary => tab,
                    ActivePane::Secondary => &mut *split.secondary,
                };
                if pane.web.is_some() {
                    return;
                }
                let mut view = pane.effective_view(default_view);
                let mut icon = pane.effective_icon_size(default_icon);
                let changed = if reset_zoom {
                    let prev = icon;
                    icon = display::DEFAULT_ICON;
                    icon != prev
                } else {
                    display::step_zoom(&mut view, &mut icon, wheel_steps)
                };
                if changed {
                    pane.view = Some(view);
                    pane.icon_size = Some(icon);
                    pane.reset_scroll = true;
                    ctx.request_repaint();
                }
            } else {
                if tab.web.is_some() {
                    return;
                }
                let mut view = tab.effective_view(self.view);
                let mut icon = tab.effective_icon_size(self.display.icon_size);
                let changed = if reset_zoom {
                    let prev = icon;
                    icon = display::DEFAULT_ICON;
                    icon != prev
                } else {
                    display::step_zoom(&mut view, &mut icon, wheel_steps)
                };
                if changed {
                    tab.view = Some(view);
                    tab.icon_size = Some(icon);
                    tab.reset_scroll = true;
                    self.view = view;
                    self.display.icon_size = icon;
                    ctx.request_repaint();
                }
            }
        }
    }

    // Sürüklenen dosya WebView2 bölmesi üzerindeyse bırakma hedefini kaydeder ve bölme çerçevesini vurgular.
    fn maybe_set_web_drop_target(
        file_drag: Option<&mut FileDrag>,
        pane: &Tab,
        pane_rect: Rect,
        pointer: Option<egui::Pos2>,
        ui: &Ui,
    ) {
        let Some(drag) = file_drag else { return };
        if drag.button != FileDragButton::Primary
            || drag.target.is_some()
            || drag.ftp_target.is_some()
            || drag.web_target.is_some()
        {
            return;
        }
        let Some(web) = pane.web.as_ref().filter(|web| web.is_ready()) else { return };
        let Some(web_rect) = web.content_rect() else { return };
        let Some(point) = pointer.filter(|point| web_rect.contains(*point)) else { return };
        let (css_x, css_y) = web::rect_to_css_pos(web_rect, point);
        let title = pane.title();
        drag.web_target = Some(WebDropTarget {
            pane_id: pane.id,
            title: title.clone(),
            css_x,
            css_y,
            skipped_dirs: drag.web_has_skipped_dirs(),
        });
        drag.target_label = Some(title);
        paint_drop_highlight(ui.painter(), pane_rect.shrink(1.0), 10, ui);
    }

    fn show_split_panes(&mut self, ui: &mut Ui, busy: bool, modal_open: bool) -> Option<Command> {
        let drag_pointer_pos = self
            .file_drag
            .as_ref()
            .and_then(|drag| live_drag_pointer(ui.ctx(), self.window.get(), drag.button).1);
        let Some(mut split) = self.tabs[self.active].split.take() else {
            let id = self.tabs[self.active].id;
            let tab = &mut self.tabs[self.active];
            let pane_rect = ui.available_rect_before_wrap();
            let mut pane_view = tab.effective_view(self.view);
            let before_view = pane_view;
            let mut pane_display = self.display.clone();
            pane_display.icon_size = tab.effective_icon_size(self.display.icon_size);
            let mut visuals = FileVisuals {
                colors: &self.folder_colors,
                previews: &mut self.folder_previews,
                images: &mut self.image_previews,
            };
            let cmd = ui
                .push_id(id, |ui| {
                    tab.files(
                        ui,
                        &mut pane_view,
                        &mut pane_display,
                        &mut visuals,
                        busy,
                        &mut self.file_drag,
                    )
                })
                .inner;
            if pane_view != before_view {
                tab.view = Some(pane_view);
                self.view = pane_view;
            }
            self.display.detail_columns = pane_display.detail_columns;
            self.display.detail_widths = pane_display.detail_widths;
            Self::maybe_set_web_drop_target(self.file_drag.as_mut(), tab, pane_rect, drag_pointer_pos, ui);
            return cmd;
        };

        let available = ui.available_rect_before_wrap();
        const SPLITTER: f32 = 10.0;
        let span = match split.direction {
            SplitDirection::Horizontal => (available.width() - SPLITTER).max(1.0),
            SplitDirection::Vertical => (available.height() - SPLITTER).max(1.0),
        };
        let min_pane = match split.direction {
            SplitDirection::Horizontal => 180.0_f32,
            SplitDirection::Vertical => 140.0_f32,
        };
        let min_ratio = (min_pane / span).min(0.45);
        let max_ratio = (1.0 - min_ratio).max(0.55);
        split.ratio = split.ratio.clamp(min_ratio, max_ratio);
        let first_span = (span * split.ratio).round();

        let (first_rect, splitter_rect, second_rect) = match split.direction {
            SplitDirection::Horizontal => {
                let first = Rect::from_min_max(
                    available.min,
                    pos2(available.left() + first_span, available.bottom()),
                );
                let splitter = Rect::from_min_max(
                    pos2(first.right(), available.top()),
                    pos2(first.right() + SPLITTER, available.bottom()),
                );
                let second = Rect::from_min_max(
                    pos2(splitter.right(), available.top()),
                    available.max,
                );
                (first, splitter, second)
            }
            SplitDirection::Vertical => {
                let first = Rect::from_min_max(
                    available.min,
                    pos2(available.right(), available.top() + first_span),
                );
                let splitter = Rect::from_min_max(
                    pos2(available.left(), first.bottom()),
                    pos2(available.right(), first.bottom() + SPLITTER),
                );
                let second = Rect::from_min_max(
                    pos2(available.left(), splitter.bottom()),
                    available.max,
                );
                (first, splitter, second)
            }
        };

        if ui.input(|input| input.pointer.any_pressed())
            && let Some(pointer) = ui.input(|input| input.pointer.interact_pos())
        {
            if first_rect.contains(pointer) {
                split.active = ActivePane::Primary;
            } else if second_rect.contains(pointer) {
                split.active = ActivePane::Secondary;
            }
        }
        split.last_rects = Some((first_rect, second_rect));

        // Ayırıcı çubuk sürüklenerek bölme boyutu ayarlanır; çift tıkta eşitlenir.
        let splitter_resp = ui
            .interact(
                splitter_rect,
                ui.id().with(("split-divider", self.tabs[self.active].id)),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(match split.direction {
                SplitDirection::Horizontal => egui::CursorIcon::ResizeHorizontal,
                SplitDirection::Vertical => egui::CursorIcon::ResizeVertical,
            })
            .on_hover_text(tr("resize_pane_double_click_to_reset"));
        if splitter_resp.double_clicked() {
            split.ratio = 0.5;
        } else if splitter_resp.dragged() {
            let delta = splitter_resp.drag_delta();
            let offset = match split.direction {
                SplitDirection::Horizontal => delta.x,
                SplitDirection::Vertical => delta.y,
            };
            split.ratio = (split.ratio + offset / span).clamp(min_ratio, max_ratio);
            ui.ctx().request_repaint();
        }
        let line_color = if splitter_resp.hovered() || splitter_resp.dragged() {
            ui.visuals().selection.stroke.color
        } else {
            theme::gray(ui, 86, 184)
        };
        let line_width = if splitter_resp.hovered() || splitter_resp.dragged() {
            2.0_f32
        } else {
            1.5_f32
        };
        let line_points = match split.direction {
            SplitDirection::Horizontal => [
                pos2(splitter_rect.center().x, available.top()),
                pos2(splitter_rect.center().x, available.bottom()),
            ],
            SplitDirection::Vertical => [
                pos2(available.left(), splitter_rect.center().y),
                pos2(available.right(), splitter_rect.center().y),
            ],
        };
        ui.painter()
            .line_segment(line_points, egui::Stroke::new(line_width, line_color));

        let handle_rect = match split.direction {
            SplitDirection::Horizontal => Rect::from_center_size(
                splitter_rect.center(),
                vec2(4.0, (splitter_rect.height() * 0.16).clamp(24.0, 44.0)),
            ),
            SplitDirection::Vertical => Rect::from_center_size(
                splitter_rect.center(),
                vec2((splitter_rect.width() * 0.16).clamp(24.0, 44.0), 4.0),
            ),
        };
        ui.painter().rect_filled(handle_rect, 2, line_color);

        let other_tabs: Vec<(usize, String, Icon, String)> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|&(index, _)| index != self.active)
            .map(|(index, tab)| {
                let icon = if tab.split.is_some() {
                    Icon::SplitHorizontal
                } else {
                    tab.pane_icon()
                };
                (index, tab.tab_bar_title(), icon, tab.tab_bar_tooltip())
            })
            .collect();

        let mut command = None;
        let mut command_pane = None;
        let mut close_which = None;
        let mut detach_which = None;
        let mut picker_result: Option<(ActivePane, PickerAction)> = None;
        let pointer_pos = ui.input(|input| input.pointer.interact_pos().or_else(|| input.pointer.hover_pos()));
        let (ctrl_mod, shift_mod) = ui.input(|input| (input.modifiers.ctrl, input.modifiers.shift));

        for (pane_kind, pane_rect) in [
            (ActivePane::Primary, first_rect),
            (ActivePane::Secondary, second_rect),
        ] {
            let is_active = split.active == pane_kind;
            let pane = match pane_kind {
                ActivePane::Primary => &mut self.tabs[self.active],
                ActivePane::Secondary => &mut *split.secondary,
            };
            let pane_id = pane.id;
            let mut pane_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("split-pane", pane_id))
                    .max_rect(pane_rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            pane_ui.set_clip_rect(ui.clip_rect().intersect(pane_rect));
            let header = pane_header(&mut pane_ui, pane, &mut self.folder_previews, is_active,
                (self.window.get(), self.settings.as_deref(), modal_open));
            if header.selected {
                split.active = pane_kind;
            }
            if header.toggle_picker {
                split.active = pane_kind;
                if pane.browser.path().is_some()
                    || pane.browser.is_computer()
                    || pane.remote.is_some()
                    || pane.web.is_some()
                    || pane.archive.is_some()
                {
                    pane.picker = !pane.picker;
                } else {
                    pane.picker = true;
                }
            }
            if header.detach {
                detach_which = Some(pane_kind);
            }
            if header.close {
                close_which = Some(pane_kind);
            }

            if pane.picker {
                if let Some(action) = show_split_picker(
                    &mut pane_ui,
                    pane_id,
                    &mut self.picker_sections,
                    &other_tabs,
                    &self.favorites,
                    &self.places,
                    &self.ftp_servers,
                ) {
                    picker_result = Some((pane_kind, action));
                }
            } else {
                let mut pane_view = pane.effective_view(self.view);
                let before_view = pane_view;
                let mut pane_display = self.display.clone();
                pane_display.icon_size = pane.effective_icon_size(self.display.icon_size);
                let mut visuals = FileVisuals {
                    colors: &self.folder_colors,
                    previews: &mut self.folder_previews,
                    images: &mut self.image_previews,
                };
                if let Some(cmd) = pane.files(
                    &mut pane_ui,
                    &mut pane_view,
                    &mut pane_display,
                    &mut visuals,
                    busy,
                    &mut self.file_drag,
                ) {
                    command = Some(cmd);
                    command_pane = Some(pane_kind);
                }
                if pane_view != before_view {
                    pane.view = Some(pane_view);
                }
                self.display.detail_columns = pane_display.detail_columns;
                self.display.detail_widths = pane_display.detail_widths;
                if let Some(drag) = self.file_drag.as_mut()
                    && drag.target.is_none()
                    && pane.id != drag.source_pane
                    && pane.remote.is_none()
                    && pane.archive.is_none()
                    && pane.web.is_none()
                    && pointer_pos.is_some_and(|point| pane_rect.contains(point))
                    && let Some(folder) = pane.browser.path()
                    && drag.can_drop_local(folder, ctrl_mod, shift_mod, true)
                {
                    drag.cross_pane = true;
                    drag.target = Some(folder.to_path_buf());
                    drag.target_label = Some(pane.title());
                    paint_drop_highlight(ui.painter(), pane_rect.shrink(2.0), 10, ui);
                }
                Self::maybe_set_web_drop_target(self.file_drag.as_mut(), pane, pane_rect, drag_pointer_pos, ui);
            }
        }

        if let Some(pane_kind) = command_pane {
            split.active = pane_kind;
        }
        self.tabs[self.active].split = Some(split);
        if let Some(pane_kind) = close_which {
            self.tabs[self.active].close_pane(pane_kind);
        } else if let Some(pane_kind) = detach_which {
            self.detach_pane(self.active, pane_kind);
        } else if let Some((pane_kind, action)) = picker_result {
            if let Some(split) = &mut self.tabs[self.active].split {
                split.active = pane_kind;
            }
            match action {
                PickerAction::MergeTab(source_idx) => self.merge_tab_into_pane(source_idx, pane_kind),
                PickerAction::Local(path) => self.visit_local(path),
                PickerAction::Computer => self.visit_computer(false),
                PickerAction::Ftp(profile, path) => self.connect_ftp_path(profile, path, ui.ctx()),
            }
        }
        command
    }
}

enum PickerAction {
    Computer,
    MergeTab(usize),
    Local(PathBuf),
    Ftp(ftp::Profile, Option<String>),
}

struct PaneHeaderResult {
    selected: bool,
    toggle_picker: bool,
    detach: bool,
    close: bool,
}

fn mini_header_button(ui: &mut Ui, icon: Icon, tip: &str, enabled: bool, active: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    let hovered = enabled && (response.hovered() || response.has_focus());
    let hover = ui.ctx().animate_bool_with_time(response.id.with("hover"), hovered, 0.12);
    let painter = ui.painter_at(rect);
    if active {
        let dark = ui.visuals().dark_mode;
        let fill = if dark {
            Color32::from_rgba_unmultiplied(74, 138, 198, 56)
        } else {
            Color32::from_rgba_unmultiplied(42, 108, 174, 34)
        };
        painter.rect_filled(rect, 7, fill);
    } else if hover > 0.01 {
        let alpha = if response.is_pointer_button_down_on() { 44 } else { (hover * 30.0).round() as u8 };
        let fill = if ui.visuals().dark_mode {
            Color32::from_white_alpha(alpha)
        } else {
            Color32::from_black_alpha(alpha)
        };
        painter.rect_filled(rect, 7, fill);
    }
    let dark = ui.visuals().dark_mode;
    let color = if !enabled {
        Color32::from_gray(if dark { 86 } else { 172 })
    } else if active {
        ui.visuals().selection.stroke.color
    } else {
        theme::muted(ui).lerp_to_gamma(ui.visuals().text_color(), hover)
    };
    icons::paint(&painter, rect.center(), icon, 17.0, color);
    let response = if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    response.on_hover_text(tip)
}

fn pane_header(ui: &mut Ui, pane: &mut Tab, previews: &mut FolderPreviews, active: bool,
    (parent, profile, busy): (isize, Option<&Path>, bool)) -> PaneHeaderResult {
    let mut result = PaneHeaderResult {
        selected: false,
        toggle_picker: false,
        detach: false,
        close: false,
    };
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
    let bg = if active {
        theme::gray(ui, 56, 232)
    } else {
        theme::gray(ui, 42, 240)
    };
    ui.painter().rect_filled(row, 6, bg);
    if active {
        let bar = Rect::from_min_max(row.left_top() + vec2(3.0, 7.0), row.left_bottom() + vec2(6.0, -7.0));
        ui.painter().rect_filled(bar, 2, ui.visuals().selection.stroke.color);
    }

    let inner = row.shrink2(vec2(8.0, 4.0));
    let show_nav = !pane.picker && pane.remote.is_none() && pane.web.is_none() && pane.archive.is_none();
    let nav_width: f32 = if show_nav { 4.0 * 28.0 + 3.0 * 3.0 + 10.0 } else { 6.0 };
    let right_count = if pane.picker { 2.0 } else { 3.0 };
    let right_width = right_count * 28.0 + (right_count - 1.0) * 3.0 + 6.0;

    let nav_rect = Rect::from_min_size(inner.min, vec2(nav_width.min(inner.width()), inner.height()));
    let right_rect = Rect::from_min_max(
        pos2((inner.right() - right_width).max(nav_rect.right()), inner.top()),
        inner.max,
    );
    let title_rect = Rect::from_min_max(
        pos2(nav_rect.right(), inner.top()),
        pos2(right_rect.left().max(nav_rect.right() + 1.0), inner.bottom()),
    );

    if show_nav {
        let mut nav_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("pane-nav", pane.id))
                .max_rect(nav_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        nav_ui.set_clip_rect(ui.clip_rect().intersect(nav_rect));
        nav_ui.spacing_mut().item_spacing.x = 3.0;
        let can_back = pane.browser.can_go_back();
        if mini_header_button(&mut nav_ui, Icon::Back, tr("back"), can_back, false).clicked() && can_back {
            pane.cancel_rename();
            pane.address.cancel();
            pane.shortcut = None;
            pane.browser.back();
            result.selected = true;
        }
        let can_forward = pane.browser.can_go_forward();
        if mini_header_button(&mut nav_ui, Icon::Forward, tr("forward"), can_forward, false).clicked() && can_forward {
            pane.cancel_rename();
            pane.address.cancel();
            pane.shortcut = None;
            pane.browser.forward();
            result.selected = true;
        }
        let can_up = pane.browser.can_go_up();
        let up_clicked = mini_header_button(&mut nav_ui, Icon::Up, tr("up"), can_up, false).clicked();
        if can_up && (up_clicked || (active && nav_ui.input_mut(|input| input.consume_key(egui::Modifiers::ALT, Key::ArrowUp)))) {
            pane.cancel_rename();
            pane.address.cancel();
            pane.shortcut = None;
            pane.browser.up();
            result.selected = true;
        }
        if mini_header_button(&mut nav_ui, Icon::Refresh, tr("refresh"), true, false).clicked() {
            pane.cancel_rename();
            pane.address.cancel();
            pane.shortcut = None;
            pane.refresh(previews);
            result.selected = true;
        }
    }

    if !pane.picker && let Some(web) = &mut pane.web {
        let mut address_ui = ui.new_child(egui::UiBuilder::new()
            .id_salt(("split-web-address", pane.id)).max_rect(title_rect)
            .layout(Layout::left_to_right(Align::Center)));
        address_ui.set_clip_rect(ui.clip_rect().intersect(title_rect));
        result.selected |= web.split_address(&mut address_ui, pane.id, parent, profile, busy, active);
    } else {
        let title = pane.title();
        let tip = pane.pane_tooltip();
        let body_resp = ui
            .interact(title_rect, ui.id().with(("pane-select", pane.id)), Sense::click())
            .on_hover_text(tip);
        if body_resp.clicked() {
            result.selected = true;
        }
        let text_color = if active {
            ui.visuals().text_color()
        } else {
            theme::muted(ui)
        };
        let galley = WidgetText::from(title).into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            (title_rect.width() - 8.0).max(1.0),
            TextStyle::Button,
        );
        ui.painter().galley(
            pos2(title_rect.left() + 4.0, title_rect.center().y - galley.size().y * 0.5),
            galley,
            text_color,
        );

    }

    let mut right_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("pane-actions", pane.id))
            .max_rect(right_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    right_ui.set_clip_rect(ui.clip_rect().intersect(right_rect));
    right_ui.spacing_mut().item_spacing.x = 3.0;
    if mini_header_button(&mut right_ui, Icon::Close, tr("close_this_pane"), true, false).clicked() {
        result.close = true;
    }
    if !pane.picker && mini_header_button(&mut right_ui, Icon::Tab, tr("detach_as_a_separate_tab"), true, false).clicked() {
        result.detach = true;
    }
    if mini_header_button(&mut right_ui, Icon::Grid, tr("choose_a_location_or_tab"), true, pane.picker).clicked() {
        result.toggle_picker = true;
    }
    result
}

// Bölünmüş alan boşken açık sekmeleri, Hızlı Erişim'i, Konumlar'ı ve FTP sunucularını listeler.
fn show_split_picker(
    ui: &mut Ui,
    pane_id: u64,
    sections: &mut SplitPickerSections,
    other_tabs: &[(usize, String, Icon, String)],
    favorites: &[PathBuf],
    places: &[(String, PathBuf)],
    ftp_servers: &[ftp::Profile],
) -> Option<PickerAction> {
    let mut action = None;
    ui.add_space(6.0);
    egui::ScrollArea::vertical()
        .id_salt(("split-picker", pane_id))
        .drag_to_scroll(false)
        .show(ui, |ui| {
            let content_width = ui.available_width().min(420.0);
            ui.set_max_width(content_width);
            ui.spacing_mut().item_spacing.y = 5.0;

            ui.label(RichText::new(tr("split_pane")).size(16.0).strong());
            ui.label(
                RichText::new(tr("select_the_open_tab_folder_or_ftp_location_to_display_in_this_pane"))
                    .size(12.5)
                    .color(theme::muted(ui)),
            );
            ui.add_space(6.0);

            if !other_tabs.is_empty() {
                section_header(ui, tr("open_tabs"), &mut sections.tabs_collapsed);
                if !sections.tabs_collapsed {
                    for (index, title, icon, tip) in other_tabs {
                        if icons::navigation(ui, *icon, Some(title), tip, content_width, false).clicked() {
                            action = Some(PickerAction::MergeTab(*index));
                        }
                    }
                }
                ui.add_space(6.0);
            }

            if !favorites.is_empty() {
                section_header(ui, tr("quick_access"), &mut sections.favorites_collapsed);
                if !sections.favorites_collapsed {
                    for path in favorites {
                        let name = folder_name(path);
                        let tip = format!("{name}\n{}", path.display());
                        if icons::navigation(ui, Icon::BookmarkSaved, Some(&name), &tip, content_width, false)
                            .clicked()
                        {
                            action = Some(PickerAction::Local(path.clone()));
                        }
                    }
                }
                ui.add_space(6.0);
            }

            section_header(ui, tr("locations"), &mut sections.places_collapsed);
            if !sections.places_collapsed {
                let label = tr("this_pc");
                if icons::navigation(ui, Icon::Computer, Some(label), label, content_width, false).clicked() {
                    action = Some(PickerAction::Computer);
                }
                for (name, path) in places {
                    let icon = if path.parent().is_some() { Icon::Home } else { Icon::Drive };
                    let tip = format!("{name}\n{}", path.display());
                    if icons::navigation(ui, icon, Some(name), &tip, content_width, false).clicked() {
                        action = Some(PickerAction::Local(path.clone()));
                    }
                }
                ui.add_space(6.0);
            }

            if !ftp_servers.is_empty() {
                section_header(ui, tr("ftp_servers"), &mut sections.ftp_collapsed);
                if !sections.ftp_collapsed {
                    for profile in ftp_servers {
                        let tip = format!("{}\n{}", profile.name, profile.endpoint());
                        if icons::navigation(ui, Icon::Server, Some(&profile.name), &tip, content_width, false)
                            .clicked()
                        {
                            action = Some(PickerAction::Ftp(profile.clone(), None));
                        }
                        if !profile.bookmarks.is_empty() {
                            ui.indent(("picker-ftp-bm", &profile.name), |ui| {
                                let nested_width = ui.available_width().min(content_width - 14.0).max(1.0);
                                for bookmark in &profile.bookmarks {
                                    let label = remote_bookmark_label(bookmark);
                                    let bm_tip = format!("{} → {bookmark}", profile.name);
                                    if icons::navigation(
                                        ui,
                                        Icon::BookmarkSaved,
                                        Some(&label),
                                        &bm_tip,
                                        nested_width,
                                        false,
                                    )
                                    .clicked()
                                    {
                                        action = Some(PickerAction::Ftp(profile.clone(), Some(bookmark.clone())));
                                    }
                                }
                            });
                        }
                    }
                }
            }
        });
    action
}

fn swap_tab_contents(left: &mut Tab, right: &mut Tab) {
    std::mem::swap(&mut left.id, &mut right.id);
    std::mem::swap(&mut left.remote, &mut right.remote);
    std::mem::swap(&mut left.web, &mut right.web);
    std::mem::swap(&mut left.browser, &mut right.browser);
    std::mem::swap(&mut left.address, &mut right.address);
    std::mem::swap(&mut left.query, &mut right.query);
    std::mem::swap(&mut left.filtered, &mut right.filtered);
    std::mem::swap(&mut left.show_hidden, &mut right.show_hidden);
    std::mem::swap(&mut left.selected, &mut right.selected);
    std::mem::swap(&mut left.selection_anchor, &mut right.selection_anchor);
    std::mem::swap(&mut left.item_context, &mut right.item_context);
    std::mem::swap(&mut left.context_popup, &mut right.context_popup);
    std::mem::swap(&mut left.reset_scroll, &mut right.reset_scroll);
    std::mem::swap(&mut left.message, &mut right.message);
    std::mem::swap(&mut left.shortcut, &mut right.shortcut);
    std::mem::swap(&mut left.pending_rename, &mut right.pending_rename);
    std::mem::swap(&mut left.rename, &mut right.rename);
    std::mem::swap(&mut left.selection_box, &mut right.selection_box);
    std::mem::swap(&mut left.dragging_column, &mut right.dragging_column);
    std::mem::swap(&mut left.view, &mut right.view);
    std::mem::swap(&mut left.icon_size, &mut right.icon_size);
    std::mem::swap(&mut left.picker, &mut right.picker);
}

impl eframe::App for Nfm {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let close_requested = ctx.input(|input| input.viewport().close_requested());
        if close_requested && !self.allow_close {
            if self.operation.as_ref().is_some_and(|operation| operation.transfer.is_some()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd_to(transfer::viewport_id(), egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd_to(transfer::viewport_id(), egui::ViewportCommand::Focus);
            } else if self.tabs.len() > 1 {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_confirm = true;
                self.remember_session_on_close = true;
            } else {
                self.remember_session_on_close = true;
                self.save_session();
                self.allow_close = true;
                ftp::conflicts::close_all(ctx);
            }
        } else if close_requested && self.allow_close {
            ftp::conflicts::close_all(ctx);
        }
        let native_scale = ctx.input(|input| input.viewport().native_pixels_per_point.unwrap_or(1.0));
        let mask = computer::mask();
        if self.drive_mask != mask {
            self.drive_mask = mask;
            self.places.truncate(usize::from(self.home.is_some()));
            self.places.extend(computer::roots(mask).map(|(letter, path)| (format!("{letter}:"), path)));
        }
        ctx.request_repaint_after(Duration::from_secs(2));
        let previous_display = self.display.clone();
        self.window_corners.update(self.window.get(), native_scale, !previous_display.light_theme);
        let surfaces = theme::surfaces(previous_display.light_theme);
        let previous_view = self.view;
        let remote_prompt = self.tabs[self.active].has_prompt_all();
        let modal_open = self.file_prompt.is_some()
            || self.color_dialog.is_some()
            || self.ftp_editor.is_some()
            || self.drop_menu.is_some()
            || self.extract_dialog.is_some()
            || self.compress_dialog.is_some()
            || self.archive_password_dialog.is_some()
            || self.paste_dialog.is_some()
            || self.close_confirm
            || self.restore_session_prompt.is_some()
            || remote_prompt || ftp::conflicts::is_open(ctx) || web::device_manager_open(ctx);
        if let Some(drag) = &mut self.file_drag {
            drag.cross_pane = false;
            drag.target = None;
            drag.ftp_target = None;
            drag.target_label = None;
            drag.web_target = None;
        }
        let terminal_focused = !modal_open && self.terminal.handle_input(ctx);
        if !terminal_focused && !modal_open {
            self.tab_shortcuts(ctx);
            self.handle_zoom_wheel(ctx);
        }
        self.poll_operation();
        self.poll_archive_op();
        self.poll_web_drop(ctx);
        self.details_pane.poll(ctx);
        self.clipboard_center.poll(self.window.get(), usize::from(self.display.clipboard_history_limit));
        self.updates.poll(ctx);
        self.folder_previews.begin_frame();
        self.image_previews.begin_frame(ctx);
        let mut pending_actions = Vec::new();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if index != self.active {
                tab.cancel_inactive_all();
            }
            pending_actions.extend(tab.poll_all(&self.folder_sorts));
        }
        for action in pending_actions {
            match action {
                PendingShortcutAction::NewTab(path) => self.add_tab(Some(path)),
                PendingShortcutAction::OpenInSplit(path) => self.open_in_split(Some(path)),
                PendingShortcutAction::NewWindow(path) => self.open_new_window(Some(path)),
            }
        }

        let tab = &mut self.tabs[self.active];
        if let Some(web) = &mut tab.web { web.poll(ctx, tab.id); }
        if let Some(split) = &mut tab.split && let Some(web) = &mut split.secondary.web {
            web.poll(ctx, split.secondary.id);
        }
        let caption = tab.tab_bar_title();
        chrome::title_bar(ctx, &caption, surfaces.window);
        egui::TopBottomPanel::bottom("status").show_separator_line(false).frame(
            panel_surface(surfaces.footer, egui::Margin::symmetric(16, 8), 10)
        ).show(ctx, |ui| {
            ui.set_min_height(ui.spacing().interact_size.y);
            if !self.show_web_drop_status(ui) {
                self.tabs[self.active].active_pane_mut().status(ui, &mut self.settings_error,
                    self.operation.as_ref(), self.archive_op.as_ref(), &mut self.operation_notice);
            }
            self.updates.notice(ui, &mut self.display.dismissed_update);
        });
        egui::TopBottomPanel::top("tabs-strip").show_separator_line(false).frame(
            panel_surface(surfaces.tabs, egui::Margin::symmetric(14, 5), 12)
        ).show(ctx, |ui| self.tab_bar(ui));
        let busy = self.operation.is_some() || self.archive_op.is_some() || modal_open;
        let bookmark = egui::TopBottomPanel::top("toolbar").show_separator_line(false).frame(
            panel_surface(surfaces.toolbar, egui::Margin::symmetric(14, 4), 13)
        ).show(ctx, |ui| toolbar_area(ui, |ui| {
            let split = self.tabs[self.active].split.is_some();
            let pane = self.tabs[self.active].active_pane_mut();
            if !pane.picker && let Some(web) = &mut pane.web {
                web.toolbar(ui, pane.id, self.window.get(), self.settings.as_deref(), modal_open,
                    &self.web_bookmarks, split).map(BookmarkTarget::Web)
            } else {
                pane.toolbar(ui, &mut self.folder_previews, busy, &self.favorites)
            }
        })).inner;
        if let Some(drag) = &mut self.file_drag
            && self.tabs[self.active].active_pane().remote.is_none()
            && self.tabs[self.active].active_pane().archive.is_none()
            && let Some(pointer) = ctx.input(|input| input.pointer.interact_pos().or_else(|| input.pointer.hover_pos()))
            && let Some((folder, rect)) = self.tabs[self.active].active_pane().address.hovered_drop_target(pointer)
            && drag.can_drop_local(
                &folder,
                ctx.input(|input| input.modifiers.ctrl),
                ctx.input(|input| input.modifiers.shift),
                false,
            )
        {
            drag.target = Some(folder.clone());
            drag.target_label = Some(folder_name(&folder));
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::new("drop-highlight")));
            painter.rect_filled(rect, 5, Color32::from_rgba_unmultiplied(76, 152, 232, 46));
            painter.rect_stroke(
                rect,
                5,
                egui::Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(92, 168, 245, 210)),
                egui::StrokeKind::Inside,
            );
        }
        match bookmark {
            Some(BookmarkTarget::Local(path)) => {
                self.update_favorite(&path, !self.favorites.contains(&path));
                ctx.request_repaint();
            }
            Some(BookmarkTarget::Web(bookmark)) => {
                self.toggle_web_bookmark(bookmark);
                ctx.request_repaint();
            }
            Some(BookmarkTarget::Remote { server, path }) => {
                self.toggle_ftp_bookmark(&server, &path);
                ctx.request_repaint();
            }
            None => {}
        }
        let places_width = if self.display.sidebar_collapsed { 48.0 } else { 156.0 };
        egui::SidePanel::left("places").exact_width(places_width).resizable(false).show_separator_line(false)
            .frame(panel_surface(surfaces.sidebar, egui::Margin::symmetric(10, 14), 12))
            .show(ctx, |ui| self.sidebar(ui));
        if self.terminal.visible() {
            let space = ctx.available_rect();
            let frame = panel_surface(surfaces.footer, egui::Margin::symmetric(10, 8), 12);
            match self.terminal.dock {
                terminal::Dock::Bottom => egui::TopBottomPanel::bottom("terminal-bottom")
                    .resizable(true).default_height(225.0).height_range(130.0..=(space.height() * 0.65).max(130.0))
                    .show_separator_line(false).frame(frame).show(ctx, |ui| self.terminal.show(ui)),
                terminal::Dock::Right => egui::SidePanel::right("terminal-right")
                    .resizable(true).default_width(360.0).width_range(240.0..=(space.width() * 0.65).max(240.0))
                    .show_separator_line(false).frame(frame).show(ctx, |ui| self.terminal.show(ui)),
            };
        }
        if self.display.details_pane {
            let (selected_count, selected_total_size, current_folder, target) = {
                let pane = self.tabs[self.active].active_pane();
                if pane.picker || pane.remote.is_some() || pane.web.is_some() || pane.archive.is_some() {
                    (0usize, None, None, None)
                } else {
                    let count = pane.selected.len();
                    let total_size = (count > 1).then(|| {
                        let mut sum = 0_u64;
                        let mut any_size = false;
                        for &idx in &pane.selected {
                            if let Some(entry) = pane.browser.entries().get(idx)
                                && let Some(s) = entry.size
                            {
                                sum += s;
                                any_size = true;
                            }
                        }
                        any_size.then_some(sum)
                    }).flatten();
                    let target = pane
                        .single_selection()
                        .and_then(|idx| pane.browser.entries().get(idx))
                        .map(|entry| details_pane::PreviewTarget {
                            path: entry.path.clone(),
                            is_dir: entry.is_dir,
                            size: entry.size,
                            modified: entry.modified,
                            created: entry.created,
                        });
                    (count, total_size, pane.browser.path().map(Path::to_path_buf), target)
                }
            };
            self.details_pane.sync_selection(
                target,
                self.window.get(),
                self.settings.as_deref(),
                previous_display.light_theme,
                ctx,
            );
            let details_frame = panel_surface(surfaces.sidebar, egui::Margin::symmetric(12, 12), 14);
            let details_action = egui::SidePanel::right("details-pane")
                .resizable(true)
                .default_width(330.0)
                .width_range(240.0..=560.0)
                .show_separator_line(false)
                .frame(details_frame)
                .show(ctx, |ui| {
                    self.details_pane.show(ui, selected_count, selected_total_size, current_folder.as_deref())
                })
                .inner;
            if let Some(act) = details_action {
                match act {
                    details_pane::DetailsAction::Open(path) => {
                        if path.is_dir() {
                            self.visit_local(path);
                        } else if archive::is_archive(&path) {
                            self.tabs[self.active].active_pane_mut().open_archive(path, ctx);
                        } else if let Err(error) = open_file(&path) {
                            self.operation_notice = Some(trf(
                                "could_not_open_file",
                                &[("0", folder_name(&path)), ("error", error.to_string())],
                            ));
                        }
                    }
                    details_pane::DetailsAction::CopyPath(path) => {
                        ctx.copy_text(path.display().to_string());
                        self.operation_notice = Some(tr("path_copied_to_the_clipboard").into());
                    }
                    details_pane::DetailsAction::Properties(path) => {
                        self.open_properties(ctx, path);
                    }
                    details_pane::DetailsAction::ClosePane => {
                        self.display.details_pane = false;
                    }
                }
            }
        } else {
            self.details_pane.deactivate_web();
        }
        let editing_name = self.tabs[self.active].active_pane().rename.is_some();
        let action = egui::CentralPanel::default().frame(
            panel_surface(surfaces.files, egui::Margin::symmetric(21, 13), 20)
        ).show(ctx, |ui| self.show_split_panes(ui, busy, modal_open)).inner;
        if let Some((server, path)) = self.tabs[self.active].take_bookmark_toggle_all() {
            self.toggle_ftp_bookmark(&server, &path);
            ctx.request_repaint();
        }
        if let Some(req) = self.tabs[self.active].take_archive_extract_all() {
            self.extract_dialog = Some(archive::ExtractDialog::new(
                req.archive,
                req.selected,
                req.default_subfolder,
                req.password,
            ));
        }
        self.tabs[self.active].show_archive_modals_all(ctx);
        self.handle_file_drag(ctx);
        self.show_drop_menu(ctx);
        ftp::conflicts::show(ctx);
        self.show_ftp_hover_popup(ctx, modal_open);
        self.show_sidebar_hover_popup(ctx, modal_open);
        let keyboard_command = if action.is_none() && !modal_open && !terminal_focused && !busy
            && self.file_drag.is_none() && !editing_name && !glass::is_context_menu_open(ctx)
        {
            self.tabs[self.active].active_pane_mut().folder_keyboard(ctx)
        } else {
            None
        };
        let paste = self.paste_pressed.replace(false);
        if !modal_open
            && let Some(command) = action.or(keyboard_command).or_else(|| {
                if editing_name || terminal_focused {
                    None
                } else {
                    self.tabs[self.active].active_pane().file_shortcut(ctx, paste)
                }
            })
        {
            self.file_command(ctx, command);
        }
        if let Some(dialog) = &mut self.paste_dialog {
            match dialog.show(ctx) {
                clipboard_center::PasteDialogOutcome::Pending => {}
                clipboard_center::PasteDialogOutcome::Cancelled => self.paste_dialog = None,
                clipboard_center::PasteDialogOutcome::Saved { folder, file_name } => {
                    self.paste_dialog = None;
                    self.refresh_folder_across_tabs(&folder);
                    self.operation_notice = Some(trf("clipboard_saved_file", &[("name", file_name)]));
                    ctx.request_repaint();
                }
            }
        }
        let active_local_folder = {
            let pane = self.tabs[self.active].active_pane();
            if pane.web.is_none() && pane.remote.is_none() && pane.archive.is_none() && !pane.is_computer() {
                pane.browser.path().map(Path::to_path_buf)
            } else {
                None
            }
        };
        if let Some(popup_action) = self.clipboard_center.show_popup(
            ctx,
            self.clipboard_button_rect,
            active_local_folder.is_some() && !busy,
            &mut self.display.clipboard_history_limit,
            self.window.get(),
        ) {
            match popup_action {
                clipboard_center::PopupAction::SaveImage { png } => {
                    if let Some(folder) = active_local_folder {
                        self.save_clipboard_image(ctx, folder, png);
                    }
                }
                clipboard_center::PopupAction::SaveText { text, format } => {
                    if let Some(folder) = active_local_folder {
                        self.save_clipboard_text(ctx, folder, text, Some(format));
                    }
                }
                clipboard_center::PopupAction::PastePaths { paths } => {
                    if let Some(folder) = active_local_folder && !busy {
                        self.start_operation(file_ops::Job::Transfer {
                            paths,
                            folder,
                            cut: false,
                            sequence: None,
                        });
                    }
                }
                clipboard_center::PopupAction::Notice(message) => {
                    self.operation_notice = Some(message);
                }
            }
        }
        if let Some(prompt) = &mut self.file_prompt {
            match prompt.show(ctx) {
                PromptResult::Pending => {}
                PromptResult::Cancel => self.file_prompt = None,
                PromptResult::Submit(job) => {
                    self.file_prompt = None;
                    self.start_operation(job);
                }
            }
        }
        if let Some(dialog) = &mut self.color_dialog {
            let preview = self.folder_previews.get(&dialog.path, self.display.show_hidden);
            match dialog.show(ctx, preview) {
                ColorAction::Pending => {}
                ColorAction::Cancel => self.color_dialog = None,
                ColorAction::Apply(color) => {
                    let mut colors = self.folder_colors.clone();
                    colors.set(dialog.path.clone(), color);
                    self.color_dialog = None;
                    self.save_folder_colors(colors);
                    ctx.request_repaint();
                }
            }
        }
        if let Some(mut editor) = self.ftp_editor.take() {
            match editor.show(ctx) {
                ftp::EditAction::Pending => self.ftp_editor = Some(editor),
                ftp::EditAction::Cancel => {}
                ftp::EditAction::Save(profile) => {
                    let original = editor.original.clone();
                    match self.update_ftp(original.as_ref(), Some(profile.clone())) {
                        Ok(()) => {
                            self.settings_error = None;
                            self.replace_or_connect_ftp(original.as_ref(), profile, ctx);
                            ctx.request_repaint();
                        }
                        Err(error) => {
                            editor.error = Some(error.to_string());
                            self.ftp_editor = Some(editor);
                        }
                    }
                }
            }
        }
        if let Some(mut dialog) = self.extract_dialog.take() {
            match dialog.show(ctx) {
                archive::DialogOutcome::Pending => self.extract_dialog = Some(dialog),
                archive::DialogOutcome::Cancel => {}
                archive::DialogOutcome::Submit(kind) => self.start_archive_op(kind),
            }
        }
        if let Some(mut dialog) = self.compress_dialog.take() {
            match dialog.show(ctx) {
                archive::DialogOutcome::Pending => self.compress_dialog = Some(dialog),
                archive::DialogOutcome::Cancel => {}
                archive::DialogOutcome::Submit(kind) => self.start_archive_op(kind),
            }
        }
        if let Some(mut dialog) = self.archive_password_dialog.take() {
            match dialog.show(ctx) {
                archive::DialogOutcome::Pending => self.archive_password_dialog = Some(dialog),
                archive::DialogOutcome::Cancel => {}
                archive::DialogOutcome::Submit(kind) => self.start_archive_op(kind),
            }
        }
        self.show_close_confirm_modal(ctx);
        self.show_restore_session_modal(ctx);
        let closing = self.allow_close && close_requested;
        if closing && self.settings_open {
            self.settings_open = false;
            self.settings_window_pos = None;
            ctx.send_viewport_cmd_to(display::settings_viewport_id(), egui::ViewportCommand::Close);
        } else {
            self.show_settings_window(ctx);
        }
        if self.completed_transfer.as_ref().is_some_and(|transfer| transfer.expired()) {
            self.completed_transfer = None;
        }
        let transfer = self.operation.as_ref().and_then(|operation| operation.transfer.as_deref())
            .or(self.completed_transfer.as_deref());
        if !closing && let Some(transfer) = transfer {
            transfer.show(ctx, self.display.light_theme);
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if !closing {
            self.show_properties(ctx);
        }
        // Yeni açılan ek pencereler (Ayarlar, Özellikler, İşlem) ilk karede yuvarlatılmış köşe alsın.
        self.window_corners.update(self.window.get(), native_scale, !self.display.light_theme);
        if previous_view != self.view {
            for tab in &mut self.tabs {
                tab.reset_scroll_all();
            }
            ctx.request_repaint();
            if self.settings_open {
                ctx.request_repaint_of(display::settings_viewport_id());
            }
            if let Some(directory) = &self.settings
                && let Err(error) = self.view.save(&directory.join("view.txt"))
            {
                self.settings_error = Some(trf("could_not_save_the_view_preference", &[("error", format!("{}", error))]));
                ctx.request_repaint();
            }
        }
        if previous_display != self.display {
            if previous_display.language != self.display.language {
                i18n::set_language(self.display.language);
                if self.home.is_some() && let Some((name, _)) = self.places.first_mut() {
                    *name = tr("home_folder").to_owned();
                }
                if self.settings_open {
                    let settings_id = display::settings_viewport_id();
                    ctx.send_viewport_cmd_to(
                        settings_id,
                        egui::ViewportCommand::Title(display::settings_window_title()),
                    );
                }
                ctx.request_repaint();
            }
            if previous_display.light_theme != self.display.light_theme {
                theme::apply(ctx, self.display.light_theme);
            }
            if self.settings_open {
                ctx.request_repaint_of(display::settings_viewport_id());
            }
            for tab in &mut self.tabs {
                tab.set_show_hidden_all(self.display.show_hidden);
            }
            if let Some(directory) = &self.settings
                && let Err(error) = self.display.save(directory)
            {
                self.settings_error = Some(trf("could_not_save_display_settings", &[("error", format!("{}", error))]));
                ctx.request_repaint();
            }
        }
        if self.operation.is_some() || self.archive_op.is_some() || self.web_drop.is_some() || self.tabs.iter().any(Tab::is_busy_all) {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        if self.file_drag.is_some() || self.scheduled_web_drop.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        let tab = &self.tabs[self.active];
        let context_open = |pane: &Tab| {
            pane.context_popup.is_open()
                || pane.remote.as_ref().is_some_and(ftp::RemoteTab::context_open)
                || pane.archive.as_ref().is_some_and(archive::ArchiveTab::context_open)
        };
        let pane_menu = context_open(tab) || tab.split.as_ref().is_some_and(|split| context_open(&split.secondary));
        // Dosya sürüklenirken WebView2 açık kalır ki kullanıcı Gmail ve yükleme sayfalarına doğrudan bırakabilsin.
        // Sol panel ve sekme çubuğu sağ tık menüleri de WebView2 tarafından kırpılmaması için kontrol edilir.
        let device_manager_was_open = web::device_manager_open(ctx);
        web::show_device_manager(ctx, self.settings.as_deref());
        let web_visible = !device_manager_was_open && !pane_menu && !closing && !modal_open && self.file_prompt.is_none()
            && self.color_dialog.is_none() && self.ftp_editor.is_none() && self.drop_menu.is_none()
            && self.extract_dialog.is_none() && self.compress_dialog.is_none() && self.archive_password_dialog.is_none()
            && self.paste_dialog.is_none() && !self.clipboard_center.is_open()
            && self.drag_reorder.is_none() && self.ftp_hover_popup.is_none()
            && self.sidebar_hover_popup.is_none()
            && !glass::is_context_menu_open(ctx)
            && !ctx.memory(|memory| memory.any_popup_open());
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            let visible = index == self.active && web_visible;
            let primary_focused = tab.web.as_mut().is_some_and(|web| web.present(visible, ctx.pixels_per_point()));
            if let Some(split) = &mut tab.split {
                let secondary_focused = split.secondary.web.as_mut()
                    .is_some_and(|web| web.present(visible, ctx.pixels_per_point()));
                if primary_focused || secondary_focused {
                    split.active = if secondary_focused { ActivePane::Secondary } else { ActivePane::Primary };
                    ctx.request_repaint();
                }
            }
        }
        self.details_pane.present(self.display.details_pane && web_visible, ctx.pixels_per_point());
        self.finish_drag_reorder(ctx);
        chrome::resize_border(ctx);
        self.window_tracker.observe(ctx, self.settings.as_deref());
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        if !self.allow_close {
            self.save_session();
        }
        self.details_pane.on_exit();
        self.clipboard_center.on_exit();
        for tab in &mut self.tabs {
            tab.web = None;
            if let Some(split) = &mut tab.split {
                split.secondary.web = None;
            }
        }
        self.window_tracker.flush(self.settings.as_deref());
        if let Some(gl) = gl {
            self.backdrop.destroy(gl);
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::surfaces(self.display.light_theme).window.to_normalized_gamma_f32()
    }
}

fn same_path_ci(left: &Path, right: &Path) -> bool {
    let normalize = |path: &Path| -> String {
        let text = path.as_os_str().to_string_lossy();
        let trimmed = text.trim_end_matches(['\\', '/']);
        if trimmed.len() == 2 && trimmed.ends_with(':') {
            format!("{trimmed}\\")
        } else {
            trimmed.to_owned()
        }
    };
    normalize(left).eq_ignore_ascii_case(&normalize(right))
}

fn is_self_or_descendant(paths: &[PathBuf], folder: &Path) -> bool {
    paths.iter().any(|source| {
        folder.ancestors().any(|ancestor| same_path_ci(ancestor, source))
    })
}

fn all_in_folder(paths: &[PathBuf], folder: &Path) -> bool {
    !paths.is_empty()
        && paths
            .iter()
            .all(|source| source.parent().is_some_and(|parent| same_path_ci(parent, folder)))
}

fn path_volume_ci(path: &Path) -> Option<String> {
    match path.components().next()? {
        std::path::Component::Prefix(prefix) => Some(prefix.as_os_str().to_string_lossy().to_ascii_lowercase()),
        _ => None,
    }
}

fn same_volume_as_sources(paths: &[PathBuf], folder: &Path) -> bool {
    let Some(target_volume) = path_volume_ci(folder) else {
        return true;
    };
    !paths.is_empty()
        && paths
            .iter()
            .all(|source| path_volume_ci(source).as_deref() == Some(target_volume.as_str()))
}

// Sol tıkla sürükle-bırak işleminde taşıma mı kopyalama mı yapılacağını belirler.
fn resolve_primary_drag_cut(paths: &[PathBuf], folder: &Path, ctrl: bool, shift: bool, cross_pane: bool) -> bool {
    if shift && !ctrl {
        true
    } else if ctrl && !shift {
        false
    } else if cross_pane {
        false
    } else {
        same_volume_as_sources(paths, folder)
    }
}

fn can_drop_into(
    paths: &[PathBuf],
    folder: &Path,
    button: FileDragButton,
    ctrl: bool,
    shift: bool,
    cross_pane: bool,
) -> bool {
    if paths.is_empty() || is_self_or_descendant(paths, folder) {
        return false;
    }
    if button == FileDragButton::Primary
        && resolve_primary_drag_cut(paths, folder, ctrl, shift, cross_pane)
        && all_in_folder(paths, folder)
    {
        return false;
    }
    true
}

fn paint_drop_highlight(painter: &egui::Painter, rect: Rect, radius: u8, ui: &Ui) {
    let _ = ui;
    painter.rect_filled(rect, radius, Color32::from_rgba_unmultiplied(76, 152, 232, 46));
    painter.rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(92, 168, 245, 210)),
        egui::StrokeKind::Inside,
    );
}

fn drag_summary(paths: &[PathBuf]) -> String {
    if paths.len() == 1 {
        folder_name(&paths[0])
    } else {
        trf("items_3", &[("0", format!("{}", paths.len()))])
    }
}

fn remote_bookmark_label(path: &str) -> String {
    path.rsplit('/').find(|segment| !segment.is_empty()).unwrap_or("/").into()
}

fn folder_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

fn open_file(path: &Path) -> io::Result<()> {
    let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // The UTF-16 path remains alive for the call. Null pointers select the default verb and parameters.
    let result = unsafe {
        ShellExecuteW(std::ptr::null_mut(), null(), wide_path.as_ptr(), null(), null(), SW_SHOWNORMAL)
    } as isize;
    if result > 32 {
        Ok(())
    } else {
        Err(io::Error::other(trf("windows_shell_error_code", &[("result", format!("{}", result))])))
    }
}

// Yeni sekme ve pencere açılırken geçerli başlangıç klasörünü etkin sekmeden önce tercih eder.
fn resolve_new_tab_folder(
    startup: Option<PathBuf>,
    active_folder: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    startup
        .filter(|path| path.is_dir())
        .or(active_folder)
        .or(home)
        .or_else(|| env::current_dir().ok())
}

fn parse_launch_args<I>(args: I) -> (bool, Option<PathBuf>)
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    let mut new_window = false;
    let mut start = None;
    for arg in args.into_iter().skip(1) {
        if arg == "--new-window" {
            new_window = true;
        } else if start.is_none() && !arg.is_empty() {
            start = Some(PathBuf::from(arg));
        }
    }
    (new_window, start)
}

// Aynı yürütülebilir dosyadan bağımsız ikinci bir uygulama penceresi başlatır.
fn spawn_new_window(path: Option<&Path>) -> io::Result<()> {
    let exe = env::current_exe()?;
    let mut command = std::process::Command::new(exe);
    command.arg("--new-window");
    if let Some(folder) = path {
        command.arg(folder);
    }
    command.spawn().map(|_| ())
}

fn main() -> eframe::Result {
    if env::args_os().nth(1).is_some_and(|arg| arg == folder_default::RESTORE_ON_UNINSTALL) {
        std::process::exit(i32::from(folder_default::uninstall().is_err()));
    }
    let window = Rc::new(Cell::new(0));
    let paste_pressed = Rc::new(Cell::new(false));
    let hook_window = Rc::clone(&window);
    let hook_paste = Rc::clone(&paste_pressed);
    let (is_new_window, cli_start) = parse_launch_args(env::args_os());
    let initial_window = settings_directory()
        .as_deref()
        .and_then(chrome::WindowPlacement::read)
        .map(|placement| if is_new_window { placement.cascaded(34.0) } else { placement });
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1080.0, 690.0])
        .with_min_inner_size([720.0, 440.0])
        .with_decorations(false)
        .with_icon(glass::application_icon());
    if let Some(placement) = initial_window {
        viewport = placement.apply(viewport);
    }
    let options = eframe::NativeOptions {
        viewport,
        event_loop_builder: Some(Box::new(move |builder| {
            builder.with_msg_hook(move |message| {
                // Winit's egui integration only emits Paste for text clipboard formats.
                // Observe the key separately so filesystem clipboard data gets the same shortcut.
                let message = unsafe { &*message.cast::<MSG>() };
                if message.hwnd as isize == hook_window.get()
                    && message.message == WM_KEYDOWN && message.wParam == b'V' as usize
                    && message.lParam & (1 << 30) == 0
                    && unsafe { GetKeyState(i32::from(VK_CONTROL)) } < 0
                {
                    hook_paste.set(true);
                }
                false
            });
        })),
        ..Default::default()
    };
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    let apartment = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let result = eframe::run_native("NobodyFileManager", options,
        Box::new(move |cc| Ok(Box::new(Nfm::new(cc, window, paste_pressed, cli_start, initial_window)))));
    if apartment {
        unsafe { CoUninitialize() };
    }
    result
}

#[cfg(test)]
mod file_panel_tests {
    use super::*;
    use egui::{Rect, pos2, vec2};
    use std::fs;

    fn text_position(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(shape) if shape.galley.text() == text => Some(shape.pos),
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_position(shape, text)),
            _ => None,
        }
    }

    fn finish_loading(tab: &mut Tab) {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while tab.browser.loading().is_some() {
            assert!(std::time::Instant::now() < deadline);
            tab.poll();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn web_and_folder_toolbars_take_the_same_height() {
        let ctx = egui::Context::default();
        let mut previews = FolderPreviews::new(&ctx);
        let mut folder = Tab::new(0, None, false);
        let mut web = web::Tab::new();
        let mut heights = Vec::new();
        for is_web in [false, true] {
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(720.0, 440.0))),
                ..Default::default()
            }, |ctx| {
                let row = egui::TopBottomPanel::top("toolbar-height-test").show(ctx, |ui| toolbar_area(ui, |ui| {
                    if is_web {
                        web.toolbar(ui, 1, 0, None, false, &[], false);
                    } else {
                        folder.toolbar(ui, &mut previews, false, &[]);
                    }
                }));
                heights.push(row.response.rect.height());
            });
        }
        assert_eq!(heights[0], heights[1]);
    }

    #[test]
    fn toolbar_search_stays_beside_the_breadcrumbs_at_minimum_width() {
        let ctx = egui::Context::default();
        let mut previews = FolderPreviews::new(&ctx);
        let mut tab = Tab::new(0, None, false);
        tab.address.set_path(Path::new(r"C:\Uzun klasör adı\Başka bir uzun klasör adı\Projeler\Belgeler"));
        let output = ctx.run(egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(720.0, 440.0))),
            ..Default::default()
        }, |ctx| {
            egui::TopBottomPanel::top("toolbar-test").show(ctx, |ui| tab.toolbar(ui, &mut previews, false, &[]));
        });
        let crumb = output.shapes.iter().find_map(|shape| text_position(&shape.shape, "Belgeler")).unwrap();
        let filter = ctx.read_response(tab.filter_id()).unwrap();
        assert!(crumb.x < filter.rect.left());
        assert!(filter.rect.y_range().contains(crumb.y));
        assert!(filter.rect.right() < 720.0);
    }

    #[test]
    fn slow_name_click_renames_inline_and_preserves_hidden_extension() {
        for mut view in [View::List, View::Details, View::Grid] {
            let folder = tempfile::tempdir().unwrap();
            let original = folder.path().join("Rapor.txt");
            fs::write(&original, b"NFM").unwrap();
            let mut tab = Tab::new(0, Some(folder.path().into()), false);
            finish_loading(&mut tab);
            let ctx = egui::Context::default();
            let mut display = DisplayOptions::default();
            display.show_extensions = false;
            let colors = FolderColors::default();
            let mut previews = FolderPreviews::new(&ctx);
            let mut images = ImagePreviews::new(&ctx);
            let mut visuals = FileVisuals { colors: &colors, previews: &mut previews, images: &mut images };

            let mut frame = |time, events| {
                let mut command = None;
                let output = ctx.run(egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(650.0, 420.0))),
                    events,
                    ..Default::default()
                }, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        command = tab.files(ui, &mut view, &mut display, &mut visuals, false, &mut None);
                    });
                });
                (output, command)
            };

            let initial = frame(0.0, Vec::new()).0;
            let point = initial.shapes.iter()
                .find_map(|shape| text_position(&shape.shape, "Rapor")).unwrap() + vec2(4.0, 4.0);
            let pointer = |pressed| vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point, button: egui::PointerButton::Primary,
                    pressed, modifiers: egui::Modifiers::NONE,
                },
            ];
            frame(0.1, pointer(true));
            assert!(frame(0.15, pointer(false)).1.is_none());
            frame(0.2, pointer(true));
            assert!(matches!(frame(0.25, pointer(false)).1, Some(Command::Open)));
            frame(0.8, pointer(true));
            assert!(frame(0.85, pointer(false)).1.is_none());
            frame(1.3, Vec::new());
            frame(1.4, Vec::new());
            frame(1.5, vec![egui::Event::Text("Yeni".into())]);
            let enter = egui::Event::Key {
                key: Key::Enter, physical_key: None, pressed: true,
                repeat: false, modifiers: egui::Modifiers::NONE,
            };
            match frame(1.6, vec![enter]).1 {
                Some(Command::ApplyRename(file_ops::Job::Rename { path, name })) => {
                    assert_eq!(path, original);
                    assert_eq!(name, "Yeni.txt");
                }
                _ => panic!("The inline editor did not submit the rename."),
            }
        }
    }

    #[test]
    fn hidden_attribute_controls_visibility_and_bulk_selection() {
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};
        let folder = tempfile::tempdir().unwrap();
        let hidden = folder.path().join("hidden-folder");
        fs::create_dir(&hidden).unwrap();
        fs::write(folder.path().join(".regular"), b"NFM").unwrap();
        let wide: Vec<_> = hidden.as_os_str().encode_wide().chain([0]).collect();
        assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN) }, 0);
        let mut tab = Tab::new(0, Some(folder.path().into()), false);
        finish_loading(&mut tab);
        assert_eq!(tab.visible_count(), 1);
        tab.select_all();
        assert_eq!(tab.selected_paths(), [folder.path().join(".regular")]);

        tab.show_hidden = true;
        tab.update_filter();
        assert_eq!(tab.visible_count(), 2);
    }

    #[test]
    fn file_submenu_opens_on_the_available_side_and_accepts_clicks() {
        for (x, opens_left) in [(35.0, false), (642.0, true)] {
            let ctx = egui::Context::default();
            let folder = tempfile::tempdir().unwrap();
            let mut tab = Tab::new(0, Some(folder.path().into()), false);
            finish_loading(&mut tab);
            let mut view = View::Grid;
            let mut display = DisplayOptions::default();
            let colors = FolderColors::default();
            let mut previews = FolderPreviews::new(&ctx);
            let mut images = ImagePreviews::new(&ctx);
            let mut visuals = FileVisuals { colors: &colors, previews: &mut previews, images: &mut images };
            let mut frame = |time, events| {
                let mut command = None;
                let output = ctx.run(egui::RawInput {
                    time: Some(time), events,
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(650.0, 420.0))),
                    ..Default::default()
                }, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        command = tab.files(ui, &mut view, &mut display, &mut visuals, false, &mut None);
                    });
                });
                (output, command)
            };
            let click = |pos, button, pressed| vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button, pressed, modifiers: egui::Modifiers::NONE,
            }];
            let label = |frame: &egui::FullOutput, text| frame.shapes.iter()
                .find_map(|shape| text_position(&shape.shape, text)).unwrap();
            frame(0.0, vec![]);
            let origin = pos2(x, 110.0);
            frame(0.1, click(origin, egui::PointerButton::Secondary, true));
            frame(0.2, click(origin, egui::PointerButton::Secondary, false));
            let root = frame(0.3, vec![]).0;
            let sort = label(&root, "Sırala");
            frame(0.4, vec![egui::Event::PointerMoved(sort + vec2(6.0, 5.0))]);
            let joined = frame(0.5, vec![]).0;
            let choice = label(&joined, "Ad");
            if opens_left { assert!(choice.x + 130.0 < sort.x); }
            else { assert!(choice.x > sort.x + 200.0); }
            let choice = choice + vec2(4.0, 5.0);
            frame(0.6, vec![egui::Event::PointerMoved(choice)]);
            frame(0.7, click(choice, egui::PointerButton::Primary, true));
            assert!(matches!(frame(0.8, click(choice, egui::PointerButton::Primary, false)).1,
                Some(Command::Sort(browser::Sort { field: browser::SortField::Name, .. }))));
            let closed = frame(0.9, vec![]).0;
            assert!(closed.shapes.iter().all(|shape| text_position(&shape.shape, "Sırala").is_none()));
        }
    }

    #[test]
    fn right_click_on_an_item_and_blank_space_opens_the_matching_menu() {
        fn has_shadow(shape: &egui::Shape, color: Color32) -> bool {
            match shape {
                egui::Shape::Rect(rect) => rect.fill == color && rect.blur_width > 0.0,
                egui::Shape::Vec(shapes) => shapes.iter().any(|shape| has_shadow(shape, color)),
                _ => false,
            }
        }

        for (on_item, count, light) in [(true, 1, false), (false, 0, false), (false, 1, false), (false, 21, true)] {
            let folder = tempfile::tempdir().unwrap();
            let name = "Sample folder";
            if count > 0 { fs::create_dir(folder.path().join(name)).unwrap(); }
            let many = count > 1;
            if many {
                for i in 0..19 { fs::create_dir(folder.path().join(format!("Extra {i:02}"))).unwrap(); }
                fs::create_dir(folder.path().join("zz-end")).unwrap();
            }
            let mut tab = Tab::new(0, Some(folder.path().to_path_buf()), false);
            finish_loading(&mut tab);

            let ctx = egui::Context::default();
            theme::apply(&ctx, light);
            let mut view = if many { View::Grid } else { View::List };
            let mut display = DisplayOptions::default();
            let colors = FolderColors::default();
            let mut previews = FolderPreviews::new(&ctx);
            let mut images = ImagePreviews::new(&ctx);
            let mut visuals = FileVisuals { colors: &colors, previews: &mut previews, images: &mut images };
            let mut frame = |time, events| {
                let mut command = None;
                let output = ctx.run(egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(650.0, 420.0))),
                    events,
                    ..Default::default()
                }, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        command = tab.files(ui, &mut view, &mut display, &mut visuals, false, &mut None);
                    });
                });
                (output, command)
            };

            let initial = frame(0.0, Vec::new()).0;
            let shadow = ctx.style().visuals.popup_shadow.color;
            let point = if many {
                frame(0.01, vec![egui::Event::PointerMoved(pos2(320.0, 250.0)), egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -2000.0), modifiers: egui::Modifiers::NONE,
                }]);
                let mut last_row = None;
                for i in 1..30 {
                    let output = frame(f64::from(i) * 0.002 + 0.011, Vec::new()).0;
                    if let Some(position) = output.shapes.iter().find_map(|shape| text_position(&shape.shape, "zz-end")) {
                        last_row = Some(position.y + 4.0);
                    }
                }
                pos2(400.0, last_row.expect("the last grid row should be visible"))
            } else if on_item {
                let text = initial.shapes.iter().find_map(|shape| text_position(&shape.shape, name)).unwrap();
                text + vec2(3.0, 4.0)
            } else {
                pos2(200.0, 220.0)
            };
            for (time, pressed) in [(0.1, true), (0.2, false)] {
                frame(time, vec![
                    egui::Event::PointerMoved(point),
                    egui::Event::PointerButton {
                        pos: point, button: egui::PointerButton::Secondary,
                        pressed, modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            let menu = frame(0.3, Vec::new()).0;
            assert!(!menu.shapes.iter().any(|shape| has_shadow(&shape.shape, shadow)));
            let label = if on_item { "Özellikler" } else { "Yapıştır" };
            assert!(menu.shapes.iter().any(|shape| text_position(&shape.shape, label).is_some()), "{label}");
            let action_label = if on_item { "Özellikler" } else { "Terminal aç" };
            let button = menu.shapes.iter().find_map(|shape| text_position(&shape.shape, action_label))
                .unwrap() + vec2(6.0, 5.0);
            let mouse = |pressed| vec![
                egui::Event::PointerMoved(button),
                egui::Event::PointerButton {
                    pos: button, button: egui::PointerButton::Primary,
                    pressed, modifiers: egui::Modifiers::NONE,
                },
            ];
            frame(0.4, mouse(true));
            let (_, action) = frame(0.5, mouse(false));
            assert!(matches!((on_item, action), (true, Some(Command::Properties)) | (false, Some(Command::Terminal))));
            assert_eq!(tab.single_selection(), on_item.then_some(0));
        }
    }

    #[test]
    fn marquee_drag_selects_intersecting_items() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("Alfa.txt"), b"1").unwrap();
        fs::write(folder.path().join("Beta.txt"), b"2").unwrap();
        fs::write(folder.path().join("Gamma.txt"), b"3").unwrap();
        let mut tab = Tab::new(0, Some(folder.path().to_path_buf()), false);
        finish_loading(&mut tab);

        let ctx = egui::Context::default();
        let mut view = View::Grid;
        let mut display = DisplayOptions::default();
        let colors = FolderColors::default();
        let mut previews = FolderPreviews::new(&ctx);
        let mut images = ImagePreviews::new(&ctx);
        let mut visuals = FileVisuals { colors: &colors, previews: &mut previews, images: &mut images };
        let mut frame = |tab: &mut Tab, time, events| {
            ctx.run(egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(650.0, 420.0))),
                events,
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = tab.files(ui, &mut view, &mut display, &mut visuals, false, &mut None);
                });
            })
        };

        let initial = frame(&mut tab, 0.0, Vec::new());
        let alfa_pos = initial.shapes.iter().find_map(|s| text_position(&s.shape, "Alfa.txt")).unwrap();
        let beta_pos = initial.shapes.iter().find_map(|s| text_position(&s.shape, "Beta.txt")).unwrap();
        let start = pos2(alfa_pos.x - 10.0, 260.0);
        let end = pos2(beta_pos.x + 10.0, alfa_pos.y - 12.0);

        frame(&mut tab, 0.1, vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start, button: egui::PointerButton::Primary,
                pressed: true, modifiers: egui::Modifiers::NONE,
            },
        ]);
        frame(&mut tab, 0.2, vec![egui::Event::PointerMoved(end)]);
        frame(&mut tab, 0.3, vec![egui::Event::PointerButton {
            pos: end, button: egui::PointerButton::Primary,
            pressed: false, modifiers: egui::Modifiers::NONE,
        }]);
        assert!(tab.selected.contains(&0));
        assert!(tab.selected.contains(&1));
        assert!(!tab.selected.contains(&2));

        // Boş alana tek tık seçimi temizlemelidir.
        let blank = pos2(400.0, 320.0);
        frame(&mut tab, 0.5, vec![
            egui::Event::PointerMoved(blank),
            egui::Event::PointerButton {
                pos: blank, button: egui::PointerButton::Primary,
                pressed: true, modifiers: egui::Modifiers::NONE,
            },
        ]);
        frame(&mut tab, 0.55, vec![egui::Event::PointerButton {
            pos: blank, button: egui::PointerButton::Primary,
            pressed: false, modifiers: egui::Modifiers::NONE,
        }]);
        assert!(tab.selected.is_empty());
    }

    #[test]
    fn drop_target_validation_blocks_self_and_descendants() {
        let src_dir = vec![PathBuf::from(r"C:\Projeler\Kaynak")];
        assert!(!can_drop_into(&src_dir, Path::new(r"c:\projeler\kaynak"), FileDragButton::Primary, false, false, false));
        assert!(!can_drop_into(&src_dir, Path::new(r"C:\Projeler\Kaynak\Alt"), FileDragButton::Secondary, false, false, false));
        assert!(!can_drop_into(&src_dir, Path::new(r"C:\Projeler"), FileDragButton::Primary, false, false, false));
        assert!(can_drop_into(&src_dir, Path::new(r"C:\Projeler"), FileDragButton::Primary, true, false, false));
        assert!(can_drop_into(&src_dir, Path::new(r"C:\Projeler"), FileDragButton::Secondary, false, false, false));
        assert!(can_drop_into(&src_dir, Path::new(r"C:\Projeler\Hedef"), FileDragButton::Primary, false, false, false));
    }

    #[test]
    fn right_drag_onto_folder_starts_secondary_file_drag_with_target() {
        let folder = tempfile::tempdir().unwrap();
        let target_dir = folder.path().join("Hedef");
        let file_path = folder.path().join("Belge.txt");
        fs::create_dir(&target_dir).unwrap();
        fs::write(&file_path, b"NFM").unwrap();

        let mut tab = Tab::new(0, Some(folder.path().to_path_buf()), false);
        finish_loading(&mut tab);

        let ctx = egui::Context::default();
        let mut view = View::List;
        let mut display = DisplayOptions::default();
        let colors = FolderColors::default();
        let mut previews = FolderPreviews::new(&ctx);
        let mut images = ImagePreviews::new(&ctx);
        let mut visuals = FileVisuals { colors: &colors, previews: &mut previews, images: &mut images };
        let mut file_drag: Option<FileDrag> = None;

        let mut frame = |time, events| {
            ctx.run(egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(650.0, 420.0))),
                events,
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = tab.files(ui, &mut view, &mut display, &mut visuals, false, &mut file_drag);
                });
            })
        };

        let initial = frame(0.0, Vec::new());
        let file_pos = initial.shapes.iter().find_map(|s| text_position(&s.shape, "Belge.txt")).unwrap() + vec2(4.0, 4.0);
        let dir_pos = initial.shapes.iter().find_map(|s| text_position(&s.shape, "Hedef")).unwrap() + vec2(4.0, 4.0);

        frame(0.1, vec![
            egui::Event::PointerMoved(file_pos),
            egui::Event::PointerButton {
                pos: file_pos, button: egui::PointerButton::Secondary,
                pressed: true, modifiers: egui::Modifiers::NONE,
            },
        ]);
        let _ = frame(0.2, vec![egui::Event::PointerMoved(dir_pos)]);
        let dragged = frame(0.25, Vec::new());
        assert!(file_drag.as_ref().is_some_and(|drag| {
            drag.button == FileDragButton::Secondary
                && drag.paths == [file_path.clone()]
                && drag.target.as_ref() == Some(&target_dir)
        }));
        assert!(dragged.shapes.iter().all(|s| text_position(&s.shape, "Özellikler").is_none()));
    }

    #[test]
    fn parse_launch_args_supports_new_window_flag_and_path() {
        let args = vec![
            std::ffi::OsString::from("nfm.exe"),
            std::ffi::OsString::from("--new-window"),
            std::ffi::OsString::from(r"C:\Projeler"),
        ];
        let (new_window, path) = parse_launch_args(args);
        assert!(new_window);
        assert_eq!(path, Some(PathBuf::from(r"C:\Projeler")));

        let normal = parse_launch_args(vec![
            std::ffi::OsString::from("nfm.exe"),
            std::ffi::OsString::from(r"D:\Belgeler"),
        ]);
        assert!(!normal.0);
        assert_eq!(normal.1, Some(PathBuf::from(r"D:\Belgeler")));
    }

    #[test]
    fn split_tab_combines_titles_toggles_direction_and_detaches_cleanly() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let path_a = dir_a.path().to_path_buf();
        let path_b = dir_b.path().to_path_buf();

        let mut tab = Tab::new(1, Some(path_a.clone()), false);
        let secondary = Tab::new(2, Some(path_b.clone()), false);
        finish_loading(&mut tab);
        let mut secondary = secondary;
        finish_loading(&mut secondary);

        tab.open_split_with(secondary);
        assert_eq!(
            tab.tab_bar_title(),
            format!("{} | {}", folder_name(&path_a), folder_name(&path_b))
        );
        assert_eq!(tab.active_pane().id, 2);

        if let Some(split) = &mut tab.split {
            assert_eq!(split.direction, SplitDirection::Horizontal);
            split.direction.toggle();
            assert_eq!(split.direction, SplitDirection::Vertical);
        } else {
            panic!("split state should exist");
        }

        tab.swap_split_panes();
        assert_eq!(tab.id, 2);
        assert_eq!(tab.active_pane().id, 2);

        let detached = tab.detach_split().expect("detached tab");
        assert_eq!(detached.id, 1);
        assert!(tab.split.is_none());
    }

    #[test]
    fn split_picker_starts_empty_and_accepts_tab_merge_and_pane_close() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let path_a = dir_a.path().to_path_buf();
        let path_b = dir_b.path().to_path_buf();

        let mut tab = Tab::new(1, Some(path_a.clone()), false);
        finish_loading(&mut tab);
        let picker = Tab::new_picker(2, false);
        assert!(picker.picker);
        assert_eq!(picker.title(), "Bölme seç");

        // Bölme ilk açıldığında boş seçici ekranı görünmelidir.
        tab.open_split_with(picker);
        assert_eq!(tab.tab_bar_title(), format!("{} | Bölme seç", folder_name(&path_a)));
        assert!(tab.active_pane().picker);

        // Seçim yapıldığında seçici kapanıp klasör açılmalıdır.
        tab.active_pane_mut().visit(path_b.clone());
        finish_loading(tab.active_pane_mut());
        assert!(!tab.active_pane().picker);
        assert_eq!(tab.tab_bar_title(), format!("{} | {}", folder_name(&path_a), folder_name(&path_b)));

        // Sol/Üst bölme kapatıldığında sağdaki bölme ana sekme olarak kalmalıdır.
        assert!(tab.close_pane(ActivePane::Primary));
        assert!(tab.split.is_none());
        assert_eq!(tab.id, 2);
        assert_eq!(tab.browser.path(), Some(path_b.as_path()));
    }

    #[test]
    fn split_panes_keep_independent_view_icon_size_and_sort() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let path_a = dir_a.path().to_path_buf();
        let path_b = dir_b.path().to_path_buf();

        let mut tab = Tab::new(1, Some(path_a), false);
        let mut secondary = Tab::new(2, Some(path_b), false);
        finish_loading(&mut tab);
        finish_loading(&mut secondary);

        tab.view = Some(View::Details);
        tab.icon_size = Some(48);
        tab.browser.set_sort(browser::Sort {
            field: browser::SortField::Size,
            descending: true,
            folders_first: true,
        });

        secondary.view = Some(View::Grid);
        secondary.icon_size = Some(128);
        secondary.browser.set_sort(browser::Sort {
            field: browser::SortField::Modified,
            descending: false,
            folders_first: false,
        });

        tab.open_split_with(secondary);

        assert_eq!(tab.effective_view(View::List), View::Details);
        assert_eq!(tab.effective_icon_size(72), 48);
        assert_eq!(tab.browser.sort.field, browser::SortField::Size);

        assert_eq!(tab.active_pane().effective_view(View::List), View::Grid);
        assert_eq!(tab.active_pane().effective_icon_size(72), 128);
        assert_eq!(tab.active_pane().browser.sort.field, browser::SortField::Modified);

        // Bölmeler yer değiştirildiğinde her bölmenin görünüm ve sıralama ayarları kendisiyle taşınmalıdır.
        tab.swap_split_panes();
        assert_eq!(tab.effective_view(View::List), View::Grid);
        assert_eq!(tab.effective_icon_size(72), 128);
        assert_eq!(tab.browser.sort.field, browser::SortField::Modified);

        let detached = tab.detach_split().expect("detached tab");
        assert_eq!(detached.effective_view(View::List), View::Details);
        assert_eq!(detached.effective_icon_size(72), 48);
        assert_eq!(detached.browser.sort.field, browser::SortField::Size);
    }

    #[test]
    fn drag_mode_resolves_ctrl_copy_shift_move_and_cross_pane_copy() {
        let same_src = vec![PathBuf::from(r"C:\Kaynak\Dosya.txt")];
        let same_dst = Path::new(r"c:\Hedef");
        let diff_dst = Path::new(r"D:\Hedef");

        // Normal bölmede aynı sürücüde varsayılan taşı, farklı sürücüde kopyaladır.
        assert!(resolve_primary_drag_cut(&same_src, same_dst, false, false, false));
        assert!(!resolve_primary_drag_cut(&same_src, diff_dst, false, false, false));

        // Ctrl her zaman kopyalar, Shift her zaman taşır.
        assert!(!resolve_primary_drag_cut(&same_src, same_dst, true, false, false));
        assert!(resolve_primary_drag_cut(&same_src, diff_dst, false, true, false));

        // Bölünmüş alanlar arasında varsayılan kopyala, Shift ile taşı, Ctrl ile kopyala olur.
        assert!(!resolve_primary_drag_cut(&same_src, same_dst, false, false, true));
        assert!(resolve_primary_drag_cut(&same_src, same_dst, false, true, true));
        assert!(!resolve_primary_drag_cut(&same_src, same_dst, true, false, true));
    }

    #[test]
    fn middle_click_on_folder_emits_open_in_new_tab_command() {
        let folder = tempfile::tempdir().unwrap();
        let target_dir = folder.path().join("Hedef");
        let file_path = folder.path().join("Belge.txt");
        fs::create_dir(&target_dir).unwrap();
        fs::write(&file_path, b"NFM").unwrap();

        let mut tab = Tab::new(0, Some(folder.path().to_path_buf()), false);
        finish_loading(&mut tab);

        let ctx = egui::Context::default();
        let mut view = View::List;
        let mut display = DisplayOptions::default();
        let colors = FolderColors::default();
        let mut previews = FolderPreviews::new(&ctx);
        let mut images = ImagePreviews::new(&ctx);
        let mut visuals = FileVisuals { colors: &colors, previews: &mut previews, images: &mut images };
        let mut file_drag: Option<FileDrag> = None;

        let mut run = |time, events| {
            let mut result = None;
            let output = ctx.run(egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(650.0, 420.0))),
                events,
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    result = tab.files(ui, &mut view, &mut display, &mut visuals, false, &mut file_drag);
                });
            });
            (output, result)
        };

        let (initial, _) = run(0.0, Vec::new());
        let dir_pos = initial.shapes.iter().find_map(|s| text_position(&s.shape, "Hedef")).unwrap() + vec2(4.0, 4.0);
        let file_pos = initial.shapes.iter().find_map(|s| text_position(&s.shape, "Belge.txt")).unwrap() + vec2(4.0, 4.0);

        let _ = run(0.1, vec![
            egui::Event::PointerMoved(dir_pos),
            egui::Event::PointerButton {
                pos: dir_pos, button: egui::PointerButton::Middle,
                pressed: true, modifiers: egui::Modifiers::NONE,
            },
        ]);
        let (_, cmd) = run(0.15, vec![egui::Event::PointerButton {
            pos: dir_pos, button: egui::PointerButton::Middle,
            pressed: false, modifiers: egui::Modifiers::NONE,
        }]);
        assert!(matches!(cmd, Some(Command::OpenPathInNewTab(path)) if path == target_dir));

        let _ = run(0.3, vec![
            egui::Event::PointerMoved(file_pos),
            egui::Event::PointerButton {
                pos: file_pos, button: egui::PointerButton::Middle,
                pressed: true, modifiers: egui::Modifiers::NONE,
            },
        ]);
        let (_, file_cmd) = run(0.35, vec![egui::Event::PointerButton {
            pos: file_pos, button: egui::PointerButton::Middle,
            pressed: false, modifiers: egui::Modifiers::NONE,
        }]);
        assert!(file_cmd.is_none());
    }

    #[test]
    fn ftp_header_and_add_button_share_vertical_center() {
        let ctx = egui::Context::default();
        let mut collapsed = false;
        let mut header_rect = Rect::NOTHING;
        let mut button_rect = Rect::NOTHING;

        let _ = ctx.run(egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(260.0, 120.0))),
            ..Default::default()
        }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                (header_rect, button_rect, _) = ftp_header_row(ui, &mut collapsed);
            });
        });

        assert!((header_rect.center().y - button_rect.center().y).abs() <= 0.5);
    }

    #[test]
    fn web_bookmarks_sidebar_target_resolution_handles_file_and_web_tabs() {
        let dir = tempfile::tempdir().unwrap();
        let file_tab = Tab::new(10, Some(dir.path().to_path_buf()), false);
        assert_eq!(active_web_bookmark_target(&file_tab), None);

        let mut web_tab = Tab::new(20, None, false);
        web_tab.web = Some(web::Tab::new());
        assert_eq!(active_web_bookmark_target(&web_tab), Some(20));

        let mut split_tab = Tab::new(30, Some(dir.path().to_path_buf()), false);
        let mut secondary = Tab::new(31, None, false);
        secondary.web = Some(web::Tab::new());
        split_tab.open_split_with(secondary);
        assert_eq!(active_web_bookmark_target(&split_tab), Some(31));
    }

    #[test]
    fn new_tab_folder_prefers_valid_startup_folder_over_active_tab() {
        let startup_dir = tempfile::tempdir().unwrap();
        let active_dir = tempfile::tempdir().unwrap();
        let home_dir = tempfile::tempdir().unwrap();
        let missing_dir = startup_dir.path().join("yok");

        // Geçerli bir başlangıç klasörü varsa etkin sekmenin klasörüne tercih edilir.
        assert_eq!(
            resolve_new_tab_folder(
                Some(startup_dir.path().to_path_buf()),
                Some(active_dir.path().to_path_buf()),
                Some(home_dir.path().to_path_buf()),
            ),
            Some(startup_dir.path().to_path_buf())
        );

        // Başlangıç klasörü boşsa etkin sekmenin klasörü kullanılır.
        assert_eq!(
            resolve_new_tab_folder(
                None,
                Some(active_dir.path().to_path_buf()),
                Some(home_dir.path().to_path_buf()),
            ),
            Some(active_dir.path().to_path_buf())
        );

        // Başlangıç klasörü diskte mevcut değilse önce etkin sekme, o da yoksa ana klasör kullanılır.
        assert_eq!(
            resolve_new_tab_folder(
                Some(missing_dir.clone()),
                Some(active_dir.path().to_path_buf()),
                Some(home_dir.path().to_path_buf()),
            ),
            Some(active_dir.path().to_path_buf())
        );
        assert_eq!(
            resolve_new_tab_folder(
                Some(missing_dir),
                None,
                Some(home_dir.path().to_path_buf()),
            ),
            Some(home_dir.path().to_path_buf())
        );
    }

    #[test]
    fn web_drop_filters_only_files_and_flags_skipped_directories() {
        let dir = tempfile::tempdir().unwrap();
        let file_a = dir.path().join("fatura.pdf");
        let file_b = dir.path().join("sunum.pptx");
        let sub_dir = dir.path().join("Klasor");
        fs::write(&file_a, b"pdf").unwrap();
        fs::write(&file_b, b"pptx").unwrap();
        fs::create_dir(&sub_dir).unwrap();

        let (only_files, skipped_none) = filter_local_files_for_web(&[file_a.clone(), file_b.clone()]);
        assert_eq!(only_files, vec![file_a.clone(), file_b.clone()]);
        assert!(!skipped_none);

        let (mixed_files, skipped_mixed) = filter_local_files_for_web(&[file_a.clone(), sub_dir.clone()]);
        assert_eq!(mixed_files, vec![file_a.clone()]);
        assert!(skipped_mixed);

        let (only_dirs, skipped_all) = filter_local_files_for_web(&[sub_dir.clone()]);
        assert!(only_dirs.is_empty());
        assert!(skipped_all);

        let local_drag = FileDrag::from_local(vec![file_a.clone(), sub_dir], 1, FileDragButton::Primary);
        assert!(local_drag.web_has_skipped_dirs());
        assert_eq!(local_drag.web_summary(), "fatura.pdf");

        let ftp_source = file_ops::RemoteCopy {
            server: "sunucu".into(),
            endpoint: "127.0.0.1:21".into(),
            user: "demo".into(),
            items: vec![
                file_ops::RemoteItem { path: "/belgeler".into(), name: "belgeler".into(), directory: true },
                file_ops::RemoteItem { path: "/rapor.pdf".into(), name: "rapor.pdf".into(), directory: false },
            ],
        };
        let (ftp_files, ftp_skipped) = filter_ftp_items_for_web(&ftp_source);
        assert_eq!(ftp_files.len(), 1);
        assert_eq!(ftp_files[0].name, "rapor.pdf");
        assert!(ftp_skipped);

        let ftp_drag = FileDrag::from_ftp(ftp_source, 2, FileDragButton::Primary);
        assert!(ftp_drag.web_has_skipped_dirs());
        assert_eq!(ftp_drag.web_summary(), "rapor.pdf");

        let mut web_tab = Tab::new(9, None, false);
        assert!(!web_tab.has_web_pane());
        web_tab.web = Some(web::Tab::new());
        assert!(web_tab.has_web_pane());
    }

    #[test]
    fn capture_pane_serializes_local_web_and_archive_tabs() {
        let dir = tempfile::tempdir().unwrap();
        let mut local_tab = Tab::new(1, Some(dir.path().to_path_buf()), false);
        finish_loading(&mut local_tab);
        assert_eq!(
            Nfm::capture_pane(&local_tab),
            Some(session::SavedPane::Local {
                path: dir.path().to_path_buf(),
            })
        );

        let mut web_tab = Tab::new(2, None, false);
        let mut web = web::Tab::new();
        web.open_url(0, None, "https://example.com/inbox");
        web_tab.web = Some(web);
        assert_eq!(
            Nfm::capture_pane(&web_tab),
            Some(session::SavedPane::Web {
                url: "https://example.com/inbox".to_owned(),
                title: tr("web").to_owned(),
            })
        );

        let zip_path = dir.path().join("arsiv.zip");
        archive::engine::create_zip(&[], &zip_path, None).ok();
        let ctx = egui::Context::default();
        let mut archive_tab = Tab::new(3, None, false);
        archive_tab.open_archive(zip_path.clone(), &ctx);
        assert_eq!(
            Nfm::capture_pane(&archive_tab),
            Some(session::SavedPane::Archive {
                archive_path: zip_path,
            })
        );
    }
}
