use crate::i18n::{text as tr, interpolate as trf};
mod profiles;
mod worker;
pub mod conflicts;

pub use profiles::{EditAction, Editor, Profile, normalize_bookmark, read, reorder, reorder_bookmarks, toggle_bookmark, update};
use crate::{
    browser::{Sort, SortField},
    display::{DisplayOptions, View},
    file_art,
    file_menu::{self, Command},
    file_ops::{self, RemoteCopy, RemoteItem},
    folder_art,
    folder_previews::FileKind,
    glass,
    icons::{self, Icon},
    search, theme,
};
use eframe::egui::{
    self, Align, Button, Color32, Context, Id, Key, Layout, Modifiers, Rect, RichText,
    Sense, Stroke, StrokeKind, TextEdit, TextStyle, Ui,
    text::{CCursor, CCursorRange, LayoutJob},
    pos2, vec2,
};
use std::{
    cmp::Ordering, collections::BTreeSet,
    env,
    ffi::OsString,
    io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::mpsc::TryRecvError,
};
use worker::{Entry, Reply, Request, Worker};

#[derive(Clone, Copy)]
enum Destination {
    New,
    History(usize),
    Refresh,
    Download,
    Upload,
    Mutate,
}

enum RemotePrompt {
    NewFolder { text: String, focus: bool },
    Rename { from: String, text: String, focus: bool },
    Delete { name: String, directory: bool },
}

pub struct RemoteTab {
    pub profile: Profile,
    worker: Option<Worker>,
    pending: Option<Destination>,
    path: Option<String>,
    history: Vec<String>,
    index: usize,
    entries: Vec<Entry>,
    sort: Sort,
    selected: BTreeSet<String>,
    selection_anchor: Option<String>,
    marquee: Option<(egui::Pos2, BTreeSet<String>)>,
    filter: String,
    address: Option<String>,
    address_focus: bool,
    prompt: Option<RemotePrompt>,
    context_popup: glass::ContextPopup,
    item_context: Option<(String, bool)>,
    error: Option<String>,
    transfer_notice: Option<String>,
    downloaded: Option<PathBuf>,
    pending_bookmark: Option<String>,
    reset_scroll: bool,
}

impl RemoteTab {
    pub fn new(profile: Profile, ctx: &Context) -> Self {
        Self::new_at(profile, None, ctx)
    }

    pub fn new_at(profile: Profile, initial_path: Option<String>, ctx: &Context) -> Self {
        let mut tab = Self::disconnected(profile);
        if let Some(path) = initial_path {
            tab.list(normalize_bookmark(&path), Destination::New, ctx);
        } else {
            tab.retry(ctx);
        }
        tab
    }

    fn disconnected(profile: Profile) -> Self {
        Self {
            profile,
            worker: None,
            pending: None,
            path: None,
            history: Vec::new(),
            index: 0,
            entries: Vec::new(),
            sort: Sort::default(),
            selected: BTreeSet::new(),
            selection_anchor: None,
            marquee: None,
            filter: String::new(),
            address: None,
            address_focus: false,
            prompt: None,
            context_popup: glass::ContextPopup::default(),
            item_context: None,
            error: None,
            transfer_notice: None,
            downloaded: None,
            pending_bookmark: None,
            reset_scroll: true,
        }
    }

    pub fn navigate(&mut self, path: String, ctx: &Context) {
        let normalized = normalize_bookmark(&path);
        if self.pending.is_none()
            && (self.path.as_deref() != Some(normalized.as_str()) || self.error.is_some())
        {
            self.list(normalized, Destination::New, ctx);
        }
    }

    pub fn sync_profile(&mut self, profile: Profile) {
        self.profile = profile;
    }

    pub fn take_bookmark_toggle(&mut self) -> Option<(String, String)> {
        self.pending_bookmark
            .take()
            .map(|path| (self.profile.name.clone(), path))
    }

    pub fn title(&self) -> String {
        self.path
            .as_deref()
            .and_then(|path| path.rsplit('/').find(|name| !name.is_empty()))
            .unwrap_or(&self.profile.name)
            .into()
    }

    pub fn tooltip(&self) -> String {
        format!(
            "{} · {}{}",
            self.profile.name,
            self.profile.endpoint(),
            self.path.as_deref().unwrap_or("")
        )
    }

    pub fn is_busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn context_open(&self) -> bool { self.context_popup.is_open() }

    pub fn has_prompt(&self) -> bool {
        self.prompt.is_some()
    }

    pub fn cancel_address(&mut self) {
        self.address = None;
        self.marquee = None;
        self.context_popup.close();
    }

    pub fn reset_scroll(&mut self) {
        self.reset_scroll = true;
    }

    pub fn retry(&mut self, ctx: &Context) {
        if self.pending.is_none() && (self.path.is_none() || self.error.is_some()) {
            let path = self.path.clone().unwrap_or_else(|| self.profile.initial.clone());
            let destination = if self.path.is_some() { Destination::Refresh } else { Destination::New };
            self.list(path, destination, ctx);
        }
    }

    fn queue(&mut self, request: Request, destination: Destination, ctx: &Context) {
        if self.pending.is_some() {
            return;
        }
        self.error = None;
        self.transfer_notice = None;
        self.downloaded = None;
        let mut request = request;
        // Durmuş bir işleyici, kullanıcının sonraki işleminde yeniden başlatılabilir.
        for _ in 0..2 {
            if self.worker.is_none() {
                match Worker::start(self.profile.clone(), ctx.clone()) {
                    Ok(worker) => self.worker = Some(worker),
                    Err(error) => {
                        self.error = Some(error.to_string());
                        return;
                    }
                }
            }
            match self.worker.as_ref().unwrap().requests.send(request) {
                Ok(()) => {
                    self.pending = Some(destination);
                    return;
                }
                Err(error) => {
                    request = error.0;
                    self.worker = None;
                }
            }
        }
        self.error = Some(tr("could_not_start_the_ftp_connection").into());
    }

    fn list(&mut self, path: String, destination: Destination, ctx: &Context) {
        self.address = None;
        self.context_popup.close();
        self.queue(Request::List(path), destination, ctx);
    }

    pub fn poll(&mut self) {
        let (Some(worker), Some(destination)) = (&self.worker, self.pending) else {
            return;
        };
        let reply = match worker.replies.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.worker = None;
                Err(io::Error::other(tr("the_ftp_connection_closed")))
            }
        };
        self.pending = None;
        match reply {
            Ok(Reply::Listing(mut listing)) => {
                sort_entries(&mut listing.entries, self.sort);
                match destination {
                    Destination::New if self.path.as_ref() != Some(&listing.path) => {
                        self.history.truncate(self.index + 1);
                        self.history.push(listing.path.clone());
                        self.index = self.history.len() - 1;
                        self.clear_selection();
                    }
                    Destination::History(index) => {
                        self.index = index;
                        self.clear_selection();
                    }
                    _ => {
                        self.selected.retain(|name| listing.entries.iter().any(|entry| &entry.name == name));
                    }
                }
                self.path = Some(listing.path);
                self.entries = listing.entries;
                self.reset_scroll = true;
                if matches!(destination, Destination::Upload) {
                    self.transfer_notice = listing.notice.or_else(|| Some(tr("copy_to_ftp_complete").into()));
                }
            }
            Ok(Reply::Downloaded(path)) => self.downloaded = Some(path),
            Ok(Reply::Opened(path)) => {
                if let Err(error) = crate::open_file(&path) {
                    self.error = Some(trf("could_not_open_file", &[("0", format!("{}", path.display())), ("error", format!("{}", error))]));
                }
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn filter_id(tab_id: u64) -> Id {
        Id::new(("ftp-filter", tab_id))
    }

    fn clear_selection(&mut self) {
        self.selected.clear();
        self.selection_anchor = None;
        self.marquee = None;
    }

    fn single_selection(&self) -> Option<&str> {
        (self.selected.len() == 1).then(|| self.selected.first().unwrap().as_str())
    }

    fn select(&mut self, index: usize, visible: &[Entry], modifiers: Modifiers) {
        let name = &visible[index].name;
        if modifiers.shift && let Some(anchor) = self.selection_anchor.as_ref()
            .and_then(|name| visible.iter().position(|entry| &entry.name == name))
        {
            if !modifiers.ctrl { self.selected.clear(); }
            self.selected.extend(visible[index.min(anchor)..=index.max(anchor)].iter().map(|entry| entry.name.clone()));
            return;
        }
        if modifiers.ctrl {
            if !self.selected.remove(name) { self.selected.insert(name.clone()); }
        } else {
            self.selected.clear();
            self.selected.insert(name.clone());
        }
        self.selection_anchor = Some(name.clone());
    }

    fn selection_payload(&self) -> Option<RemoteCopy> {
        let path = self.path.as_deref()?;
        let items: Vec<_> = self.entries.iter().filter(|entry| self.selected.contains(&entry.name))
            .map(|entry| RemoteItem { path: child_path(path, &entry.name), name: entry.name.clone(), directory: entry.directory })
            .collect();
        (!items.is_empty()).then(|| RemoteCopy { server: self.profile.name.clone(), endpoint: self.profile.endpoint(),
            user: self.profile.user.clone(), items })
    }

    pub fn drop_directory(&self) -> Option<&str> { if self.is_busy() { None } else { self.path.as_deref() } }

    // Oturum kaydı için bağlantının etkin uzak klasör yolunu döndürür.
    pub fn current_path(&self) -> Option<String> {
        self.path.clone()
    }

    pub fn upload_from(&mut self, directory: String, paths: Vec<PathBuf>, ctx: &Context) {
        if let Some(view) = self.path.clone() {
            self.queue(Request::Upload { directory, view, paths }, Destination::Upload, ctx);
        }
    }

    pub fn transfer_shortcut(&self, ctx: &Context, tab_id: u64, paste: bool) -> Option<Command> {
        if self.prompt.is_some() || self.address.is_some() || self.path.is_none()
            || ctx.memory(|memory| memory.has_focus(Self::filter_id(tab_id)))
        {
            return None;
        }
        if paste && file_ops::can_paste() { return Some(Command::Paste { inside: false }); }
        if ctx.input(|input| input.events.iter().any(|event| matches!(event, egui::Event::Copy))) {
            return Some(Command::Copy { cut: false });
        }
        None
    }

    pub fn transfer_command(&mut self, owner: isize, ctx: &Context, command: Command) {
        let Some(path) = &self.path else { return };
        let selected = self.single_selection().and_then(|name| self.entries.iter().find(|entry| entry.name == name));
        match command {
            Command::Copy { cut: false } => {
                if let Some(source) = self.selection_payload() {
                    match file_ops::copy_remote(owner, &source) {
                        Ok(()) => {
                            self.error = None;
                            self.transfer_notice = Some(trf("copied_items", &[("0", format!("{}", source.items.len()))]));
                        }
                        Err(error) => self.error = Some(trf("could_not_write_to_the_clipboard", &[("error", format!("{}", error))])),
                    }
                }
            }
            Command::Paste { inside } if !self.is_busy() => {
                let directory = if inside {
                    let Some(folder) = selected.filter(|entry| entry.directory) else { return };
                    child_path(path, &folder.name)
                } else { path.clone() };
                match file_ops::clipboard_paths(owner) {
                    Ok(paths) => self.upload_from(directory, paths, ctx),
                    Err(error) => self.error = Some(trf("could_not_paste", &[("error", format!("{}", error))])),
                }
            }
            _ => {}
        }
        ctx.request_repaint();
    }

    pub fn toolbar(&mut self, ui: &mut Ui, tab_id: u64, blocked: bool) -> Option<(String, String)> {
        ui.add_space(5.0);
        let mut bookmark = None;
        ui.horizontal(|ui| {
            let ready = self.pending.is_none() && !blocked;
            let nav = [
                (
                    Icon::Back,
                    tr("back"),
                    Some(tr("alt_left_arrow")),
                    Key::ArrowLeft,
                    self.index.checked_sub(1).and_then(|index| {
                        self.history.get(index).map(|path| (path.clone(), Destination::History(index)))
                    }),
                ),
                (
                    Icon::Forward,
                    tr("forward"),
                    Some(tr("alt_right_arrow")),
                    Key::ArrowRight,
                    self.history
                        .get(self.index + 1)
                        .map(|path| (path.clone(), Destination::History(self.index + 1))),
                ),
                (
                    Icon::Up,
                    tr("up"),
                    Some(tr("alt_up_arrow")),
                    Key::ArrowUp,
                    self.path
                        .as_deref()
                        .and_then(parent_path)
                        .map(|path| (path.into(), Destination::New)),
                ),
            ];
            for (icon, label, shortcut, key, target) in nav {
                let enabled = ready && target.is_some();
                let clicked = icons::button(ui, icon, label, shortcut, enabled, false).clicked();
                if (clicked || (enabled && ui.input_mut(|input| input.consume_key(Modifiers::ALT, key))))
                    && let Some((path, destination)) = target
                {
                    self.list(path, destination, ui.ctx());
                }
            }
            if icons::button(ui, Icon::Refresh, tr("refresh"), Some("F5"), ready, false).clicked()
                || (ready && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::F5)))
            {
                let path = self.path.clone().unwrap_or_else(|| self.profile.initial.clone());
                let destination = if self.path.is_some() { Destination::Refresh } else { Destination::New };
                self.list(path, destination, ui.ctx());
            }
            let current_dir = self.path.as_deref().map(normalize_bookmark);
            let saved = current_dir
                .as_deref()
                .is_some_and(|path| self.profile.bookmarks.iter().any(|item| item == path));
            let (bm_icon, bm_tip) = if saved {
                (Icon::BookmarkSaved, tr("remove_from_ftp_bookmarks"))
            } else {
                (Icon::Bookmark, tr("add_to_ftp_bookmarks"))
            };
            if icons::button(ui, bm_icon, bm_tip, None, ready && current_dir.is_some(), false).clicked()
                && let Some(path) = current_dir
            {
                bookmark = Some((self.profile.name.clone(), path));
            }
            let available = ui.available_width();
            let search_width = (available * 0.30).clamp(145.0, 280.0);
            let address_width = (available - search_width - ui.spacing().item_spacing.x).max(1.0);
            let (_, rect) = ui.allocate_space(vec2(address_width, 28.0));
            let mut address = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("ftp-address", tab_id))
                    .max_rect(rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            address.set_clip_rect(ui.clip_rect().intersect(rect));
            self.address_bar(&mut address, tab_id, ready);
            if search::field(ui, Self::filter_id(tab_id), &mut self.filter, search_width, !blocked) {
                self.reset_scroll = true;
            }
        });
        ui.add_space(5.0);
        bookmark
    }

    fn address_bar(&mut self, ui: &mut Ui, tab_id: u64, ready: bool) {
        let current = self.path.as_deref().unwrap_or(&self.profile.initial).to_owned();
        if ready && ui.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::L)) {
            self.address = Some(current.clone());
            self.address_focus = true;
        }
        if self.address.is_some() {
            if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
                self.address = None;
                self.address_focus = false;
                ui.ctx().request_repaint();
                return;
            }
            let Some(text) = &mut self.address else { return };
            let id = Id::new(("ftp-path", tab_id));
            let width = (ui.available_width() - 28.0 - ui.spacing().item_spacing.x).max(1.0);
            let mut output = TextEdit::singleline(text)
                .id(id)
                .desired_width(width)
                .min_size(vec2(width, 26.0))
                .hint_text(tr("folder_path_2"))
                .show(ui);
            let go = icons::button(ui, Icon::Go, tr("go"), Some("Enter"), ready, false);
            if std::mem::take(&mut self.address_focus) {
                output.response.request_focus();
                output.state.cursor.set_char_range(Some(CCursorRange::two(
                    CCursor::new(0),
                    CCursor::new(text.chars().count()),
                )));
                output.state.store(ui.ctx(), id);
                return;
            }
            let enter = output.response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            if ready && (go.clicked() || enter) {
                let raw = text.trim();
                if !raw.is_empty() && !raw.contains(['\r', '\n', '\0']) {
                    let target = if raw.starts_with('/') {
                        raw.to_owned()
                    } else {
                        child_path(&current, raw)
                    };
                    self.list(target, Destination::New, ui.ctx());
                } else {
                    self.address = None;
                }
                ui.ctx().request_repaint();
                return;
            }
            let go_pressed = go.contains_pointer() && ui.input(|input| input.pointer.primary_down());
            if !output.response.has_focus() && !go.has_focus() && !go_pressed {
                self.address = None;
                ui.ctx().request_repaint();
            }
            return;
        }

        let width = ui.available_width();
        let mut target = None;
        let mut double_click = false;
        let endpoint = self.profile.endpoint();
        let segments: Vec<&str> = self
            .path
            .as_deref()
            .map(|path| path.split('/').filter(|segment| !segment.is_empty()).collect())
            .unwrap_or_default();

        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .corner_radius(5)
            .inner_margin(egui::Margin::symmetric(4, 2))
            .show(ui, |ui| {
                ui.set_width((width - 8.0).max(1.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let root_label = RichText::new(&self.profile.name);
                    let root_label = if segments.is_empty() { root_label.strong() } else { root_label };
                    let root_width = segment_width(ui, &self.profile.name);
                    let home = ui
                        .add_sized([root_width, 24.0], Button::new(root_label).frame(false).truncate())
                        .on_hover_text(format!("{endpoint}/"));
                    double_click |= home.double_clicked();
                    if home.clicked() && ready && !segments.is_empty() {
                        target = Some("/".to_owned());
                    }

                    let first = first_visible_segment(ui, &segments);
                    if first > 0 {
                        let id = ui.make_persistent_id(("ftp-breadcrumb-overflow", tab_id));
                        let overflow = ui.button("…").on_hover_text(tr("show_parent_folders"));
                        glass::popup(
                            ui,
                            id,
                            &overflow,
                            egui::AboveOrBelow::Below,
                            egui::PopupCloseBehavior::CloseOnClick,
                            |ui| {
                                for index in 0..first {
                                    let prefix = format!("/{}", segments[..=index].join("/"));
                                    if ui.button(segments[index]).on_hover_text(&prefix).clicked() && ready {
                                        target = Some(prefix);
                                        ui.close_menu();
                                    }
                                }
                            },
                        );
                    }

                    for (index, name) in segments.iter().enumerate().skip(first) {
                        ui.weak("›");
                        let is_current = index + 1 == segments.len();
                        let prefix = format!("/{}", segments[..=index].join("/"));
                        let label = RichText::new(*name);
                        let label = if is_current { label.strong() } else { label };
                        let seg_width = segment_width(ui, name);
                        let segment = ui
                            .add_sized([seg_width, 24.0], Button::new(label).frame(false).truncate())
                            .on_hover_text(&prefix);
                        double_click |= segment.double_clicked();
                        if ready && !is_current && segment.clicked() {
                            target = Some(prefix);
                        }
                    }

                    let (_, empty) = ui.allocate_exact_size(
                        vec2(ui.available_width().max(16.0), 24.0),
                        Sense::click(),
                    );
                    double_click |= empty
                        .on_hover_text(tr("edit_remote_path_double_click_or_ctrl_l"))
                        .double_clicked();
                });
            });

        if double_click && ready {
            self.address = Some(current);
            self.address_focus = true;
            ui.ctx().request_repaint();
            return;
        }
        if let Some(path) = target {
            self.list(path, Destination::New, ui.ctx());
        }
    }

    pub(crate) fn files(&mut self, ui: &mut Ui, tab_id: u64, view: &mut View, display: &DisplayOptions,
        busy: bool, file_drag: &mut Option<crate::FileDrag>) -> Option<Command> {
        let ready = self.pending.is_none() && !busy;
        let query = self.filter.trim().to_lowercase();
        let mut filtered: Vec<Entry> = self
            .entries
            .iter()
            .filter(|entry| {
                (display.show_hidden || !entry.name.starts_with('.'))
                    && (query.is_empty() || entry.name.to_lowercase().contains(&query))
            })
            .cloned()
            .collect();

        let mut sort_change = None;
        ui.horizontal(|ui| {
            let proto = if self.profile.tls { "FTPS" } else { "FTP" };
            ui.weak(format!("{proto} · {}", self.profile.endpoint()));
            if !query.is_empty() {
                ui.weak(trf("results", &[("0", format!("{}", filtered.len()))]));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                view.picker(ui);
                let mut cmd = None;
                icons::popup_button(ui, "ftp-quick-sort", Icon::Sort, tr("sort"), |ui| {
                    ui.set_min_width(175.0);
                    file_menu::sort_options(ui, self.sort, &mut cmd);
                });
                if let Some(Command::Sort(sort)) = cmd {
                    sort_change = Some(sort);
                }
            });
        });

        if let Some(error) = &self.error {
            ui.add_space(4.0);
            ui.colored_label(ui.visuals().error_fg_color, error);
        }

        ui.add_space(6.0);

        let metrics = RemoteLayout::new(ui, *view, display);
        if *view == View::Details
            && let Some(sort) = metrics.header(ui, self.sort)
        {
            sort_change = Some(sort);
        }

        if let Some(sort) = sort_change {
            self.sort = sort;
            sort_entries(&mut self.entries, self.sort);
            sort_entries(&mut filtered, self.sort);
            self.marquee = None;
            self.reset_scroll = true;
            ui.ctx().request_repaint();
        }

        let menu_id = ui.id().with(("ftp-context", tab_id));
        let background = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        let mut menu_response = ui.interact(background, menu_id, Sense::click_and_drag());
        let pointer = ui.input(|input| input.pointer.interact_pos().or_else(|| input.pointer.hover_pos()));
        let spacing = ui.spacing().item_spacing;
        let mut content_y = background.top();
        let mut item_right_clicked = None;
        let mut open_entry: Option<Entry> = None;
        let mut download_entry: Option<(String, bool)> = None;
        let mut copy_path_entry: Option<String> = None;
        let mut new_folder = false;
        let mut rename_entry: Option<String> = None;
        let mut delete_entry: Option<(String, bool)> = None;
        let mut refresh_now = false;
        let mut transfer = None;

        if filtered.is_empty() {
            ui.add_space(14.0);
            if self.pending.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.colored_label(
                        theme::muted(ui),
                        if self.path.is_none() {
                            tr("connecting_to_ftp_server")
                        } else {
                            tr("reading_folder")
                        },
                    );
                });
            } else if self.path.is_some() {
                ui.colored_label(
                    theme::muted(ui),
                    if query.is_empty() {
                        tr("this_folder_is_empty")
                    } else {
                        tr("no_items_match_the_filter")
                    },
                );
            }
        } else {
            let columns = metrics.columns;
            let height = metrics.height;
            let mut scroll = egui::ScrollArea::vertical().id_salt(("ftp-items", tab_id)).drag_to_scroll(false);
            if std::mem::take(&mut self.reset_scroll) {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll.show_rows(ui, height, filtered.len().div_ceil(columns), |ui, rows| {
                content_y = ui.min_rect().top();
                let blank = ui.interact(ui.clip_rect(), menu_id.with("scroll-background"), Sense::click_and_drag());
                menu_response = menu_response.clone().union(blank);
                for row in rows {
                    ui.horizontal(|ui| {
                        let first = row * columns;
                        for (offset, entry) in filtered[first..(first + columns).min(filtered.len())].iter().enumerate() {
                            let index = first + offset;
                            let is_selected = self.selected.contains(&entry.name);
                            let response = metrics.item(ui, entry, is_selected);
                            let item_rect = response.rect.intersect(ui.clip_rect());
                            if file_drag.is_none() && ready && let Some(button) = crate::file_drag_button(&response) {
                                if !is_selected { self.select(index, &filtered, Modifiers::NONE); }
                                if let Some(source) = self.selection_payload() {
                                    self.marquee = None;
                                    self.context_popup.close();
                                    *file_drag = Some(crate::FileDrag::from_ftp(source, tab_id, button));
                                }
                            }
                            if file_drag.is_none() && response.clicked() {
                                let modifiers = ui.input(|input| input.modifiers);
                                self.select(index, &filtered, modifiers);
                                if response.double_clicked() && ready && modifiers.is_none() {
                                    open_entry = Some(entry.clone());
                                }
                            }
                            if file_drag.is_none() && response.secondary_clicked() {
                                if !is_selected { self.select(index, &filtered, Modifiers::NONE); }
                                item_right_clicked = Some((entry.name.clone(), entry.directory));
                                menu_response = menu_response.union(response);
                            }
                            if ready && entry.directory && pointer.is_some_and(|point| item_rect.contains(point))
                                && let Some(drag) = file_drag.as_mut().filter(|drag| drag.is_local()) && let Some(path) = &self.path
                            {
                                drag.set_ftp_target(tab_id, child_path(path, &entry.name), entry.name.clone());
                                crate::paint_drop_highlight(ui.painter(), item_rect.shrink(1.0), 6, ui);
                            }
                        }
                    });
                }
            });
        }

        if ready && file_drag.is_none() && self.marquee.is_none()
            && menu_response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|input| input.pointer.press_origin().or_else(|| input.pointer.interact_pos()))
        {
            let additive = ui.input(|input| input.modifiers.ctrl || input.modifiers.shift);
            self.marquee = Some((
                pos2(origin.x, origin.y - content_y),
                if additive { self.selected.clone() } else { BTreeSet::new() },
            ));
            self.selection_anchor = None;
            self.context_popup.close();
        }
        let marking = self.marquee.is_some();
        if let Some((origin, base)) = &self.marquee {
            if let Some(pointer) = pointer {
                let point = background.clamp(pointer);
                let selection = Rect::from_two_pos(*origin, pos2(point.x, point.y - content_y));
                self.selected.clone_from(base);
                for (index, entry) in filtered.iter().enumerate() {
                    let x = background.left() + (index % metrics.columns) as f32 * (metrics.cell_width + spacing.x);
                    let y = (index / metrics.columns) as f32 * (metrics.height + spacing.y);
                    let rect = Rect::from_min_size(pos2(x, y), vec2(metrics.cell_width, metrics.height));
                    if selection.intersects(rect) {
                        self.selected.insert(entry.name.clone());
                        self.selection_anchor = Some(entry.name.clone());
                    }
                }
                if ui.input(|input| input.pointer.primary_down()) {
                    let screen = selection.translate(vec2(0.0, content_y)).intersect(background);
                    crate::paint_drop_highlight(ui.painter(), screen, 2, ui);
                    ui.ctx().request_repaint();
                }
            }
            if !ui.input(|input| input.pointer.primary_down()) {
                self.marquee = None;
            }
        }
        if ready && pointer.is_some_and(|point| background.contains(point))
            && let Some(drag) = file_drag.as_mut().filter(|drag| drag.is_local() && drag.ftp_target.is_none())
            && let Some(path) = self.drop_directory()
        {
            drag.set_ftp_target(tab_id, path.to_owned(), self.title());
            crate::paint_drop_highlight(ui.painter(), background.shrink(1.0), 8, ui);
        }
        if file_drag.is_none() && menu_response.secondary_clicked() {
            self.item_context = item_right_clicked;
        } else if file_drag.is_none() && !marking && menu_response.clicked() {
            self.clear_selection();
        }

        let has_folder = self.path.is_some();
        let can_paste = has_folder && ready && file_ops::can_paste();
        let active_item = self.item_context.clone();
        let current_dir_path = self.path.clone();
        let bookmarks_snapshot = &self.profile.bookmarks;
        let mut toggle_folder_bookmark = None;
        if file_drag.is_none() { self.context_popup.show(&menu_response, |ui, submenus| {
            ui.set_width(220.0);
            let mut acted = false;
            if let Some((name, is_dir)) = &active_item {
                let single = self.selected.len() == 1;
                if icons::menu_item(ui, Icon::Open, tr("open"), "Enter", ready && single).clicked() {
                    open_entry = filtered.iter().find(|entry| &entry.name == name).cloned();
                    acted = true;
                }
                if let Some(parent) = &current_dir_path
                    && icons::menu_item(ui, Icon::Link, tr("open_in_web_tab"), "", ready && single).clicked()
                {
                    transfer = Some(Command::OpenFtpInWeb { path: child_path(parent, name), directory: *is_dir });
                    acted = true;
                }
                if *is_dir && let Some(parent) = &current_dir_path {
                    let target = normalize_bookmark(&child_path(parent, name));
                    let saved = bookmarks_snapshot.iter().any(|item| item == &target);
                    let (bm_icon, bm_label) = if saved {
                        (Icon::BookmarkSaved, tr("remove_bookmark"))
                    } else {
                        (Icon::Bookmark, tr("add_bookmark"))
                    };
                    if icons::menu_item(ui, bm_icon, bm_label, "", has_folder).clicked() {
                        toggle_folder_bookmark = Some(target);
                        acted = true;
                    }
                }
                if icons::menu_item(ui, Icon::Down, tr("download"), "", ready && single).clicked() {
                    download_entry = Some((name.clone(), *is_dir));
                    acted = true;
                }
                if icons::menu_item(ui, Icon::Copy, tr("copy"), "Ctrl+C", has_folder && !self.selected.is_empty()).clicked() {
                    transfer = Some(Command::Copy { cut: false });
                    acted = true;
                }
                if *is_dir && icons::menu_item(ui, Icon::Paste, tr("paste_into_this_folder"), "", can_paste && single).clicked() {
                    transfer = Some(Command::Paste { inside: true });
                    acted = true;
                }
                if icons::menu_item(ui, Icon::Link, tr("copy_path"), "", has_folder).clicked() {
                    copy_path_entry = Some(name.clone());
                    acted = true;
                }
                ui.separator();
                if icons::menu_item(ui, Icon::Rename, tr("rename"), "F2", ready && has_folder && single).clicked() {
                    rename_entry = Some(name.clone());
                    acted = true;
                }
                if icons::menu_item(ui, Icon::Delete, tr("delete"), "Del", ready && has_folder && single).clicked() {
                    delete_entry = Some((name.clone(), *is_dir));
                    acted = true;
                }
                ui.separator();
            } else {
                if icons::menu_item(ui, Icon::Paste, tr("paste"), "Ctrl+V", can_paste).clicked() {
                    transfer = Some(Command::Paste { inside: false });
                    acted = true;
                }
                if icons::menu_item(ui, Icon::Folder, tr("new_folder"), "Ctrl+Shift+N", ready && has_folder).clicked() {
                    new_folder = true;
                    acted = true;
                }
                if icons::menu_item(ui, Icon::Refresh, tr("refresh"), "F5", ready).clicked() {
                    refresh_now = true;
                    acted = true;
                }
                ui.separator();
            }
            let mut sort_cmd = None;
            submenus.button(ui, Icon::Sort, tr("sort"), true, 175.0, |ui| {
                file_menu::sort_options(ui, self.sort, &mut sort_cmd);
            });
            if let Some(Command::Sort(sort)) = sort_cmd {
                self.sort = sort;
                sort_entries(&mut self.entries, self.sort);
                self.reset_scroll = true;
                acted = true;
            }
            acted
        }); }

        if let Some(path) = toggle_folder_bookmark {
            self.pending_bookmark = Some(path);
        }

        // Modal, adres düzenleyici ve arama odak dışındayken klavye kısayollarını işle.
        let search_focused = ui.ctx().memory(|memory| memory.has_focus(Self::filter_id(tab_id)));
        if ready && file_drag.is_none() && self.prompt.is_none() && self.address.is_none() && !search_focused && has_folder {
            ui.ctx().input_mut(|input| {
                if input.consume_key(Modifiers::CTRL, Key::A) {
                    self.selected = filtered.iter().map(|entry| entry.name.clone()).collect();
                    self.selection_anchor = filtered.first().map(|entry| entry.name.clone());
                } else if input.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::N) {
                    new_folder = true;
                } else if input.consume_key(Modifiers::NONE, Key::F2) {
                    if let Some(name) = self.single_selection() {
                        rename_entry = Some(name.to_owned());
                    }
                } else if input.consume_key(Modifiers::NONE, Key::Delete) {
                    if let Some(name) = self.single_selection()
                        && let Some(entry) = self.entries.iter().find(|entry| entry.name == name)
                    {
                        delete_entry = Some((entry.name.clone(), entry.directory));
                    }
                } else if input.consume_key(Modifiers::NONE, Key::Enter)
                    && let Some(name) = self.single_selection()
                    && let Some(entry) = self.entries.iter().find(|entry| entry.name == name)
                {
                    open_entry = Some(entry.clone());
                }
            });
        }

        if let Some(name) = copy_path_entry && let Some(path) = &self.path {
            ui.ctx().copy_text(child_path(path, &name));
        }
        if new_folder {
            self.prompt = Some(RemotePrompt::NewFolder {
                text: tr("new_folder").into(),
                focus: true,
            });
        } else if let Some(name) = rename_entry {
            self.prompt = Some(RemotePrompt::Rename {
                from: name.clone(),
                text: name,
                focus: true,
            });
        } else if let Some((name, directory)) = delete_entry {
            self.prompt = Some(RemotePrompt::Delete { name, directory });
        }

        if refresh_now {
            let path = self.path.clone().unwrap_or_else(|| self.profile.initial.clone());
            let destination = if self.path.is_some() { Destination::Refresh } else { Destination::New };
            self.list(path, destination, ui.ctx());
        } else if let Some(entry) = open_entry && let Some(path) = &self.path {
            let remote = child_path(path, &entry.name);
            if entry.directory {
                self.list(remote, Destination::New, ui.ctx());
            } else {
                let folder = env::temp_dir().join("nfm-ftp-preview");
                self.queue(
                    Request::Download {
                        remote,
                        name: entry.name,
                        folder,
                        open: true,
                    },
                    Destination::Download,
                    ui.ctx(),
                );
            }
        } else if let Some((name, directory)) = download_entry && let Some(path) = &self.path {
            let remote = child_path(path, &name);
            match downloads_folder() {
                Ok(folder) => {
                    let request = if directory {
                        Request::DownloadTree { remote, name, folder }
                    } else {
                        Request::Download { remote, name, folder, open: false }
                    };
                    self.queue(request, Destination::Download, ui.ctx());
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }

        self.show_prompt(ui.ctx());
        transfer
    }

    fn show_prompt(&mut self, ctx: &Context) {
        let Some(prompt) = &mut self.prompt else { return };
        let mut close = false;
        let mut pending_request = None;
        let current_path = self.path.clone();

        let (_, should_close) = glass::modal(ctx, Id::new("ftp-remote-prompt"), 340.0, |ui| {
            match prompt {
                RemotePrompt::NewFolder { text, focus } => {
                    ui.label(RichText::new(tr("new_remote_folder")).size(16.0).strong());
                    ui.add_space(10.0);
                    let edit = ui.add(
                        TextEdit::singleline(text)
                            .desired_width(ui.available_width())
                            .min_size(vec2(ui.available_width(), 28.0))
                            .hint_text(tr("folder_name")),
                    );
                    if std::mem::take(focus) {
                        edit.request_focus();
                    }
                    ui.add_space(12.0);
                    let enter = ui.input(|input| input.key_pressed(Key::Enter));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let valid = crate::file_ops::validate_name(text.trim()).is_ok();
                        if glass::primary_button(ui, tr("create"), valid).clicked() || (valid && enter) {
                            if let Some(path) = &current_path {
                                pending_request = Some(Request::Mkdir(child_path(path, text.trim())));
                            }
                            close = true;
                        } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                            close = true;
                        }
                    });
                }
                RemotePrompt::Rename { from, text, focus } => {
                    ui.label(RichText::new(tr("rename")).size(16.0).strong());
                    ui.add_space(10.0);
                    let edit = ui.add(
                        TextEdit::singleline(text)
                            .desired_width(ui.available_width())
                            .min_size(vec2(ui.available_width(), 28.0))
                            .hint_text(tr("new_name")),
                    );
                    if std::mem::take(focus) {
                        edit.request_focus();
                    }
                    ui.add_space(12.0);
                    let enter = ui.input(|input| input.key_pressed(Key::Enter));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let next = text.trim();
                        let valid = crate::file_ops::validate_name(next).is_ok();
                        if glass::primary_button(ui, tr("save"), valid).clicked() || (valid && enter) {
                            if let Some(path) = &current_path && next != from {
                                pending_request = Some(Request::Rename {
                                    from: child_path(path, from),
                                    to: child_path(path, next),
                                });
                            }
                            close = true;
                        } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                            close = true;
                        }
                    });
                }
                RemotePrompt::Delete { name, directory } => {
                    ui.label(RichText::new(tr("delete_remote_item")).size(16.0).strong());
                    ui.add_space(6.0);
                    let kind = if *directory { tr("folder_2") } else { tr("file_3") };
                    ui.label(
                        RichText::new(trf("permanently_delete_the_from_the_server", &[("name", format!("{}", name)), ("kind", format!("{}", kind))]))
                            .color(theme::muted(ui)),
                    );
                    ui.add_space(14.0);
                    let enter = ui.input(|input| input.key_pressed(Key::Enter));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if glass::danger_button(ui, tr("delete"), true).clicked() || enter {
                            if let Some(path) = &current_path {
                                pending_request = Some(Request::Delete {
                                    path: child_path(path, name),
                                    directory: *directory,
                                });
                            }
                            close = true;
                        } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                            close = true;
                        }
                    });
                }
            }
        });

        if should_close || close {
            self.prompt = None;
        }
        if let Some(request) = pending_request {
            self.queue(request, Destination::Mutate, ctx);
        }
    }

    pub fn status(&mut self, ui: &mut Ui) {
        if let Some(destination) = self.pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(match destination {
                    Destination::Download => tr("downloading"),
                    Destination::Upload => tr("copying_to_ftp"),
                    Destination::Mutate => tr("running_remote_operation"),
                    _ if self.path.is_none() => tr("connecting_to_ftp_server"),
                    _ => tr("reading_folder"),
                });
            });
        } else if let Some(error) = self.error.clone() {
            ui.horizontal(|ui| {
                if icons::button(ui, Icon::Refresh, tr("retry"), None, true, false).clicked() {
                    self.retry(ui.ctx());
                }
                if icons::button(ui, Icon::Close, tr("close"), None, true, false).clicked() {
                    self.error = None;
                }
                ui.add(
                    egui::Label::new(RichText::new(&error).color(ui.visuals().error_fg_color)).truncate(),
                )
                .on_hover_text(&error);
            });
        } else if let Some(file) = self.downloaded.clone() {
            ui.horizontal(|ui| {
                if icons::button(ui, Icon::Folder, &format!("{}\n{}", tr("show_downloaded_file"), file.display()), None, true, false)
                    .clicked()
                    && let Some(folder) = file.parent()
                {
                    let _ = crate::open_file(folder);
                }
                if icons::button(ui, Icon::Close, tr("close"), None, true, false).clicked() {
                    self.downloaded = None;
                }
            });
        } else if let Some(notice) = &self.transfer_notice {
            ui.add(egui::Label::new(notice).truncate()).on_hover_text(notice);
        } else if self.path.is_some() {
            let query = self.filter.trim().to_lowercase();
            let shown = if query.is_empty() {
                self.entries.len()
            } else {
                self.entries
                    .iter()
                    .filter(|entry| entry.name.to_lowercase().contains(&query))
                    .count()
            };
            let mut text = if query.is_empty() {
                trf("items", &[("shown", format!("{}", shown)), ("0", format!("{}", self.profile.name))])
            } else {
                trf("items_2", &[("shown", format!("{}", shown)), ("0", format!("{}", self.entries.len())), ("1", format!("{}", self.profile.name))])
            };
            if let Some(selected) = self.single_selection() {
                text.push_str(&trf("selected", &[("selected", format!("{}", selected))]));
            } else if !self.selected.is_empty() {
                text.push_str(&trf("selected_2", &[("0", format!("{}", self.selected.len()))]));
            }
            ui.colored_label(theme::muted(ui), text);
        }
    }
}

#[derive(Clone, Copy)]
struct DetailColumns {
    name: f32,
    modified: f32,
    kind: f32,
    size: f32,
}

struct RemoteLayout {
    view: View,
    columns: usize,
    cell_width: f32,
    height: f32,
    font: eframe::egui::FontId,
    icon: f32,
    line_height: f32,
    name_rows: usize,
    details: Option<DetailColumns>,
}

impl RemoteLayout {
    fn new(ui: &Ui, view: View, display: &DisplayOptions) -> Self {
        let font = display.font();
        let line_height = ui.fonts(|fonts| fonts.row_height(&font)).ceil();
        let name_rows = if display.single_line_names { 1 } else { 2 };
        let name_height = line_height * name_rows as f32;
        let width = (ui.available_width() - 14.0).max(1.0);
        let space = ui.spacing().item_spacing.x;
        let grid = view == View::Grid;
        let icon = if grid {
            f32::from(display.icon_size)
        } else {
            (f32::from(display.icon_size) * 0.30).round().clamp(15.0, 30.0)
        };
        let minimum_cell = (icon + 50.0).max(font.size * 8.5).max(114.0);
        let columns = if grid {
            ((width + space) / (minimum_cell + space)).max(1.0) as usize
        } else {
            1
        };
        let cell_width = (width - space * (columns - 1) as f32) / columns as f32;
        let height = if grid {
            icon + name_height + 24.0
        } else {
            (icon + 10.0).max(name_height + 12.0)
        };
        let details = (view == View::Details).then(|| {
            let modified = (font.size * 9.4 + 14.0).min(width * 0.33);
            let kind = (font.size * 6.9 + 12.0).min(width * 0.21);
            let size = (font.size * 5.0 + 12.0).min(width * 0.17);
            DetailColumns {
                name: width - modified - kind - size,
                modified,
                kind,
                size,
            }
        });
        Self {
            view,
            columns,
            cell_width,
            height,
            font,
            icon,
            line_height,
            name_rows,
            details,
        }
    }

    fn header(&self, ui: &mut Ui, sort: Sort) -> Option<Sort> {
        let widths = self.details?;
        let (row, _) = ui.allocate_exact_size(vec2(self.cell_width, self.line_height + 11.0), Sense::hover());
        ui.painter().rect_filled(row, 6, ui.visuals().panel_fill);
        let mut left = row.left();
        let mut action = None;
        for (index, (field, title, width)) in [
            (SortField::Name, tr("name"), widths.name),
            (SortField::Modified, tr("date_modified"), widths.modified),
            (SortField::Type, tr("type"), widths.kind),
            (SortField::Size, tr("size"), widths.size),
        ]
        .into_iter()
        .enumerate()
        {
            let section = Rect::from_min_size(pos2(left, row.top()), vec2(width, row.height()));
            let response = ui.interact(section, ui.id().with(("ftp-column", index)), Sense::click());
            if response.hovered() {
                ui.painter().rect_filled(section, 3, ui.visuals().widgets.hovered.bg_fill);
            }
            let caption = if field == sort.field {
                format!("{title} {}", if sort.descending { "↓" } else { "↑" })
            } else {
                title.to_owned()
            };
            self.draw_text(
                ui,
                ui.painter(),
                section.shrink2(vec2(8.0, 0.0)),
                &caption,
                theme::muted(ui),
                1,
                Align::Min,
                false,
            );
            if response.on_hover_text(title).clicked() {
                action = Some(sort.toggle_column(field));
            }
            left += width;
        }
        action
    }

    fn name_region(&self, area: Rect) -> Rect {
        if self.view == View::Grid {
            let top = area.top() + self.icon + 13.0;
            Rect::from_min_max(
                pos2(area.left() + 7.0, top),
                pos2(area.right() - 7.0, area.bottom() - 4.0),
            )
        } else {
            let left = area.left() + self.icon + 14.0;
            let right = area.left() + self.details.map_or(area.width(), |details| details.name) - 8.0;
            Rect::from_min_max(pos2(left, area.top()), pos2(right.max(left + 1.0), area.bottom()))
        }
    }

    fn item(&self, ui: &mut Ui, entry: &Entry, selected: bool) -> egui::Response {
        let (area, response) = ui.allocate_exact_size(vec2(self.cell_width, self.height), Sense::click_and_drag());
        let mut clipped = false;
        if ui.is_rect_visible(area) {
            let grid = self.view == View::Grid;
            let palette = ui.visuals();
            let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
            if selected && !grid {
                painter.rect_filled(area, 4, palette.selection.bg_fill);
            } else if !grid && response.hovered() {
                painter.rect_filled(area, 4, theme::gray(ui, 49, 239));
            }
            if grid && (selected || response.hovered()) {
                let tile = area.shrink2(vec2(6.0, 2.0));
                let fill = if selected {
                    theme::gray(ui, 62, 222)
                } else {
                    theme::gray(ui, 49, 239)
                };
                painter.rect_filled(tile, 11, fill);
                painter.rect_stroke(
                    tile,
                    11,
                    Stroke::new(1.0_f32, theme::gray(ui, 54, 218)),
                    StrokeKind::Inside,
                );
            }

            let center = if grid {
                pos2(area.center().x, area.top() + self.icon * 0.5 + 8.0)
            } else {
                pos2(area.left() + self.icon * 0.5 + 7.0, area.center().y)
            };
            if entry.directory {
                let lift = ui.ctx().animate_bool_with_time(
                    Id::new(("ftp-folder-hover", &entry.name, ui.layer_id())),
                    response.hovered(),
                    0.18,
                );
                folder_art::paint(&painter, center, self.icon, None, None, lift);
            } else {
                let kind = FileKind::for_path(Path::new(&entry.name));
                file_art::paint(&painter, center, self.icon, kind, None);
            }

            clipped = self.draw_text(
                ui,
                &painter,
                self.name_region(area),
                &entry.name,
                palette.text_color(),
                self.name_rows,
                if grid { Align::Center } else { Align::Min },
                grid,
            );

            if let Some(columns) = self.details {
                let date = entry.modified.as_deref().and_then(format_modified);
                let kind = if entry.directory {
                    tr("folder").into()
                } else {
                    Path::new(&entry.name).extension().map_or_else(
                        || tr("file").into(),
                        |ext| trf("file_2", &[("0", format!("{}", ext.to_string_lossy().to_uppercase()))]),
                    )
                };
                let size = entry.size.map(format_size);
                let mut left = area.left() + columns.name;
                for (text, width, align) in [
                    (date.as_deref().unwrap_or(""), columns.modified, Align::Min),
                    (&kind, columns.kind, Align::Min),
                    (size.as_deref().unwrap_or(""), columns.size, Align::Max),
                ] {
                    let rect = Rect::from_min_size(pos2(left, area.top()), vec2(width, area.height()))
                        .shrink2(vec2(8.0, 0.0));
                    self.draw_text(ui, &painter, rect, text, theme::muted(ui), 1, align, false);
                    left += width;
                }
            }
        }
        if clipped || !entry.directory {
            response.on_hover_text(&entry.name)
        } else {
            response
        }
    }

    fn draw_text(
        &self,
        ui: &Ui,
        painter: &eframe::egui::Painter,
        rect: Rect,
        text: &str,
        color: Color32,
        rows: usize,
        align: Align,
        top: bool,
    ) -> bool {
        let mut job = LayoutJob::simple(text.to_owned(), self.font.clone(), color, rect.width().max(1.0));
        job.halign = align;
        job.wrap.max_rows = rows;
        job.wrap.break_anywhere = true;
        let galley = ui.fonts(|fonts| fonts.layout_job(job));
        let origin = pos2(
            align.to_factor() * rect.width() + rect.left(),
            if top { rect.top() } else { rect.center().y - galley.size().y / 2.0 },
        );
        let elided = galley.elided;
        painter
            .with_clip_rect(rect.intersect(painter.clip_rect()))
            .galley(origin, galley, color);
        elided
    }
}

fn segment_width(ui: &Ui, label: &str) -> f32 {
    let font = TextStyle::Button.resolve(ui.style());
    let width = ui.fonts(|fonts| {
        fonts
            .layout_no_wrap(label.to_owned(), font, ui.visuals().text_color())
            .size()
            .x
    });
    (width + 12.0).clamp(30.0, 160.0)
}

fn first_visible_segment(ui: &Ui, segments: &[&str]) -> usize {
    let available = (ui.available_width() - 24.0).max(0.0);
    let mut used = 0.0;
    for (index, segment) in segments.iter().enumerate().rev() {
        used += segment_width(ui, segment) + 16.0;
        let menu_width = if index > 0 { 30.0 } else { 0.0 };
        if index + 1 < segments.len() && used + menu_width > available {
            return index + 1;
        }
    }
    0
}

fn sort_entries(entries: &mut [Entry], sort: Sort) {
    entries.sort_by(|left, right| {
        if sort.folders_first {
            let group = right.directory.cmp(&left.directory);
            if group != Ordering::Equal {
                return group;
            }
        }
        let order = match sort.field {
            SortField::Name => compare_name(left, right),
            SortField::Modified | SortField::Created => {
                left.modified.cmp(&right.modified).then_with(|| compare_name(left, right))
            }
            SortField::Type => entry_ext(left)
                .cmp(&entry_ext(right))
                .then_with(|| compare_name(left, right)),
            SortField::Size => left.size.cmp(&right.size).then_with(|| compare_name(left, right)),
        };
        if sort.descending { order.reverse() } else { order }
    });
}

fn compare_name(left: &Entry, right: &Entry) -> Ordering {
    left.name.to_lowercase().cmp(&right.name.to_lowercase())
}

fn entry_ext(entry: &Entry) -> String {
    if entry.directory {
        String::new()
    } else {
        Path::new(&entry.name)
            .extension()
            .map(|ext| ext.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    }
}

fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    for unit in ["KB", "MB", "GB", "TB", "PB"] {
        if value < 1024.0 || unit == "PB" {
            let size = format!("{value:.1} {unit}");
            return if crate::i18n::uses_english() { size } else { size.replace('.', ",") };
        }
        value /= 1024.0;
    }
    unreachable!()
}

fn format_modified(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() < 12 || !bytes[..12].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let year = &raw[0..4];
    let month = &raw[4..6];
    let day = &raw[6..8];
    let hour = &raw[8..10];
    let minute = &raw[10..12];
    Some(if crate::i18n::uses_english() {
        format!("{year}-{month}-{day} {hour}:{minute}")
    } else {
        format!("{day}.{month}.{year} {hour}:{minute}")
    })
}

fn child_path(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{}/{name}", parent.trim_end_matches('/'))
    }
}

pub fn copy_to_local(profile: Profile, source: &RemoteCopy, folder: PathBuf) -> io::Result<()> {
    let worker = Worker::start(profile, Context::default())?;
    for (index, item) in source.items.iter().enumerate() {
        let request = if item.directory {
            Request::DownloadTree { remote: item.path.clone(), name: item.name.clone(), folder: folder.clone() }
        } else {
            Request::Download { remote: item.path.clone(), name: item.name.clone(), folder: folder.clone(), open: false }
        };
        worker.requests.send(request).map_err(io::Error::other)?;
        match worker.replies.recv().map_err(io::Error::other)? {
            Ok(Reply::Downloaded(_)) => {}
            Err(error) if index > 0 => return Err(io::Error::other(trf("copied_items_transfer_stopped", &[("index", format!("{}", index)), ("error", format!("{}", error))]))),
            Err(error) => return Err(error),
            _ => return Err(io::Error::other(tr("could_not_verify_the_ftp_copy"))),
        }
    }
    Ok(())
}

fn parent_path(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    trimmed
        .rsplit_once('/')
        .map(|(parent, _)| if parent.is_empty() { "/" } else { parent })
}

fn downloads_folder() -> io::Result<PathBuf> {
    use windows::Win32::{
        Foundation::HANDLE,
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    };
    let pointer = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, HANDLE::default()) }
        .map_err(io::Error::other)?;
    let path = PathBuf::from(OsString::from_wide(unsafe { pointer.as_wide() }));
    unsafe {
        CoTaskMemFree(Some(pointer.0.cast()));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ftp_grid_selects_with_ctrl_shift_and_marquee_and_drags_selected_items() {
        let profile = serde_json::from_value(serde_json::json!({
            "name": "Test", "host": "localhost", "port": 21, "user": "", "tls": false, "initial": "/"
        })).unwrap();
        let mut tab = RemoteTab::disconnected(profile);
        tab.path = Some("/".into());
        tab.entries = ["Alfa", "Beta.txt", "Gamma.txt"].into_iter().enumerate().map(|(i, name)| Entry {
            name: name.into(), directory: i == 0, size: None, modified: None,
        }).collect();

        let ctx = Context::default();
        let mut view = View::Grid;
        let display = DisplayOptions::default();
        let mut metrics = None;
        let mut time = 0.0;
        let mut frame = |tab: &mut RemoteTab, modifiers: Modifiers, events, drag: &mut Option<crate::FileDrag>| {
            time += 0.15;
            let _ = ctx.run(egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(650.0, 420.0))),
                modifiers, events, ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let layout = RemoteLayout::new(ui, view, &display);
                    metrics = Some((ui.min_rect().left(), layout.cell_width, ui.spacing().item_spacing.x));
                    tab.files(ui, 1, &mut view, &display, false, drag);
                });
            });
            metrics.unwrap()
        };
        let mut drag = None;
        let (left, cell, gap) = frame(&mut tab, Modifiers::NONE, vec![], &mut drag);
        let points = [0, 1, 2].map(|index| pos2(left + (cell + gap) * index as f32 + cell / 2.0, 75.0));
        let pointer = |pos, pressed, modifiers| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers,
        };
        let mut click = |tab: &mut RemoteTab, index: usize, modifiers: Modifiers| {
            let point = points[index];
            frame(tab, modifiers, vec![egui::Event::PointerMoved(point), pointer(point, true, modifiers)], &mut drag);
            frame(tab, modifiers, vec![pointer(point, false, modifiers)], &mut drag);
        };

        click(&mut tab, 0, Modifiers::NONE);
        click(&mut tab, 2, Modifiers::CTRL);
        assert_eq!(tab.selected.iter().map(String::as_str).collect::<Vec<_>>(), ["Alfa", "Gamma.txt"]);
        click(&mut tab, 0, Modifiers::SHIFT);
        assert_eq!(tab.selected.len(), 3);

        let start = pos2(points[0].x - 10.0, 260.0);
        let end = points[1];
        frame(&mut tab, Modifiers::NONE, vec![egui::Event::PointerMoved(start), pointer(start, true, Modifiers::NONE)], &mut drag);
        frame(&mut tab, Modifiers::NONE, vec![egui::Event::PointerMoved(end)], &mut drag);
        frame(&mut tab, Modifiers::NONE, vec![pointer(end, false, Modifiers::NONE)], &mut drag);
        assert!(drag.is_none());
        assert_eq!(tab.selected.iter().map(String::as_str).collect::<Vec<_>>(), ["Alfa", "Beta.txt"]);

        frame(&mut tab, Modifiers::NONE, vec![egui::Event::PointerMoved(points[0]), pointer(points[0], true, Modifiers::NONE)], &mut drag);
        frame(&mut tab, Modifiers::NONE, vec![egui::Event::PointerMoved(start)], &mut drag);
        let source = drag.unwrap().ftp_source.unwrap();
        assert_eq!(source.items.len(), 2);
        assert!(source.items[0].directory);
        assert_eq!(source.items[1].path, "/Beta.txt");
    }

    #[test]
    fn remote_paths_join_and_walk_up_cleanly() {
        assert_eq!(child_path("/", "Belgeler"), "/Belgeler");
        assert_eq!(child_path("/Belgeler/", "rapor.pdf"), "/Belgeler/rapor.pdf");
        assert_eq!(parent_path("/"), None);
        assert_eq!(parent_path("/Belgeler"), Some("/"));
        assert_eq!(parent_path("/Belgeler/2026/"), Some("/Belgeler"));
    }

    #[test]
    fn size_and_date_formatting_match_local_explorer() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1,5 KB");
        assert_eq!(format_size(2 * 1024 * 1024), "2,0 MB");
        assert_eq!(format_modified("20261203091542").as_deref(), Some("03.12.2026 09:15"));
        assert_eq!(format_modified("gecersiz"), None);
    }

    #[test]
    fn sort_keeps_directories_above_files_and_honors_fields() {
        let mut items = vec![
            Entry { name: "b.txt".into(), directory: false, size: Some(10), modified: Some("20260101120000".into()) },
            Entry { name: "Zeta".into(), directory: true, size: None, modified: None },
            Entry { name: "a.md".into(), directory: false, size: Some(300), modified: Some("20260201120000".into()) },
            Entry { name: "Alfa".into(), directory: true, size: None, modified: None },
        ];
        sort_entries(&mut items, Sort { field: SortField::Name, descending: false, folders_first: true });
        assert_eq!(
            items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["Alfa", "Zeta", "a.md", "b.txt"]
        );

        sort_entries(&mut items, Sort { field: SortField::Size, descending: true, folders_first: true });
        assert_eq!(
            items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["Zeta", "Alfa", "a.md", "b.txt"]
        );

        // Klasörleri üstte tut kapatıldığında dosyalar ve klasörler tarihe göre birlikte sıralanır.
        let mut dated = vec![
            Entry { name: "eski_klasor".into(), directory: true, size: None, modified: Some("20260101000000".into()) },
            Entry { name: "yeni_dosya.txt".into(), directory: false, size: Some(10), modified: Some("20260301000000".into()) },
            Entry { name: "orta_klasor".into(), directory: true, size: None, modified: Some("20260201000000".into()) },
        ];
        sort_entries(&mut dated, Sort { field: SortField::Modified, descending: true, folders_first: false });
        assert_eq!(
            dated.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["yeni_dosya.txt", "orta_klasor", "eski_klasor"]
        );
    }
}
