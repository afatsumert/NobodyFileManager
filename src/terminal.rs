use crate::i18n::{text as tr};
mod https;
mod pty;
mod screen;

use eframe::egui::{self, Color32, FontId, Id, Key, RichText, Sense, TextFormat, Ui, pos2, vec2};
use pty::{Control, State};
use screen::Style;
use std::{io, path::PathBuf, sync::{Arc, Mutex, mpsc}, thread};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Dock {
    #[default]
    Bottom,
    Right,
}

struct Session {
    folder: PathBuf,
    state: Arc<Mutex<State>>,
    commands: mpsc::Sender<Control>,
    size: (i16, i16),
    line: String,
    https: Option<https::Server>,
    https_error: Option<String>,
}

#[derive(Default)]
pub struct Pane {
    sessions: Vec<Session>,
    active: usize,
    pub dock: Dock,
    focus: bool,
    scroll_to_bottom: bool,
}

fn input_id() -> Id { Id::new("embedded-terminal-input") }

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
        self.sessions.push(Session {
            folder, state, commands, size, line: String::new(), https: None, https_error: None,
        });
        self.active = self.sessions.len() - 1;
        self.focus = true;
        self.scroll_to_bottom = true;
        Ok(())
    }

    pub fn visible(&self) -> bool { !self.sessions.is_empty() }

    pub fn handle_input(&mut self, ctx: &egui::Context) -> bool {
        let Some(session) = self.sessions.get(self.active) else { return false };
        if !ctx.memory(|memory| memory.has_focus(input_id())) { return false; }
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
                        if bracketed_paste { bytes.extend_from_slice(b"\x1b[200~"); }
                        bytes.extend_from_slice(text.as_bytes());
                        if bracketed_paste { bytes.extend_from_slice(b"\x1b[201~"); }
                    }
                    egui::Event::Key { key, pressed, modifiers, .. } => {
                        let duplicate = modifiers.ctrl && match key { Key::C => copy, Key::V => paste, Key::X => cut, _ => false };
                        if *pressed && !duplicate { write_key(&mut bytes, *key, *modifiers, application_cursor); }
                    }
                    _ => return true,
                }
                false
            });
        });
        if !bytes.is_empty() {
            let _ = session.commands.send(Control::Input(bytes));
            self.scroll_to_bottom = true;
        }
        true
    }

    pub fn show(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("terminal")).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::icons::button(ui, crate::icons::Icon::Close, tr("close_terminal"), None, true, false).clicked() {
                    self.sessions.remove(self.active);
                    self.active = self.active.min(self.sessions.len().saturating_sub(1));
                    self.focus = self.visible();
                    ui.ctx().request_repaint();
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
            });
        });
        if !self.visible() { return; }
        let active = self.active;
        let folder = &self.sessions[active].folder;
        let caption = format!("PowerShell · {}", folder.display());
        if self.sessions.len() > 1 {
            egui::ComboBox::from_id_salt("terminal-sessions").selected_text(&caption).truncate().show_ui(ui, |ui| {
                for (index, session) in self.sessions.iter().enumerate() {
                    let caption = format!("{} · {}", index + 1, session.folder.display());
                    ui.selectable_value(&mut self.active, index, caption);
                }
            });
        } else {
            ui.add(egui::Label::new(RichText::new(&caption).small().color(crate::theme::muted(ui))).truncate())
                .on_hover_text(caption);
        }
        self.focus |= active != self.active;
        ui.add_space(3.0);
        let session = &mut self.sessions[self.active];
        session.https_bar(ui);
        let rect = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        let line_mode = session.state.lock().unwrap().line_input;
        let focus = std::mem::take(&mut self.focus);
        let focused = if line_mode { false } else {
            let input = ui.interact(rect, input_id(), Sense::click());
            if input.clicked() || focus { input.request_focus(); }
            input.has_focus()
        };
        ui.painter().rect_filled(rect, 6, crate::theme::gray(ui, 26, 249));
        let font = FontId::monospace(13.0);
        let (width, height) = ui.fonts(|fonts| (fonts.glyph_width(&font, 'M'), fonts.row_height(&font).ceil()));
        let horizontal_padding = 16.0;
        let input_height = if line_mode { 28.0 } else { 0.0 };
        let vertical_padding = 12.0 + input_height;
        let size = (((rect.width() - horizontal_padding - 10.0) / width).floor().clamp(10.0, 400.0) as i16,
            ((rect.height() - vertical_padding) / height).floor().clamp(3.0, 180.0) as i16);
        if session.size != size {
            session.size = size;
            let _ = session.commands.send(Control::Resize(size.0, size.1));
        }

        egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let finished = {
                let state = session.state.lock().unwrap();
                let cursor = (!state.finished && focused).then(|| state.screen.cursor()).flatten();
                let columns = size.0 as usize;
                let rows: Vec<_> = (0..state.screen.len()).flat_map(|line| {
                    let cursor_extent = cursor.filter(|&(_, row)| row == line).map_or(0, |(column, _)| column + 1);
                    let count = state.screen.row(line).len().max(cursor_extent).max(1).div_ceil(columns);
                    (0..count).map(move |part| (line, part * columns))
                }).collect();
                let last = rows.len();
                let mut scroll = egui::ScrollArea::vertical().id_salt(("terminal-output", &session.folder, self.active))
                    .max_height((rect.height() - vertical_padding).max(height))
                    .auto_shrink([false, false]).stick_to_bottom(true);
                if std::mem::take(&mut self.scroll_to_bottom) { scroll = scroll.vertical_scroll_offset(f32::MAX); }
                scroll.show_rows(ui, height, last + usize::from(!state.message.is_empty()), |ui, range| {
                    for index in range {
                        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                        let painter = ui.painter().with_clip_rect(row.intersect(rect.shrink2(vec2(6.0, 0.0))));
                        if index == last {
                            painter.text(row.left_top(), egui::Align2::LEFT_TOP, &state.message, font.clone(), crate::theme::muted(ui));
                        } else {
                            let mut text = egui::text::LayoutJob::default();
                            let (line, offset) = rows[index];
                            let cells = state.screen.row(line);
                            let cells = &cells[offset.min(cells.len())..(offset + columns).min(cells.len())];
                            for group in cells.chunk_by(|left, right| left.style == right.style) {
                                let Style { fg, bg } = group[0].style;
                                let fg = if ui.visuals().dark_mode || bg != Color32::TRANSPARENT { fg }
                                    else if fg == screen::INK { ui.visuals().text_color() }
                                    else { fg.lerp_to_gamma(Color32::BLACK, 0.32) };
                                let content: String = group.iter().map(|cell| cell.ch).collect();
                                text.append(&content, 0.0, TextFormat { font_id: font.clone(), color: fg, background: bg, ..Default::default() });
                            }
                            let galley = ui.fonts(|fonts| fonts.layout_job(text));
                            painter.galley(row.left_top(), galley, screen::INK);
                            if let Some((column, cursor_line)) = cursor
                                && cursor_line == line && (offset..offset + columns).contains(&column)
                            {
                                let x = row.left() + (column - offset) as f32 * width;
                                let at = pos2(x, row.top() + 2.0);
                                painter.rect_filled(egui::Rect::from_min_size(at, vec2(1.2, height - 4.0)), 0, ui.visuals().text_color());
                            }
                        }
                    }
                });
                state.finished
            };
            if line_mode && !finished {
                ui.add_space(4.0);
                let edit = ui.add(egui::TextEdit::singleline(&mut session.line).id(input_id())
                    .font(font).desired_width(f32::INFINITY).hint_text(tr("powershell_command")));
                if focus { edit.request_focus(); }
                if edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                    let mut bytes = std::mem::take(&mut session.line).into_bytes();
                    bytes.push(b'\r');
                    let _ = session.commands.send(Control::Input(bytes));
                    edit.request_focus();
                    self.scroll_to_bottom = true;
                }
            }
        });
    }
}

impl Session {
    fn https_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let status = self.https.as_ref().map(https::Server::status);
            let running = matches!(status, Some(https::Status::Starting | https::Status::Ready(_)));
            let label = if running { tr("stop_https") } else { tr("python_https") };
            let (accent, fill) = if ui.visuals().dark_mode {
                (Color32::from_rgb(184, 218, 232), Color32::from_rgb(44, 62, 69))
            } else {
                (Color32::from_rgb(28, 75, 99), Color32::from_rgb(217, 234, 242))
            };
            let action = egui::Button::new(RichText::new(label).color(accent).strong())
                .fill(fill).stroke(egui::Stroke::NONE);
            if ui.add(action).on_hover_text(if running { tr("stop_local_server") }
                else { tr("start_a_local_https_server_in_the_terminal_s_current_folder") }).clicked()
            {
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
            match status {
                Some(https::Status::Starting) => { ui.spinner(); }
                Some(https::Status::Ready(port)) => {
                    let url = format!("https://localhost:{port}");
                    ui.hyperlink_to(&url, &url).on_hover_text(tr("accessible_from_this_computer_only_the_certificate_is_self_signed"));
                }
                Some(https::Status::Failed(ref error)) => {
                    ui.add(egui::Label::new(RichText::new(error).color(ui.visuals().error_fg_color)).truncate()).on_hover_text(error);
                }
                None => {
                    if let Some(error) = &self.https_error {
                        ui.add(egui::Label::new(RichText::new(error).color(ui.visuals().error_fg_color)).truncate()).on_hover_text(error);
                    }
                }
            }
        });
        ui.add_space(3.0);
    }
}

fn write_key(bytes: &mut Vec<u8>, key: Key, modifiers: egui::Modifiers, application_cursor: bool) {
    let arrow = match key {
        Key::ArrowUp => Some(b'A'), Key::ArrowDown => Some(b'B'),
        Key::ArrowRight => Some(b'C'), Key::ArrowLeft => Some(b'D'),
        Key::Home => Some(b'H'), Key::End => Some(b'F'), _ => None,
    };
    if let Some(arrow) = arrow {
        let flags = 1 + u8::from(modifiers.shift) + 2 * u8::from(modifiers.alt) + 4 * u8::from(modifiers.ctrl);
        if flags > 1 { bytes.extend_from_slice(&[27, b'[', b'1', b';', b'0' + flags, arrow]); }
        else { bytes.extend_from_slice(&[27, if application_cursor { b'O' } else { b'[' }, arrow]); }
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

    #[test]
    fn narrow_terminal_wraps_rows_written_before_a_resize() {
        let ctx = egui::Context::default();
        let mut pane = Pane::default();
        let (commands, _input) = mpsc::channel();
        let mut state = State::new(80, 6);
        let line = format!("{}-END", "x".repeat(68));
        state.screen.feed(line.as_bytes());
        pane.sessions.push(Session {
            folder: PathBuf::new(), commands, size: (80, 6), state: Arc::new(Mutex::new(state)),
            line: String::new(), https: None, https_error: None,
        });
        let output = ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(240.0, 400.0))),
            ..Default::default()
        }, |ctx| egui::CentralPanel::default().show(ctx, |ui| pane.show(ui)).inner);
        let pieces: Vec<_> = output.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text().starts_with('x') || text.galley.text().ends_with("-END") => {
                assert!(text.pos.x + text.galley.size().x < 240.0);
                Some(text.galley.text())
            }
            _ => None,
        }).collect();
        assert!(pieces.len() > 1);
        assert_eq!(pieces.concat(), line);
    }

    #[test]
    fn focused_terminal_consumes_file_shortcuts() {
        let ctx = egui::Context::default();
        let mut pane = Pane::default();
        let (commands, input) = mpsc::channel();
        pane.sessions.push(Session {
            folder: PathBuf::new(), commands, size: (80, 14),
            state: Arc::new(Mutex::new(State::new(80, 14))), line: String::new(),
            https: None, https_error: None,
        });
        pane.focus = true;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| pane.show(ui));
        });
        let events = vec![egui::Event::Key {
            key: Key::F, pressed: true, physical_key: None, repeat: false, modifiers: egui::Modifiers::CTRL,
        }];
        let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
            assert!(pane.handle_input(ctx));
            assert!(!ctx.input(|input| input.key_pressed(Key::F)));
        });
        assert!(input.try_iter().any(|command| matches!(command, Control::Input(bytes) if bytes == [6])));
    }
}
