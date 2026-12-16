use crate::{browser::{Location, is_drive_path}, i18n::text as tr, icons::{self, Icon}};
use eframe::egui::{
    self, Button, Id, Key, Modifiers, Sense, TextEdit, TextStyle, Ui,
    text::{CCursor, CCursorRange},
    vec2,
};
use std::{path::{Path, PathBuf}, time::Duration};

#[derive(Default)]
pub struct AddressBar {
    segments: Vec<Segment>,
    segment_rects: Vec<(PathBuf, egui::Rect)>,
    edit: Option<String>,
    focus_edit: bool,
    pending_click: Option<(usize, f64)>,
}

struct Segment {
    label: String,
    target: Location,
}

impl Segment {
    fn label(&self) -> &str {
        match &self.target {
            Location::Computer => tr("this_pc"),
            Location::Folder(_) => &self.label,
        }
    }

    fn tooltip(&self) -> String {
        match &self.target {
            Location::Computer => self.label().into(),
            Location::Folder(path) => path.display().to_string(),
        }
    }
}

impl AddressBar {
    pub fn is_editing(&self) -> bool {
        self.edit.is_some()
    }

    pub fn set_path(&mut self, path: &Path) {
        self.segments = segments(path);
        self.pending_click = None;
    }

    pub fn is_computer(&self) -> bool {
        matches!(self.segments.last().map(|segment| &segment.target), Some(Location::Computer))
    }

    pub fn set_computer(&mut self) {
        self.segments = vec![computer_segment()];
        self.segment_rects.clear();
        self.pending_click = None;
    }

    pub fn cancel(&mut self) {
        self.edit = None;
        self.pending_click = None;
        self.focus_edit = false;
    }

    pub fn hovered_drop_target(&self, pointer: egui::Pos2) -> Option<(PathBuf, egui::Rect)> {
        self.segment_rects
            .iter()
            .find(|(_, rect)| rect.contains(pointer))
            .map(|(path, rect)| (path.clone(), *rect))
    }

    pub fn show(&mut self, ui: &mut Ui, tab_id: u64, loading: Option<&Path>) -> Option<Location> {
        if ui.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::L)) {
            self.begin_edit(loading);
        }
        if self.edit.is_some() {
            self.segment_rects.clear();
            return self.show_editor(ui, tab_id).map(Location::Folder);
        }

        self.segment_rects.clear();
        let width = ui.available_width();
        let mut double_click = false;
        let mut clicked = None;
        let mut menu_path = None;
        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .corner_radius(5)
            .inner_margin(egui::Margin::symmetric(4, 2))
            .show(ui, |ui| {
                ui.set_width((width - 8.0).max(1.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let first = self.first_visible_segment(ui);
                    if first > 0 {
                        let id = ui.make_persistent_id("breadcrumb-overflow");
                        let overflow = ui.button("…").on_hover_text(tr("show_parent_folders"));
                        crate::glass::popup(ui, id, &overflow, egui::AboveOrBelow::Below,
                            egui::PopupCloseBehavior::CloseOnClick, |ui| {
                            for segment in &self.segments[..first] {
                                if ui.button(segment.label()).on_hover_text(segment.tooltip())
                                    .clicked()
                                {
                                    menu_path = Some(segment.target.clone());
                                    ui.close_menu();
                                }
                            }
                        });
                    }

                    for (index, segment) in self.segments.iter().enumerate().skip(first) {
                        if index > 0 {
                            ui.weak("›");
                        }
                        let current = index + 1 == self.segments.len();
                        let label = egui::RichText::new(segment.label());
                        let label = if current { label.strong() } else { label };
                        let response = ui.add_sized(
                            [segment_width(ui, segment), 24.0],
                            Button::new(label).frame(false).truncate(),
                        ).on_hover_text(segment.tooltip());
                        if let Location::Folder(path) = &segment.target {
                            self.segment_rects.push((path.clone(), response.rect));
                        }
                        double_click |= response.double_clicked();
                        if response.clicked() && !current {
                            clicked = Some(index);
                        }
                    }

                    if self.segments.is_empty() {
                        ui.weak(tr("folder_path"));
                    }
                    let (_, empty) = ui.allocate_exact_size(
                        vec2(ui.available_width().max(16.0), 24.0),
                        Sense::click(),
                    );
                    double_click |= empty.on_hover_text(tr("edit_path_double_click_or_ctrl_l"))
                        .double_clicked();
                });
            });

        if double_click {
            self.begin_edit(loading);
            ui.ctx().request_repaint();
            return None;
        }
        if menu_path.is_some() {
            self.pending_click = None;
            return menu_path;
        }

        let (now, held) = ui.input(|input| (input.time, input.pointer.primary_down()));
        if let Some(index) = clicked {
            // A second click must be able to open the editor before the first click navigates.
            let delay = ui.ctx().options(|options| options.input_options.max_double_click_delay);
            self.pending_click = Some((index, now + delay));
        }
        if let Some((index, deadline)) = self.pending_click {
            if now < deadline {
                ui.ctx().request_repaint_after(Duration::from_secs_f64(deadline - now));
            } else if !held {
                self.pending_click = None;
                return Some(self.segments[index].target.clone());
            }
        }
        None
    }

    fn first_visible_segment(&self, ui: &Ui) -> usize {
        let available = ui.available_width() - 24.0;
        let mut used = 0.0;
        for (index, segment) in self.segments.iter().enumerate().rev() {
            used += segment_width(ui, segment) + if index > 0 { 16.0 } else { 0.0 };
            let menu_width = if index > 0 { 30.0 } else { 0.0 };
            if index + 1 < self.segments.len() && used + menu_width > available {
                return index + 1;
            }
        }
        0
    }

    fn begin_edit(&mut self, loading: Option<&Path>) {
        self.pending_click = None;
        self.edit.get_or_insert_with(|| {
            self.segments.last().and_then(|segment| match &segment.target {
                Location::Folder(path) => Some(path.as_path()),
                Location::Computer => None,
            })
                .or(loading).map(|path| path.display().to_string()).unwrap_or_default()
        });
        self.focus_edit = true;
    }

    fn show_editor(&mut self, ui: &mut Ui, tab_id: u64) -> Option<PathBuf> {
        if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            self.cancel();
            ui.ctx().request_repaint();
            return None;
        }
        let text = self.edit.as_mut()?;
        let id = Id::new(("address-editor", tab_id));
        let width = (ui.available_width() - 28.0 - ui.spacing().item_spacing.x).max(1.0);
        let mut output = TextEdit::singleline(text).id(id).desired_width(width).min_size(vec2(width, 26.0))
            .hint_text(tr("folder_path")).show(ui);
        let go = icons::button(ui, Icon::Go, tr("go"), Some("Enter"), true, false);
        if std::mem::take(&mut self.focus_edit) {
            output.response.request_focus();
            output.state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0), CCursor::new(text.chars().count()),
            )));
            output.state.store(ui.ctx(), id);
            return None;
        }

        let enter = output.response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        if go.clicked() || enter {
            let input = self.edit.take().unwrap_or_default();
            let address = input.trim().trim_matches('"');
            ui.ctx().request_repaint();
            return (!address.is_empty()).then(|| PathBuf::from(address));
        }
        let go_pressed = go.contains_pointer() && ui.input(|input| input.pointer.primary_down());
        if !output.response.has_focus() && !go.has_focus() && !go_pressed {
            self.cancel();
            ui.ctx().request_repaint();
        }
        None
    }
}

fn segment_width(ui: &Ui, segment: &Segment) -> f32 {
    let font = TextStyle::Button.resolve(ui.style());
    let width = ui.fonts(|fonts| {
        fonts.layout_no_wrap(segment.label().into(), font, ui.visuals().text_color()).size().x
    });
    (width + 12.0).clamp(30.0, 160.0)
}

fn segments(path: &Path) -> Vec<Segment> {
    let mut segments: Vec<_> = path.ancestors().take_while(|ancestor| ancestor.is_absolute())
        .map(|ancestor| Segment {
            label: super::folder_name(ancestor),
            target: Location::Folder(ancestor.to_path_buf()),
        }).collect();
    segments.reverse();
    if is_drive_path(path) {
        segments.insert(0, computer_segment());
    }
    segments
}

fn computer_segment() -> Segment {
    Segment { target: Location::Computer, label: String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breadcrumbs_keep_drive_and_share_roots() {
        for (path, expected) in [
            (r"C:\Projeler\Görseller", [r"C:\", r"C:\Projeler", r"C:\Projeler\Görseller"]),
            (r"\\sunucu\paylasim\Proje\Görseller", [
                r"\\sunucu\paylasim\", r"\\sunucu\paylasim\Proje", r"\\sunucu\paylasim\Proje\Görseller",
            ]),
        ] {
            let segments = segments(Path::new(path));
            assert_eq!(matches!(segments[0].target, Location::Computer), is_drive_path(Path::new(path)));
            let paths: Vec<_> = segments.into_iter().filter_map(|segment| match segment.target {
                Location::Computer => None,
                Location::Folder(path) => Some(path),
            }).collect();
            assert_eq!(paths, expected.map(PathBuf::from));
        }
    }

    #[test]
    fn parent_click_navigates_and_double_click_edits_the_original_path() {
        let ctx = egui::Context::default();
        let path = r"C:\Projeler\Görseller";
        let mut bar = AddressBar::default();
        bar.set_path(Path::new(path));
        let root_button = egui::pos2(26.0, 22.0);

        let mut frame = |time, click: Option<bool>| {
            let events = click.map_or_else(Vec::new, |pressed| vec![
                egui::Event::PointerMoved(root_button),
                egui::Event::PointerButton {
                    pos: root_button, button: egui::PointerButton::Primary,
                    pressed, modifiers: Modifiers::NONE,
                },
            ]);
            let mut destination = None;
            let _ = ctx.run(egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 100.0))),
                events,
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| destination = bar.show(ui, 0, None));
                });
            });
            destination
        };

        frame(0.0, None);
        frame(1.0, Some(true));
        assert_eq!(frame(1.05, Some(false)), None);
        assert_eq!(frame(1.5, None), Some(Location::Computer));

        frame(2.0, Some(true));
        assert_eq!(frame(2.05, Some(false)), None);
        frame(2.1, Some(true));
        assert_eq!(frame(2.15, Some(false)), None);
        assert_eq!(frame(2.6, None), None);
        assert_eq!(bar.edit.as_deref(), Some(path));
    }
}
