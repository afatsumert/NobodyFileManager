use eframe::egui::{self, Color32, ColorImage, Id, Painter, Pos2, Rect, TextureHandle, Ui, vec2};
use image::ImageFormat;
use resvg::{tiny_skia, usvg};
use std::{
    collections::BTreeMap,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};

const REFRESH_INTERVAL: Duration = Duration::from_secs(10);

// Koyu ve açık tema için gömülü 256x256 şeffaf PNG cihaz ikonları (kablolu / kablosuz).
const HEADPHONES_WIRED_DARK: &[u8] = include_bytes!("../assets/icons/device-headphones-wired-dark.png");
const HEADPHONES_WIRED_LIGHT: &[u8] = include_bytes!("../assets/icons/device-headphones-wired-light.png");
const HEADPHONES_WIRELESS_DARK: &[u8] = include_bytes!("../assets/icons/device-headphones-wireless-dark.png");
const HEADPHONES_WIRELESS_LIGHT: &[u8] = include_bytes!("../assets/icons/device-headphones-wireless-light.png");
const MICROPHONE_DARK: &[u8] = include_bytes!("../assets/icons/device-microphone-dark.png");
const MICROPHONE_LIGHT: &[u8] = include_bytes!("../assets/icons/device-microphone-light.png");
const KEYBOARD_WIRED_DARK: &[u8] = include_bytes!("../assets/icons/device-keyboard-wired-dark.png");
const KEYBOARD_WIRED_LIGHT: &[u8] = include_bytes!("../assets/icons/device-keyboard-wired-light.png");
const KEYBOARD_WIRELESS_DARK: &[u8] = include_bytes!("../assets/icons/device-keyboard-wireless-dark.png");
const KEYBOARD_WIRELESS_LIGHT: &[u8] = include_bytes!("../assets/icons/device-keyboard-wireless-light.png");
const MOUSE_WIRED_DARK: &[u8] = include_bytes!("../assets/icons/device-mouse-wired-dark.png");
const MOUSE_WIRED_LIGHT: &[u8] = include_bytes!("../assets/icons/device-mouse-wired-light.png");
const MOUSE_WIRELESS_DARK: &[u8] = include_bytes!("../assets/icons/device-mouse-wireless-dark.png");
const MOUSE_WIRELESS_LIGHT: &[u8] = include_bytes!("../assets/icons/device-mouse-wireless-light.png");
const GAMEPAD_DARK: &[u8] = include_bytes!("../assets/icons/device-gamepad-dark.png");
const GAMEPAD_LIGHT: &[u8] = include_bytes!("../assets/icons/device-gamepad-light.png");
const GENERIC_DARK: &[u8] = include_bytes!("../assets/icons/device-generic-dark.png");
const GENERIC_LIGHT: &[u8] = include_bytes!("../assets/icons/device-generic-light.png");

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeviceKind {
    Headphones,
    Microphone,
    Keyboard,
    Mouse,
    Gamepad,
    Phone,
    Speaker,
    Camera,
    Bluetooth,
    UsbDevice,
}

impl DeviceKind {
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Headphones => "device_headphones",
            Self::Microphone => "device_microphone",
            Self::Keyboard => "device_keyboard",
            Self::Mouse => "device_mouse",
            Self::Gamepad => "device_gamepad",
            Self::Phone => "device_phone",
            Self::Speaker => "device_speaker",
            Self::Camera => "device_camera",
            Self::Bluetooth => "device_bluetooth",
            Self::UsbDevice => "device_usb",
        }
    }

    pub fn accent(self) -> Color32 {
        match self {
            Self::Headphones | Self::Speaker => Color32::from_rgb(122, 168, 248),
            Self::Microphone => Color32::from_rgb(236, 146, 118),
            Self::Keyboard => Color32::from_rgb(154, 138, 240),
            Self::Mouse => Color32::from_rgb(82, 206, 184),
            Self::Gamepad => Color32::from_rgb(232, 136, 194),
            Self::Phone => Color32::from_rgb(104, 186, 242),
            Self::Camera => Color32::from_rgb(235, 178, 102),
            Self::Bluetooth => Color32::from_rgb(96, 165, 250),
            Self::UsbDevice => Color32::from_rgb(94, 198, 170),
        }
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConnectionKind {
    Bluetooth,
    Wireless,
    Usb,
    Wired,
}

impl ConnectionKind {
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Bluetooth => "device_bluetooth",
            Self::Wireless => "device_wireless",
            Self::Usb => "device_usb",
            Self::Wired => "device_wired",
        }
    }

    pub fn is_wireless(self) -> bool {
        matches!(self, Self::Bluetooth | Self::Wireless)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectedDevice {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub connection: ConnectionKind,
    pub battery: Option<u8>,
}

#[derive(Default)]
pub struct Monitor {
    devices: Vec<ConnectedDevice>,
    checked: Option<Instant>,
    pending: Option<Receiver<Vec<ConnectedDevice>>>,
}

impl Monitor {
    pub fn refresh(&mut self) {
        self.checked = None;
    }

    pub fn devices(&self) -> &[ConnectedDevice] {
        &self.devices
    }

    pub fn poll(&mut self, ui: &Ui, now: Instant) {
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(list) => {
                    self.devices = list;
                }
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
        if thread::Builder::new()
            .name("nfm-devices".to_owned())
            .spawn(move || {
                let _ = send.send(enumerate_connected_devices());
                ctx.request_repaint();
            })
            .is_ok()
        {
            self.pending = Some(receive);
        } else {
            self.checked = Some(now);
        }
    }
}

// Pil yüzdesine göre renk seçer: %50+ yeşil/turkuaz, %20-49 kehribar, <%20 mercan kırmızısı.
pub fn battery_color(percent: u8, dark: bool) -> Color32 {
    if percent <= 20 {
        if dark {
            Color32::from_rgb(238, 102, 102)
        } else {
            Color32::from_rgb(212, 62, 62)
        }
    } else if percent < 50 {
        if dark {
            Color32::from_rgb(238, 174, 62)
        } else {
            Color32::from_rgb(202, 132, 18)
        }
    } else if dark {
        Color32::from_rgb(76, 212, 148)
    } else {
        Color32::from_rgb(28, 158, 98)
    }
}

// Cihaz türü, bağlantı biçimi (kablolu/kablosuz) ve temaya göre gömülü PNG ikon baytlarını döndürür.
fn embedded_png(kind: DeviceKind, connection: ConnectionKind, dark: bool) -> Option<&'static [u8]> {
    let wireless = connection.is_wireless();
    match (kind, wireless, dark) {
        (DeviceKind::Headphones, true, true) => Some(HEADPHONES_WIRELESS_DARK),
        (DeviceKind::Headphones, true, false) => Some(HEADPHONES_WIRELESS_LIGHT),
        (DeviceKind::Headphones, false, true) => Some(HEADPHONES_WIRED_DARK),
        (DeviceKind::Headphones, false, false) => Some(HEADPHONES_WIRED_LIGHT),
        (DeviceKind::Microphone, _, true) => Some(MICROPHONE_DARK),
        (DeviceKind::Microphone, _, false) => Some(MICROPHONE_LIGHT),
        (DeviceKind::Keyboard, true, true) => Some(KEYBOARD_WIRELESS_DARK),
        (DeviceKind::Keyboard, true, false) => Some(KEYBOARD_WIRELESS_LIGHT),
        (DeviceKind::Keyboard, false, true) => Some(KEYBOARD_WIRED_DARK),
        (DeviceKind::Keyboard, false, false) => Some(KEYBOARD_WIRED_LIGHT),
        (DeviceKind::Mouse, true, true) => Some(MOUSE_WIRELESS_DARK),
        (DeviceKind::Mouse, true, false) => Some(MOUSE_WIRELESS_LIGHT),
        (DeviceKind::Mouse, false, true) => Some(MOUSE_WIRED_DARK),
        (DeviceKind::Mouse, false, false) => Some(MOUSE_WIRED_LIGHT),
        (DeviceKind::Gamepad, _, true) => Some(GAMEPAD_DARK),
        (DeviceKind::Gamepad, _, false) => Some(GAMEPAD_LIGHT),
        (DeviceKind::Bluetooth | DeviceKind::UsbDevice, _, true) => Some(GENERIC_DARK),
        (DeviceKind::Bluetooth | DeviceKind::UsbDevice, _, false) => Some(GENERIC_LIGHT),
        _ => None,
    }
}

// Cihaz ikonunun 256x256 kutusu içindeki gerçek görünür genişlik/yükseklik oranlarını döndürür.
pub fn visual_fill(kind: DeviceKind, connection: ConnectionKind) -> (f32, f32) {
    let wireless = connection.is_wireless();
    match (kind, wireless) {
        (DeviceKind::Headphones, true) => (0.824, 0.922),
        (DeviceKind::Headphones, false) => (0.648, 0.922),
        (DeviceKind::Microphone, _) => (0.383, 0.922),
        (DeviceKind::Keyboard, true) => (0.922, 0.512),
        (DeviceKind::Keyboard, false) => (0.922, 0.715),
        (DeviceKind::Mouse, true) => (0.504, 0.922),
        (DeviceKind::Mouse, false) => (0.414, 0.922),
        (DeviceKind::Gamepad, _) => (0.922, 0.648),
        (DeviceKind::Bluetooth | DeviceKind::UsbDevice, _) => (0.922, 0.754),
        _ => (0.76, 0.76),
    }
}

fn decode_png_icon(bytes: &[u8]) -> Option<ColorImage> {
    let rgba = image::load_from_memory_with_format(bytes, ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        rgba.as_raw(),
    ))
}

// Cihaz türü, bağlantı (kablolu/kablosuz) ve temaya göre özel PNG veya yedek vektörel ikonu çizer.
pub fn paint_icon(
    painter: &Painter,
    center: Pos2,
    size: f32,
    kind: DeviceKind,
    connection: ConnectionKind,
    dark: bool,
) {
    let ctx = painter.ctx();
    let key = Id::new(("connected-device-icon", kind, connection, dark));
    let texture = ctx.data(|data| data.get_temp::<TextureHandle>(key)).or_else(|| {
        let color_image = if let Some(bytes) = embedded_png(kind, connection, dark) {
            decode_png_icon(bytes)?
        } else {
            let pixmap = render_temp_svg(kind, dark)?;
            ColorImage::from_rgba_premultiplied(
                [pixmap.width() as usize, pixmap.height() as usize],
                pixmap.data(),
            )
        };
        let texture = ctx.load_texture("device-icon", color_image, egui::TextureOptions::LINEAR);
        ctx.data_mut(|data| data.insert_temp(key, texture.clone()));
        Some(texture)
    });
    if let Some(texture) = texture {
        painter.image(
            texture.id(),
            Rect::from_center_size(center, vec2(size, size)),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
}

fn render_temp_svg(kind: DeviceKind, dark: bool) -> Option<tiny_skia::Pixmap> {
    let (stroke_main, fill_soft, accent_hex) = if dark {
        ("#e2e8f0", "rgba(255,255,255,0.12)", "#93c5fd")
    } else {
        ("#1e293b", "rgba(15,23,42,0.08)", "#2563eb")
    };
    let glyph = match kind {
        DeviceKind::Headphones => format!(
            r##"<path d="M22 60v-8a26 26 0 0 1 52 0v8" fill="none" stroke="{stroke_main}" stroke-width="5.5" stroke-linecap="round"/>
            <rect x="16" y="54" width="14" height="24" rx="6" fill="{fill_soft}" stroke="{stroke_main}" stroke-width="4.5"/>
            <rect x="66" y="54" width="14" height="24" rx="6" fill="{fill_soft}" stroke="{stroke_main}" stroke-width="4.5"/>
            <path d="M23 62v8M73 62v8" stroke="{accent_hex}" stroke-width="3" stroke-linecap="round"/>"##
        ),
        DeviceKind::Microphone => format!(
            r##"<rect x="36" y="14" width="24" height="42" rx="12" fill="{fill_soft}" stroke="{stroke_main}" stroke-width="4.5"/>
            <path d="M26 44a22 22 0 0 0 44 0M48 66v14M34 80h28" fill="none" stroke="{stroke_main}" stroke-width="4.5" stroke-linecap="round"/>"##
        ),
        DeviceKind::Keyboard => format!(
            r##"<rect x="12" y="28" width="72" height="42" rx="9" fill="{fill_soft}" stroke="{stroke_main}" stroke-width="4.5"/>
            <path d="M23 41h6m7 0h6m7 0h6m7 0h6M23 51h6m7 0h6m7 0h6m7 0h6" stroke="{stroke_main}" stroke-width="4" stroke-linecap="round"/>
            <path d="M31 61h34" stroke="{accent_hex}" stroke-width="4" stroke-linecap="round"/>"##
        ),
        DeviceKind::Mouse => format!(
            r##"<rect x="28" y="14" width="40" height="68" rx="20" fill="{fill_soft}" stroke="{stroke_main}" stroke-width="4.5"/>
            <path d="M48 16v22" stroke="{stroke_main}" stroke-width="3.5"/>
            <rect x="44" y="26" width="8" height="14" rx="4" fill="{accent_hex}"/>"##
        ),
        DeviceKind::Gamepad => format!(
            r##"<path d="M22 36h52c9 0 14 10 12 24-1 8-6 14-12 14-5 0-9-4-13-9H35c-4 5-8 9-13 9-6 0-11-6-12-14-2-14 3-24 12-24z" fill="{fill_soft}" stroke="{stroke_main}" stroke-width="4.5" stroke-linejoin="round"/>
            <path d="M30 47v12M24 53h12" stroke="{stroke_main}" stroke-width="4" stroke-linecap="round"/>
            <circle cx="64" cy="49" r="3" fill="{accent_hex}"/>
            <circle cx="71" cy="55" r="3" fill="{stroke_main}"/>"##
        ),
        DeviceKind::Phone => format!(
            r##"<rect x="27" y="12" width="42" height="72" rx="9" fill="{fill_soft}" stroke="{stroke_main}" stroke-width="4.5"/>
            <path d="M41 20h14" stroke="{stroke_main}" stroke-width="3.2" stroke-linecap="round"/>
            <circle cx="48" cy="75" r="3" fill="{accent_hex}"/>"##
        ),
        DeviceKind::Speaker => format!(
            r##"<rect x="24" y="14" width="48" height="68" rx="10" fill="{fill_soft}" stroke="{stroke_main}" stroke-width="4.5"/>
            <circle cx="48" cy="31" r="6" fill="none" stroke="{stroke_main}" stroke-width="4"/>
            <circle cx="48" cy="59" r="14" fill="none" stroke="{stroke_main}" stroke-width="4.5"/>
            <circle cx="48" cy="59" r="4.5" fill="{accent_hex}"/>"##
        ),
        DeviceKind::Camera => format!(
            r##"<path d="M16 32h14l6-9h24l6 9h14a6 6 0 0 1 6 6v32a6 6 0 0 1-6 6H16a6 6 0 0 1-6-6V38a6 6 0 0 1 6-6z" fill="{fill_soft}" stroke="{stroke_main}" stroke-width="4.5" stroke-linejoin="round"/>
            <circle cx="48" cy="54" r="14" fill="none" stroke="{stroke_main}" stroke-width="4.5"/>
            <circle cx="48" cy="54" r="5" fill="{accent_hex}"/>"##
        ),
        DeviceKind::Bluetooth => format!(
            r##"<path d="M34 30l30 34-16 16V16l16 16-30 34" fill="none" stroke="{accent_hex}" stroke-width="5.5" stroke-linecap="round" stroke-linejoin="round"/>"##
        ),
        DeviceKind::UsbDevice => format!(
            r##"<path d="M48 78V22M48 22l-8 10h16l-8-10z" fill="{accent_hex}" stroke="{stroke_main}" stroke-width="4" stroke-linejoin="round"/>
            <path d="M48 56l-16-10v-8M48 48l16-10v-6" fill="none" stroke="{stroke_main}" stroke-width="4" stroke-linecap="round"/>
            <circle cx="32" cy="34" r="4.5" fill="{stroke_main}"/>
            <rect x="60" y="25" width="8" height="8" rx="2" fill="{accent_hex}"/>
            <circle cx="48" cy="78" r="5.5" fill="{stroke_main}"/>"##
        ),
    };
    let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 96 96">{glyph}</svg>"##);
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(96, 96)?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    Some(pixmap)
}

// --- Windows CfgMgr32 PnP FFI ---

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DevPropKey {
    fmtid: Guid,
    pid: u32,
}

const CR_SUCCESS: u32 = 0;
const CM_GETIDLIST_FILTER_PRESENT: u32 = 0x0000_0100;
const CM_LOCATE_DEVNODE_NORMAL: u32 = 0;
const DN_HAS_PROBLEM: u32 = 0x0000_0400;
const DEVPROP_TYPE_BYTE: u32 = 0x0000_0003;
const DEVPROP_TYPE_GUID: u32 = 0x0000_000D;
const DEVPROP_TYPE_BOOLEAN: u32 = 0x0000_0011;
const DEVPROP_TYPE_STRING: u32 = 0x0000_0012;

const DEVPKEY_DEVICE_DESC: DevPropKey = DevPropKey {
    fmtid: Guid { data1: 0xA45C_254E, data2: 0xDF1C, data3: 0x4EFD, data4: [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0] },
    pid: 2,
};
const DEVPKEY_DEVICE_CLASS: DevPropKey = DevPropKey {
    fmtid: Guid { data1: 0xA45C_254E, data2: 0xDF1C, data3: 0x4EFD, data4: [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0] },
    pid: 9,
};
const DEVPKEY_DEVICE_FRIENDLY_NAME: DevPropKey = DevPropKey {
    fmtid: Guid { data1: 0xA45C_254E, data2: 0xDF1C, data3: 0x4EFD, data4: [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0] },
    pid: 14,
};
// USB ve 2.4 GHz alıcılı cihazların firmware tarafından bildirilen gerçek ürün adı.
const DEVPKEY_DEVICE_BUS_REPORTED_DESC: DevPropKey = DevPropKey {
    fmtid: Guid { data1: 0x540B_947E, data2: 0x8B40, data3: 0x45BC, data4: [0xA8, 0xA2, 0x6A, 0x0B, 0x89, 0x4C, 0xBD, 0xA2] },
    pid: 4,
};
const DEVPKEY_DEVICE_CONTAINER_ID: DevPropKey = DevPropKey {
    fmtid: Guid { data1: 0x8C7E_D206, data2: 0x3F8A, data3: 0x4827, data4: [0xB3, 0xAB, 0xAE, 0x9E, 0x1F, 0xAE, 0xFC, 0x6C] },
    pid: 2,
};
const DEVPKEY_DEVICE_IN_LOCAL_MACHINE_CONTAINER: DevPropKey = DevPropKey {
    fmtid: Guid { data1: 0x8C7E_D206, data2: 0x3F8A, data3: 0x4827, data4: [0xB3, 0xAB, 0xAE, 0x9E, 0x1F, 0xAE, 0xFC, 0x6C] },
    pid: 4,
};
const DEVPKEY_BLUETOOTH_BATTERY: DevPropKey = DevPropKey {
    fmtid: Guid { data1: 0x104E_A319, data2: 0x6EE2, data3: 0x4701, data4: [0xBD, 0x47, 0x8D, 0xDB, 0xF4, 0x25, 0xBB, 0xE5] },
    pid: 2,
};
const DEVPKEY_BLUETOOTH_CONNECTED: DevPropKey = DevPropKey {
    fmtid: Guid { data1: 0x83DA_6326, data2: 0x97A6, data3: 0x4088, data4: [0x94, 0x53, 0xA1, 0x92, 0x3F, 0x57, 0x3B, 0x29] },
    pid: 15,
};

#[link(name = "cfgmgr32")]
unsafe extern "system" {
    fn CM_Get_Device_ID_List_SizeW(pul_len: *mut u32, psz_filter: *const u16, ul_flags: u32) -> u32;
    fn CM_Get_Device_ID_ListW(psz_filter: *const u16, buffer: *mut u16, buffer_len: u32, ul_flags: u32) -> u32;
    fn CM_Locate_DevNodeW(pdn_dev_inst: *mut u32, p_device_id: *const u16, ul_flags: u32) -> u32;
    fn CM_Get_DevNode_Status(pul_status: *mut u32, pul_problem_number: *mut u32, dn_dev_inst: u32, ul_flags: u32) -> u32;
    fn CM_Get_DevNode_PropertyW(
        dn_dev_inst: u32,
        property_key: *const DevPropKey,
        property_type: *mut u32,
        property_buffer: *mut u8,
        property_buffer_size: *mut u32,
        ul_flags: u32,
    ) -> u32;
}

fn read_prop_bytes(devinst: u32, key: &DevPropKey) -> Option<(u32, Vec<u8>)> {
    let mut prop_type = 0_u32;
    let mut size = 0_u32;
    let _ = unsafe {
        CM_Get_DevNode_PropertyW(devinst, key, &mut prop_type, std::ptr::null_mut(), &mut size, 0)
    };
    if size == 0 || size > 16_384 {
        return None;
    }
    let mut buf = vec![0_u8; size as usize];
    let cr = unsafe {
        CM_Get_DevNode_PropertyW(devinst, key, &mut prop_type, buf.as_mut_ptr(), &mut size, 0)
    };
    if cr != CR_SUCCESS {
        return None;
    }
    buf.truncate(size as usize);
    Some((prop_type, buf))
}

fn read_prop_string(devinst: u32, key: &DevPropKey) -> Option<String> {
    let (prop_type, buf) = read_prop_bytes(devinst, key)?;
    if prop_type != DEVPROP_TYPE_STRING || buf.len() < 2 {
        return None;
    }
    let wide: Vec<u16> = buf
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    let text = String::from_utf16_lossy(&wide).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn read_prop_bool(devinst: u32, key: &DevPropKey) -> Option<bool> {
    let (prop_type, buf) = read_prop_bytes(devinst, key)?;
    if prop_type != DEVPROP_TYPE_BOOLEAN || buf.is_empty() {
        return None;
    }
    Some(buf[0] != 0)
}

fn read_prop_u8(devinst: u32, key: &DevPropKey) -> Option<u8> {
    let (prop_type, buf) = read_prop_bytes(devinst, key)?;
    if prop_type != DEVPROP_TYPE_BYTE || buf.is_empty() {
        return None;
    }
    Some(buf[0])
}

fn read_prop_guid(devinst: u32, key: &DevPropKey) -> Option<[u8; 16]> {
    let (prop_type, buf) = read_prop_bytes(devinst, key)?;
    if prop_type != DEVPROP_TYPE_GUID || buf.len() != 16 {
        return None;
    }
    let mut out = [0_u8; 16];
    out.copy_from_slice(&buf);
    Some(out)
}

fn format_guid(bytes: [u8; 16]) -> String {
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[derive(Default)]
struct RawGroup {
    id: String,
    best_name: Option<(u8, String)>,
    classes: Vec<String>,
    is_bluetooth: bool,
    is_usb: bool,
    is_storage_or_display: bool,
    has_audio_capture: bool,
    has_audio_render: bool,
    has_xinput: bool,
    keyboard_nodes: usize,
    mouse_nodes: usize,
    connected_flag: Option<bool>,
    battery: Option<u8>,
}

// Windows'un jenerik sürücü/servis adlarını ayıklar ve gerçek cihaz adına yüksek puan verir.
fn name_quality(name: &str, instance_id: &str) -> u8 {
    let lower = name.to_lowercase();
    let generic_fragments = [
        "bluetooth le genel",
        "generic attribute",
        "aygıt bilgileri hizmeti",
        "device information service",
        "hid uyumlu",
        "hid-compliant",
        "usb giriş aygıtı",
        "usb input device",
        "usb bileşik aygıt",
        "usb composite device",
        "usb yığın depolama",
        "usb mass storage",
        "microsoft bluetooth",
        "avrcp",
        "genel usb hub",
        "generic usb hub",
        "usb kök hub",
        "usb root hub",
        "hid klavye aygıtı",
        "hid keyboard device",
        "hid uyumlu fare",
        "hid-compliant mouse",
        "sistem denetleyicisi",
        "tüketici denetimi",
        "satıcı tarafından tanımlanan",
        "hands-free ag audio",
        "hands-free",
        "a2dp snk",
        "stereo",
    ];
    if generic_fragments.iter().any(|frag| lower.contains(frag)) {
        return 1;
    }
    let upper_id = instance_id.to_uppercase();
    if upper_id.starts_with(r"BTHLE\DEV_") || upper_id.starts_with(r"BTHENUM\DEV_") || upper_id.starts_with(r"WPD\") {
        return 6;
    }
    if upper_id.starts_with(r"USB\VID_") {
        return 5;
    }
    if upper_id.starts_with(r"USB\") || upper_id.starts_with(r"SWD\WPDBUSENUM\") {
        return 4;
    }
    3
}

fn clean_device_name(raw: &str) -> String {
    let mut name = raw.trim().to_owned();
    if let Some(inner) = name.strip_prefix("Controller (").and_then(|s| s.strip_suffix(')')) {
        if !inner.trim().is_empty() {
            name = inner.trim().to_owned();
        }
    }
    for suffix in [" Hands-Free AG Audio", " Hands-Free", " A2DP SNK", " Avrcp Transport", " Stereo"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            if !stripped.trim().is_empty() {
                name = stripped.trim().to_owned();
            }
        }
    }
    name
}

// Evrensel PnP sınıfları, ses giriş/çıkış yönü ve standart terimlerle cihaz türünü belirler.
fn classify_device(group: &RawGroup, name: &str) -> DeviceKind {
    let lower = name.to_lowercase();
    let has_class = |target: &str| group.classes.iter().any(|c| c.eq_ignore_ascii_case(target));

    if has_class("WPD")
        || (!lower.contains("headphone")
            && (lower.contains("phone")
                || lower.contains("mobile device")
                || lower.contains("android")
                || lower.contains("mtp")))
    {
        return DeviceKind::Phone;
    }
    if group.has_xinput
        || has_class("XnaComposite")
        || has_class("XboxComposite")
        || lower.contains("gamepad")
        || lower.contains("controller")
        || lower.contains("joystick")
        || lower.contains("xbox")
        || lower.contains("dualsense")
        || lower.contains("dualshock")
    {
        return DeviceKind::Gamepad;
    }
    if has_class("Camera") || has_class("Image") || lower.contains("webcam") || lower.contains("camera") || lower.contains("kamera") {
        return DeviceKind::Camera;
    }
    // Ses giriş/çıkış uç noktaları: mikrofon (Capture) varsa ve cihaz adı kulaklık/headset değilse Microphone olarak sınıflandırır.
    if lower.contains("mic") || lower.contains("mikrofon") || lower.contains("condenser") {
        return DeviceKind::Microphone;
    }
    if lower.contains("speaker") || lower.contains("hoparlör") || lower.contains("soundbar") {
        return DeviceKind::Speaker;
    }
    if lower.contains("headset")
        || lower.contains("headphone")
        || lower.contains("kulak")
        || lower.contains("earbud")
        || lower.contains("airpods")
        || lower.contains("buds")
    {
        return DeviceKind::Headphones;
    }
    if group.has_audio_capture {
        return DeviceKind::Microphone;
    }
    // Fare ve klavye ayrımı (makro tuşlu farelerde her iki HID sınıfı da bulunabilir).
    if lower.contains("mouse") || lower.contains("fare") || lower.contains("gaming ms") {
        return DeviceKind::Mouse;
    }
    if lower.contains("keyboard") || lower.contains("klavye") || lower.contains(" kb") || lower.ends_with("kb") {
        return DeviceKind::Keyboard;
    }
    if has_class("Mouse") && !has_class("Keyboard") {
        return DeviceKind::Mouse;
    }
    if has_class("Keyboard") && !has_class("Mouse") {
        return DeviceKind::Keyboard;
    }
    if has_class("Mouse") && has_class("Keyboard") {
        return if group.mouse_nodes > group.keyboard_nodes {
            DeviceKind::Mouse
        } else {
            DeviceKind::Keyboard
        };
    }
    if group.has_audio_render || has_class("MEDIA") || has_class("AudioEndpoint") {
        return DeviceKind::Headphones;
    }
    if group.is_bluetooth {
        DeviceKind::Bluetooth
    } else {
        DeviceKind::UsbDevice
    }
}

fn is_relevant_class(class_name: &str, instance_id: &str) -> bool {
    let upper = instance_id.to_uppercase();
    if upper.starts_with(r"BTHLE\")
        || upper.starts_with(r"BTHENUM\")
        || upper.starts_with(r"BTHHFENUM\")
        || upper.starts_with(r"BTHLEDEVICE\")
        || upper.starts_with(r"WPD\")
        || upper.starts_with(r"SWD\WPDBUSENUM\")
        || upper.starts_with(r"SWD\MMDEVAPI\")
        || upper.starts_with(r"USB\VID_")
        || upper.starts_with(r"HID\VID_")
    {
        return true;
    }
    matches!(
        class_name.to_ascii_lowercase().as_str(),
        "bluetooth"
            | "wpd"
            | "usb"
            | "usbdevice"
            | "keyboard"
            | "mouse"
            | "hidclass"
            | "media"
            | "audioendpoint"
            | "camera"
            | "image"
            | "xboxcomposite"
            | "xnacomposite"
            | "printer"
            | "biometric"
    )
}

fn is_storage_or_system_noise(name: &str, classes: &[String]) -> bool {
    let lower = name.to_lowercase();
    if classes.iter().any(|c| {
        c.eq_ignore_ascii_case("DiskDrive")
            || c.eq_ignore_ascii_case("Volume")
            || c.eq_ignore_ascii_case("CDROM")
            || c.eq_ignore_ascii_case("Monitor")
    }) {
        return true;
    }
    let noise = [
        "root hub",
        "kök hub",
        "usb hub",
        "usb 2.0 hub",
        "usb 3.0 hub",
        "usb 3.1 hub",
        "usb 3.2 hub",
        "super speed hub",
        "süper hızlı usb hub",
        "usb mass storage",
        "usb yığın depolama",
        "virtual audio",
        "virtual input",
        "nvidia high definition audio",
        "steam streaming",
        "nvidia broadcast",
        "nahimic",
        "bluetooth enumerator",
        "bluetooth numaralandırıcı",
        "rfcomm",
        "microsoft bluetooth",
    ];
    noise.iter().any(|n| lower.contains(n))
}

// 3.5 mm jakla anakarta/ses kartına bağlı fiziksel kulaklık veya mikrofon uç noktalarını (dahili hoparlör/dizi mikrofon/sanal ses hariç) ayıklar.
fn classify_wired_audio_endpoint(friendly_name: &str, is_capture: bool) -> Option<DeviceKind> {
    let lower = friendly_name.to_lowercase();
    let excluded = [
        "mikrofon dizisi",
        "microphone array",
        "steam streaming",
        "virtual",
        "nvidia",
        "nahimic",
        "vb-audio",
        "voicemeeter",
        "stereo mix",
        "stereo karışımı",
        "hoparlör",
        "speakers",
        "speaker",
        "digital audio",
        "dijital ses",
        "s/pdif",
        "hdmi",
    ];
    if excluded.iter().any(|word| lower.contains(word)) {
        return None;
    }
    if !is_capture
        && (lower.starts_with("kulaklık")
            || lower.starts_with("headphone")
            || lower.starts_with("headset"))
    {
        return Some(DeviceKind::Headphones);
    }
    if is_capture && (lower.starts_with("mikrofon") || lower.starts_with("microphone")) {
        return Some(DeviceKind::Microphone);
    }
    None
}

// Bağlı harici ve kablosuz cihazları doğrudan yerel Windows CfgMgr32 PnP API üzerinden okur (~10 ms).
pub fn enumerate_connected_devices() -> Vec<ConnectedDevice> {
    let mut len = 0_u32;
    let cr = unsafe {
        CM_Get_Device_ID_List_SizeW(&mut len, std::ptr::null(), CM_GETIDLIST_FILTER_PRESENT)
    };
    if cr != CR_SUCCESS || len == 0 {
        return Vec::new();
    }
    let mut buffer = vec![0_u16; len as usize];
    let cr = unsafe {
        CM_Get_Device_ID_ListW(std::ptr::null(), buffer.as_mut_ptr(), len, CM_GETIDLIST_FILTER_PRESENT)
    };
    if cr != CR_SUCCESS {
        return Vec::new();
    }

    let mut groups: BTreeMap<String, RawGroup> = BTreeMap::new();
    let mut wired_audio: Vec<ConnectedDevice> = Vec::new();
    let mut capture_names: Vec<String> = Vec::new();
    for slice in buffer.split(|&unit| unit == 0) {
        if slice.is_empty() {
            continue;
        }
        let instance_id = String::from_utf16_lossy(slice);
        let upper_id = instance_id.to_uppercase();
        // Sistem/sanal/anakart kök düğümlerini erken aşamada atla.
        if upper_id.starts_with(r"ROOT\")
            || upper_id.starts_with(r"ACPI\")
            || upper_id.starts_with(r"PCI\")
            || upper_id.starts_with(r"STORAGE\")
            || upper_id.starts_with(r"DISPLAY\")
            || upper_id.starts_with(r"SCSI\")
            || upper_id.starts_with(r"HDAUDIO\")
            || upper_id.starts_with(r"INTELAUDIO\")
        {
            continue;
        }

        let mut wide_id = Vec::with_capacity(slice.len() + 1);
        wide_id.extend_from_slice(slice);
        wide_id.push(0);

        let mut devinst = 0_u32;
        if unsafe { CM_Locate_DevNodeW(&mut devinst, wide_id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) } != CR_SUCCESS {
            continue;
        }
        let mut status = 0_u32;
        let mut problem = 0_u32;
        if unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, devinst, 0) } != CR_SUCCESS {
            continue;
        }
        if (status & DN_HAS_PROBLEM) != 0 {
            continue;
        }

        // Aktif ses uç noktalarını (SWD\MMDEVAPI) InLocalMachineContainer değerinden bağımsız olarak işle.
        let is_capture = upper_id.starts_with(r"SWD\MMDEVAPI\{0.0.1.");
        let is_render = upper_id.starts_with(r"SWD\MMDEVAPI\{0.0.0.");
        if is_capture || is_render {
            let friendly = read_prop_string(devinst, &DEVPKEY_DEVICE_FRIENDLY_NAME);
            if is_capture {
                if let Some(name) = &friendly {
                    capture_names.push(name.to_lowercase());
                }
            }
            if let Some(container_guid) = read_prop_guid(devinst, &DEVPKEY_DEVICE_CONTAINER_ID) {
                let container_key = format_guid(container_guid);
                let group = groups.entry(container_key.clone()).or_insert_with(|| RawGroup {
                    id: container_key,
                    ..Default::default()
                });
                if is_capture {
                    group.has_audio_capture = true;
                } else {
                    group.has_audio_render = true;
                }
            }
            if let Some(friendly_name) = friendly {
                if let Some(kind) = classify_wired_audio_endpoint(&friendly_name, is_capture) {
                    wired_audio.push(ConnectedDevice {
                        id: format!("audio:{instance_id}"),
                        name: friendly_name,
                        kind,
                        connection: ConnectionKind::Wired,
                        battery: None,
                    });
                }
            }
            continue;
        }

        // Bilgisayarın kendi dahili parçalarını (LocalMachineContainer) eler.
        if read_prop_bool(devinst, &DEVPKEY_DEVICE_IN_LOCAL_MACHINE_CONTAINER) == Some(true) {
            continue;
        }

        let class_name = read_prop_string(devinst, &DEVPKEY_DEVICE_CLASS).unwrap_or_default();
        let is_storage_node = upper_id.starts_with(r"USBSTOR\")
            || class_name.eq_ignore_ascii_case("DiskDrive")
            || class_name.eq_ignore_ascii_case("Volume")
            || class_name.eq_ignore_ascii_case("CDROM")
            || class_name.eq_ignore_ascii_case("Monitor");
        if !is_storage_node && !is_relevant_class(&class_name, &instance_id) {
            continue;
        }

        let Some(container_guid) = read_prop_guid(devinst, &DEVPKEY_DEVICE_CONTAINER_ID) else {
            continue;
        };
        let container_key = format_guid(container_guid);
        let group = groups.entry(container_key.clone()).or_insert_with(|| RawGroup {
            id: container_key,
            ..Default::default()
        });

        if is_storage_node {
            // Depolama aygıtları (USB bellek / harici disk) ve monitörler üstteki Sürücüler bölümünde yer alır.
            group.is_storage_or_display = true;
            continue;
        }

        let is_bt_node = upper_id.starts_with("BTH") || class_name.eq_ignore_ascii_case("Bluetooth");
        if is_bt_node {
            group.is_bluetooth = true;
        }
        if upper_id.starts_with(r"USB\") || upper_id.starts_with(r"HID\VID_") || upper_id.starts_with(r"WPD\") {
            group.is_usb = true;
        }
        if upper_id.contains("&IG_") {
            group.has_xinput = true;
        }
        if class_name.eq_ignore_ascii_case("Keyboard") {
            group.keyboard_nodes += 1;
        } else if class_name.eq_ignore_ascii_case("Mouse") {
            group.mouse_nodes += 1;
        }
        if !class_name.is_empty() && !group.classes.iter().any(|c| c.eq_ignore_ascii_case(&class_name)) {
            group.classes.push(class_name);
        }

        if let Some(connected) = read_prop_bool(devinst, &DEVPKEY_BLUETOOTH_CONNECTED) {
            group.connected_flag = Some(group.connected_flag.unwrap_or(false) || connected);
        }
        if let Some(bat) = read_prop_u8(devinst, &DEVPKEY_BLUETOOTH_BATTERY).filter(|&v| v <= 100) {
            group.battery = Some(bat);
        }

        // Önce firmware'in bildirdiği gerçek ürün adını (BusReportedDeviceDesc +2 öncelik), sonra FriendlyName/DeviceDesc'i değerlendirir.
        let candidates = [
            (2_u8, read_prop_string(devinst, &DEVPKEY_DEVICE_BUS_REPORTED_DESC)),
            (1_u8, read_prop_string(devinst, &DEVPKEY_DEVICE_FRIENDLY_NAME)),
            (0_u8, read_prop_string(devinst, &DEVPKEY_DEVICE_DESC)),
        ];
        for (bonus, maybe_name) in candidates {
            let Some(candidate) = maybe_name else { continue };
            let base_score = name_quality(&candidate, &instance_id);
            let score = if base_score <= 1 { base_score } else { base_score.saturating_add(bonus) };
            let cleaned = clean_device_name(&candidate);
            let replace = match &group.best_name {
                None => true,
                Some((prev_score, prev_name)) => {
                    score > *prev_score || (score == *prev_score && cleaned.len() > prev_name.len())
                }
            };
            if replace {
                group.best_name = Some((score, cleaned));
            }
        }
    }

    let mut result: Vec<ConnectedDevice> = groups
        .into_values()
        .map(|mut group| {
            // ContainerId farklı olsa bile aktif Capture uç noktası adında bu cihaz geçiyorsa mikrofon olarak işaretle.
            if !group.has_audio_capture {
                if let Some((_, name)) = &group.best_name {
                    let needle = name.to_lowercase();
                    if needle.len() >= 3 && capture_names.iter().any(|cap| cap.contains(&needle)) {
                        group.has_audio_capture = true;
                    }
                }
            }
            group
        })
        .filter_map(finalize_device_group)
        .collect();
    // 3.5 mm jakla bağlı aktif kulaklık/mikrofonları (mevcut USB/Bluetooth cihazlarla çakışmıyorsa) ekler.
    for endpoint in wired_audio {
        let lower_ep = endpoint.name.to_lowercase();
        let already_present = result
            .iter()
            .any(|dev| lower_ep.contains(&dev.name.to_lowercase()));
        if !already_present {
            result.push(endpoint);
        }
    }

    // Önce pil bilgisi olanlar, sonra Bluetooth cihazlar, sonra USB cihazlar; kendi içinde alfabetik.
    result.sort_by(|a, b| {
        b.battery
            .is_some()
            .cmp(&a.battery.is_some())
            .then_with(|| a.connection.cmp(&b.connection))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    result
}

// Toplanan cihaz grubunu filtreleyip yalnızca gerçekten bağlı olan kullanıcı cihazlarını döndürür.
fn finalize_device_group(group: RawGroup) -> Option<ConnectedDevice> {
    if group.is_storage_or_display {
        return None;
    }
    let (score, name) = group.best_name.clone()?;
    if is_storage_or_system_noise(&name, &group.classes) {
        return None;
    }
    // Bluetooth cihazlarda Windows önbellekte eski pil değerini tutabildiği için yalnızca IsConnected == true kabul edilir.
    if group.is_bluetooth && group.connected_flag != Some(true) {
        return None;
    }
    let has_meaningful_class = group.classes.iter().any(|c| {
        matches!(
            c.to_ascii_lowercase().as_str(),
            "keyboard" | "mouse" | "wpd" | "camera" | "image" | "xboxcomposite" | "xnacomposite" | "printer"
        )
    });
    // Jenerik sürücü adına sahip ama gerçek bir harici donanım sınıfı olmayan kayıtları ele.
    if score <= 1 && !has_meaningful_class {
        return None;
    }
    let kind = classify_device(&group, &name);
    let lower_name = name.to_lowercase();
    let is_wireless_dongle = lower_name.contains("2.4g")
        || lower_name.contains("wireless")
        || lower_name.contains("kablosuz")
        || lower_name.contains("dongle")
        || lower_name.contains("receiver");
    let connection = if group.is_bluetooth {
        ConnectionKind::Bluetooth
    } else if is_wireless_dongle {
        ConnectionKind::Wireless
    } else {
        ConnectionKind::Usb
    };
    Some(ConnectedDevice {
        id: group.id,
        name,
        kind,
        connection,
        battery: group.battery,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_classification_and_name_cleaning_work_as_expected() {
        assert_eq!(clean_device_name("WF-1000XM5 Hands-Free"), "WF-1000XM5");
        assert_eq!(clean_device_name("Mr.Nobody A2DP SNK"), "Mr.Nobody");
        let make = |classes: &[&str], bt: bool, cap: bool, ren: bool| RawGroup {
            classes: classes.iter().map(|s| (*s).to_owned()).collect(),
            is_bluetooth: bt,
            has_audio_capture: cap,
            has_audio_render: ren,
            ..Default::default()
        };
        assert_eq!(classify_device(&make(&["Bluetooth"], true, false, false), "Any 5.0 KB"), DeviceKind::Keyboard);
        assert_eq!(classify_device(&make(&["Mouse"], false, false, false), "Generic Device"), DeviceKind::Mouse);
        assert_eq!(classify_device(&make(&["MEDIA"], false, true, false), "Studio USB Audio"), DeviceKind::Microphone);
        assert_eq!(classify_device(&make(&["MEDIA"], true, false, true), "Studio Headphones"), DeviceKind::Headphones);
        assert_eq!(classify_device(&make(&["WPD"], false, false, false), "Phone"), DeviceKind::Phone);
        assert_eq!(classify_device(&make(&["XnaComposite"], false, false, false), "Gamepad"), DeviceKind::Gamepad);
        assert!(name_quality("AULA-F75 5.0 KB", r"BTHLE\DEV_EEAB50BD8867") > name_quality("HID uyumlu fare", r"HID\VID_1"));

        // Bağlı olmayan Bluetooth cihaz önbellekte eski pil yüzdesine sahip olsa bile elenmelidir.
        let disconnected_bt = RawGroup {
            id: "bt-1".into(),
            best_name: Some((5, "Wireless Mouse".into())),
            classes: vec!["Bluetooth".into()],
            is_bluetooth: true,
            connected_flag: Some(false),
            battery: Some(92),
            ..Default::default()
        };
        assert!(finalize_device_group(disconnected_bt).is_none());

        // Gerçekten bağlı (connected_flag == Some(true)) Bluetooth cihaz pil yüzdesiyle görünmelidir.
        let connected_bt = RawGroup {
            id: "bt-2".into(),
            best_name: Some((5, "Wireless Headset".into())),
            classes: vec!["Bluetooth".into()],
            is_bluetooth: true,
            connected_flag: Some(true),
            battery: Some(85),
            ..Default::default()
        };
        let resolved = finalize_device_group(connected_bt).expect("bağlı bluetooth cihaz görünmeli");
        assert_eq!(resolved.name, "Wireless Headset");
        assert_eq!(resolved.battery, Some(85));

        // Harici depolama birimleri (USB bellek/disk) Sürücüler bölümünde yer aldığı için burada yinelenmemelidir.
        let usb_disk = RawGroup {
            id: "disk-1".into(),
            best_name: Some((5, "External SSD".into())),
            is_storage_or_display: true,
            ..Default::default()
        };
        assert!(finalize_device_group(usb_disk).is_none());

        // 3.5 mm jakla bağlı kulaklık/mikrofonların evrensel ayıklanmasını ve dahili seslerin elenmesini doğrular.
        assert_eq!(
            classify_wired_audio_endpoint("Kulaklıklar (2- Realtek(R) Audio)", false),
            Some(DeviceKind::Headphones)
        );
        assert_eq!(
            classify_wired_audio_endpoint("Headphones (High Definition Audio Device)", false),
            Some(DeviceKind::Headphones)
        );
        assert_eq!(
            classify_wired_audio_endpoint("Mikrofon Dizisi (Intel Smart Sound)", true),
            None
        );
        assert_eq!(
            classify_wired_audio_endpoint("Hoparlör (2- Realtek(R) Audio)", false),
            None
        );
        assert_eq!(
            classify_wired_audio_endpoint("Mikrofon (Steam Streaming Microphone)", true),
            None
        );
    }

    #[test]
    fn embedded_png_and_fallback_icons_render_in_both_themes() {
        for (kind, conn) in [
            (DeviceKind::Headphones, ConnectionKind::Usb),
            (DeviceKind::Headphones, ConnectionKind::Bluetooth),
            (DeviceKind::Microphone, ConnectionKind::Usb),
            (DeviceKind::Keyboard, ConnectionKind::Usb),
            (DeviceKind::Keyboard, ConnectionKind::Bluetooth),
            (DeviceKind::Mouse, ConnectionKind::Usb),
            (DeviceKind::Mouse, ConnectionKind::Bluetooth),
            (DeviceKind::Gamepad, ConnectionKind::Usb),
            (DeviceKind::Bluetooth, ConnectionKind::Bluetooth),
            (DeviceKind::UsbDevice, ConnectionKind::Usb),
        ] {
            let dark_img = decode_png_icon(embedded_png(kind, conn, true).unwrap()).unwrap();
            let light_img = decode_png_icon(embedded_png(kind, conn, false).unwrap()).unwrap();
            assert_eq!(dark_img.size, [256, 256]);
            assert_eq!(light_img.size, [256, 256]);
            assert_eq!(dark_img.pixels[0].a(), 0);
            assert_eq!(light_img.pixels[0].a(), 0);
            assert_ne!(dark_img.pixels, light_img.pixels);
        }
        for kind in [DeviceKind::Phone, DeviceKind::Speaker, DeviceKind::Camera] {
            for dark in [false, true] {
                let pixmap = render_temp_svg(kind, dark).expect("yedek ikon çizilmeli");
                assert_eq!((pixmap.width(), pixmap.height()), (96, 96));
            }
        }
    }

    #[test]
    fn enumerate_connected_devices_runs_fast_without_panicking() {
        let start = Instant::now();
        let list = enumerate_connected_devices();
        assert!(start.elapsed() < Duration::from_secs(3), "PnP taraması hızlı tamamlanmalı");
        for dev in &list {
            assert!(!dev.name.is_empty());
            if let Some(bat) = dev.battery {
                assert!(bat <= 100);
            }
        }
    }
}
