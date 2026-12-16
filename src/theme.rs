use crate::i18n::{text as tr};
use crate::icons::{self, Icon};
use eframe::egui::{self, Color32, Context, Theme, Ui, Visuals};

pub struct Surfaces {
    pub window: Color32,
    pub tabs: Color32,
    pub toolbar: Color32,
    pub sidebar: Color32,
    pub files: Color32,
    pub footer: Color32,
}

pub fn surfaces(light: bool) -> Surfaces {
    if light {
        Surfaces {
            window: Color32::from_gray(240), tabs: Color32::from_gray(230),
            toolbar: Color32::from_gray(241), sidebar: Color32::from_gray(235),
            files: Color32::from_gray(251), footer: Color32::from_gray(233),
        }
    } else {
        Surfaces {
            window: Color32::from_gray(47), tabs: Color32::from_gray(40),
            toolbar: Color32::from_gray(52), sidebar: Color32::from_gray(49),
            files: Color32::from_gray(35), footer: Color32::from_gray(43),
        }
    }
}

pub fn apply(ctx: &Context, light: bool) {
    let (theme, mut visuals) = if light { (Theme::Light, Visuals::light()) }
        else { (Theme::Dark, Visuals::dark()) };
    visuals.panel_fill = surfaces(light).window;
    visuals.extreme_bg_color = Color32::from_gray(if light { 253 } else { 35 });
    if light {
        visuals.selection.bg_fill = Color32::from_rgb(210, 226, 242);
        visuals.selection.stroke.color = Color32::from_rgb(35, 67, 95);
    } else {
        visuals.selection.bg_fill = Color32::from_gray(67);
    }
    for (widget, strong, weak) in [
        (&mut visuals.widgets.inactive, if light { 230 } else { 47 }, if light { 237 } else { 47 }),
        (&mut visuals.widgets.hovered, if light { 217 } else { 62 }, if light { 221 } else { 60 }),
        (&mut visuals.widgets.active, if light { 205 } else { 73 }, if light { 211 } else { 68 }),
    ] {
        widget.bg_fill = Color32::from_gray(strong);
        widget.weak_bg_fill = Color32::from_gray(weak);
    }
    crate::glass::menu_visuals(&mut visuals);
    ctx.set_visuals_of(theme, visuals);
    ctx.set_theme(theme);
    ctx.request_repaint();
}

pub fn gray(ui: &Ui, dark: u8, light: u8) -> Color32 {
    Color32::from_gray(if ui.visuals().dark_mode { dark } else { light })
}

pub fn muted(ui: &Ui) -> Color32 { gray(ui, 169, 93) }

pub fn accent(dark: bool) -> Color32 {
    if dark { Color32::from_rgb(74, 138, 198) } else { Color32::from_rgb(42, 108, 174) }
}

// Tema değiştirme anahtarını düğmenin kendi içindeki Güneş/Ay ikonu ile çizer.
pub fn theme_toggle(ui: &mut Ui, light_theme: &mut bool) {
    let tip = if *light_theme { tr("switch_to_dark_theme") } else { tr("switch_to_light_theme") };
    let (track, mut response) = ui.allocate_exact_size(egui::vec2(48.0, 24.0), egui::Sense::click());
    if response.clicked() {
        *light_theme = !*light_theme;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *light_theme, tip)
    });

    let progress = ui.ctx().animate_bool_with_time(response.id, *light_theme, 0.16);
    let dark_track = Color32::from_rgb(46, 54, 70);
    let light_track = Color32::from_rgb(86, 149, 204);
    let fill = dark_track.lerp_to_gamma(light_track, progress);
    ui.painter().rect_filled(track, 12.0, fill);
    ui.painter().rect_stroke(
        track,
        12.0,
        egui::Stroke::new(1.0_f32, Color32::from_white_alpha(if ui.visuals().dark_mode { 28 } else { 45 })),
        egui::StrokeKind::Inside,
    );

    // Kayan yuvarlak başlık ve içinde aktif tema ikonu.
    let center = egui::pos2(
        egui::lerp(track.left() + 12.0..=track.right() - 12.0, progress),
        track.center().y,
    );
    let radius = if response.hovered() || response.has_focus() { 9.5 } else { 9.0 };
    ui.painter().circle_filled(center, radius, Color32::WHITE);

    let (active_icon, icon_color) = if *light_theme {
        (Icon::Sun, Color32::from_rgb(218, 134, 18))
    } else {
        (Icon::Moon, Color32::from_rgb(42, 63, 108))
    };
    icons::paint(ui.painter(), center, active_icon, 12.5, icon_color);

    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_switch_applies_both_palettes() {
        let ctx = Context::default();
        for light in [false, true, false] {
            apply(&ctx, light);
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                let style = ctx.style();
                assert_eq!(style.visuals.dark_mode, !light);
                assert_eq!(style.visuals.panel_fill, surfaces(light).window);
            });
        }
    }
}
