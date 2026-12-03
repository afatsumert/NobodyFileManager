use eframe::egui::{
    Align2, Button, Color32, FontId, Id, Painter, Pos2, Rect, Response, Sense,
    TextStyle, TextWrapMode, TextureHandle, Ui, WidgetInfo, WidgetText, WidgetType, pos2, vec2,
};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Icon {
    Back,
    Forward,
    Up,
    Down,
    Refresh,
    Add,
    Close,
    Bookmark,
    BookmarkSaved,
    Settings,
    SidebarClose,
    SidebarOpen,
    DockBottom,
    DockRight,
    Home,
    Drive,
    Server,
    Open,
    Tab,
    Palette,
    Cut,
    Copy,
    Link,
    Paste,
    Rename,
    Delete,
    Info,
    Folder,
    File,
    All,
    Search,
    Grid,
    FileText,
    Sheet,
    Picture,
    Film,
    Music,
    Archive,
    Code,
    Presentation,
    List,
    Details,
    Sort,
    Sun,
    Moon,
    ChevronDown,
    ChevronRight,
    SplitHorizontal,
    SplitVertical,
    NewWindow,
}

pub fn button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    shortcut: Option<&str>,
    enabled: bool,
    show_label: bool,
) -> Response {
    icon_button(ui, icon, label, shortcut, enabled, show_label, false)
}

pub fn navigation(
    ui: &mut Ui, icon: Icon, title: Option<&str>, tooltip: &str, width: f32, active: bool,
) -> Response {
    navigation_row(ui, icon, title, tooltip, width, active, None, Sense::click())
}

pub fn navigation_draggable(
    ui: &mut Ui, icon: Icon, title: Option<&str>, tooltip: &str, width: f32, active: bool,
) -> Response {
    navigation_row(ui, icon, title, tooltip, width, active, None, Sense::click_and_drag())
}

pub fn bookmark(ui: &mut Ui, name: &str, compact: bool, tooltip: &str, width: f32, active: bool) -> Response {
    let initial = name.chars().find(|ch| ch.is_alphanumeric()).map(|ch| match ch {
        'i' => 'İ',
        _ => ch.to_uppercase().next().unwrap_or(ch),
    });
    navigation_row(ui, Icon::Bookmark, (!compact).then_some(name), tooltip, width, active, initial, Sense::click_and_drag())
}

fn navigation_row(
    ui: &mut Ui, icon: Icon, title: Option<&str>, tooltip: &str, width: f32, active: bool, initial: Option<char>, sense: Sense,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 29.0), sense);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title.unwrap_or(tooltip)));
    let painter = ui.painter_at(rect);
    let center = title.map_or(rect.center(), |_| pos2(rect.left() + 14.0, rect.center().y));
    if response.hovered() || active || response.has_focus() {
        let fill = if active { crate::theme::gray(ui, 62, 215) } else { crate::theme::gray(ui, 53, 224) };
        painter.rect_filled(rect.shrink(1.0), 8, fill);
    }
    let color = glyph_color(&response, active);
    if let Some(initial) = initial {
        paint(&painter, center, icon, 26.0, color);
        painter.text(center - vec2(0.0, 2.0), Align2::CENTER_CENTER, initial, FontId::proportional(13.0), color);
    } else {
        paint(&painter, center, icon, 17.0, color);
    }
    if let Some(title) = title {
        let galley = WidgetText::from(title).into_galley(
            ui, Some(TextWrapMode::Truncate), (width - 34.0).max(1.0), TextStyle::Button,
        );
        let point = pos2(rect.left() + 30.0, rect.center().y - galley.size().y * 0.5);
        painter.galley(point, galley, color);
    }
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

pub fn menu_item(
    ui: &mut Ui, icon: Icon, label: &str, shortcut: &str, enabled: bool,
) -> Response {
    menu_item_with_sense(ui, icon, label, shortcut, enabled, Sense::click())
}

pub fn menu_item_draggable(
    ui: &mut Ui, icon: Icon, label: &str, shortcut: &str, enabled: bool,
) -> Response {
    menu_item_with_sense(ui, icon, label, shortcut, enabled, Sense::click_and_drag())
}

fn menu_item_with_sense(
    ui: &mut Ui, icon: Icon, label: &str, shortcut: &str, enabled: bool, sense: Sense,
) -> Response {
    ui.add_enabled_ui(enabled, |ui| {
        let width = ui.available_width().clamp(1.0, 248.0);
        let (rect, response) = ui.allocate_exact_size(vec2(width, 27.0), sense);
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
        let painter = ui.painter_at(rect);
        let center = pos2(rect.left() + 13.0, rect.center().y);
        let danger = matches!(icon, Icon::Delete);
        let dark = ui.visuals().dark_mode;
        let color = if !enabled { crate::theme::gray(ui, 131, 98) }
            else if danger && dark { Color32::from_rgb(255, 192, 199) }
            else if danger { Color32::from_rgb(122, 23, 41) }
            else { crate::theme::gray(ui, 248, 24) };
        if response.hovered() || response.has_focus() {
            let color = if danger && dark { Color32::from_rgb(63, 42, 43) }
                else if danger { Color32::from_rgb(250, 226, 230) } else { crate::theme::gray(ui, 52, 224) };
            painter.rect_filled(rect.shrink(1.0), 6, color);
        }
        paint(&painter, center, icon, 16.0, color);
        painter.text(pos2(rect.left() + 30.0, rect.center().y), Align2::LEFT_CENTER,
            label, FontId::proportional(13.0), color);
        if !shortcut.is_empty() {
            let color = if enabled && dark { Color32::from_rgb(197, 219, 231) }
                else { crate::theme::gray(ui, 129, if enabled { 54 } else { 98 }) };
            painter.text(pos2(rect.right() - 8.0, rect.center().y), Align2::RIGHT_CENTER,
                shortcut, FontId::proportional(11.0), color);
        }
        response
    }).inner
}

fn icon_button(
    ui: &mut Ui, icon: Icon, label: &str, shortcut: Option<&str>, enabled: bool,
    show_label: bool, selected: bool,
) -> Response {
    let caption = if show_label { format!("     {label}") } else { String::new() };
    let response = ui.add_enabled(enabled, Button::new(caption).min_size(vec2(28.0, 27.0)).frame(false).selected(selected));
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    let mut center = response.rect.center();
    if show_label {
        center.x = response.rect.left() + 12.0;
    }
    let painter = ui.painter_at(response.rect);
    if enabled && (response.hovered() || response.has_focus()) {
        painter.rect_filled(response.rect.shrink(1.0), 6, crate::theme::gray(ui, 56, 220));
    }
    paint(&painter, center, icon, 17.0, glyph_color(&response, selected));
    match shortcut {
        Some(shortcut) => response.on_hover_text(format!("{label} ({shortcut})")),
        None => response.on_hover_text(label),
    }
}

fn glyph_color(response: &Response, active: bool) -> Color32 {
    let dark = response.ctx.style().visuals.dark_mode;
    Color32::from_gray(match (dark, response.enabled(), active || response.hovered()) {
        (true, false, _) => 78, (true, true, true) => 231, (true, true, false) => 165,
        (false, false, _) => 163, (false, true, true) => 43, (false, true, false) => 87,
    })
}

fn source(icon: Icon) -> &'static str {
    match icon {
        Icon::Back => include_str!("../assets/lucide/chevron-left.svg"),
        Icon::Forward => include_str!("../assets/lucide/chevron-right.svg"),
        Icon::Up => include_str!("../assets/lucide/arrow-up.svg"),
        Icon::Down => include_str!("../assets/lucide/download.svg"),
        Icon::Refresh => include_str!("../assets/lucide/rotate-cw.svg"),
        Icon::Add => include_str!("../assets/lucide/plus.svg"),
        Icon::Close => include_str!("../assets/lucide/x.svg"),
        Icon::Bookmark => include_str!("../assets/lucide/bookmark.svg"),
        Icon::BookmarkSaved => include_str!("../assets/lucide/bookmark-filled.svg"),
        Icon::Settings => include_str!("../assets/lucide/settings.svg"),
        Icon::SidebarClose => include_str!("../assets/lucide/panel-left-close.svg"),
        Icon::SidebarOpen => include_str!("../assets/lucide/panel-left-open.svg"),
        Icon::DockBottom => include_str!("../assets/lucide/panel-bottom.svg"),
        Icon::DockRight => include_str!("../assets/lucide/panel-right.svg"),
        Icon::Home => include_str!("../assets/lucide/house.svg"),
        Icon::Drive => include_str!("../assets/lucide/hard-drive.svg"),
        Icon::Server => include_str!("../assets/lucide/server.svg"),
        Icon::Open => include_str!("../assets/lucide/external-link.svg"),
        Icon::Tab => include_str!("../assets/lucide/square-plus.svg"),
        Icon::Palette => include_str!("../assets/lucide/palette.svg"),
        Icon::Cut => include_str!("../assets/lucide/scissors.svg"),
        Icon::Copy => include_str!("../assets/lucide/copy.svg"),
        Icon::Link => include_str!("../assets/lucide/link.svg"),
        Icon::Paste => include_str!("../assets/lucide/clipboard-paste.svg"),
        Icon::Rename => include_str!("../assets/lucide/pencil.svg"),
        Icon::Delete => include_str!("../assets/lucide/trash-2.svg"),
        Icon::Info => include_str!("../assets/lucide/info.svg"),
        Icon::Folder => include_str!("../assets/lucide/folder.svg"),
        Icon::File => include_str!("../assets/lucide/file.svg"),
        Icon::All => include_str!("../assets/lucide/list-checks.svg"),
        Icon::Search => include_str!("../assets/lucide/search.svg"),
        Icon::Grid => include_str!("../assets/lucide/layout-grid.svg"),
        Icon::FileText => include_str!("../assets/lucide/file-text.svg"),
        Icon::Sheet => include_str!("../assets/lucide/sheet.svg"),
        Icon::Picture => include_str!("../assets/lucide/image.svg"),
        Icon::Film => include_str!("../assets/lucide/film.svg"),
        Icon::Music => include_str!("../assets/lucide/music-2.svg"),
        Icon::Archive => include_str!("../assets/lucide/archive.svg"),
        Icon::Code => include_str!("../assets/lucide/code-xml.svg"),
        Icon::Presentation => include_str!("../assets/lucide/presentation.svg"),
        Icon::List => include_str!("../assets/lucide/list.svg"),
        Icon::Details => include_str!("../assets/lucide/table-2.svg"),
        Icon::Sort => include_str!("../assets/lucide/arrow-down-wide-narrow.svg"),
        Icon::Sun => include_str!("../assets/lucide/sun.svg"),
        Icon::Moon => include_str!("../assets/lucide/moon.svg"),
        Icon::ChevronDown => include_str!("../assets/lucide/chevron-down.svg"),
        Icon::ChevronRight => include_str!("../assets/lucide/chevron-right.svg"),
        Icon::SplitHorizontal => include_str!("../assets/lucide/columns-2.svg"),
        Icon::SplitVertical => include_str!("../assets/lucide/rows-2.svg"),
        Icon::NewWindow => include_str!("../assets/lucide/app-window.svg"),
    }
}

pub fn popup_button(
    ui: &mut Ui, id: &str, icon: Icon, label: &str, contents: impl FnOnce(&mut Ui),
) {
    let popup = ui.id().with(id);
    let response = button(ui, icon, label, None, true, false);
    crate::glass::popup(ui, popup, &response, eframe::egui::AboveOrBelow::Below,
        eframe::egui::PopupCloseBehavior::CloseOnClick, contents);
}

pub fn paint(painter: &Painter, center: Pos2, icon: Icon, size: f32, color: Color32) {
    let ctx = painter.ctx();
    let key = Id::new(("lucide-texture", icon));
    let cached = ctx.data(|data| data.get_temp::<TextureHandle>(key));
    let texture = cached.or_else(|| {
        let svg = source(icon).replace("currentColor", "#fff").replace("stroke-width=\"2\"", "stroke-width=\"1.55\"");
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).ok()?;
        let mut pixels = resvg::tiny_skia::Pixmap::new(72, 72)?;
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(3.0, 3.0), &mut pixels.as_mut());
        let image = eframe::egui::ColorImage::from_rgba_premultiplied([72, 72], pixels.data());
        let texture = ctx.load_texture(format!("lucide-{icon:?}"), image, eframe::egui::TextureOptions::LINEAR);
        ctx.data_mut(|data| data.insert_temp(key, texture.clone()));
        Some(texture)
    });
    if let Some(texture) = texture {
        painter.image(texture.id(), Rect::from_center_size(center, vec2(size, size)),
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), color);
    }
}
