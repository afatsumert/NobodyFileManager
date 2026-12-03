use crate::{browser::Entry, file_ops::{self, Job}};
use eframe::egui::{
    Align, FontId, Id, Key, Layout, Modifiers, Rect, TextEdit, Ui, UiBuilder,
    text::{CCursor, CCursorRange},
};
use std::{ffi::OsStr, path::PathBuf};

pub struct InlineRename {
    pub index: usize,
    path: PathBuf,
    text: String,
    suffix: Option<String>,
    selection_end: usize,
    pub needs_focus: bool,
    pub scroll_offset: Option<f32>,
}

pub enum RenameResult {
    Editing,
    Cancel,
    Invalid(String),
    Submit(Job),
}

impl InlineRename {
    pub fn new(index: usize, entry: &Entry, show_extensions: bool) -> Self {
        let extension = (!entry.is_dir).then(|| entry.path.extension()).flatten();
        let suffix = if !show_extensions {
            extension.and_then(OsStr::to_str).map(|extension| format!(".{extension}"))
        } else {
            None
        };
        let text = entry.display_name(show_extensions || suffix.is_none()).to_owned();
        let selected = if extension.is_some() {
            entry.path.file_stem().and_then(OsStr::to_str).unwrap_or(&text)
        } else {
            &text
        };
        let selection_end = selected.chars().count();
        Self {
            index, path: entry.path.clone(), text, suffix, selection_end,
            needs_focus: true, scroll_offset: None,
        }
    }

    fn full_name(&self) -> String {
        let mut name = self.text.clone();
        if let Some(suffix) = &self.suffix {
            name.push_str(suffix);
        }
        name
    }

    pub fn show(&mut self, ui: &mut Ui, rect: Rect, id: Id, font: FontId) -> RenameResult {
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)));
        let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        if escape {
            return RenameResult::Cancel;
        }
        let enter = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
        let mut edit = TextEdit::singleline(&mut self.text)
            .id(id).font(font).desired_width((rect.width() - 8.0).max(1.0))
            .min_size(rect.size()).vertical_align(Align::Center)
            .return_key(None).show(&mut child);
        if std::mem::take(&mut self.needs_focus) {
            edit.response.request_focus();
            edit.state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0), CCursor::new(self.selection_end),
            )));
            edit.state.store(ui.ctx(), id);
            ui.ctx().request_repaint();
        } else if enter {
            let name = self.full_name();
            let validation = if self.text.is_empty() {
                file_ops::validate_name(&self.text)
            } else {
                file_ops::validate_name(&name)
            };
            if let Err(error) = validation {
                edit.response.request_focus();
                return RenameResult::Invalid(error.to_string());
            }
            if self.path.file_name() == Some(OsStr::new(&name)) {
                return RenameResult::Cancel;
            }
            return RenameResult::Submit(Job::Rename { path: self.path.clone(), name });
        } else if edit.response.lost_focus()
            || (ui.input(|input| input.pointer.any_pressed()) && !edit.response.contains_pointer())
        {
            return RenameResult::Cancel;
        }
        RenameResult::Editing
    }
}
