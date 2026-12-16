use crate::{
    devices::{self, ConnectedDevice},
    display::{DisplayOptions, View},
    drive_art::{self, Device},
    file_layout::format_size,
    i18n::{interpolate as trf, text as tr},
    theme,
};
use eframe::egui::{self, Align, Align2, Color32, ColorImage, FontId, Id, Layout, Mesh, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, epaint::Vertex, pos2, vec2};
use std::{
    f32::consts::{FRAC_PI_2, PI, TAU},
    mem::{offset_of, size_of}, path::PathBuf, ptr::{null, null_mut}, sync::mpsc::{self, Receiver, TryRecvError},
    thread, time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        BusTypeUsb, CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW,
        GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, OPEN_EXISTING,
    },
    System::{
        Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetThreadErrorMode},
        IO::DeviceIoControl,
        Ioctl::{
            DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery,
            STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_ID, STORAGE_PROPERTY_QUERY,
            StorageDeviceProperty, StorageDeviceSeekPenaltyProperty,
        },
        WindowsProgramming::{DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOTE, DRIVE_REMOVABLE},
    },
};

const REFRESH_INTERVAL: Duration = Duration::from_secs(4);
const DRIVE_MASK: u32 = (1 << 26) - 1;

pub fn mask() -> u32 {
    (unsafe { GetLogicalDrives() }) & DRIVE_MASK
}

pub fn roots(mask: u32) -> impl Iterator<Item = (char, PathBuf)> {
    letters(mask).map(|letter| (letter, root(letter)))
}

fn letters(mask: u32) -> impl Iterator<Item = char> {
    (0..26).filter(move |index| mask & (1 << index) != 0).map(|index| char::from(b'A' + index))
}

fn root(letter: char) -> PathBuf {
    PathBuf::from(format!("{letter}:\\"))
}

#[derive(Clone, Copy)]
struct Capacity {
    total: u64,
    free: u64,
}

impl Capacity {
    fn new(total: u64, free: u64) -> Option<Self> {
        (total > 0).then_some(Self { total, free: free.min(total) })
    }

    fn used(self) -> u64 { self.total - self.free }

    fn fraction(self) -> f32 { (self.used() as f64 / self.total as f64) as f32 }
}

#[derive(Clone, Copy, Default)]
enum ExternalMedia {
    #[default]
    None,
    Usb,
    SolidState,
}

#[derive(Default)]
struct Info {
    name: Option<String>,
    kind: u32,
    external: ExternalMedia,
    solid_state: bool,
    capacity: Option<Capacity>,
}

impl Info {
    fn kind_label(&self) -> &'static str {
        match self.external {
            ExternalMedia::Usb => return tr("drive_external"),
            ExternalMedia::SolidState => return tr("drive_external_ssd"),
            ExternalMedia::None => {}
        }
        tr(match self.kind {
            DRIVE_FIXED => "drive_local",
            DRIVE_REMOVABLE => "drive_removable",
            DRIVE_REMOTE => "drive_network",
            DRIVE_CDROM => "drive_optical",
            DRIVE_RAMDISK => "drive_ram",
            _ => "drive_generic",
        })
    }

    fn artwork(&self) -> (Device, Color32) {
        match self.external {
            ExternalMedia::Usb | ExternalMedia::SolidState => {
                return (Device::External, Color32::from_rgb(166, 147, 224));
            }
            ExternalMedia::None => {}
        }
        match self.kind {
            DRIVE_REMOVABLE => (Device::Usb, Color32::from_rgb(76, 204, 173)),
            DRIVE_REMOTE => (Device::Network, Color32::from_rgb(155, 138, 233)),
            DRIVE_CDROM => (Device::Optical, Color32::from_rgb(231, 178, 104)),
            DRIVE_RAMDISK => (Device::Ram, Color32::from_rgb(209, 147, 220)),
            _ if self.solid_state => (Device::Ssd, Color32::from_rgb(104, 179, 239)),
            _ => (Device::Disk, Color32::from_rgb(104, 179, 239)),
        }
    }
}

fn query_storage(handle: HANDLE, property: STORAGE_PROPERTY_ID) -> Option<([u8; 1024], usize)> {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: property, QueryType: PropertyStandardQuery, AdditionalParameters: [0],
    };
    let mut output = [0_u8; 1024];
    let mut returned = 0;
    let success = unsafe {
        DeviceIoControl(handle, IOCTL_STORAGE_QUERY_PROPERTY, std::ptr::from_ref(&query).cast(),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32, output.as_mut_ptr().cast(),
            output.len() as u32, &mut returned, null_mut())
    };
    (success != 0).then_some((output, (returned as usize).min(output.len())))
}

// Sürücünün harici USB bağlantı türünü ve SSD (seek penalty yok) olup olmadığını sorgular.
fn probe_media(letter: char) -> (ExternalMedia, bool) {
    let path: Vec<u16> = format!(r"\\.\{letter}:").encode_utf16().chain([0]).collect();
    let handle = unsafe {
        CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(),
            OPEN_EXISTING, 0, null_mut())
    };
    if handle == INVALID_HANDLE_VALUE {
        return (ExternalMedia::None, false);
    }
    let bus = offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType);
    let via_usb = query_storage(handle, StorageDeviceProperty).is_some_and(|(data, length)| {
        data[..length].get(bus..bus + 4) == Some(BusTypeUsb.to_le_bytes().as_slice())
    });
    let seek = offset_of!(DEVICE_SEEK_PENALTY_DESCRIPTOR, IncursSeekPenalty);
    let solid_state = query_storage(handle, StorageDeviceSeekPenaltyProperty)
        .is_some_and(|(data, length)| data[..length].get(seek) == Some(&0));
    let media = if via_usb {
        if solid_state { ExternalMedia::SolidState }
        else { ExternalMedia::Usb }
    } else {
        ExternalMedia::None
    };
    unsafe { CloseHandle(handle); }
    (media, solid_state)
}

// Sürücü etiketindeki kontrol karakterlerini ve fontta kutu (□) oluşturan desteklenmeyen karakterleri temizler.
fn sanitize_drive_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|&ch| {
            !ch.is_control()
                && (ch.is_ascii()
                    || ('\u{00A0}'..='\u{024F}').contains(&ch)
                    || ('\u{1E00}'..='\u{1EFF}').contains(&ch)
                    || ('\u{0400}'..='\u{04FF}').contains(&ch))
        })
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn read_drive(letter: char) -> Info {
    let path = [letter as u16, b':' as u16, b'\\' as u16, 0];
    let mut label = [0; 261];
    let mut free = 0;
    let mut total = 0;
    let (kind, has_name, has_space) = unsafe {
        // Sürücü çıkarılma yarışında Windows'un sistem hata penceresi açmasını engeller.
        SetThreadErrorMode(SEM_FAILCRITICALERRORS, null_mut());
        let kind = GetDriveTypeW(path.as_ptr());
        let has_name = GetVolumeInformationW(path.as_ptr(), label.as_mut_ptr(), label.len() as u32,
            null_mut(), null_mut(), null_mut(), null_mut(), 0) != 0;
        let has_space = GetDiskFreeSpaceExW(path.as_ptr(), &mut free, &mut total, null_mut()) != 0;
        (kind, has_name, has_space)
    };
    let name = has_name.then(|| {
        let end = label.iter().position(|&unit| unit == 0).unwrap_or(label.len());
        String::from_utf16_lossy(&label[..end])
    }).and_then(|raw| sanitize_drive_name(&raw));
    let (external, solid_state) = if has_space && kind == DRIVE_FIXED {
        probe_media(letter)
    } else {
        (ExternalMedia::None, false)
    };
    Info {
        name,
        kind,
        external,
        solid_state,
        capacity: has_space.then(|| Capacity::new(total, free)).flatten(),
    }
}

#[derive(Default)]
struct Drive {
    info: Info,
    checked: Option<Instant>,
    pending: Option<Receiver<Info>>,
}

impl Drive {
    fn poll(&mut self, ui: &Ui, letter: char, now: Instant) {
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(info) => { self.info = info; }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {}
            }
            self.pending = None;
            self.checked = Some(now);
        }
        if self.checked.is_some_and(|last| now.duration_since(last) < REFRESH_INTERVAL) {
            return;
        }
        let (send, receive) = mpsc::channel();
        let ctx = ui.ctx().clone();
        if thread::Builder::new().name(format!("nfm-drive-{letter}")).spawn(move || {
            let _ = send.send(read_drive(letter));
            ctx.request_repaint();
        }).is_ok() {
            self.pending = Some(receive);
        } else {
            self.checked = Some(now);
        }
    }
}

#[derive(Default)]
pub struct List {
    drives: std::collections::BTreeMap<char, Drive>,
    selected: Option<char>,
    devices: devices::Monitor,
}

impl List {
    pub fn refresh(&mut self) {
        for drive in self.drives.values_mut() {
            drive.checked = None;
        }
        self.devices.refresh();
    }

    pub fn show(&mut self, ui: &mut Ui, view: &mut View, display: &DisplayOptions, busy: bool) -> Option<(PathBuf, bool)> {
        let mask = mask();
        self.drives.retain(|letter, _| mask & (1 << (*letter as u8 - b'A')) != 0);
        if self.selected.is_some_and(|letter| !self.drives.contains_key(&letter)) {
            self.selected = None;
        }
        let now = Instant::now();
        for letter in letters(mask) {
            self.drives.entry(letter).or_default().poll(ui, letter, now);
        }
        self.devices.poll(ui, now);
        ui.ctx().request_repaint_after(Duration::from_secs(2));
        // Üst araç satırı: sağda görünüm ayarları seçicisi.
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                view.picker(ui);
            });
        });
        ui.add_space(6.0);
        if self.drives.is_empty() && self.devices.devices().is_empty() {
            ui.label(RichText::new(tr("no_drives")).color(theme::muted(ui)));
            return None;
        }

        self.show_cards(ui, *view, display.icon_size, busy)
    }

    fn show_cards(&mut self, ui: &mut Ui, view: View, icon_size: u16, busy: bool) -> Option<(PathBuf, bool)> {
        let mut action = None;
        egui::ScrollArea::vertical().id_salt("computer-drives").show(ui, |ui| {
            let width = ui.available_width();
            let gap = 12.0;
            let (columns, card_height) = drive_grid_metrics(view, icon_size, width, gap);
            let card_width = ((width - gap * (columns - 1) as f32) / columns as f32).max(1.0);
            let mut drives = self.drives.iter();
            for _ in 0..self.drives.len().div_ceil(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (&letter, drive) in drives.by_ref().take(columns) {
                        let selected = self.selected == Some(letter);
                        let response = ui
                            .push_id(letter, |ui| {
                                card(ui, letter, drive, card_width, card_height, view, icon_size, !busy, selected)
                            })
                            .inner;
                        if busy {
                            continue;
                        }
                        let primary = egui::PointerButton::Primary;
                        if response.clicked_by(primary) {
                            self.selected = Some(letter);
                            response.request_focus();
                            ui.ctx().request_repaint();
                        }
                        let enter = selected && response.has_focus()
                            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                        if response.double_clicked_by(primary) || enter {
                            action = Some((root(letter), false));
                        } else if response.middle_clicked() {
                            action = Some((root(letter), true));
                        }
                    }
                });
                ui.add_space(if view == View::List { 8.0 } else { 10.0 });
            }

            // Bağlı ve kablosuz cihazlar bölümü (sürücü kartlarının hemen altında, her biri sürücü kartının yarısı genişliğinde).
            let connected = self.devices.devices();
            if !connected.is_empty() {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("connected_devices")).size(16.0).strong());
                    ui.label(
                        RichText::new(format!("({})", connected.len()))
                            .size(13.0)
                            .color(theme::muted(ui)),
                    );
                });
                ui.add_space(8.0);
                let device_columns = if card_width >= 260.0 { columns * 2 } else { columns };
                let device_width = ((width - gap * (device_columns - 1) as f32) / device_columns as f32).max(1.0);
                let device_height = match view {
                    View::List => (card_height * 0.85).clamp(48.0, 88.0),
                    View::Details => (card_height * 0.85).clamp(56.0, 112.0),
                    View::Grid => (card_height * 0.62).clamp(68.0, 168.0),
                };
                let mut iter = connected.iter().enumerate();
                for _ in 0..connected.len().div_ceil(device_columns) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for (idx, device) in iter.by_ref().take(device_columns) {
                            ui.push_id(("connected-device", &device.id), |ui| {
                                device_card(ui, idx, device, device_width, device_height, view);
                            });
                        }
                    });
                    ui.add_space(8.0);
                }
            }
        });
        action
    }
}

// Görünüm modu ve simge boyutuna göre sürücü ızgara sütun sayısı ile kart yüksekliğini hesaplar.
fn drive_grid_metrics(view: View, icon_size: u16, available_width: f32, gap: f32) -> (usize, f32) {
    let ring = ring_diameter_for(view, icon_size);
    match view {
        View::Grid => {
            let min_width = (ring + 206.0).clamp(312.0, 460.0);
            let columns = (((available_width + gap) / (min_width + gap)).floor() as usize).clamp(1, 3);
            let height = (ring + 28.0).max(132.0);
            (columns, height)
        }
        View::Details => (1, (ring + 22.0).max(66.0)),
        View::List => {
            let min_width = (ring + 240.0).clamp(300.0, 420.0);
            let columns = (((available_width + gap) / (min_width + gap)).floor() as usize).clamp(1, 2);
            let height = (ring + 16.0).max(56.0);
            (columns, height)
        }
    }
}

// Görünüm modu ve etkin simge boyutuna göre ikon etrafındaki doluluk halkasının çapını hesaplar.
fn ring_diameter_for(view: View, icon_size: u16) -> f32 {
    let base = f32::from(icon_size);
    match view {
        View::Grid => (base * 1.48).round().clamp(76.0, 212.0),
        View::Details => (base * 0.78).round().clamp(48.0, 108.0),
        View::List => (base * 0.62).round().clamp(40.0, 84.0),
    }
}

// Doluluk oranına göre NFM temasına uyumlu durum rengini seçer.
fn usage_color(fraction: f32, accent: Color32, dark: bool) -> Color32 {
    if fraction >= 0.90 {
        if dark {
            Color32::from_rgb(236, 102, 102)
        } else {
            Color32::from_rgb(212, 64, 64)
        }
    } else if fraction >= 0.75 {
        if dark {
            Color32::from_rgb(234, 170, 58)
        } else {
            Color32::from_rgb(202, 132, 18)
        }
    } else {
        accent
    }
}

#[allow(clippy::too_many_arguments)]
fn card(
    ui: &mut Ui,
    letter: char,
    drive: &Drive,
    width: f32,
    height: f32,
    view: View,
    icon_size: u16,
    enabled: bool,
    selected: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let info = &drive.info;
    let name = info.name.as_deref().unwrap_or_else(|| info.kind_label());
    let title = format!("{name} ({letter}:)");
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, selected, &title));
    let hovered = enabled && (response.hovered() || response.has_focus());
    let lift = ui.ctx().animate_bool_with_time(response.id, hovered, 0.15);
    let dark = ui.visuals().dark_mode;
    let p = ui.painter_at(rect);
    let (device, accent) = info.artwork();
    let (ring_fraction, ring_color) = match info.capacity {
        Some(space) => {
            let fraction = space.fraction();
            (Some(fraction), usage_color(fraction, accent, dark))
        }
        None => (None, accent),
    };
    let anim_time = ui.ctx().input(|input| input.time) as f32;
    ui.ctx().request_repaint_after(Duration::from_millis(24));

    // Kart zemininde kenarlıksız, hafifçe yer değiştiren pürüzsüz aurora cam degrade çizer.
    let card_radius = if view == View::List { 12.0 } else { 16.0 };
    let phase_seed = (letter as u32 as f32) * 1.37;
    paint_aurora_card(
        &p,
        Id::new(("drive-aurora-tex", letter)),
        rect,
        card_radius,
        ring_color,
        accent,
        dark,
        lift,
        selected,
        anim_time,
        phase_seed,
    );

    // Sol tarafta ikonu her kenarından eşit uzaklıkta saran ince, dikdörtgen doluluk çerçevesi ve sabit sürücü ikonu.
    let outer_h = ring_diameter_for(view, icon_size).min(height - 16.0).max(36.0);
    let frame_stroke = (outer_h * 0.030).clamp(2.0, 4.0);
    let pad = (outer_h * 0.11).clamp(5.0, 13.0);
    let (fill_w, fill_h) = drive_art::visual_fill(device);
    let vis_h = (outer_h - frame_stroke - pad * 2.0).max(16.0);
    let icon_draw_size = vis_h / fill_h;
    let vis_w = icon_draw_size * fill_w;
    let outer_w = (vis_w + pad * 2.0 + frame_stroke).min(outer_h * 1.15);
    let slot_w = (outer_h * 0.78).max(outer_w);
    let left_pad = if view == View::List { 12.0 } else { 18.0 };
    let icon_center = pos2(rect.left() + left_pad + slot_w * 0.5, rect.center().y);
    paint_frame_meter(
        &p,
        icon_center,
        vec2(outer_w, outer_h),
        frame_stroke,
        ring_fraction,
        ring_color,
        dark,
        anim_time,
    );
    drive_art::paint(&p, icon_center, icon_draw_size, device, accent, dark);

    let content_left = rect.left() + left_pad + slot_w + if view == View::List { 12.0 } else { 18.0 };
    let content_right = rect.right() - 18.0;
    let content_width = (content_right - content_left).max(1.0);
    if content_width <= 4.0 {
        return response;
    }

    let ink = if dark { Color32::from_rgb(248, 250, 252) } else { ui.visuals().text_color() };
    let muted = if dark { Color32::from_rgba_unmultiplied(226, 232, 240, 178) } else { theme::muted(ui) };

    if let Some(space) = info.capacity {
        let fraction = space.fraction();
        let meter_color = usage_color(fraction, accent, dark);
        let used = trf("drive_used_of_total", &[("used", format_size(space.used())), ("total", format_size(space.total))]);
        let free = trf("drive_free", &[("free", format_size(space.free))]);
        let total = trf("drive_total", &[("total", format_size(space.total))]);
        let percentage = trf("drive_percentage", &[("percent", format!("{:.0}", fraction * 100.0))]);

        let badge_font = if view == View::Grid { 13.0 } else { 11.5 };
        let badge_height = if view == View::Grid { 26.0 } else { 22.0 };
        let badge_width = ui.fonts(|fonts| {
            fonts
                .layout_no_wrap(percentage.clone(), FontId::proportional(badge_font), ink)
                .size()
                .x
                .ceil()
        }) + if view == View::Grid { 20.0 } else { 14.0 };
        let detail_ink = if dark {
            Color32::from_rgba_unmultiplied(241, 245, 249, 224)
        } else {
            ink.lerp_to_gamma(muted, 0.22)
        };

        match view {
            View::Grid => {
                // Dikeyde ortalanmış 3 satırlı metin bloğu: başlık+cam yüzde kapsülü, dolu/toplam kapasite, boş alan.
                let block_top = (rect.center().y - 34.0).max(rect.top() + 14.0);
                let badge_rect = Rect::from_min_max(
                    pos2((content_right - badge_width).max(content_left), block_top - 2.0),
                    pos2(content_right, block_top - 2.0 + badge_height),
                );
                paint_glass_badge(&p, badge_rect, &percentage, badge_font, meter_color, dark);

                let title_width = (badge_rect.left() - content_left - 10.0).max(1.0);
                paint_text(ui, &p, pos2(content_left, block_top), title_width, &title, 16.5, ink, true);
                paint_text(ui, &p, pos2(content_left, block_top + 28.0), content_width, &used, 13.0, detail_ink, false);
                paint_text(ui, &p, pos2(content_left, block_top + 48.0), content_width, &free, 12.5, muted, false);
            }
            View::Details => {
                // Ayrıntılar görünümü: solda sürücü adı ve türü, sağda kapasite/boş alan ve cam yüzde kapsülü.
                let cy = rect.center().y;
                let badge_rect = Rect::from_min_max(
                    pos2((content_right - badge_width).max(content_left), cy - badge_height * 0.5),
                    pos2(content_right, cy + badge_height * 0.5),
                );
                paint_glass_badge(&p, badge_rect, &percentage, badge_font, meter_color, dark);

                let right_limit = (badge_rect.left() - 14.0).max(content_left);
                let available = (right_limit - content_left).max(1.0);
                if available >= 260.0 {
                    let info_width = (available * 0.48).clamp(130.0, 250.0);
                    let title_width = (available - info_width - 12.0).max(1.0);
                    paint_text(ui, &p, pos2(content_left, cy - 17.0), title_width, &title, 15.0, ink, true);
                    paint_text(ui, &p, pos2(content_left, cy + 3.0), title_width, info.kind_label(), 12.0, muted, false);
                    let stats_x = right_limit - info_width;
                    paint_text(ui, &p, pos2(stats_x, cy - 16.0), info_width, &used, 12.5, detail_ink, false);
                    paint_text(ui, &p, pos2(stats_x, cy + 3.0), info_width, &free, 12.0, muted, false);
                } else {
                    paint_text(ui, &p, pos2(content_left, cy - 17.0), available, &title, 14.5, ink, true);
                    paint_text(ui, &p, pos2(content_left, cy + 3.0), available, &used, 12.0, detail_ink, false);
                }
            }
            View::List => {
                // Liste görünümü: kompakt iki satırlı düzen (sürücü adı + kapasite özeti) ve sağda cam yüzde kapsülü.
                let cy = rect.center().y;
                let badge_rect = Rect::from_min_max(
                    pos2((content_right - badge_width).max(content_left), cy - badge_height * 0.5),
                    pos2(content_right, cy + badge_height * 0.5),
                );
                paint_glass_badge(&p, badge_rect, &percentage, badge_font, meter_color, dark);

                let text_width = (badge_rect.left() - content_left - 10.0).max(1.0);
                paint_text(ui, &p, pos2(content_left, cy - 16.0), text_width, &title, 13.5, ink, true);
                paint_text(ui, &p, pos2(content_left, cy + 2.0), text_width, &used, 11.5, detail_ink, false);
            }
        }

        response.on_hover_text(format!("{title}\n{used}\n{free}\n{total} · {percentage}"))
    } else {
        let cy = rect.center().y;
        paint_text(ui, &p, pos2(content_left, cy - 16.0), content_width, &title, 15.0, ink, true);
        let status = if drive.checked.is_some() { tr("drive_capacity_unavailable") } else { tr("drive_reading_capacity") };
        paint_text(ui, &p, pos2(content_left, cy + 4.0), content_width, status, 12.0, muted, false);
        response.on_hover_text(format!("{title}\n{status}"))
    }
}

fn paint_text(ui: &Ui, p: &egui::Painter, pos: Pos2, width: f32, value: &str, size: f32, ink: Color32, bold: bool) {
    let mut label = RichText::new(value).size(size);
    if bold { label = label.strong(); }
    let galley = egui::WidgetText::from(label).into_galley(
        ui, Some(egui::TextWrapMode::Truncate), width.max(1.0), egui::TextStyle::Body,
    );
    p.galley(pos, galley, ink);
}

// Yuvarlatılmış dörtgenin çevresi üzerinde saat 12 yönünden başlayarak saat yönünde t (0..=1) konumundaki noktayı hesaplar.
fn rounded_rect_perimeter_point(rect: Rect, radius: f32, t: f32) -> Pos2 {
    let w = rect.width().max(1.0);
    let h = rect.height().max(1.0);
    let r = radius.clamp(0.0, w.min(h) * 0.5);
    let sx = (w - 2.0 * r).max(0.0);
    let sy = (h - 2.0 * r).max(0.0);
    let half_top = sx * 0.5;
    let arc = FRAC_PI_2 * r;
    let perimeter = 2.0 * sx + 2.0 * sy + TAU * r;
    let mut dist = t.clamp(0.0, 1.0) * perimeter;

    // 1. Üst kenar sağ yarısı
    if dist <= half_top {
        return pos2(rect.center().x + dist, rect.top());
    }
    dist -= half_top;

    // 2. Üst-sağ köşe yayı (-PI/2 -> 0)
    if dist <= arc && arc > 0.0 {
        let a = -FRAC_PI_2 + (dist / arc) * FRAC_PI_2;
        return pos2(rect.right() - r + r * a.cos(), rect.top() + r + r * a.sin());
    }
    dist -= arc;

    // 3. Sağ kenar
    if dist <= sy {
        return pos2(rect.right(), rect.top() + r + dist);
    }
    dist -= sy;

    // 4. Alt-sağ köşe yayı (0 -> PI/2)
    if dist <= arc && arc > 0.0 {
        let a = (dist / arc) * FRAC_PI_2;
        return pos2(rect.right() - r + r * a.cos(), rect.bottom() - r + r * a.sin());
    }
    dist -= arc;

    // 5. Alt kenar
    if dist <= sx {
        return pos2(rect.right() - r - dist, rect.bottom());
    }
    dist -= sx;

    // 6. Alt-sol köşe yayı (PI/2 -> PI)
    if dist <= arc && arc > 0.0 {
        let a = FRAC_PI_2 + (dist / arc) * FRAC_PI_2;
        return pos2(rect.left() + r + r * a.cos(), rect.bottom() - r + r * a.sin());
    }
    dist -= arc;

    // 7. Sol kenar
    if dist <= sy {
        return pos2(rect.left(), rect.bottom() - r - dist);
    }
    dist -= sy;

    // 8. Üst-sol köşe yayı (PI -> 3*PI/2)
    if dist <= arc && arc > 0.0 {
        let a = PI + (dist / arc) * FRAC_PI_2;
        return pos2(rect.left() + r + r * a.cos(), rect.top() + r + r * a.sin());
    }
    dist -= arc;

    // 9. Üst kenar sol yarısı
    pos2(rect.left() + r + dist.min(half_top), rect.top())
}

// Yüzde değerini buzlu cam kapsül (pill) biçiminde çizer.
fn paint_glass_badge(
    p: &egui::Painter,
    rect: Rect,
    text: &str,
    font_size: f32,
    meter_color: Color32,
    dark: bool,
) {
    let radius = rect.height() * 0.5;
    // Kapsül altında hafif derinlik gölgesi.
    let shadow_rect = rect.translate(vec2(0.0, 2.0));
    let shadow = Color32::from_rgba_unmultiplied(0, 0, 0, if dark { 54 } else { 22 });
    p.rect_filled(shadow_rect, radius, shadow);

    let bg = if dark {
        Color32::from_rgba_unmultiplied(14, 18, 28, 138)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 208)
    };
    let border = if dark {
        Color32::from_rgba_unmultiplied(255, 255, 255, 72)
    } else {
        Color32::from_rgba_unmultiplied(15, 23, 42, 42)
    };
    let ink = if dark {
        meter_color.lerp_to_gamma(Color32::WHITE, 0.42)
    } else {
        meter_color.lerp_to_gamma(Color32::BLACK, 0.30)
    };
    p.rect_filled(rect, radius, bg);
    p.rect_stroke(rect, radius, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    p.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(font_size), ink);
}

// Bağlı/kablosuz cihaz kartını sürücü kartının yarısı genişliğinde kompakt aurora cam tasarımı ve pil göstergesiyle çizer.
fn device_card(
    ui: &mut Ui,
    index: usize,
    device: &ConnectedDevice,
    width: f32,
    height: f32,
    view: View,
) {
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let hovered = response.hovered();
    let lift = ui.ctx().animate_bool_with_time(response.id, hovered, 0.15);
    let dark = ui.visuals().dark_mode;
    let p = ui.painter_at(rect);
    let accent = device.kind.accent();
    let meter_color = device
        .battery
        .map_or(accent, |percent| devices::battery_color(percent, dark));
    let anim_time = ui.ctx().input(|input| input.time) as f32;
    ui.ctx().request_repaint_after(Duration::from_millis(24));

    let card_radius = if view == View::List { 10.0 } else { 13.0 };
    let phase_seed = (index as f32 + 1.0) * 1.93;
    paint_aurora_card(
        &p,
        Id::new(("device-aurora-tex", &device.id)),
        rect,
        card_radius,
        meter_color,
        accent,
        dark,
        lift,
        false,
        anim_time,
        phase_seed,
    );

    // Sol tarafta kart yüksekliğiyle orantılı büyüyen kablolu/kablosuz tema duyarlı cihaz ikonu; pil varsa eşit boşluklu çerçeve.
    let max_h = (height - 16.0).clamp(30.0, 140.0);
    let max_w = (max_h * 1.15).min(width * 0.40).max(30.0);
    let frame_stroke = (max_h * 0.036).clamp(2.0, 3.6);
    let pad = (max_h * 0.10).clamp(4.0, 11.0);
    let (fill_w, fill_h) = devices::visual_fill(device.kind, device.connection);
    let avail_h = (max_h - frame_stroke - pad * 2.0).max(16.0);
    let avail_w = (max_w - frame_stroke - pad * 2.0).max(16.0);
    let icon_draw_size = (avail_h / fill_h).min(avail_w / fill_w);
    let vis_w = icon_draw_size * fill_w;
    let vis_h = icon_draw_size * fill_h;
    let outer_w = vis_w + pad * 2.0 + frame_stroke;
    let outer_h = vis_h + pad * 2.0 + frame_stroke;
    let slot_w = (max_h * 0.88).max(outer_w);
    let left_pad = 10.0;
    let icon_center = pos2(rect.left() + left_pad + slot_w * 0.5, rect.center().y);
    if let Some(percent) = device.battery {
        paint_frame_meter(
            &p,
            icon_center,
            vec2(outer_w, outer_h),
            frame_stroke,
            Some(f32::from(percent) / 100.0),
            meter_color,
            dark,
            anim_time,
        );
    }
    devices::paint_icon(&p, icon_center, icon_draw_size, device.kind, device.connection, dark);

    let content_left = rect.left() + left_pad + slot_w + 10.0;
    let content_right = rect.right() - 10.0;
    let content_width = (content_right - content_left).max(1.0);
    if content_width <= 4.0 {
        return;
    }

    let ink = if dark { Color32::from_rgb(248, 250, 252) } else { ui.visuals().text_color() };
    let muted = if dark { Color32::from_rgba_unmultiplied(226, 232, 240, 178) } else { theme::muted(ui) };

    let conn_label = tr(device.connection.label_key());
    let kind_label = tr(device.kind.label_key());
    let subtitle = if conn_label == kind_label {
        conn_label.to_owned()
    } else {
        format!("{conn_label} · {kind_label}")
    };

    let battery_badge = device
        .battery
        .map(|percent| trf("drive_percentage", &[("percent", percent.to_string())]));
    let battery_line = device
        .battery
        .map(|percent| trf("battery_level", &[("percent", percent.to_string())]));

    let cy = rect.center().y;
    if let Some(badge_text) = &battery_badge {
        let badge_font = 10.5;
        let badge_height = 20.0;
        let badge_width = ui.fonts(|fonts| {
            fonts
                .layout_no_wrap(badge_text.clone(), FontId::proportional(badge_font), ink)
                .size()
                .x
                .ceil()
        }) + 12.0;
        let badge_rect = Rect::from_min_max(
            pos2((content_right - badge_width).max(content_left), cy - badge_height * 0.5),
            pos2(content_right, cy + badge_height * 0.5),
        );
        paint_glass_badge(&p, badge_rect, badge_text, badge_font, meter_color, dark);
        let text_width = (badge_rect.left() - content_left - 6.0).max(1.0);
        paint_text(ui, &p, pos2(content_left, cy - 15.0), text_width, &device.name, 12.5, ink, true);
        paint_text(ui, &p, pos2(content_left, cy + 2.0), text_width, &subtitle, 10.5, muted, false);
    } else {
        paint_text(ui, &p, pos2(content_left, cy - 15.0), content_width, &device.name, 12.5, ink, true);
        paint_text(ui, &p, pos2(content_left, cy + 2.0), content_width, &subtitle, 10.5, muted, false);
    }

    let hover_tip = match &battery_line {
        Some(line) => format!("{}\n{}\n{}", device.name, subtitle, line),
        None => format!("{}\n{}", device.name, subtitle),
    };
    let _ = response.on_hover_text(hover_tip);
}

// Kart zemininde hafifçe yer değiştiren, vektörel yuvarlatılmış köşeli ve GPU bilinear filtreli aurora cam degrade çizer.
#[allow(clippy::too_many_arguments)]
fn paint_aurora_card(
    p: &egui::Painter,
    tex_key: Id,
    rect: Rect,
    corner_radius: f32,
    meter_color: Color32,
    accent: Color32,
    dark: bool,
    lift: f32,
    selected: bool,
    time: f32,
    seed: f32,
) {
    // Tam opak 64x28 aurora dokusu GPU bilinear filtresiyle ipeksi geçiş verir; dış sınır ise vektörel yuvarlatılmış dikdörtgendir.
    const W: usize = 64;
    const H: usize = 28;
    let rw = rect.width().max(1.0);
    let rh = rect.height().max(1.0);
    let aspect = rw / rh;

    // Kart içinde sakin sinüs yörüngelerinde hafifçe yer değiştiren 3 renk odağı.
    let b0 = (
        0.13 + 0.09 * (time * 0.36 + seed).sin(),
        0.24 + 0.16 * (time * 0.29 + seed).cos(),
    );
    let b1 = (
        0.58 + 0.14 * (time * 0.25 + seed * 0.7).cos(),
        0.48 + 0.18 * (time * 0.33 + seed * 1.1).sin(),
    );
    let b2 = (
        0.84 + 0.09 * (time * 0.22 + seed * 1.4 + 2.1).sin(),
        0.82 + 0.14 * (time * 0.28 + seed * 0.85).cos(),
    );

    // Koyu temada derin, zengin cam tonları; açık temada ferah pastel cam tonları.
    let (base, c0, c1, c2) = if dark {
        (
            [23.0_f32, 26.0, 35.0],
            [34.0_f32, 60.0, 88.0],
            [
                f32::from(meter_color.r()) * 0.42 + 22.0,
                f32::from(meter_color.g()) * 0.34 + 16.0,
                f32::from(meter_color.b()) * 0.28 + 12.0,
            ],
            [
                f32::from(accent.r()) * 0.26 + 14.0,
                f32::from(accent.g()) * 0.42 + 24.0,
                f32::from(accent.b()) * 0.50 + 32.0,
            ],
        )
    } else {
        (
            [240.0_f32, 244.0, 250.0],
            [188.0_f32, 218.0, 246.0],
            [
                f32::from(meter_color.r()) * 0.38 + 162.0,
                f32::from(meter_color.g()) * 0.34 + 154.0,
                f32::from(meter_color.b()) * 0.30 + 148.0,
            ],
            [
                f32::from(accent.r()) * 0.32 + 158.0,
                f32::from(accent.g()) * 0.38 + 168.0,
                f32::from(accent.b()) * 0.42 + 174.0,
            ],
        )
    };

    let mut pixels = Vec::with_capacity(W * H);
    for py in 0..H {
        let v = (py as f32 + 0.5) / H as f32;
        for px in 0..W {
            let u = (px as f32 + 0.5) / W as f32;

            // Orantılı mesafe hesabı ile dairesel, geniş ve yumuşak renk bulutları.
            let dx0 = (u - b0.0) * aspect;
            let dy0 = v - b0.1;
            let dx1 = (u - b1.0) * aspect;
            let dy1 = v - b1.1;
            let dx2 = (u - b2.0) * aspect;
            let dy2 = v - b2.1;

            let w0 = (-(dx0 * dx0 / 1.15 + dy0 * dy0 / 0.62)).exp() * if dark { 0.56 } else { 0.48 };
            let w1 = (-(dx1 * dx1 / 1.05 + dy1 * dy1 / 0.58)).exp() * if dark { 0.64 } else { 0.52 };
            let w2 = (-(dx2 * dx2 / 0.95 + dy2 * dy2 / 0.55)).exp() * if dark { 0.56 } else { 0.48 };

            // Sol üstten sağ alta çok hafif buzlu cam ışık geçişi.
            let sheen = ((1.0 - (u * 0.45 + v * 0.75)).clamp(0.0, 1.0)).powi(2) * if dark { 8.0 } else { 20.0 };
            let hover_boost = lift * if dark { 9.0 } else { 10.0 };

            let mut r = base[0];
            let mut g = base[1];
            let mut b = base[2];
            r = r + (c0[0] - r) * w0;
            g = g + (c0[1] - g) * w0;
            b = b + (c0[2] - b) * w0;
            r = r + (c1[0] - r) * w1;
            g = g + (c1[1] - g) * w1;
            b = b + (c1[2] - b) * w1;
            r = r + (c2[0] - r) * w2;
            g = g + (c2[1] - g) * w2;
            b = b + (c2[2] - b) * w2;

            if selected {
                let sel = if dark { 0.12 } else { 0.10 };
                r = r + (f32::from(meter_color.r()) - r) * sel;
                g = g + (f32::from(meter_color.g()) - g) * sel;
                b = b + (f32::from(meter_color.b()) - b) * sel;
            }

            r = (r + sheen + hover_boost).clamp(0.0, 255.0);
            g = (g + sheen + hover_boost).clamp(0.0, 255.0);
            b = (b + sheen + hover_boost).clamp(0.0, 255.0);

            pixels.push(Color32::from_rgb(r.round() as u8, g.round() as u8, b.round() as u8));
        }
    }

    let image = ColorImage {
        size: [W, H],
        pixels,
    };
    let ctx = p.ctx();
    let texture = if let Some(mut existing) = ctx.data(|data| data.get_temp::<TextureHandle>(tex_key)) {
        existing.set(image, TextureOptions::LINEAR);
        existing
    } else {
        let created = ctx.load_texture("card-aurora", image, TextureOptions::LINEAR);
        ctx.data_mut(|data| data.insert_temp(tex_key, created.clone()));
        created
    };

    // Kart hangi boyutta olursa olsun her 90° köşeyi sabit 12 açısal segmentle pürüzsüz çizer (düz kesik oluşmaz).
    let build_rounded_ring = |r_rect: Rect, radius: f32| -> Vec<Pos2> {
        const CORNER_SEGS: usize = 12;
        let rad = radius.clamp(0.0, r_rect.width().min(r_rect.height()) * 0.5);
        let corners = [
            (pos2(r_rect.right() - rad, r_rect.top() + rad), -FRAC_PI_2, 0.0),
            (pos2(r_rect.right() - rad, r_rect.bottom() - rad), 0.0, FRAC_PI_2),
            (pos2(r_rect.left() + rad, r_rect.bottom() - rad), FRAC_PI_2, PI),
            (pos2(r_rect.left() + rad, r_rect.top() + rad), PI, 3.0 * FRAC_PI_2),
        ];
        let mut pts = Vec::with_capacity(4 * (CORNER_SEGS + 1));
        for (c, a0, a1) in corners {
            for s in 0..=CORNER_SEGS {
                let a = a0 + (a1 - a0) * (s as f32 / CORNER_SEGS as f32);
                pts.push(pos2(c.x + rad * a.cos(), c.y + rad * a.sin()));
            }
        }
        pts
    };

    let inner_pts = build_rounded_ring(rect.shrink(0.5), (corner_radius - 0.5).max(1.0));
    let outer_pts = build_rounded_ring(rect.expand(0.5), corner_radius + 0.5);
    let mut mesh = Mesh::with_texture(texture.id());
    let center = rect.center();
    mesh.vertices.push(Vertex {
        pos: center,
        uv: pos2(0.5, 0.5),
        color: Color32::WHITE,
    });
    for (&inner_pos, &outer_pos) in inner_pts.iter().zip(outer_pts.iter()) {
        let iu = ((inner_pos.x - rect.left()) / rw).clamp(0.0, 1.0);
        let iv = ((inner_pos.y - rect.top()) / rh).clamp(0.0, 1.0);
        let ou = ((outer_pos.x - rect.left()) / rw).clamp(0.0, 1.0);
        let ov = ((outer_pos.y - rect.top()) / rh).clamp(0.0, 1.0);
        mesh.vertices.push(Vertex {
            pos: inner_pos,
            uv: pos2(iu, iv),
            color: Color32::WHITE,
        });
        mesh.vertices.push(Vertex {
            pos: outer_pos,
            uv: pos2(ou, ov),
            color: Color32::TRANSPARENT,
        });
    }
    let n = inner_pts.len() as u32;
    for i in 0..n {
        let next = (i + 1) % n;
        let i0 = 1 + i * 2;
        let o0 = i0 + 1;
        let i1 = 1 + next * 2;
        let o1 = i1 + 1;
        mesh.indices.extend_from_slice(&[0, i0, i1]);
        mesh.indices.extend_from_slice(&[i0, o0, o1, i0, o1, i1]);
    }
    p.add(egui::Shape::mesh(mesh));
}

// Doluluk çizgisi üzerinde akan 3 tonlu pürüzsüz degrade rengini üretir.
fn frame_gradient_color(base: Color32, dark: bool, phase: f32) -> Color32 {
    // Ana durum renginden uyumlu açık/sıcak ve derin/canlı kardeş tonlar türetir.
    let tone_a = base;
    let tone_b = if dark {
        base.lerp_to_gamma(Color32::from_rgb(255, 236, 179), 0.38)
    } else {
        base.lerp_to_gamma(Color32::WHITE, 0.32)
    };
    let tone_c = if dark {
        base.lerp_to_gamma(Color32::from_rgb(88, 122, 235), 0.28)
    } else {
        base.lerp_to_gamma(Color32::from_rgb(30, 58, 138), 0.26)
    };

    // 0..1 döngüsünde tone_a -> tone_b -> tone_c -> tone_a şeklinde yumuşak geçiş.
    let p = phase.rem_euclid(1.0) * 3.0;
    let smooth = |x: f32| x * x * (3.0 - 2.0 * x);
    if p < 1.0 {
        tone_a.lerp_to_gamma(tone_b, smooth(p))
    } else if p < 2.0 {
        tone_b.lerp_to_gamma(tone_c, smooth(p - 1.0))
    } else {
        tone_c.lerp_to_gamma(tone_a, smooth(p - 2.0))
    }
}

// Sürücü ikonunu her kenarından eşit uzaklıkta saran, ince, dikişsiz degrade akışlı dikdörtgen doluluk çerçevesini çizer.
#[allow(clippy::too_many_arguments)]
fn paint_frame_meter(
    p: &egui::Painter,
    center: Pos2,
    outer_size: egui::Vec2,
    thickness: f32,
    usage: Option<f32>,
    color: Color32,
    dark: bool,
    time: f32,
) {
    let frame_size = vec2((outer_size.x - thickness).max(12.0), (outer_size.y - thickness).max(12.0));
    let frame = Rect::from_center_size(center, frame_size);
    let min_side = frame_size.x.min(frame_size.y);
    let corner_radius = (min_side * 0.18).clamp(6.0, 18.0);

    // Arka plan dikdörtgen izi (buzlu cam boş kapasite yolu).
    let track_bg = if dark {
        Color32::from_rgba_unmultiplied(255, 255, 255, 34)
    } else {
        Color32::from_rgba_unmultiplied(15, 23, 42, 26)
    };
    p.rect_stroke(frame, corner_radius, Stroke::new(thickness, track_bg), StrokeKind::Middle);

    let Some(raw_usage) = usage else {
        return;
    };
    let clamped = raw_usage.clamp(0.0, 1.0);
    if clamped <= 0.001 {
        return;
    }

    // Dolu kısmı dikdörtgen çevresi boyunca saat 12 yönünden saat yönünde yüksek yoğunlukta örnekler.
    let samples = ((clamped * 144.0).ceil() as usize).clamp(24, 144);
    let mut points = Vec::with_capacity(samples + 1);
    for step in 0..=samples {
        let t = clamped * (step as f32 / samples as f32);
        points.push(rounded_rect_perimeter_point(frame, corner_radius, t));
    }

    // 4-şeritli anti-aliased (1px şeffaf kenar yumuşatmalı) vertex-renkli mesh ile pürüzsüz köşeler ve sıfır ek yeri elde edilir.
    let scroll = time * 0.32;
    let color_at = |t: f32| frame_gradient_color(color, dark, t * 1.35 - scroll);
    let feather = 1.0_f32;
    let inner_hw = (thickness * 0.5 - feather * 0.5).max(0.4);
    let outer_hw = inner_hw + feather;
    let mut mesh = Mesh::default();
    let mut normals = Vec::with_capacity(points.len());

    for i in 0..points.len() {
        let prev = if i > 0 { points[i - 1] } else { points[i] };
        let next = if i + 1 < points.len() { points[i + 1] } else { points[i] };
        let dir = next - prev;
        let len = dir.length().max(1e-4);
        let tangent = dir / len;
        let normal = vec2(-tangent.y, tangent.x);
        normals.push((tangent, normal));

        let t = clamped * (i as f32 / samples as f32);
        let col = color_at(t);
        let clear = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 0);
        // 0: sol-dış AA (şeffaf), 1: sol gövde (opak), 2: sağ gövde (opak), 3: sağ-dış AA (şeffaf).
        mesh.vertices.push(Vertex { pos: points[i] - normal * outer_hw, uv: Pos2::ZERO, color: clear });
        mesh.vertices.push(Vertex { pos: points[i] - normal * inner_hw, uv: Pos2::ZERO, color: col });
        mesh.vertices.push(Vertex { pos: points[i] + normal * inner_hw, uv: Pos2::ZERO, color: col });
        mesh.vertices.push(Vertex { pos: points[i] + normal * outer_hw, uv: Pos2::ZERO, color: clear });
    }

    for i in 0..samples {
        let a = (i * 4) as u32;
        let b = a + 4;
        for lane in 0..3_u32 {
            let p0 = a + lane;
            let p1 = a + lane + 1;
            let q0 = b + lane;
            let q1 = b + lane + 1;
            mesh.indices.extend_from_slice(&[p0, q0, q1, p0, q1, p1]);
        }
    }

    // Tam dolu değilse başlangıç ve bitiş uçlarına aynı anti-aliasing eteğine sahip dış yarım daire kapak ekler.
    if clamped < 0.999 {
        const CAP_STEPS: usize = 10;
        let mut append_half_cap = |anchor: Pos2, outward: egui::Vec2, normal: egui::Vec2, col: Color32| {
            let clear = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 0);
            let center_idx = mesh.vertices.len() as u32;
            mesh.vertices.push(Vertex { pos: anchor, uv: Pos2::ZERO, color: col });
            let rim_start = mesh.vertices.len() as u32;
            for step in 0..=CAP_STEPS {
                let angle = -FRAC_PI_2 + PI * (step as f32 / CAP_STEPS as f32);
                let unit = outward * angle.cos() + normal * angle.sin();
                mesh.vertices.push(Vertex { pos: anchor + unit * inner_hw, uv: Pos2::ZERO, color: col });
                mesh.vertices.push(Vertex { pos: anchor + unit * outer_hw, uv: Pos2::ZERO, color: clear });
            }
            for step in 0..CAP_STEPS as u32 {
                let i0 = rim_start + step * 2;
                let o0 = i0 + 1;
                let i1 = i0 + 2;
                let o1 = i0 + 3;
                mesh.indices.extend_from_slice(&[center_idx, i0, i1]);
                mesh.indices.extend_from_slice(&[i0, o0, o1, i0, o1, i1]);
            }
        };

        let (start_tangent, start_normal) = normals[0];
        append_half_cap(points[0], -start_tangent, start_normal, color_at(0.0));
        let last = points.len() - 1;
        let (end_tangent, end_normal) = normals[last];
        append_half_cap(points[last], end_tangent, end_normal, color_at(clamped));
    }

    p.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_click_selects_and_double_click_opens_only_the_clicked_drive() {
        let ctx = egui::Context::default();
        let mut list = List::default();
        list.drives.insert('C', Drive::default());
        list.drives.insert('D', Drive::default());
        let mut frame = |time, pointer: Option<(Pos2, egui::PointerButton, bool)>| {
            let events = pointer.map_or_else(Vec::new, |(pos, button, pressed)| vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE },
            ]);
            let mut action = None;
            let _ = ctx.run(egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760.0, 260.0))),
                events,
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    action = list.show_cards(ui, View::Grid, 72, false);
                });
            });
            (list.selected, action)
        };
        let first = pos2(40.0, 35.0);
        let second = pos2(460.0, 35.0);
        let primary = egui::PointerButton::Primary;
        let middle = egui::PointerButton::Middle;
        frame(0.0, None);
        frame(1.0, Some((first, primary, true)));
        assert_eq!(frame(1.04, Some((first, primary, false))), (Some('C'), None));
        frame(2.0, Some((second, primary, true)));
        assert_eq!(frame(2.04, Some((second, primary, false))), (Some('D'), None));
        frame(2.12, Some((second, primary, true)));
        assert_eq!(frame(2.16, Some((second, primary, false))), (Some('D'), Some((root('D'), false))));
        frame(3.0, Some((first, middle, true)));
        assert_eq!(frame(3.04, Some((first, middle, false))).1, Some((root('C'), true)));
    }

    #[test]
    fn drive_letters_and_capacity_handle_unavailable_or_inconsistent_sizes() {
        assert_eq!(letters(0b1100 | (1 << 25)).collect::<Vec<_>>(), ['C', 'D', 'Z']);
        assert_eq!(root('C'), PathBuf::from(r"C:\"));
        assert!(Capacity::new(0, 0).is_none());
        assert_eq!(Capacity::new(100, 110).unwrap().used(), 0);
        assert_eq!(Capacity::new(100, 25).unwrap().fraction(), 0.75);
        assert_eq!(sanitize_drive_name("HonorSuite\u{4E2D}\u{6587}\0 "), Some("HonorSuite".to_owned()));
        assert_eq!(sanitize_drive_name("Yerel Disk ŞİÖÜ"), Some("Yerel Disk ŞİÖÜ".to_owned()));
        assert_eq!(sanitize_drive_name("   \u{0000} "), None);
        // Simge boyutu arttıkça doluluk çerçevesi boyutunun da büyüdüğünü doğrular.
        assert!(ring_diameter_for(View::Grid, 128) > ring_diameter_for(View::Grid, 72));
        assert!(ring_diameter_for(View::Grid, 72) > ring_diameter_for(View::Details, 72));
        assert!(ring_diameter_for(View::Details, 72) > ring_diameter_for(View::List, 72));

        // Yuvarlatılmış dörtgen çevre noktalarının saat 12'den başlayıp saat yönünde simetrik döndüğünü doğrular.
        let square = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0));
        let top = rounded_rect_perimeter_point(square, 16.0, 0.0);
        let right = rounded_rect_perimeter_point(square, 16.0, 0.25);
        let bottom = rounded_rect_perimeter_point(square, 16.0, 0.5);
        let left = rounded_rect_perimeter_point(square, 16.0, 0.75);
        let end = rounded_rect_perimeter_point(square, 16.0, 1.0);
        assert!((top.x - 50.0).abs() < 0.1 && top.y.abs() < 0.1);
        assert!((right.x - 100.0).abs() < 0.1 && (right.y - 50.0).abs() < 0.1);
        assert!((bottom.x - 50.0).abs() < 0.1 && (bottom.y - 100.0).abs() < 0.1);
        assert!(left.x.abs() < 0.1 && (left.y - 50.0).abs() < 0.1);
        assert!((end.x - 50.0).abs() < 0.1 && end.y.abs() < 0.1);
    }
}
