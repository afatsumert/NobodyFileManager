use crate::i18n::text as tr;
mod https;
mod pty;
mod screen;

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Id, Key, Layout, Rect, RichText, Sense, Stroke,
    StrokeKind, TextFormat, Ui, pos2, vec2,
};
use pty::{Control, State};
use screen::Style;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Dock {
    #[default]
    Bottom,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SplitLayout {
    #[default]
    Single,
    Horizontal,
    Vertical,
}

struct Session {
    id: u64,
    folder: PathBuf,
    state: Arc<Mutex<State>>,
    commands: mpsc::Sender<Control>,
    size: (i16, i16),
    line: String,
    https: Option<https::Server>,
    https_error: Option<String>,
    scroll_to_bottom: bool,
}

#[derive(Default)]
pub struct Pane {
    sessions: Vec<Session>,
    active: usize,
    next_id: u64,
    pub dock: Dock,
    layout: SplitLayout,
    focus: bool,
}

fn session_input_id(id: u64) -> Id {
    Id::new(("embedded-terminal-input", id))
}

fn short_folder_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            let text = path.display().to_string();
            if text.is_empty() {
                "PowerShell".to_owned()
            } else {
                text
            }
        })
}

impl Pane {
    pub fn open(&mut self, ctx: &egui::Context, folder: PathBuf) -> io::Result<()> {
        let size = (80, 14);
        let state = Arc::new(Mutex::new(State::new(size.0, size.1)));
        let (commands, input) = mpsc::channel();
        let worker_state = state.clone();
        let worker_folder = folder.clone();
        let ctx = ctx.clone();
        thread::Builder::new().name("nfm-terminal".into()).spawn(move || {
            pty::run(&worker_folder, &worker_state, &ctx, input);
        })?;
        self.next_id += 1;
        let id = self.next_id;
        self.sessions.push(Session {
            id,
            folder,
            state,
            commands,
            size,
            line: String::new(),
            https: None,
            https_error: None,
            scroll_to_bottom: true,
        });
        self.active = self.sessions.len() - 1;
        self.focus = true;
        Ok(())
    }

    pub fn visible(&self) -> bool {
        !self.sessions.is_empty()
    }

    fn close_session(&mut self, index: usize) {
        if index >= self.sessions.len() {
            return;
        }
        self.sessions.remove(index);
        if self.sessions.is_empty() {
            self.active = 0;
            self.layout = SplitLayout::Single;
            self.focus = false;
        } else {
            if self.active > index {
                self.active -= 1;
            } else if self.active >= self.sessions.len() {
                self.active = self.sessions.len() - 1;
            }
            if self.sessions.len() < 2 {
                self.layout = SplitLayout::Single;
            }
            self.focus = true;
        }
    }

    fn toggle_split(&mut self, ctx: &egui::Context, target: SplitLayout) {
        if self.layout == target {
            self.layout = SplitLayout::Single;
            self.focus = true;
            return;
        }
        if self.sessions.len() < 2
            && let Some(folder) = self.sessions.get(self.active).map(|s| s.folder.clone())
        {
            let _ = self.open(ctx, folder);
        }
        if self.sessions.len() >= 2 {
            self.layout = target;
            self.focus = true;
        }
    }

    pub fn handle_input(&mut self, ctx: &egui::Context) -> bool {
        // Odaklı terminal oturumunu bulur (bölünmüş görünümde herhangi biri odaklı olabilir).
        let focused_index = ctx.memory(|memory| {
            self.sessions
                .iter()
                .position(|session| memory.has_focus(session_input_id(session.id)))
        });
        let Some(index) = focused_index else {
            return false;
        };
        self.active = index;
        let session = &mut self.sessions[index];
        let state = session.state.lock().unwrap();
        if state.line_input {
            ctx.input_mut(|input| {
                input.consume_key(egui::Modifiers::CTRL, Key::L);
                input.consume_key(egui::Modifiers::CTRL, Key::F);
                input.consume_key(egui::Modifiers::ALT, Key::ArrowLeft);
                input.consume_key(egui::Modifiers::ALT, Key::ArrowRight);
                input.consume_key(egui::Modifiers::ALT, Key::ArrowUp);
                input.consume_key(egui::Modifiers::NONE, Key::F5);
            });
            return true;
        }
        let application_cursor = state.screen.application_cursor;
        let bracketed_paste = state.screen.bracketed_paste;
        drop(state);

        let mut bytes = Vec::new();
        ctx.input_mut(|input| {
            let copy = input.events.iter().any(|event| matches!(event, egui::Event::Copy));
            let paste = input.events.iter().any(|event| matches!(event, egui::Event::Paste(_)));
            let cut = input.events.iter().any(|event| matches!(event, egui::Event::Cut));
            input.events.retain(|event| {
                match event {
                    egui::Event::Text(text) => bytes.extend_from_slice(text.as_bytes()),
                    egui::Event::Copy => bytes.push(3),
                    egui::Event::Cut => bytes.push(24),
                    egui::Event::Paste(text) => {
                        let text = text.replace("\r\n", "\n").replace('\n', "\r");
                        if bracketed_paste {
                            bytes.extend_from_slice(b"\x1b[200~");
                        }
                        bytes.extend_from_slice(text.as_bytes());
                        if bracketed_paste {
                            bytes.extend_from_slice(b"\x1b[201~");
                        }
                    }
                    egui::Event::Key {
                        key,
                        pressed,
                        modifiers,
                        ..
                    } => {
                        let duplicate = modifiers.ctrl
                            && match key {
                                Key::C => copy,
                                Key::V => paste,
                                Key::X => cut,
                                _ => false,
                            };
                        if *pressed && !duplicate {
                            write_key(&mut bytes, *key, *modifiers, application_cursor);
                        }
                    }
                    _ => return true,
                }
                false
            });
        });
        if !bytes.is_empty() {
            let _ = session.commands.send(Control::Input(bytes));
            session.scroll_to_bottom = true;
        }
        true
    }

    pub fn show(&mut self, ui: &mut Ui) {
        if !self.visible() {
            return;
        }
        let mut close_target: Option<usize> = None;
        let mut add_terminal = false;
        let mut requested_split: Option<SplitLayout> = None;

        // Tek satırlık ultra-minimal başlık: solda sekmeler + (+), sağda HTTPS, bölme, sabitleme ve kapatma.
        let mut tab_close: Option<usize> = None;
        let mut tab_select: Option<usize> = None;
        let active_idx = self.active;
        let is_single = self.layout == SplitLayout::Single || self.sessions.len() < 2;

        ui.horizontal(|ui| {
            ui.set_height(30.0);
            ui.spacing_mut().item_spacing.x = 4.0;

            // Sağ tarafta yalnızca sabit genişlikli ikon butonları yer alır; sekmeler kalan alana kesin olarak kırpılır.
            let right_controls_width = if is_single { 152.0 } else { 122.0 };
            let tabs_max_width = (ui.available_width() - right_controls_width - 4.0).max(40.0);

            let (tabs_rect, _) = ui.allocate_exact_size(vec2(tabs_max_width, 30.0), Sense::hover());
            let mut tabs_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("terminal-tabs-clip")
                    .max_rect(tabs_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            tabs_ui.set_clip_rect(ui.clip_rect().intersect(tabs_rect));
            egui::ScrollArea::horizontal()
                .id_salt("terminal-tab-strip")
                .max_width(tabs_max_width)
                .max_height(30.0)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(&mut tabs_ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let dark = ui.visuals().dark_mode;
                        for (index, session) in self.sessions.iter().enumerate() {
                            let is_active = index == active_idx;
                            let title = format!("{} · {}", index + 1, short_folder_name(&session.folder));
                            let (tab_clicked, close_clicked) =
                                terminal_tab_chip(ui, session.id, &title, &session.folder, is_active, dark);
                            if close_clicked {
                                tab_close = Some(index);
                            } else if tab_clicked {
                                tab_select = Some(index);
                            }
                        }
                        if crate::icons::button(ui, crate::icons::Icon::Add, tr("new_terminal_tab"), None, true, false).clicked() {
                            add_terminal = true;
                        }
                    });
                });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if crate::icons::button(ui, crate::icons::Icon::Close, tr("close_terminal"), None, true, false).clicked() {
                    close_target = Some(self.active);
                }
                let (target, icon, label) = match self.dock {
                    Dock::Bottom => (Dock::Right, crate::icons::Icon::DockRight, tr("dock_terminal_on_the_right")),
                    Dock::Right => (Dock::Bottom, crate::icons::Icon::DockBottom, tr("dock_terminal_at_the_bottom")),
                };
                if crate::icons::button(ui, icon, label, None, true, false).clicked() {
                    self.dock = target;
                    self.focus = true;
                    ui.ctx().request_repaint();
                }
                // Dikey bölme (alt alta tüm terminaller).
                let v_active = self.layout == SplitLayout::Vertical;
                let v_tip = if v_active {
                    tr("single_terminal_view")
                } else {
                    tr("split_terminals_vertically")
                };
                if crate::icons::toggle(ui, crate::icons::Icon::SplitVertical, v_tip, true, v_active, 15.0).clicked() {
                    requested_split = Some(SplitLayout::Vertical);
                }
                // Yatay bölme (yan yana tüm terminaller).
                let h_active = self.layout == SplitLayout::Horizontal;
                let h_tip = if h_active {
                    tr("single_terminal_view")
                } else {
                    tr("split_terminals_horizontally")
                };
                if crate::icons::toggle(ui, crate::icons::Icon::SplitHorizontal, h_tip, true, h_active, 15.0).clicked() {
                    requested_split = Some(SplitLayout::Horizontal);
                }
                if is_single && let Some(session) = self.sessions.get_mut(active_idx) {
                    session.https_toggle(ui);
                }
            });
        });

        // Tekli görünümde HTTPS sunucusu çalışıyorsa veya hata varsa üst üste binmeden ayrı ince satırda gösterir.
        if is_single && let Some(session) = self.sessions.get(active_idx) {
            session.https_status_bar(ui);
        }

        if let Some(target) = requested_split {
            self.toggle_split(ui.ctx(), target);
            ui.ctx().request_repaint();
        }
        if add_terminal
            && let Some(folder) = self.sessions.get(self.active).map(|s| s.folder.clone())
        {
            let _ = self.open(ui.ctx(), folder);
            ui.ctx().request_repaint();
        }
        if let Some(index) = tab_select {
            self.active = index;
            self.focus = true;
            ui.ctx().request_repaint();
        }
        if let Some(index) = tab_close.or(close_target) {
            self.close_session(index);
            ui.ctx().request_repaint();
        }
        if !self.visible() {
            return;
        }

        ui.add_space(4.0);

        let request_focus = std::mem::take(&mut self.focus);
        let mut pane_close: Option<usize> = None;
        let mut pane_focus: Option<usize> = None;

        // Kalan panel alanının tamamını ebeveyn UI üzerinde ayırır; böylece boyutlandırılan panel asla geri küçülmez.
        let avail = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        if avail.width() < 20.0 || avail.height() < 20.0 {
            return;
        }
        let _ = ui.allocate_rect(avail, Sense::hover());

        if self.layout == SplitLayout::Single || self.sessions.len() < 2 {
            let active = self.active;
            let session = &mut self.sessions[active];
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("terminal-single-pane", session.id))
                    .max_rect(avail),
            );
            child.set_clip_rect(avail);
            let clicked = session.show_body(&mut child, request_focus, true, false, active + 1, &mut pane_close);
            if clicked {
                pane_focus = Some(active);
            }
        } else {
            // Yatay (yan yana) veya dikey (alt alta) bölünmüş çoklu terminal görünümü.
            let count = self.sessions.len();
            let gap = 6.0;
            let active_idx = self.active;
            for (index, session) in self.sessions.iter_mut().enumerate() {
                let pane_rect = match self.layout {
                    SplitLayout::Horizontal => {
                        let w = ((avail.width() - gap * (count - 1) as f32) / count as f32).max(80.0);
                        let left = avail.left() + index as f32 * (w + gap);
                        Rect::from_min_size(pos2(left, avail.top()), vec2(w, avail.height().max(40.0)))
                    }
                    SplitLayout::Vertical => {
                        let h = ((avail.height() - gap * (count - 1) as f32) / count as f32).max(60.0);
                        let top = avail.top() + index as f32 * (h + gap);
                        Rect::from_min_size(pos2(avail.left(), top), vec2(avail.width().max(80.0), h))
                    }
                    SplitLayout::Single => avail,
                };
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(("terminal-split-pane", session.id))
                        .max_rect(pane_rect),
                );
                child.set_clip_rect(pane_rect);
                let is_active = index == active_idx;
                let clicked = session.show_body(
                    &mut child,
                    request_focus && is_active,
                    is_active,
                    true,
                    index + 1,
                    &mut pane_close,
                );
                if clicked {
                    pane_focus = Some(index);
                }
            }
        }

        if let Some(index) = pane_focus
            && index != self.active
        {
            self.active = index;
            self.focus = true;
            ui.ctx().request_repaint();
        }
        if let Some(index) = pane_close {
            self.close_session(index);
            ui.ctx().request_repaint();
        }
    }
}

// Terminal sekme çubuğundaki tek bir sekme kapsülünü (tıklama, orta tık ve kapatma × ile) çizer.
fn terminal_tab_chip(
    ui: &mut Ui,
    id: u64,
    title: &str,
    folder: &Path,
    active: bool,
    dark: bool,
) -> (bool, bool) {
    let font = FontId::proportional(12.0);
    let text_w = ui
        .fonts(|fonts| fonts.layout_no_wrap(title.to_owned(), font.clone(), Color32::WHITE).size().x.ceil())
        .min(150.0);
    let chip_w = text_w + 32.0;
    let chip_h = 24.0;
    let (rect, response) = ui.allocate_exact_size(vec2(chip_w, chip_h), Sense::click());
    let close_rect = Rect::from_center_size(pos2(rect.right() - 12.0, rect.center().y), vec2(16.0, 16.0));
    let close_resp = ui.interact(close_rect, Id::new(("term-tab-close", id)), Sense::click());

    let hovered = response.hovered() || close_resp.hovered();
    let bg = if active {
        if dark {
            Color32::from_rgba_unmultiplied(96, 165, 250, 42)
        } else {
            Color32::from_rgba_unmultiplied(37, 99, 235, 30)
        }
    } else if hovered {
        crate::theme::gray(ui, 54, 232)
    } else {
        crate::theme::gray(ui, 38, 242)
    };
    let border = if active {
        if dark {
            Color32::from_rgba_unmultiplied(147, 197, 253, 120)
        } else {
            Color32::from_rgba_unmultiplied(37, 99, 235, 110)
        }
    } else {
        crate::theme::gray(ui, 58, 218)
    };
    let p = ui.painter();
    p.rect_filled(rect, 7, bg);
    p.rect_stroke(rect, 7, Stroke::new(1.0_f32, border), StrokeKind::Inside);

    let ink = if active {
        ui.visuals().text_color()
    } else {
        crate::theme::muted(ui)
    };
    let galley = egui::WidgetText::from(RichText::new(title).size(12.0)).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (chip_w - 28.0).max(16.0),
        egui::TextStyle::Body,
    );
    p.galley(pos2(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5), galley, ink);

    if close_resp.hovered() {
        p.circle_filled(close_rect.center(), 7.5, crate::theme::gray(ui, 76, 210));
    }
    let close_ink = if close_resp.hovered() {
        ui.visuals().text_color()
    } else {
        crate::theme::muted(ui)
    };
    p.text(close_rect.center(), Align2::CENTER_CENTER, "×", FontId::proportional(13.0), close_ink);

    let tip = folder.display().to_string();
    let _ = response.clone().on_hover_text(tip);
    let _ = close_resp.clone().on_hover_text(tr("close_terminal_tab"));

    let close_clicked = close_resp.clicked() || response.middle_clicked();
    let tab_clicked = response.clicked() && !close_clicked;
    (tab_clicked, close_clicked)
}

impl Session {
    fn show_body(
        &mut self,
        ui: &mut Ui,
        request_focus: bool,
        is_active: bool,
        show_split_header: bool,
        number: usize,
        close_target: &mut Option<usize>,
    ) -> bool {
        let mut clicked = false;
        let dark = ui.visuals().dark_mode;
        if show_split_header {
            // Bölünmüş görünümde her terminalin kendi ince mini başlığı, HTTPS düğmesi ve kapatma (×) düğmesi.
            ui.horizontal(|ui| {
                ui.set_height(22.0);
                let caption = format!("{} · {}", number, short_folder_name(&self.folder));
                let title_color = if is_active {
                    ui.visuals().text_color()
                } else {
                    crate::theme::muted(ui)
                };
                if ui
                    .add(egui::Label::new(RichText::new(&caption).small().strong().color(title_color)).truncate().sense(Sense::click()))
                    .on_hover_text(self.folder.display().to_string())
                    .clicked()
                {
                    clicked = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::icons::button(ui, crate::icons::Icon::Close, tr("close_terminal_tab"), None, true, false).clicked() {
                        *close_target = Some(number - 1);
                    }
                    self.https_toggle(ui);
                });
            });
            self.https_status_bar(ui);
            ui.add_space(2.0);
        }

        let rect = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        if rect.width() < 20.0 || rect.height() < 20.0 {
            return clicked;
        }
        let line_mode = self.state.lock().unwrap().line_input;
        let input_key = session_input_id(self.id);
        let focused = if line_mode {
            false
        } else {
            let input = ui.interact(rect, input_key, Sense::click());
            if input.clicked() {
                clicked = true;
                input.request_focus();
            } else if request_focus {
                input.request_focus();
            }
            input.has_focus()
        };

        ui.painter().rect_filled(rect, 6, crate::theme::gray(ui, 26, 249));
        if show_split_header {
            let border_color = if is_active || focused {
                if dark {
                    Color32::from_rgba_unmultiplied(125, 180, 250, 145)
                } else {
                    Color32::from_rgba_unmultiplied(37, 99, 235, 130)
                }
            } else {
                crate::theme::gray(ui, 52, 218)
            };
            ui.painter().rect_stroke(rect, 6, Stroke::new(1.0_f32, border_color), StrokeKind::Inside);
        }

        let font = FontId::monospace(13.0);
        let (width, height) = ui.fonts(|fonts| (fonts.glyph_width(&font, 'M'), fonts.row_height(&font).ceil()));
        let horizontal_padding = 16.0;
        let input_height = if line_mode { 28.0 } else { 0.0 };
        let vertical_padding = 12.0 + input_height;
        let size = (
            ((rect.width() - horizontal_padding - 10.0) / width)
                .floor()
                .clamp(10.0, 400.0) as i16,
            ((rect.height() - vertical_padding) / height)
                .floor()
                .clamp(3.0, 180.0) as i16,
        );
        if self.size != size {
            self.size = size;
            let _ = self.commands.send(Control::Resize(size.0, size.1));
        }

        egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let finished = {
                let state = self.state.lock().unwrap();
                let cursor = (!state.finished && focused).then(|| state.screen.cursor()).flatten();
                let columns = size.0 as usize;
                let rows: Vec<_> = (0..state.screen.len())
                    .flat_map(|line| {
                        let cursor_extent = cursor
                            .filter(|&(_, row)| row == line)
                            .map_or(0, |(column, _)| column + 1);
                        let count = state
                            .screen
                            .row(line)
                            .len()
                            .max(cursor_extent)
                            .max(1)
                            .div_ceil(columns);
                        (0..count).map(move |part| (line, part * columns))
                    })
                    .collect();
                let last = rows.len();
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt(("terminal-output", self.id))
                    .max_height((rect.height() - vertical_padding).max(height))
                    .auto_shrink([false, false])
                    .stick_to_bottom(true);
                if std::mem::take(&mut self.scroll_to_bottom) {
                    scroll = scroll.vertical_scroll_offset(f32::MAX);
                }
                scroll.show_rows(ui, height, last + usize::from(!state.message.is_empty()), |ui, range| {
                    for index in range {
                        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                        let painter = ui.painter().with_clip_rect(row.intersect(rect.shrink2(vec2(6.0, 0.0))));
                        if index == last {
                            painter.text(
                                row.left_top(),
                                Align2::LEFT_TOP,
                                &state.message,
                                font.clone(),
                                crate::theme::muted(ui),
                            );
                        } else {
                            let mut text = egui::text::LayoutJob::default();
                            let (line, offset) = rows[index];
                            let cells = state.screen.row(line);
                            let cells = &cells[offset.min(cells.len())..(offset + columns).min(cells.len())];
                            for group in cells.chunk_by(|left, right| left.style == right.style) {
                                let Style { fg, bg } = group[0].style;
                                let fg = if ui.visuals().dark_mode || bg != Color32::TRANSPARENT {
                                    fg
                                } else if fg == screen::INK {
                                    ui.visuals().text_color()
                                } else {
                                    fg.lerp_to_gamma(Color32::BLACK, 0.32)
                                };
                                let content: String = group.iter().map(|cell| cell.ch).collect();
                                text.append(
                                    &content,
                                    0.0,
                                    TextFormat {
                                        font_id: font.clone(),
                                        color: fg,
                                        background: bg,
                                        ..Default::default()
                                    },
                                );
                            }
                            let galley = ui.fonts(|fonts| fonts.layout_job(text));
                            painter.galley(row.left_top(), galley, screen::INK);
                            if let Some((column, cursor_line)) = cursor
                                && cursor_line == line
                                && (offset..offset + columns).contains(&column)
                            {
                                let x = row.left() + (column - offset) as f32 * width;
                                let at = pos2(x, row.top() + 2.0);
                                painter.rect_filled(
                                    Rect::from_min_size(at, vec2(1.2, height - 4.0)),
                                    0,
                                    ui.visuals().text_color(),
                                );
                            }
                        }
                    }
                });
                state.finished
            };
            if line_mode && !finished {
                ui.add_space(4.0);
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.line)
                        .id(input_key)
                        .font(font)
                        .desired_width(f32::INFINITY)
                        .hint_text(tr("powershell_command")),
                );
                if edit.gained_focus() {
                    clicked = true;
                }
                if request_focus {
                    edit.request_focus();
                }
                if edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                    let mut bytes = std::mem::take(&mut self.line).into_bytes();
                    bytes.push(b'\r');
                    let _ = self.commands.send(Control::Input(bytes));
                    edit.request_focus();
                    self.scroll_to_bottom = true;
                }
            }
        });
        clicked
    }

    // Yalnızca sabit genişlikli HTTPS sunucu başlat/durdur ikon düğmesini çizer.
    fn https_toggle(&mut self, ui: &mut Ui) {
        let status = self.https.as_ref().map(https::Server::status);
        let running = matches!(status, Some(https::Status::Starting | https::Status::Ready(_)));
        let (icon, label) = if running {
            (crate::icons::Icon::Close, tr("stop_local_server"))
        } else {
            (
                crate::icons::Icon::Server,
                tr("start_a_local_https_server_in_the_terminal_s_current_folder"),
            )
        };
        if crate::icons::toggle(ui, icon, label, true, running, 15.0).clicked() {
            self.https = None;
            self.https_error = None;
            if !running {
                match https::Server::start(&self.folder, ui.ctx()) {
                    Ok(server) => self.https = Some(server),
                    Err(error) => self.https_error = Some(error.to_string()),
                }
            }
            ui.ctx().request_repaint();
        }
    }

    // HTTPS sunucusu aktifse veya hata varsa localhost bağlantısını başlıkla çakışmadan ince bir satırda gösterir.
    fn https_status_bar(&self, ui: &mut Ui) {
        let status = self.https.as_ref().map(https::Server::status);
        if status.is_none() && self.https_error.is_none() {
            return;
        }
        ui.horizontal(|ui| {
            ui.set_height(20.0);
            match status {
                Some(https::Status::Starting) => {
                    ui.spinner();
                }
                Some(https::Status::Ready(port)) => {
                    let url = format!("https://localhost:{port}");
                    ui.hyperlink_to(&url, &url)
                        .on_hover_text(tr("accessible_from_this_computer_only_the_certificate_is_self_signed"));
                }
                Some(https::Status::Failed(ref error)) => {
                    ui.add(egui::Label::new(RichText::new(error).small().color(ui.visuals().error_fg_color)).truncate())
                        .on_hover_text(error);
                }
                None => {
                    if let Some(error) = &self.https_error {
                        ui.add(egui::Label::new(RichText::new(error).small().color(ui.visuals().error_fg_color)).truncate())
                            .on_hover_text(error);
                    }
                }
            }
        });
    }
}

fn write_key(bytes: &mut Vec<u8>, key: Key, modifiers: egui::Modifiers, application_cursor: bool) {
    let arrow = match key {
        Key::ArrowUp => Some(b'A'),
        Key::ArrowDown => Some(b'B'),
        Key::ArrowRight => Some(b'C'),
        Key::ArrowLeft => Some(b'D'),
        Key::Home => Some(b'H'),
        Key::End => Some(b'F'),
        _ => None,
    };
    if let Some(arrow) = arrow {
        let flags = 1 + u8::from(modifiers.shift) + 2 * u8::from(modifiers.alt) + 4 * u8::from(modifiers.ctrl);
        if flags > 1 {
            bytes.extend_from_slice(&[27, b'[', b'1', b';', b'0' + flags, arrow]);
        } else {
            bytes.extend_from_slice(&[27, if application_cursor { b'O' } else { b'[' }, arrow]);
        }
        return;
    }
    if modifiers.ctrl && !modifiers.alt {
        let letter = key.name().as_bytes();
        if let [letter @ b'A'..=b'Z'] = letter {
            bytes.push(letter - b'A' + 1);
            return;
        }
    }
    let sequence: &[u8] = match key {
        Key::Enter => b"\r",
        Key::Backspace if modifiers.ctrl => b"\x17",
        Key::Backspace => b"\x7f",
        Key::Tab if modifiers.shift => b"\x1b[Z",
        Key::Tab => b"\t",
        Key::Escape => b"\x1b",
        Key::Insert => b"\x1b[2~",
        Key::Delete => b"\x1b[3~",
        Key::PageUp => b"\x1b[5~",
        Key::PageDown => b"\x1b[6~",
        _ => return,
    };
    bytes.extend_from_slice(sequence);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_session(id: u64, folder: &str) -> (Session, mpsc::Receiver<Control>) {
        let (commands, input) = mpsc::channel();
        let session = Session {
            id,
            folder: PathBuf::from(folder),
            commands,
            size: (80, 14),
            state: Arc::new(Mutex::new(State::new(80, 14))),
            line: String::new(),
            https: None,
            https_error: None,
            scroll_to_bottom: false,
        };
        (session, input)
    }

    #[test]
    fn narrow_terminal_wraps_rows_written_before_a_resize() {
        let ctx = egui::Context::default();
        let mut pane = Pane::default();
        let (mut session, _input) = mock_session(1, "");
        session.size = (80, 6);
        let mut state = State::new(80, 6);
        let line = format!("{}-END", "x".repeat(68));
        state.screen.feed(line.as_bytes());
        session.state = Arc::new(Mutex::new(state));
        pane.sessions.push(session);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(240.0, 400.0))),
                ..Default::default()
            },
            |ctx| egui::CentralPanel::default().show(ctx, |ui| pane.show(ui)).inner,
        );
        let pieces: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().starts_with('x') || text.galley.text().ends_with("-END") => {
                    assert!(text.pos.x + text.galley.size().x < 240.0);
                    Some(text.galley.text())
                }
                _ => None,
            })
            .collect();
        assert!(pieces.len() > 1);
        assert_eq!(pieces.concat(), line);
    }

    #[test]
    fn focused_terminal_consumes_file_shortcuts() {
        let ctx = egui::Context::default();
        let mut pane = Pane::default();
        let (session, input) = mock_session(1, "");
        pane.sessions.push(session);
        pane.focus = true;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| pane.show(ui));
        });
        let events = vec![egui::Event::Key {
            key: Key::F,
            pressed: true,
            physical_key: None,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        }];
        let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
            assert!(pane.handle_input(ctx));
            assert!(!ctx.input(|input| input.key_pressed(Key::F)));
        });
        assert!(input.try_iter().any(|command| matches!(command, Control::Input(bytes) if bytes == [6])));
    }

    #[test]
    fn multiple_terminal_tabs_support_split_layouts_and_individual_closing() {
        let ctx = egui::Context::default();
        let mut pane = Pane::default();
        let (s1, _r1) = mock_session(1, r"C:\Alpha");
        let (s2, _r2) = mock_session(2, r"C:\Beta");
        let (s3, _r3) = mock_session(3, r"C:\Gamma");
        pane.sessions.push(s1);
        pane.sessions.push(s2);
        pane.sessions.push(s3);
        pane.active = 1;
        pane.layout = SplitLayout::Horizontal;

        // Yatay ve dikey bölünmüş görünümlerin panik olmadan çizildiğini doğrular.
        for layout in [SplitLayout::Horizontal, SplitLayout::Vertical] {
            pane.layout = layout;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 420.0))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| pane.show(ui));
                },
            );
        }

        // Ortadaki sekme kapatıldığında kalanlar korunur ve aktif indeks geçerli kalır.
        pane.close_session(1);
        assert_eq!(pane.sessions.len(), 2);
        assert_eq!(pane.sessions[0].id, 1);
        assert_eq!(pane.sessions[1].id, 3);
        assert_eq!(pane.active, 1);

        // Tek terminal kalınca bölünmüş görünüm otomatik tekli görünüme döner.
        pane.close_session(0);
        assert_eq!(pane.sessions.len(), 1);
        assert_eq!(pane.active, 0);
        assert_eq!(pane.layout, SplitLayout::Single);
    }
}
