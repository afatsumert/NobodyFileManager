use crate::i18n::{text as tr};
use eframe::egui::{
    self, Color32, CursorIcon, Painter, Pos2, Rect, ResizeDirection, RichText, Sense, Stroke,
    StrokeKind, TextStyle, TextWrapMode, Ui, ViewportCommand, WidgetInfo, WidgetText, WidgetType,
    pos2, vec2,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::Path,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{BOOL, HWND, LPARAM, RECT},
    Graphics::{
        Dwm::{
            DWMNCRP_ENABLED, DWMWCP_DONOTROUND, DWMWCP_ROUND, DWMWA_BORDER_COLOR,
            DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE, DwmExtendFrameIntoClientArea,
            DwmSetWindowAttribute,
        },
        Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn},
    },
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{
        Controls::MARGINS,
        WindowsAndMessaging::{
            EnumThreadWindows, GetClassNameW, GetSystemMetrics, GetWindowRect, ICON_BIG,
            ICON_SMALL, IMAGE_ICON, IsIconic, IsWindowVisible, IsZoomed, LR_DEFAULTCOLOR,
            LoadImageW, SM_CXICON, SM_CXSMICON, SM_CXVIRTUALSCREEN, SM_CYICON, SM_CYSMICON,
            SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SendMessageW, WM_SETICON,
        },
    },
};

const TITLE_HEIGHT: f32 = 34.0;
const CONTROL_WIDTH: f32 = 38.0;
const CONTROL_MARGIN: f32 = 8.0;
const CORNER_RADIUS: f32 = 10.0;

#[derive(Clone, Copy)]
enum WindowControl {
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn control_colors(control: WindowControl, dark: bool) -> (Color32, Color32) {
    let idle = if dark {
        Color32::from_gray(172)
    } else {
        Color32::from_gray(96)
    };
    let accent = match control {
        WindowControl::Minimize => {
            if dark {
                Color32::from_rgb(245, 194, 82)
            } else {
                Color32::from_rgb(196, 132, 0)
            }
        }
        WindowControl::Maximize | WindowControl::Restore => {
            if dark {
                Color32::from_rgb(88, 206, 134)
            } else {
                Color32::from_rgb(26, 148, 82)
            }
        }
        WindowControl::Close => {
            if dark {
                Color32::from_rgb(248, 86, 98)
            } else {
                Color32::from_rgb(220, 38, 56)
            }
        }
    };
    (idle, accent)
}

fn draw_control_icon(painter: &Painter, center: Pos2, control: WindowControl, color: Color32) {
    match control {
        WindowControl::Minimize => {
            let stroke = Stroke::new(1.35_f32, color);
            painter.line_segment(
                [pos2(center.x - 4.5, center.y), pos2(center.x + 4.5, center.y)],
                stroke,
            );
        }
        WindowControl::Maximize => {
            let box_rect = Rect::from_center_size(center, vec2(9.0, 9.0));
            painter.rect_stroke(box_rect, 1.8, Stroke::new(1.3_f32, color), StrokeKind::Middle);
        }
        WindowControl::Restore => {
            let front = Rect::from_center_size(center + vec2(-1.1, 1.1), vec2(7.2, 7.2));
            painter.rect_stroke(front, 1.5, Stroke::new(1.25_f32, color), StrokeKind::Middle);
            let stroke = Stroke::new(1.25_f32, color);
            let back_top = front.top() - 2.3;
            let back_right = front.right() + 2.3;
            let back_left = front.left() + 2.0;
            let back_bottom = front.bottom() - 2.0;
            painter.line_segment([pos2(back_left, back_top), pos2(back_right, back_top)], stroke);
            painter.line_segment([pos2(back_right, back_top), pos2(back_right, back_bottom)], stroke);
        }
        WindowControl::Close => {
            let stroke = Stroke::new(1.4_f32, color);
            let half = 4.4;
            painter.line_segment(
                [pos2(center.x - half, center.y - half), pos2(center.x + half, center.y + half)],
                stroke,
            );
            painter.line_segment(
                [pos2(center.x + half, center.y - half), pos2(center.x - half, center.y + half)],
                stroke,
            );
        }
    }
}

pub fn title_bar(ctx: &egui::Context, caption: &str, fill: Color32) {
    // Her pencerenin başlık paneli ve düğme animasyonları kendi viewport kimliğine bağlı tutulur.
    let viewport = ctx.viewport_id();
    egui::TopBottomPanel::top(egui::Id::new(("native-title", viewport)))
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(fill))
        .show(ctx, |ui| title(ui, caption));
}

fn title(ui: &mut Ui, caption: &str) {
    let right = ui.max_rect().right().min(ui.clip_rect().right());
    let width = (right - ui.cursor().left()).max(0.0);
    let size = vec2(width, TITLE_HEIGHT);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let maximized = ui.input(|input| input.viewport().maximized.unwrap_or(false));
    let controls_left = area.right() - CONTROL_MARGIN - CONTROL_WIDTH * 3.0;
    let title_rect = Rect::from_min_max(area.left_top(), pos2(controls_left, area.bottom()));
    let viewport = ui.ctx().viewport_id();
    let drag = ui.interact(title_rect, ui.id().with(("window-title", viewport)), Sense::click_and_drag());
    let caption = WidgetText::from(RichText::new(caption).size(14.0).strong()).into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        (title_rect.width() - 32.0).max(1.0),
        TextStyle::Body,
    );
    let origin = pos2(title_rect.left() + 16.0, area.center().y - caption.size().y * 0.5);
    ui.painter_at(title_rect)
        .galley(origin, caption, crate::theme::gray(ui, 227, 43));
    if drag.double_clicked() {
        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if drag.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }

    let dark = ui.visuals().dark_mode;
    for (index, (label, control, command)) in [
        (tr("minimize"), WindowControl::Minimize, ViewportCommand::Minimized(true)),
        (
            if maximized { tr("restore") } else { tr("maximize") },
            if maximized { WindowControl::Restore } else { WindowControl::Maximize },
            ViewportCommand::Maximized(!maximized),
        ),
        (tr("close"), WindowControl::Close, ViewportCommand::Close),
    ]
    .into_iter()
    .enumerate()
    {
        let center = pos2(controls_left + (index as f32 + 0.5) * CONTROL_WIDTH, area.center().y);
        let rect = Rect::from_center_size(center, vec2(34.0, 26.0));
        let button = ui
            .interact(rect, ui.id().with(("window-button", viewport, index)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
        let hover = ui.ctx().animate_bool_with_time(
            button.id.with("chrome-hover"),
            button.hovered() || button.has_focus(),
            0.18,
        );
        let pressed = button.is_pointer_button_down_on();
        let (idle, accent) = control_colors(control, dark);
        let color = idle.lerp_to_gamma(accent, hover);
        let painter = ui.painter_at(rect);
        if hover > 0.01 {
            let max_alpha = if matches!(control, WindowControl::Close) { 38.0 } else { 26.0 };
            let alpha = (hover * max_alpha + if pressed { 16.0 } else { 0.0 })
                .round()
                .clamp(0.0, 255.0) as u8;
            let pill = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), alpha);
            painter.rect_filled(rect, 7, pill);
        }
        let press = if pressed { 0.8 } else { 0.0 };
        draw_control_icon(&painter, center + vec2(0.0, press), control, color);
        if button.on_hover_text(label).clicked() {
            ui.ctx().send_viewport_cmd(command);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowShape {
    Rectangular,
    Rounded { width: i32, height: i32, diameter: i32 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowFrameState {
    Dwm { maximized: bool, dark: bool },
    Gdi(WindowShape),
}

#[derive(Default)]
pub struct WindowCorners {
    applied: HashMap<isize, WindowFrameState>,
    cleared_gdi_for_dwm: HashSet<isize>,
    icon_applied: HashSet<isize>,
}

impl WindowCorners {
    // Ana pencere ve aynı UI iş parçacığındaki tüm görünür NFM pencerelerine yuvarlatılmış köşe uygular.
    pub fn update(&mut self, handle: isize, native_scale: f32, dark: bool) {
        if handle == 0 {
            return;
        }
        let windows = matching_thread_windows(handle);
        for &window_handle in &windows {
            self.update_window(window_handle, native_scale, dark);
        }
        // Kapanan ikincil pencerelerin önbellek kayıtlarını temizler.
        self.applied.retain(|window_handle, _| windows.contains(window_handle));
        self.cleared_gdi_for_dwm.retain(|window_handle| windows.contains(window_handle));
        self.icon_applied.retain(|window_handle| windows.contains(window_handle));
    }

    fn update_window(&mut self, handle: isize, native_scale: f32, dark: bool) {
        if handle == 0 {
            return;
        }
        let hwnd = handle as HWND;
        if self.icon_applied.insert(handle) {
            apply_window_icon(hwnd);
        }
        // HWND yerel pencereye aittir ve UI iş parçacığında kullanılır.
        if unsafe { IsIconic(hwnd) } != 0 {
            return;
        }
        let maximized = unsafe { IsZoomed(hwnd) } != 0;
        let dwm_state = WindowFrameState::Dwm { maximized, dark };
        if self.applied.get(&handle) == Some(&dwm_state) {
            return;
        }
        if apply_dwm_frame(hwnd, maximized, dark) {
            if self.cleared_gdi_for_dwm.insert(handle) {
                // Önceden atanmış GDI kırpma bölgesi varsa DWM gölgesini engellememesi için temizlenir.
                let _ = apply_shape(hwnd, WindowShape::Rectangular);
            }
            self.applied.insert(handle, dwm_state);
            return;
        }
        let shape = if maximized {
            WindowShape::Rectangular
        } else {
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
                return;
            }
            let width = rect.right - rect.left;
            let height = rect.bottom - rect.top;
            if width <= 0 || height <= 0 {
                return;
            }
            let diameter = (2.0 * CORNER_RADIUS * native_scale).round() as i32;
            let diameter = diameter.clamp(1, width.min(height));
            WindowShape::Rounded { width, height, diameter }
        };
        let gdi_state = WindowFrameState::Gdi(shape);
        if self.applied.get(&handle) == Some(&gdi_state) {
            return;
        }
        if apply_shape(hwnd, shape) {
            self.applied.insert(handle, gdi_state);
        }
    }
}

// Pencerenin Win32 sınıf adını UTF-16 olarak okur.
fn window_class_name(hwnd: HWND) -> Vec<u16> {
    let mut buffer = [0_u16; 128];
    let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if len <= 0 {
        return Vec::new();
    }
    buffer[..len as usize].to_vec()
}

// Ana pencereyle aynı Win32 sınıfına sahip görünür üst düzey uygulama pencerelerini toplar.
fn matching_thread_windows(primary: isize) -> Vec<isize> {
    struct Collector {
        class_name: Vec<u16>,
        handles: Vec<isize>,
    }

    unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let collector = unsafe { &mut *(lparam as *mut Collector) };
        if unsafe { IsWindowVisible(hwnd) } != 0
            && !collector.class_name.is_empty()
            && window_class_name(hwnd) == collector.class_name
        {
            let handle = hwnd as isize;
            if !collector.handles.contains(&handle) {
                collector.handles.push(handle);
            }
        }
        1
    }

    let mut collector = Collector {
        class_name: window_class_name(primary as HWND),
        handles: vec![primary],
    };
    unsafe {
        EnumThreadWindows(
            GetCurrentThreadId(),
            Some(collect_window),
            (&raw mut collector) as LPARAM,
        );
    }
    collector.handles
}

// Pencere çerçevesine hafif DWM gölgesi ve yuvarlatılmış köşe uygular.
fn apply_dwm_frame(hwnd: HWND, maximized: bool, dark: bool) -> bool {
    unsafe {
        let policy = DWMNCRP_ENABLED as i32;
        let policy_ok = DwmSetWindowAttribute(
            hwnd,
            DWMWA_NCRENDERING_POLICY as u32,
            (&raw const policy).cast(),
            std::mem::size_of::<i32>() as u32,
        ) == 0;
        let margins = if maximized {
            MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 0, cyBottomHeight: 0 }
        } else {
            MARGINS { cxLeftWidth: 1, cxRightWidth: 1, cyTopHeight: 1, cyBottomHeight: 1 }
        };
        let margins_ok = DwmExtendFrameIntoClientArea(hwnd, &raw const margins) == 0;
        let corner_pref = if maximized { DWMWCP_DONOTROUND } else { DWMWCP_ROUND } as i32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const corner_pref).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let border_color: u32 = if dark { 0x003C_3C3C } else { 0x00D0_D0D0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            (&raw const border_color).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        policy_ok && margins_ok
    }
}

// Yürütülebilir dosyadaki gömülü simge kaynağını pencerenin büyük ve küçük ikonuna uygular.
fn apply_window_icon(hwnd: HWND) {
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        if module.is_null() {
            return;
        }
        let resource_id = 1_usize as *const u16;
        let big_w = GetSystemMetrics(SM_CXICON).max(32);
        let big_h = GetSystemMetrics(SM_CYICON).max(32);
        let small_w = GetSystemMetrics(SM_CXSMICON).max(16);
        let small_h = GetSystemMetrics(SM_CYSMICON).max(16);
        let big = LoadImageW(module, resource_id, IMAGE_ICON, big_w, big_h, LR_DEFAULTCOLOR);
        if !big.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, big as isize);
        }
        let small = LoadImageW(module, resource_id, IMAGE_ICON, small_w, small_h, LR_DEFAULTCOLOR);
        if !small.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small as isize);
        }
    }
}

fn apply_shape(hwnd: HWND, shape: WindowShape) -> bool {
    unsafe {
        match shape {
            WindowShape::Rectangular => SetWindowRgn(hwnd, null_mut(), 1) != 0,
            WindowShape::Rounded { width, height, diameter } => {
                let region = CreateRoundRectRgn(0, 0, width, height, diameter, diameter);
                if region.is_null() {
                    return false;
                }
                if SetWindowRgn(hwnd, region, 1) == 0 {
                    // Windows yalnızca SetWindowRgn başarılı olduğunda sahipliği devralır.
                    DeleteObject(region);
                    return false;
                }
                true
            }
        }
    }
}

pub fn resize_border(ctx: &egui::Context) {
    use ResizeDirection::*;
    let hit = ctx.input(|input| {
        if input.viewport().maximized.unwrap_or(false) {
            return None;
        }
        let position = input.pointer.hover_pos()?;
        let rect = input.screen_rect();
        let (left, right) = (position.x < rect.left() + 4.0, position.x > rect.right() - 4.0);
        let (top, bottom) = (position.y < rect.top() + 4.0, position.y > rect.bottom() - 4.0);
        let edge = match (left, right, top, bottom) {
            (true, _, true, _) => (NorthWest, CursorIcon::ResizeNwSe),
            (_, true, true, _) => (NorthEast, CursorIcon::ResizeNeSw),
            (true, _, _, true) => (SouthWest, CursorIcon::ResizeNeSw),
            (_, true, _, true) => (SouthEast, CursorIcon::ResizeNwSe),
            (true, _, _, _) => (West, CursorIcon::ResizeHorizontal),
            (_, true, _, _) => (East, CursorIcon::ResizeHorizontal),
            (_, _, true, _) => (North, CursorIcon::ResizeVertical),
            (_, _, _, true) => (South, CursorIcon::ResizeVertical),
            _ => return None,
        };
        Some((edge, input.pointer.button_pressed(egui::PointerButton::Primary)))
    });
    if let Some(((edge, cursor), pressed)) = hit {
        ctx.set_cursor_icon(cursor);
        if pressed {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(edge));
        }
    }
}

fn default_scale() -> f32 {
    1.0
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPlacement {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default = "default_scale")]
    pub scale: f32,
}

impl WindowPlacement {
    pub fn read(directory: &Path) -> Option<Self> {
        let bytes = fs::read(directory.join("window.json")).ok()?;
        let state: Self = serde_json::from_slice(&bytes).ok()?;
        let valid = [state.x, state.y, state.width, state.height, state.scale]
            .into_iter()
            .all(f32::is_finite)
            && state.width >= 320.0
            && state.height >= 240.0
            && state.scale >= 0.5;
        valid.then_some(state)
    }

    pub fn save(&self, directory: &Path) -> io::Result<()> {
        fs::create_dir_all(directory)?;
        let temp = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(temp.as_file(), self)?;
        temp.as_file().sync_all()?;
        temp.persist(directory.join("window.json"))
            .map_err(|error| error.error)?;
        Ok(())
    }

    pub fn apply(&self, mut builder: egui::ViewportBuilder) -> egui::ViewportBuilder {
        let width = self.width.max(720.0);
        let height = self.height.max(440.0);
        builder = builder.with_inner_size([width, height]);
        if self.is_visible_on_screen() {
            builder = builder.with_position([self.x, self.y]);
        }
        if self.maximized {
            builder = builder.with_maximized(true);
        }
        builder
    }

    // İkinci pencereyi ilk pencerenin üstüne tam binmeyecek şekilde çapraz kaydırır.
    pub fn cascaded(&self, offset: f32) -> Self {
        let forward = Self {
            x: self.x + offset,
            y: self.y + offset,
            maximized: false,
            ..*self
        };
        if forward.is_visible_on_screen() {
            return forward;
        }
        let backward = Self {
            x: self.x - offset,
            y: self.y - offset,
            maximized: false,
            ..*self
        };
        if backward.is_visible_on_screen() {
            backward
        } else {
            Self {
                maximized: false,
                ..*self
            }
        }
    }

    fn is_visible_on_screen(&self) -> bool {
        let (vx, vy, vw, vh) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        if vw <= 0 || vh <= 0 {
            return true;
        }
        visible_in_virtual_screen(*self, vx, vy, vw, vh)
    }
}

fn visible_in_virtual_screen(state: WindowPlacement, vx: i32, vy: i32, vw: i32, vh: i32) -> bool {
    let win_left = state.x * state.scale;
    let win_top = state.y * state.scale;
    let win_right = win_left + state.width * state.scale;
    let win_bottom = win_top + state.height * state.scale;

    let scr_left = vx as f32;
    let scr_top = vy as f32;
    let scr_right = scr_left + vw as f32;
    let scr_bottom = scr_top + vh as f32;

    let overlap_w = (win_right.min(scr_right) - win_left.max(scr_left)).max(0.0);
    let overlap_h = (win_bottom.min(scr_bottom) - win_top.max(scr_top)).max(0.0);
    overlap_w >= 64.0 && overlap_h >= 36.0
}

pub struct WindowTracker {
    current: Option<WindowPlacement>,
    saved: Option<WindowPlacement>,
    dirty_since: Option<Instant>,
}

impl WindowTracker {
    pub fn new(initial: Option<WindowPlacement>) -> Self {
        Self {
            current: initial,
            saved: initial,
            dirty_since: None,
        }
    }

    pub fn observe(&mut self, ctx: &egui::Context, settings: Option<&Path>) {
        let (minimized, maximized, outer_rect, inner_rect, native_scale, close_requested) =
            ctx.input(|input| {
                let vp = input.viewport();
                (
                    vp.minimized.unwrap_or(false),
                    vp.maximized.unwrap_or(false),
                    vp.outer_rect,
                    vp.inner_rect,
                    vp.native_pixels_per_point,
                    vp.close_requested(),
                )
            });

        if minimized {
            return;
        }

        let scale = native_scale.unwrap_or(1.0).max(0.5);
        let next = if maximized {
            let base = self.current.unwrap_or(WindowPlacement {
                x: 80.0,
                y: 80.0,
                width: 1080.0,
                height: 690.0,
                maximized: true,
                scale,
            });
            Some(WindowPlacement {
                maximized: true,
                scale,
                ..base
            })
        } else if let (Some(outer), Some(inner)) = (outer_rect, inner_rect)
            && [outer.min.x, outer.min.y, inner.width(), inner.height()]
                .into_iter()
                .all(f32::is_finite)
            && inner.width() >= 320.0
            && inner.height() >= 240.0
        {
            Some(WindowPlacement {
                x: outer.min.x.round(),
                y: outer.min.y.round(),
                width: inner.width().round().max(720.0),
                height: inner.height().round().max(440.0),
                maximized: false,
                scale,
            })
        } else {
            None
        };

        if let Some(next) = next
            && self.current != Some(next)
        {
            self.current = Some(next);
            self.dirty_since = Some(Instant::now());
        }

        if close_requested {
            self.flush(settings);
        } else if let Some(since) = self.dirty_since {
            if since.elapsed() >= Duration::from_millis(350) {
                self.flush(settings);
            } else {
                ctx.request_repaint_after(Duration::from_millis(120));
            }
        }
    }

    pub fn flush(&mut self, settings: Option<&Path>) {
        if self.current != self.saved
            && let (Some(state), Some(directory)) = (self.current, settings)
            && state.save(directory).is_ok()
        {
            self.saved = Some(state);
            self.dirty_since = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{
        Graphics::Gdi::{CreateRectRgn, GetWindowRgn, PtInRegion},
        UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP},
    };

    #[test]
    fn rounded_region_clips_corners_and_can_be_cleared() {
        let class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                160,
                80,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!window.is_null());
        assert!(apply_shape(
            window,
            WindowShape::Rounded { width: 160, height: 80, diameter: 30 },
        ));
        let region = unsafe { CreateRectRgn(0, 0, 0, 0) };
        assert!(!region.is_null());

        unsafe {
            let read_region = GetWindowRgn(window, region);
            let top_left = PtInRegion(region, 0, 0);
            let center = PtInRegion(region, 80, 40);
            let bottom_right = PtInRegion(region, 159, 79);
            let rectangular = apply_shape(window, WindowShape::Rectangular);
            let cleared = GetWindowRgn(window, region);
            DeleteObject(region);
            DestroyWindow(window);
            assert_ne!(read_region, 0);
            assert_eq!((top_left, center, bottom_right), (0, 1, 0));
            assert!(rectangular);
            assert_eq!(cleared, 0);
        }
    }

    #[test]
    fn dwm_frame_configures_shadow_and_corners_safely() {
        let class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                160,
                80,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!window.is_null());
        let mut corners = WindowCorners::default();
        corners.update(window as isize, 1.0, false);
        corners.update(window as isize, 1.0, true);
        assert!(corners.applied.contains_key(&(window as isize)));
        unsafe {
            DestroyWindow(window);
        }
    }

    #[test]
    fn dwm_frame_applies_to_visible_sibling_windows_and_cleans_up_closed_ones() {
        use windows_sys::Win32::UI::WindowsAndMessaging::WS_VISIBLE;
        let class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
        let make_window = || unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                160,
                80,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        let primary = make_window();
        let sibling = make_window();
        assert!(!primary.is_null() && !sibling.is_null());

        let mut corners = WindowCorners::default();
        corners.update(primary as isize, 1.0, true);
        assert!(corners.applied.contains_key(&(primary as isize)));
        assert!(corners.applied.contains_key(&(sibling as isize)));

        unsafe {
            DestroyWindow(sibling);
        }
        corners.update(primary as isize, 1.0, true);
        assert!(corners.applied.contains_key(&(primary as isize)));
        assert!(!corners.applied.contains_key(&(sibling as isize)));

        unsafe {
            DestroyWindow(primary);
        }
    }

    #[test]
    fn right_aligned_controls_emit_their_window_commands() {
        const WIDTH: f32 = 800.0;
        for index in 0..3 {
            let ctx = egui::Context::default();
            let point = pos2(WIDTH - CONTROL_MARGIN - (2.5 - index as f32) * CONTROL_WIDTH, TITLE_HEIGHT / 2.0);
            let frame = |time, events| {
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, 100.0))),
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::TopBottomPanel::top("title-test")
                            .frame(egui::Frame::NONE)
                            .show(ctx, |ui| title(ui, "Belgeler"));
                    },
                )
            };
            frame(0.0, vec![]);
            let event = |pressed| egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(0.1, vec![egui::Event::PointerMoved(point), event(true)]);
            let released = frame(0.2, vec![event(false)]);
            let viewport = &released.viewport_output[&egui::ViewportId::ROOT];
            assert!(viewport.commands.iter().any(|command| matches!(
                (index, command),
                (0, ViewportCommand::Minimized(true))
                    | (1, ViewportCommand::Maximized(true))
                    | (2, ViewportCommand::Close)
            )));
        }
    }

    fn collect_control_shapes(shape: &egui::Shape, clip: Rect, controls_left: f32, bounds: &mut [Rect; 3], colors: &mut Vec<(usize, Color32)>) {
        match shape {
            egui::Shape::LineSegment { points, stroke } if stroke.width > 0.0 => {
                let rect = Rect::from_two_pos(points[0], points[1]);
                if rect.center().x >= controls_left {
                    assert!(clip.contains_rect(rect));
                    let index = ((rect.center().x - controls_left) / CONTROL_WIDTH).clamp(0.0, 2.0) as usize;
                    bounds[index] = bounds[index].union(rect);
                    colors.push((index, stroke.color));
                }
            }
            egui::Shape::Rect(rect)
                if rect.stroke.width > 0.0 && rect.rect.width() <= 14.0 && rect.rect.height() <= 14.0 =>
            {
                if rect.rect.center().x >= controls_left {
                    assert!(clip.contains_rect(rect.rect));
                    let index = ((rect.rect.center().x - controls_left) / CONTROL_WIDTH).clamp(0.0, 2.0) as usize;
                    bounds[index] = bounds[index].union(rect.rect);
                    colors.push((index, rect.stroke.color));
                }
            }
            egui::Shape::Vec(shapes) => {
                for item in shapes {
                    collect_control_shapes(item, clip, controls_left, bounds, colors);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn controls_are_visible_at_rest_and_stay_inside_the_title_clip() {
        const CLIP_RIGHT: f32 = 760.0;
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let ctx = egui::Context::default();
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 100.0))),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let output = ctx.run(input, |ctx| {
                egui::TopBottomPanel::top("title-visibility")
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.set_clip_rect(Rect::from_min_max(Pos2::ZERO, pos2(CLIP_RIGHT, TITLE_HEIGHT)));
                        title(ui, "Belgeler");
                    });
            });
            let mut bounds = [Rect::NOTHING; 3];
            let mut colors = Vec::new();
            let first = CLIP_RIGHT - CONTROL_MARGIN - CONTROL_WIDTH * 3.0;
            for clipped in output.shapes {
                collect_control_shapes(&clipped.shape, clipped.clip_rect, first, &mut bounds, &mut colors);
            }
            assert!(bounds.iter().all(|rect| rect.width() >= 8.0));
            assert!(bounds[1..].iter().all(|rect| rect.height() >= 8.0));
        }
    }

    #[test]
    fn hovering_close_button_animates_toward_red() {
        let ctx = egui::Context::default();
        let controls_left = 800.0 - CONTROL_MARGIN - CONTROL_WIDTH * 3.0;
        let close_point = pos2(controls_left + 2.5 * CONTROL_WIDTH, TITLE_HEIGHT / 2.0);
        let render = |time, events| {
            let output = ctx.run(
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 100.0))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::TopBottomPanel::top("hover-test")
                        .exact_height(TITLE_HEIGHT)
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| title(ui, "Belgeler"));
                },
            );
            let mut bounds = [Rect::NOTHING; 3];
            let mut colors = Vec::new();
            for clipped in output.shapes {
                collect_control_shapes(&clipped.shape, clipped.clip_rect, controls_left, &mut bounds, &mut colors);
            }
            colors
                .into_iter()
                .find(|(index, _)| *index == 2)
                .map(|(_, color)| color)
                .unwrap()
        };

        let idle = render(0.0, vec![]);
        render(0.02, vec![egui::Event::PointerMoved(close_point)]);
        render(0.15, vec![]);
        let hover = render(0.30, vec![]);
        assert_eq!((idle.r(), idle.g()), (idle.b(), idle.g()));
        assert!(hover.r() > hover.g() + 30 && hover.r() > hover.b() + 30);
        assert!(hover.r() > idle.r());
    }

    #[test]
    fn window_placement_persists_and_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        assert!(WindowPlacement::read(dir.path()).is_none());

        let state = WindowPlacement {
            x: 140.0,
            y: 95.0,
            width: 1220.0,
            height: 780.0,
            maximized: true,
            scale: 1.25,
        };
        state.save(dir.path()).unwrap();
        assert_eq!(WindowPlacement::read(dir.path()), Some(state));
    }

    #[test]
    fn visible_in_virtual_screen_accepts_onscreen_and_rejects_disconnected_monitor() {
        let onscreen = WindowPlacement {
            x: 120.0,
            y: 80.0,
            width: 1000.0,
            height: 680.0,
            maximized: false,
            scale: 1.0,
        };
        assert!(visible_in_virtual_screen(onscreen, 0, 0, 1920, 1080));

        // Bağlantısı kesilmiş ikinci monitörde kalan koordinat reddedilmelidir.
        let offscreen = WindowPlacement {
            x: 2400.0,
            y: 120.0,
            ..onscreen
        };
        assert!(!visible_in_virtual_screen(offscreen, 0, 0, 1920, 1080));
    }

    #[test]
    fn window_tracker_preserves_normal_bounds_when_maximized_or_minimized() {
        let dir = tempfile::tempdir().unwrap();
        let initial = WindowPlacement {
            x: 200.0,
            y: 120.0,
            width: 1100.0,
            height: 700.0,
            maximized: false,
            scale: 1.0,
        };
        let mut tracker = WindowTracker::new(Some(initial));

        let ctx = egui::Context::default();
        let run = |tracker: &mut WindowTracker, minimized, maximized| {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0))),
                ..Default::default()
            };
            let vp = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            vp.minimized = Some(minimized);
            vp.maximized = Some(maximized);
            vp.outer_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0)));
            vp.inner_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0)));
            let _ = ctx.run(input, |ctx| tracker.observe(ctx, Some(dir.path())));
        };

        // Ekranı kaplarken normal pencere konum ve boyutu korunmalıdır.
        run(&mut tracker, false, true);
        tracker.flush(Some(dir.path()));
        let saved = WindowPlacement::read(dir.path()).unwrap();
        assert!(saved.maximized);
        assert_eq!((saved.x, saved.y, saved.width, saved.height), (200.0, 120.0, 1100.0, 700.0));

        // Simge durumuna küçültülürken mevcut durum bozulmamalıdır.
        run(&mut tracker, true, false);
        tracker.flush(Some(dir.path()));
        let after_min = WindowPlacement::read(dir.path()).unwrap();
        assert_eq!(after_min, saved);
    }

    #[test]
    fn title_bar_hover_animations_stay_isolated_per_viewport() {
        const WIDTH: f32 = 600.0;
        let ctx = egui::Context::default();
        let close_point = pos2(WIDTH - CONTROL_MARGIN - 0.5 * CONTROL_WIDTH, TITLE_HEIGHT / 2.0);
        let secondary_id = egui::ViewportId::from_hash_of("properties-window");

        let run_viewport = |viewport_id: egui::ViewportId, time: f64, pointer: Option<Pos2>| {
            let mut input = egui::RawInput {
                viewport_id,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, 100.0))),
                time: Some(time),
                events: pointer.into_iter().map(egui::Event::PointerMoved).collect(),
                ..Default::default()
            };
            input.viewports.entry(viewport_id).or_default();
            ctx.run(input, |ctx| title_bar(ctx, "Pencere", Color32::from_gray(24)))
        };

        // İkincil pencerede kapat düğmesinin üzerine gelinir.
        let _ = run_viewport(egui::ViewportId::ROOT, 0.0, None);
        let _ = run_viewport(secondary_id, 0.0, Some(close_point));
        let secondary_out = run_viewport(secondary_id, 0.25, Some(close_point));
        // Ana pencerede işaretçi düğmenin üzerinde değildir.
        let root_out = run_viewport(egui::ViewportId::ROOT, 0.26, None);

        let has_hover_pill = |out: &egui::FullOutput| {
            out.shapes.iter().any(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) => rect.fill.a() > 0 && rect.fill.r() > rect.fill.b(),
                _ => false,
            })
        };
        assert!(has_hover_pill(&secondary_out));
        assert!(!has_hover_pill(&root_out));
    }

    #[test]
    fn cascaded_placement_offsets_position_for_second_window() {
        let base = WindowPlacement {
            x: 120.0,
            y: 90.0,
            width: 1080.0,
            height: 690.0,
            maximized: true,
            scale: 1.0,
        };
        let second = base.cascaded(34.0);
        assert!(!second.maximized);
        assert_eq!((second.width, second.height), (base.width, base.height));
        assert!(second.x >= 120.0 - 34.0 && second.y >= 90.0 - 34.0);
    }
}
