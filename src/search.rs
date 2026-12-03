use crate::i18n::{text as tr};
use crate::{theme, icons::{self, Icon}};
use eframe::egui::{
    self, Align, Color32, Id, Key, Modifiers, Sense, Stroke, TextEdit, Ui, vec2,
    text::{CCursor, CCursorRange},
};

pub fn field(ui: &mut Ui, id: Id, text: &mut String, width: f32, allow_shortcut: bool) -> bool {
    let find = allow_shortcut && ui.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::F));
    let focused = ui.memory(|memory| memory.has_focus(id));
    let previously_focused = ui.memory(|memory| memory.had_focus_last_frame(id));
    let escape = (focused || previously_focused)
        && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
    let mut changed = escape && !text.is_empty();
    if changed {
        text.clear();
    } else if escape {
        ui.memory_mut(|memory| memory.surrender_focus(id));
    }
    let active = focused || find;
    let dark = ui.visuals().dark_mode;
    let fill = if active { theme::gray(ui, 42, 255) } else { theme::gray(ui, 37, 250) };
    let border = if active && dark { Color32::from_rgb(122, 151, 168) }
        else if active { Color32::from_rgb(75, 123, 161) } else { theme::gray(ui, 68, 204) };
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(7)
        .inner_margin(egui::Margin::symmetric(8, 1))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (area, search) = ui.allocate_exact_size(vec2(17.0, 24.0), Sense::click());
                let search = search.on_hover_text(tr("search_this_folder_ctrl_f"));
                let ink = if (active || search.hovered()) && dark { Color32::from_rgb(181, 209, 223) }
                    else if active || search.hovered() { Color32::from_rgb(43, 94, 128) } else { theme::muted(ui) };
                icons::paint(ui.painter(), area.center(), Icon::Search, 16.0, ink);

                let text_width = (width - 18.0 - 17.0 - 22.0 - 10.0).max(25.0);
                let mut edit = TextEdit::singleline(text)
                    .id(id).frame(false).margin(egui::Margin::ZERO)
                    .vertical_align(Align::Center)
                    .hint_text(egui::RichText::new(tr("search_this_folder")).color(theme::muted(ui)))
                    .desired_width(text_width).min_size(vec2(text_width, 24.0)).show(ui);
                changed |= edit.response.changed();

                if find {
                    edit.response.request_focus();
                    let end = CCursor::new(text.chars().count());
                    edit.state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), end)));
                    edit.state.store(ui.ctx(), id);
                } else if search.clicked() || (escape && changed) {
                    edit.response.request_focus();
                }

                if text.is_empty() {
                    ui.allocate_space(vec2(22.0, 24.0));
                } else {
                    let (area, clear) = ui.allocate_exact_size(vec2(22.0, 24.0), Sense::click());
                    clear.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("clear_search")));
                    if clear.hovered() || clear.has_focus() {
                        ui.painter().rect_filled(area.shrink(2.0), 5, theme::gray(ui, 68, 217));
                    }
                    icons::paint(ui.painter(), area.center(), Icon::Close, 14.0, theme::muted(ui));
                    if clear.on_hover_text(tr("clear_search")).clicked() {
                        text.clear();
                        edit.response.request_focus();
                        changed = true;
                    }
                }
            });
        });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_can_focus_replace_and_clear_the_query() {
        let ctx = egui::Context::default();
        let id = Id::new("test-filter");
        let mut query = "Eski".to_owned();
        let mut frame = |events| {
            let mut changed = false;
            let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| changed = field(ui, id, &mut query, 220.0, true));
            });
            (changed, query.clone())
        };
        let key = |key, modifiers| egui::Event::Key {
            key, modifiers, physical_key: None, pressed: true, repeat: false,
        };
        frame(Vec::new());
        frame(vec![key(Key::F, Modifiers::CTRL)]);
        assert!(ctx.memory(|memory| memory.has_focus(id)));
        assert_eq!(frame(vec![egui::Event::Text("Yeni".into())]), (true, "Yeni".into()));
        assert_eq!(frame(vec![key(Key::Escape, Modifiers::NONE)]), (true, String::new()));
        assert!(ctx.memory(|memory| memory.has_focus(id)));
    }
}
