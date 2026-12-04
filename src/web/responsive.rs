use crate::{i18n::text as tr, icons::{self, Icon}};
use eframe::egui::{self, Color32, Rect, Ui, pos2, vec2};
use serde_json::json;

pub(crate) mod devices;
use devices::{Device, DIMENSIONS};
use eframe::egui::{CursorIcon, Pos2, Sense, Vec2};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Metrics {
    pub width: u16,
    pub height: u16,
    pub dpr: f32,
    pub mobile: bool,
    pub landscape: bool,
    pub scale: f32,
}

impl Metrics {
    pub fn from_device(device: &Device, landscape: bool, scale: f32) -> Self {
        let (width, height) = if (device.width > device.height) == landscape {
            (device.width, device.height)
        } else {
            (device.height, device.width)
        };
        Self { width, height, dpr: device.dpr, mobile: device.mobile, landscape, scale }
    }

    pub fn parameters(self) -> String {
        json!({
            "width": self.width, "height": self.height,
            "screenWidth": self.width, "screenHeight": self.height,
            "deviceScaleFactor": self.dpr, "mobile": self.mobile, "scale": self.scale,
            "screenOrientation": if self.landscape {
                json!({ "type": "landscapePrimary", "angle": 90 })
            } else {
                json!({ "type": "portraitPrimary", "angle": 0 })
            }
        }).to_string()
    }
}

pub(super) struct Preview {
    device: Option<u64>,
    landscape: bool,
    home: bool,
    free_width: u16,
    free_height: u16,
    resize: Option<(Pos2, Vec2, f32)>,
}

impl Default for Preview {
    fn default() -> Self {
        Self { device: Some(1), landscape: false, home: false, free_width: 390, free_height: 700, resize: None }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Navigation {
    pub back: bool,
    pub forward: bool,
}

pub(super) struct Frame {
    pub content: Option<Rect>,
    pub metrics: Metrics,
    pub display_scale: f32,
    pub history: Option<i32>,
}

impl Preview {
    pub fn resume(&mut self) { self.home = false; }

    pub fn show(&mut self, ui: &mut Ui, navigation: Navigation) -> Option<Frame> {
        let profiles = devices::profiles(ui.ctx());
        if self.device.is_some_and(|id| !profiles.iter().any(|device| device.id == id)) {
            self.device = None;
        }
        ui.horizontal_wrapped(|ui| {
            let selected = profiles.iter().find(|device| Some(device.id) == self.device);
            egui::ComboBox::from_id_salt("responsive-device")
                .selected_text(selected.map_or_else(|| tr("responsive_free"), Device::label))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.device, None, tr("responsive_free"));
                    for device in &profiles {
                        if ui.selectable_value(&mut self.device, Some(device.id), device.label()).clicked() {
                            self.landscape = device.width > device.height;
                        }
                    }
                }).response.on_hover_text(tr("responsive_device"));
            if icons::button(ui, Icon::Settings, tr("responsive_manage_devices"), None, true, false).clicked() {
                devices::open(ui.ctx(), self.device);
            }
            let free = self.device.is_none();
            let landscape = if free { self.free_width > self.free_height } else { self.landscape };
            if icons::toggle(ui, Icon::Portrait, tr("responsive_portrait"), true, !landscape, 19.0).clicked() {
                if free && landscape { std::mem::swap(&mut self.free_width, &mut self.free_height); }
                self.landscape = false;
            }
            if icons::toggle(ui, Icon::Landscape, tr("responsive_landscape"), true, landscape, 19.0).clicked() {
                if free && !landscape { std::mem::swap(&mut self.free_width, &mut self.free_height); }
                self.landscape = true;
            }
            if free {
                ui.add(egui::DragValue::new(&mut self.free_width).range(DIMENSIONS).suffix(" px"))
                    .on_hover_text(tr("responsive_width"));
                ui.label("×");
                ui.add(egui::DragValue::new(&mut self.free_height).range(DIMENSIONS).suffix(" px"))
                    .on_hover_text(tr("responsive_height"));
            } else {
                let dimensions = self.metrics(&profiles);
                ui.label(format!("{} × {} · {} DPR", dimensions.width, dimensions.height, dimensions.dpr));
            }
        });
        ui.add_space(4.0);

        let area = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        let dimensions = self.metrics(&profiles);
        let screen = vec2(f32::from(dimensions.width), f32::from(dimensions.height));
        let rim = 7.0;
        let nav_height = 34.0;
        let available = area.size() - vec2(2.0 * rim + 18.0, 2.0 * rim + nav_height + 18.0);
        let display_scale = (available.x / screen.x).min(available.y / screen.y).min(1.0);
        if display_scale <= 0.0 { return None; }

        let screen_size = screen * display_scale;
        let device_rect = Rect::from_center_size(area.center(), screen_size + vec2(2.0 * rim, 2.0 * rim + nav_height));
        let content = Rect::from_min_size(device_rect.min + vec2(rim, rim), screen_size);
        let ink = Color32::from_gray(242);
        ui.painter().rect_filled(device_rect, 15, Color32::from_rgb(38, 40, 46));

        let mut history = None;
        let nav = Rect::from_min_max(pos2(content.left(), content.bottom()), pos2(content.right(), content.bottom() + nav_height));
        let width = (nav.width() / 3.0).min(54.0);
        for (index, icon, label, enabled) in [
            (-1, Icon::Back, tr("back"), navigation.back),
            (0, Icon::Home, tr("responsive_home"), true),
            (1, Icon::Forward, tr("forward"), navigation.forward),
        ] {
            let center = nav.center() + vec2(index as f32 * width, 0.0);
            let rect = Rect::from_center_size(center, vec2(width, nav_height));
            let response = ui.interact(rect, ui.id().with(("responsive-device-button", index)), egui::Sense::click())
                .on_hover_text(label);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
            let color = if enabled { ink } else { Color32::from_gray(112) };
            if (response.hovered() || response.has_focus()) && enabled {
                ui.painter().rect_filled(rect.shrink(3.0), 6, Color32::from_gray(65));
            }
            icons::paint(ui.painter(), center, icon, 18.0, color);
            if response.clicked() && enabled {
                if index == 0 { self.home = !self.home; }
                else { self.home = false; history = Some(index); }
            }
        }
        if self.home {
            ui.painter().rect_filled(content, 7, Color32::from_rgb(25, 31, 45));
            let resume = Rect::from_center_size(content.center(), vec2(38.0, 28.0));
            let mut home = ui.new_child(egui::UiBuilder::new().id_salt("responsive-resume").max_rect(resume));
            home.set_clip_rect(content.intersect(home.clip_rect()));
            if icons::toggle(&mut home, Icon::Open, tr("responsive_resume"), true, false, 25.0).clicked() {
                self.resume();
            }
        }
        if self.device.is_none() {
            self.resize_handles(ui, device_rect, display_scale);
        }
        let native_scale = ui.input(|input| input.viewport().native_pixels_per_point).unwrap_or(1.0);
        Some(Frame {
            content: (!self.home).then_some(content),
            metrics: Metrics { scale: display_scale * ui.ctx().pixels_per_point() / native_scale, ..dimensions },
            display_scale,
            history,
        })
    }
    fn metrics(&self, profiles: &[Device]) -> Metrics {
        if let Some(device) = profiles.iter().find(|device| Some(device.id) == self.device) {
            Metrics::from_device(device, self.landscape, 1.0)
        } else {
            Metrics { width: self.free_width, height: self.free_height, dpr: 1.0, mobile: false,
                landscape: self.free_width > self.free_height, scale: 1.0 }
        }
    }

    fn resize_handles(&mut self, ui: &mut Ui, frame: Rect, scale: f32) {
        for (index, center, size, cursor) in [
            (0, pos2(frame.right() + 4.0, frame.center().y), vec2(9.0, 38.0), CursorIcon::ResizeHorizontal),
            (1, pos2(frame.center().x, frame.bottom() + 4.0), vec2(38.0, 9.0), CursorIcon::ResizeVertical),
            (2, frame.right_bottom() + vec2(4.0, 4.0), vec2(14.0, 14.0), CursorIcon::ResizeNwSe),
        ] {
            let handle = Rect::from_center_size(center, size);
            let response = ui.interact(handle, ui.id().with(("responsive-resize", index)), Sense::drag())
                .on_hover_cursor(cursor);
            ui.painter().rect_filled(handle.shrink(2.0), 3, if response.hovered() || response.dragged() {
                ui.visuals().selection.stroke.color
            } else {
                ui.visuals().widgets.inactive.fg_stroke.color
            });
            if response.drag_started() && let Some(origin) = ui.input(|input| input.pointer.press_origin()) {
                self.resize = Some((origin, vec2(f32::from(self.free_width), f32::from(self.free_height)), scale));
            }
            if response.dragged()
                && let Some((origin, start, scale)) = self.resize
                && let Some(pointer) = response.interact_pointer_pos()
            {
                let size = start + (pointer - origin) * (2.0 / scale);
                let bounded = |value: f32| value.round().clamp(f32::from(*DIMENSIONS.start()), f32::from(*DIMENSIONS.end())) as u16;
                if index != 1 { self.free_width = bounded(size.x); }
                if index != 0 { self.free_height = bounded(size.y); }
                ui.ctx().request_repaint();
            }
            if response.drag_stopped() { self.resize = None; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_swaps_css_dimensions_and_preserves_mobile_density() {
        let devices = devices::defaults();
        let device = &devices[0];
        let portrait = Metrics::from_device(device, false, 0.5);
        let landscape = Metrics::from_device(device, true, 0.5);
        assert_eq!((portrait.width, portrait.height), (393, 852));
        assert_eq!((landscape.width, landscape.height), (852, 393));
        let command: serde_json::Value = serde_json::from_str(&landscape.parameters()).unwrap();
        assert_eq!(command["deviceScaleFactor"], 3.0);
        assert_eq!(command["scale"], 0.5);
        assert_eq!(command["screenOrientation"]["type"], "landscapePrimary");
    }
}
