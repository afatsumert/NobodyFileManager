use eframe::egui::{self, Color32, ColorImage, Id, Painter, Pos2, Rect, TextureHandle, vec2};
use image::ImageFormat;
use resvg::{tiny_skia, usvg};

// Koyu ve açık tema için gömülü 256x256 şeffaf PNG sürücü ikonları.
const SSD_DARK_PNG: &[u8] = include_bytes!("../assets/icons/drive-ssd-dark.png");
const SSD_LIGHT_PNG: &[u8] = include_bytes!("../assets/icons/drive-ssd-light.png");
const HDD_DARK_PNG: &[u8] = include_bytes!("../assets/icons/drive-hdd-dark.png");
const HDD_LIGHT_PNG: &[u8] = include_bytes!("../assets/icons/drive-hdd-light.png");
const EXTERNAL_DARK_PNG: &[u8] = include_bytes!("../assets/icons/drive-external-dark.png");
const EXTERNAL_LIGHT_PNG: &[u8] = include_bytes!("../assets/icons/drive-external-light.png");
const USB_DARK_PNG: &[u8] = include_bytes!("../assets/icons/drive-usb-dark.png");
const USB_LIGHT_PNG: &[u8] = include_bytes!("../assets/icons/drive-usb-light.png");

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Device {
    Ssd,
    Disk,
    Usb,
    External,
    Network,
    Optical,
    Ram,
}

// Sürücü türü ve tema seçimine göre gömülü özel PNG ikon baytlarını döndürür.
fn embedded_png(device: Device, dark: bool) -> Option<&'static [u8]> {
    match (device, dark) {
        (Device::Ssd, true) => Some(SSD_DARK_PNG),
        (Device::Ssd, false) => Some(SSD_LIGHT_PNG),
        (Device::Disk, true) => Some(HDD_DARK_PNG),
        (Device::Disk, false) => Some(HDD_LIGHT_PNG),
        (Device::External, true) => Some(EXTERNAL_DARK_PNG),
        (Device::External, false) => Some(EXTERNAL_LIGHT_PNG),
        (Device::Usb, true) => Some(USB_DARK_PNG),
        (Device::Usb, false) => Some(USB_LIGHT_PNG),
        (Device::Network | Device::Optical | Device::Ram, _) => None,
    }
}

// İkonun çizilen kutu içindeki gerçek görünür genişlik ve yükseklik oranlarını döndürür.
pub fn visual_fill(device: Device) -> (f32, f32) {
    match device {
        Device::Ssd | Device::Disk | Device::External => (0.652, 0.922),
        Device::Usb => (0.363, 0.922),
        Device::Network | Device::Optical | Device::Ram => (0.82, 0.72 * 0.79),
    }
}

// Gömülü PNG baytlarını egui dokusu için RGBA ColorImage biçimine çözer.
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

pub fn paint(painter: &Painter, center: Pos2, width: f32, device: Device, accent: Color32, dark: bool) {
    let ctx = painter.ctx();
    let key = if embedded_png(device, dark).is_some() {
        Id::new(("drive-png", device, dark))
    } else {
        Id::new(("drive-glass", device, accent, dark))
    };
    let texture = ctx.data(|data| data.get_temp::<TextureHandle>(key)).or_else(|| {
        let color_image = if let Some(bytes) = embedded_png(device, dark) {
            decode_png_icon(bytes)?
        } else {
            let image = render(device, accent, dark)?;
            ColorImage::from_rgba_premultiplied(
                [image.width() as usize, image.height() as usize],
                image.data(),
            )
        };
        let texture = ctx.load_texture("drive-art", color_image, egui::TextureOptions::LINEAR);
        ctx.data_mut(|data| data.insert_temp(key, texture.clone()));
        Some(texture)
    });
    if let Some(texture) = texture {
        let tex_size = texture.size_vec2();
        let aspect = if tex_size.x > 0.0 { tex_size.y / tex_size.x } else { 0.79 };
        painter.image(
            texture.id(),
            Rect::from_center_size(center, vec2(width, width * aspect)),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
}

fn rgb(color: Color32) -> String {
    let [r, g, b, _] = color.to_array();
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn render(device: Device, accent: Color32, dark: bool) -> Option<tiny_skia::Pixmap> {
    let accent = rgb(accent);
    let (body_top, body_bottom, back, rim, shade) = if dark {
        ("#abb8ca", "#293341", "#252c38", "#d9e7fa", 0.67)
    } else {
        ("#eef5fc", "#8296ab", "#9cacbe", "#ffffff", 0.32)
    };
    let (profile, connector, window) = match device {
        Device::Usb => (
            "M54 38 Q54 29 64 29 H136 Q147 29 147 42 V124 Q147 139 132 139 H68 Q54 139 54 124Z",
            r##"<rect x="77" y="9" width="47" height="33" rx="5" fill="url(#metal)"/><path d="M88 20h8m9 0h8" stroke="#34465b" stroke-width="4" stroke-linecap="round"/>"##,
            r##"<rect x="80" y="71" width="40" height="30" rx="7" fill="url(#lens)"/><path d="M81 80H69 M81 92H69 M119 80h12 M119 92h12 M100 70V58" fill="none" stroke="url(#signal)" stroke-width="3" stroke-linecap="round"/>"##,
        ),
        Device::External => (
            "M25 52 Q25 37 44 34 L144 18 Q160 16 169 28 L184 57 Q190 68 188 81 L184 107 Q181 123 165 128 L62 141 Q44 143 38 129 L23 93 Q19 83 21 72Z",
            "",
            r##"<path d="M39 55 150 34 Q160 33 167 44L175 57 54 80Z" fill="url(#lens)"/><path d="M49 57 151 39M52 62 156 44M55 67 158 49" fill="none" stroke="url(#signal)" stroke-width="2" stroke-linecap="round" opacity=".43"/><path d="m143 110 16-2" stroke="url(#signal)" stroke-width="4" stroke-linecap="round"/>"##,
        ),
        Device::Network => (
            "M46 44 Q49 36 63 36 H144 Q154 36 160 45 L176 70 Q180 77 180 84 V120 Q180 134 164 134 H35 Q19 134 19 120 V84 Q19 78 24 72Z",
            "",
            r##"<path d="M62 90h76v20H62z" fill="url(#lens)"/><path d="M70 91v10m10-10v10m10-10v10m20-10v10m10-10v10m10-10v10" stroke="url(#signal)" stroke-width="3" stroke-linecap="round"/>"##,
        ),
        _ => (
            "M47 35 Q53 27 67 27 H133 Q145 27 152 35 L176 67 Q181 74 181 83 V120 Q181 135 166 135 H34 Q19 135 19 120 V83 Q19 75 24 68Z",
            "",
            match device {
                Device::Optical => r##"<ellipse cx="100" cy="66" rx="47" ry="25" fill="url(#lens)"/><ellipse cx="100" cy="66" rx="34" ry="18" fill="none" stroke="url(#signal)" stroke-width="3"/><ellipse cx="100" cy="66" rx="8" ry="5" fill="url(#metal)"/><path d="M57 105h86" stroke="url(#signal)" stroke-width="3" stroke-linecap="round"/>"##,
                Device::Ram => r##"<rect x="56" y="56" width="89" height="36" rx="8" fill="url(#lens)"/><path d="M66 66h67m-67 8h67m-67 8h67" stroke="url(#signal)" stroke-width="3" stroke-linecap="round"/>"##,
                _ => r##"<ellipse cx="98" cy="65" rx="46" ry="23" fill="url(#lens)"/><ellipse cx="98" cy="65" rx="32" ry="17" fill="none" stroke="url(#signal)" stroke-width="2.6"/><ellipse cx="98" cy="65" rx="9" ry="5" fill="url(#metal)"/><path d="M139 81l-29-12-12 3" fill="none" stroke="url(#signal)" stroke-width="3.2" stroke-linecap="round"/>"##,
            },
        ),
    };
    let svg = format!(r##"
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="158" viewBox="0 0 200 158">
  <defs>
    <path id="shell" d="{profile}"/>
    <clipPath id="edge"><use xlink:href="#shell"/></clipPath>
    <linearGradient id="glass" x2="0" y2="1">
      <stop stop-color="{body_top}"/><stop offset=".16" stop-color="{body_top}" stop-opacity=".79"/><stop offset=".54" stop-color="{body_bottom}" stop-opacity=".72"/><stop offset="1" stop-color="{back}"/>
    </linearGradient>
    <linearGradient id="specular" x1="0" x2=".85" y1="0" y2="1">
      <stop stop-color="white" stop-opacity=".64"/><stop offset=".27" stop-color="white" stop-opacity=".18"/><stop offset=".55" stop-color="white" stop-opacity="0"/><stop offset=".86" stop-color="{accent}" stop-opacity=".10"/><stop offset="1" stop-color="{accent}" stop-opacity=".38"/>
    </linearGradient>
    <linearGradient id="metal" x2="0" y2="1">
      <stop stop-color="#edf5ff"/><stop offset=".43" stop-color="#bacbdc"/><stop offset="1" stop-color="#60768d"/>
    </linearGradient>
    <linearGradient id="signal" x2="1" y2="1">
      <stop stop-color="#f1f8ff" stop-opacity=".82"/><stop offset="1" stop-color="{accent}" stop-opacity=".81"/>
    </linearGradient>
    <radialGradient id="lens" cx=".45" cy=".35" r=".7">
      <stop stop-color="{accent}" stop-opacity=".55"/><stop offset="1" stop-color="#111c2a" stop-opacity=".76"/>
    </radialGradient>
    <filter id="shadow"><feGaussianBlur stdDeviation="6"/></filter>
  </defs>
  <use xlink:href="#shell" transform="translate(1 7)" fill="#09101a" opacity="{shade}" filter="url(#shadow)"/>
  {connector}
  <use xlink:href="#shell" transform="translate(0 5)" fill="{back}" stroke="{rim}" stroke-opacity=".16" stroke-width="2"/>
  <use xlink:href="#shell" fill="url(#glass)" stroke="{rim}" stroke-opacity=".44" stroke-width="1.9"/>
  <g clip-path="url(#edge)">
    {window}
    <path d="M0 92 Q67 102 200 83 V155 H0Z" fill="{back}" fill-opacity=".58"/>
    <path d="M0 92 Q67 102 200 83" fill="none" stroke="{rim}" stroke-opacity=".38" stroke-width="2"/><path d="M0 123 Q67 138 200 111" fill="none" stroke="#ffffff" stroke-opacity=".15" stroke-width="1.4"/>
    <path d="M70 117h13m5 0h6" stroke="{rim}" stroke-opacity=".48" stroke-width="2.8" stroke-linecap="round"/>
    <circle cx="121" cy="116" r="8" fill="{accent}" opacity=".27" filter="url(#shadow)"/>
    <circle cx="121" cy="116" r="3.9" fill="{accent}"/><circle cx="120" cy="115" r="1.3" fill="#f4faff"/>
    <use xlink:href="#shell" fill="url(#specular)"/>
  </g>
</svg>"##);
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(200, 158)?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    Some(pixmap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_silhouettes_render_with_transparent_edges_in_both_themes() {
        // Koyu ve açık tema özel gömülü SSD, HDD, harici disk ve USB PNG ikonlarını doğrular.
        for device in [Device::Ssd, Device::Disk, Device::External, Device::Usb] {
            let dark_img = decode_png_icon(embedded_png(device, true).unwrap()).unwrap();
            let light_img = decode_png_icon(embedded_png(device, false).unwrap()).unwrap();
            assert_eq!(dark_img.size, [256, 256]);
            assert_eq!(light_img.size, [256, 256]);
            assert_eq!(dark_img.pixels[0].a(), 0);
            assert_eq!(light_img.pixels[0].a(), 0);
            assert!(dark_img.pixels[128 * 256 + 128].a() > 200);
            assert!(light_img.pixels[128 * 256 + 128].a() > 200);
            assert_ne!(dark_img.pixels, light_img.pixels);
        }
        for dark in [false, true] {
            let color = Color32::from_rgb(86, 166, 232);
            let disk = render(Device::Disk, color, dark).unwrap();
            for device in [Device::Usb, Device::External, Device::Network, Device::Optical, Device::Ram] {
                let image = render(device, color, dark).unwrap();
                assert_eq!(image.pixel(0, 0).unwrap().alpha(), 0);
                assert_eq!(image.pixel(100, 75).unwrap().alpha(), 255);
                assert_ne!(image.data(), disk.data());
            }
        }
    }
}
