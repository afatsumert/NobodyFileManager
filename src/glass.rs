use eframe::egui::{
    self, Align, Align2, Area, Button, Color32, CornerRadius, Frame, Id, Layout, Order, Rect,
    Response, RichText, Sense, Shape, Stroke, Ui, menu::MenuRoot, pos2, vec2,
};

const MENU_RADIUS: u8 = 11;
const CONTEXT_MENU_PASS_KEY: &str = "glass-context-menu-pass";

// Geçerli geçişte bir bağlam menüsünün açık olduğunu işaretler; böylece WebView2 menüyü kırpmaz.
fn mark_context_menu_open(ctx: &egui::Context) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|data| data.insert_temp(Id::new(CONTEXT_MENU_PASS_KEY), pass));
}

// Geçerli geçişte glass::context_menu ile açılmış bir sağ tık menüsü olup olmadığını döndürür.
pub fn is_context_menu_open(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|data| data.get_temp::<u64>(Id::new(CONTEXT_MENU_PASS_KEY))) == Some(pass)
}

pub fn menu_visuals(visuals: &mut egui::Visuals) {
    visuals.window_fill = Color32::from_gray(if visuals.dark_mode { 50 } else { 248 });
    visuals.window_stroke = Stroke::NONE;
    visuals.menu_corner_radius = CornerRadius::same(MENU_RADIUS);
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 8], blur: 20, spread: 0,
        color: Color32::from_black_alpha(if visuals.dark_mode { 133 } else { 65 }),
    };
}

fn clear_outer_frame(visuals: &mut egui::Visuals) {
    // Cam zemin bulanıklaştırmasının gölge veya dış çerçeveden etkilenmemesi için tüm temalarda temizlenir.
    visuals.window_fill = Color32::TRANSPARENT;
    visuals.window_stroke = Stroke::NONE;
    visuals.popup_shadow = egui::epaint::Shadow::NONE;
}

pub fn context_menu(response: &Response, contents: impl FnOnce(&mut Ui)) {
    if !response.secondary_clicked() && !response.context_menu_opened() {
        return;
    }
    // Yerleşik bağlam menüsü dış çerçevesini bağlam stilinden alır.
    let original = response.ctx.style();
    response.ctx.style_mut(context_menu_style);
    response.context_menu(|ui| menu(ui, contents));
    response.ctx.set_style(original);
    // Kilit çakışmasını önlemek için bağlam menüsü işareti menü kapanışı dışında yazılır.
    if response.context_menu_opened() {
        mark_context_menu_open(&response.ctx);
    }
}

fn context_menu_style(style: &mut egui::Style) {
    clear_outer_frame(&mut style.visuals);
    // The backdrop samples the framebuffer, including a shadow painted by this frame.
    style.visuals.popup_shadow = egui::epaint::Shadow::NONE;
}

#[derive(Default)]
pub struct ContextPopup {
    root: Option<MenuRoot>,
    submenu: Submenus,
}

impl ContextPopup {
    pub fn is_open(&self) -> bool { self.root.is_some() }

    pub fn close(&mut self) {
        self.root = None;
        self.submenu.active = None;
    }

    pub fn show(&mut self, response: &Response, contents: impl FnOnce(&mut Ui, &mut Submenus) -> bool) {
        let ctx = &response.ctx;
        if response.secondary_clicked() && let Some(position) = response.interact_pointer_pos() {
            self.close();
            let global = ctx.layer_transform_to_global(response.layer_id).map_or(position, |map| map * position);
            self.root = Some(MenuRoot::new(global, response.id));
        }
        let Some(root) = &self.root else { return };
        let parent = root.menu_state.read().rect;
        let outside = ctx.input(|input| input.pointer.any_pressed() && input.pointer.interact_pos().is_some_and(|point| {
            !parent.contains(point) && !self.submenu.active.is_some_and(|menu| menu.rect.contains(point))
        }));
        if outside || root.id != response.id {
            self.close();
            return;
        }
        self.submenu.parent = parent;
        if let Some(active) = self.submenu.active
            && ctx.input(|input| input.pointer.hover_pos().is_some_and(|point| {
                parent.contains(point) && !active.trigger.contains(point) && !active.rect.contains(point)
                    && (input.pointer.is_still() || !active.rect.intersects_ray(point, input.pointer.direction().normalized()))
            }))
        {
            self.submenu.active = None;
        }
        let original = ctx.style();
        ctx.style_mut(context_menu_style);
        let (status, _) = root.show(response, |ui| menu(ui, |ui| {
            if contents(ui, &mut self.submenu) { ui.close_menu(); }
        }));
        ctx.set_style(original);
        if status.is_close() {
            self.close();
        }
    }
}

#[derive(Clone, Copy)]
struct OpenSubmenu {
    id: Id,
    trigger: Rect,
    rect: Rect,
}

pub struct Submenus {
    parent: Rect,
    active: Option<OpenSubmenu>,
}

impl Default for Submenus {
    fn default() -> Self { Self { parent: Rect::NOTHING, active: None } }
}

impl Submenus {
    pub fn button(&mut self, ui: &mut Ui, icon: crate::icons::Icon, label: &str, enabled: bool,
        width: f32, contents: impl FnOnce(&mut Ui),
    ) {
        let id = ui.make_persistent_id(("side-submenu", label));
        let screen = ui.ctx().screen_rect();
        let margin = ui.spacing().menu_margin;
        let gap = ui.spacing().menu_spacing.max(0.0);
        let left_space = self.parent.left() - screen.left() - gap;
        let right_space = screen.right() - self.parent.right() - gap;
        let open_left = right_space < width + margin.sum().x && left_space > right_space;
        let arrow = if open_left { "‹" } else { "›" };
        let trigger = crate::icons::menu_item(ui, icon, label, arrow, enabled);
        if enabled && (trigger.hovered() || trigger.clicked()) {
            let rect = self.active.filter(|menu| menu.id == id).map_or(Rect::NOTHING, |menu| menu.rect);
            self.active = Some(OpenSubmenu { id, trigger: trigger.rect, rect });
        }
        let Some(active) = self.active.as_mut().filter(|menu| menu.id == id && enabled) else { return };
        let (x, pivot, space) = if open_left { (self.parent.left() - gap, Align2::RIGHT_TOP, left_space) }
            else { (self.parent.right() + gap, Align2::LEFT_TOP, right_space) };
        let width = width.min((space - margin.sum().x).max(128.0));
        let area = Area::new(id).kind(egui::UiKind::Menu).order(Order::Foreground).sense(Sense::hover())
            .pivot(pivot).fixed_pos(pos2(x, trigger.rect.top() - margin.topf())).default_width(width + margin.sum().x);
        ui.ctx().set_sublayer(ui.layer_id(), area.layer());
        active.rect = area.show(ui.ctx(), |ui| {
            ui.set_style(ui.ctx().style());
            Frame::new().inner_margin(margin).show(ui, |ui| {
                ui.set_width(width);
                ui.with_layout(Layout::top_down_justified(Align::Min), |ui| menu(ui, contents));
            });
        }).response.rect;
        active.trigger = trigger.rect;
    }
}

pub fn popup(
    ui: &mut Ui, id: Id, button: &Response, position: egui::AboveOrBelow,
    close: egui::PopupCloseBehavior, contents: impl FnOnce(&mut Ui),
) {
    if button.clicked() {
        ui.memory_mut(|memory| memory.toggle_popup(id));
    }
    if !ui.memory(|memory| memory.is_popup_open(id)) {
        return;
    }
    let original_ui = ui.style().clone();
    let original_ctx = ui.ctx().style();
    clear_outer_frame(ui.visuals_mut());
    ui.ctx().style_mut(|style| clear_outer_frame(&mut style.visuals));
    egui::popup_above_or_below_widget(ui, id, button, position, close, |ui| menu(ui, contents));
    ui.ctx().set_style(original_ctx);
    ui.set_style(original_ui);
}

pub fn menu(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let slot = ui.painter().add(Shape::Noop);
    ui.spacing_mut().item_spacing.y = 2.0;
    let text = crate::theme::gray(ui, 248, 24);
    ui.visuals_mut().override_text_color = Some(text);
    contents(ui);
    let margin = ui.spacing().menu_margin;
    let bounds = Rect::from_min_max(
        ui.min_rect().min - vec2(margin.leftf(), margin.topf()),
        ui.min_rect().max + vec2(margin.rightf(), margin.bottomf()),
    );
    ui.painter().set(slot, glass_surface(ui.ctx(), bounds, MENU_RADIUS, ui.visuals().dark_mode));
}

const MODAL_RADIUS: u8 = 14;

fn glass_surface(ctx: &egui::Context, bounds: Rect, radius: u8, dark: bool) -> Shape {
    if let Some(blur) = crate::backdrop::Backdrop::shape(ctx, bounds, radius, !dark) {
        blur
    } else {
        let tint = if dark {
            Color32::from_rgba_unmultiplied(34, 34, 36, 158)
        } else {
            Color32::from_rgba_unmultiplied(190, 203, 216, 80)
        };
        Shape::rect_filled(bounds, radius, tint)
    }
}

pub fn modal<R>(
    ctx: &egui::Context,
    id: Id,
    width: f32,
    contents: impl FnOnce(&mut Ui) -> R,
) -> (R, bool) {
    let dark = ctx.style().visuals.dark_mode;
    let backdrop = if dark {
        Color32::from_black_alpha(72)
    } else {
        Color32::from_black_alpha(28)
    };
    let result = egui::Modal::new(id)
        .backdrop_color(backdrop)
        .frame(Frame::NONE.inner_margin(egui::Margin::same(18)))
        .show(ctx, |ui| {
            let slot = ui.painter().add(Shape::Noop);
            ui.set_width(width);
            ui.visuals_mut().override_text_color = Some(crate::theme::gray(ui, 248, 24));
            let inner = contents(ui);
            let bounds = ui.min_rect().expand(18.0);
            ui.painter().set(slot, glass_surface(ctx, bounds, MODAL_RADIUS, dark));
            inner
        });
    let should_close = result.should_close();
    (result.inner, should_close)
}

pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let dark = ui.visuals().dark_mode;
    let fill = if dark {
        Color32::from_rgb(74, 138, 198)
    } else {
        Color32::from_rgb(42, 108, 174)
    };
    accent_button(ui, label, enabled, fill)
}

pub fn danger_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let dark = ui.visuals().dark_mode;
    let fill = if dark {
        Color32::from_rgb(212, 60, 72)
    } else {
        Color32::from_rgb(214, 46, 62)
    };
    accent_button(ui, label, enabled, fill)
}

fn accent_button(ui: &mut Ui, label: &str, enabled: bool, fill: Color32) -> Response {
    let text = RichText::new(label).color(if enabled {
        Color32::WHITE
    } else {
        Color32::from_white_alpha(130)
    });
    let fill = if enabled {
        fill
    } else {
        Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 100)
    };
    ui.add_enabled(
        enabled,
        Button::new(text)
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(7)
            .min_size(vec2(84.0, 30.0)),
    )
}

pub fn secondary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let dark = ui.visuals().dark_mode;
    let fill = if dark {
        Color32::from_rgba_unmultiplied(62, 66, 72, 210)
    } else {
        Color32::from_rgba_unmultiplied(230, 234, 240, 220)
    };
    let border = Stroke::new(
        1.0_f32,
        if dark {
            Color32::from_white_alpha(26)
        } else {
            Color32::from_black_alpha(28)
        },
    );
    ui.add_enabled(
        enabled,
        Button::new(label)
            .fill(fill)
            .stroke(border)
            .corner_radius(7)
            .min_size(vec2(80.0, 30.0)),
    )
}

pub fn segment_button(ui: &mut Ui, label: &str, selected: bool, width: f32) -> Response {
    let dark = ui.visuals().dark_mode;
    let (fill, text_color, border) = if selected {
        let accent = if dark {
            Color32::from_rgb(74, 138, 198)
        } else {
            Color32::from_rgb(42, 108, 174)
        };
        (accent, Color32::WHITE, Stroke::NONE)
    } else {
        let bg = if dark {
            Color32::from_rgba_unmultiplied(56, 60, 66, 185)
        } else {
            Color32::from_rgba_unmultiplied(234, 238, 243, 210)
        };
        let border = Stroke::new(
            1.0_f32,
            if dark {
                Color32::from_white_alpha(20)
            } else {
                Color32::from_black_alpha(22)
            },
        );
        (bg, crate::theme::gray(ui, 230, 32), border)
    };
    ui.add_sized(
        [width, 28.0],
        Button::new(RichText::new(label).color(text_color))
            .fill(fill)
            .stroke(border)
            .corner_radius(7),
    )
}

// Uygulama ve görev çubuğu ikonu olarak cam klasör SVG tasarımını 128x128 RGBA piksellere dönüştürür.
pub fn application_icon() -> egui::IconData {
    const SIZE: u32 = 128;
    if let Some(rgba) = render_app_icon_rgba(SIZE) {
        return egui::IconData { rgba, width: SIZE, height: SIZE };
    }
    fallback_application_icon()
}

fn render_app_icon_rgba(size: u32) -> Option<Vec<u8>> {
    let tree = resvg::usvg::Tree::from_str(
        include_str!("../assets/app-icon.svg"),
        &resvg::usvg::Options::default(),
    )
    .ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
    let svg_size = tree.size();
    let transform = resvg::tiny_skia::Transform::from_scale(
        size as f32 / svg_size.width(),
        size as f32 / svg_size.height(),
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for chunk in pixmap.data().chunks_exact(4) {
        let [pr, pg, pb, a] = [chunk[0], chunk[1], chunk[2], chunk[3]];
        if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            rgba.extend_from_slice(&[pr, pg, pb, 255]);
        } else {
            let alpha = u16::from(a);
            let restore = |c: u8| ((u16::from(c) * 255 + alpha / 2) / alpha).min(255) as u8;
            rgba.extend_from_slice(&[restore(pr), restore(pg), restore(pb), a]);
        }
    }
    Some(rgba)
}

fn fallback_application_icon() -> egui::IconData {
    const SIZE: u32 = 64;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for _ in 0..(SIZE * SIZE) {
        rgba.extend_from_slice(&[70, 124, 181, 255]);
    }
    egui::IconData { rgba, width: SIZE, height: SIZE }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn application_icon_renders_non_transparent_folder_pixels() {
        let icon = application_icon();
        assert_eq!((icon.width, icon.height), (128, 128));
        assert_eq!(icon.rgba.len(), 128 * 128 * 4);
        let center_offset = ((64 * 128) + 64) * 4;
        let [r, _, b, a] = [
            icon.rgba[center_offset],
            icon.rgba[center_offset + 1],
            icon.rgba[center_offset + 2],
            icon.rgba[center_offset + 3],
        ];
        assert!(a > 200);
        assert!(b > r);
    }

    #[test]
    fn glass_context_menu_reports_open_state_for_webview_hiding() {
        let ctx = egui::Context::default();
        let run = |time: f64, events: Vec<egui::Event>| {
            let mut pos = egui::Pos2::ZERO;
            let mut open = false;
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 300.0))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let resp = ui.button("Yer imi");
                        pos = resp.rect.center();
                        context_menu(&resp, |ui| {
                            let _ = ui.button("Yeni sekmede aç");
                        });
                    });
                    open = is_context_menu_open(ctx);
                },
            );
            (open, pos)
        };

        let (open_initial, trigger_pos) = run(0.0, Vec::new());
        assert!(!open_initial);
        let _ = run(
            0.1,
            vec![
                egui::Event::PointerMoved(trigger_pos),
                egui::Event::PointerButton {
                    pos: trigger_pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert!(
            run(
                0.2,
                vec![
                    egui::Event::PointerMoved(trigger_pos),
                    egui::Event::PointerButton {
                        pos: trigger_pos,
                        button: egui::PointerButton::Secondary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            )
            .0
        );
        assert!(run(0.3, Vec::new()).0);
        let _ = run(
            0.4,
            vec![
                egui::Event::PointerMoved(pos2(360.0, 260.0)),
                egui::Event::PointerButton {
                    pos: pos2(360.0, 260.0),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert!(
            !run(
                0.5,
                vec![
                    egui::Event::PointerMoved(pos2(360.0, 260.0)),
                    egui::Event::PointerButton {
                        pos: pos2(360.0, 260.0),
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            )
            .0
        );
    }
}
