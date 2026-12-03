use crate::folder_previews::{FileKind, FolderPreview, MAX_SHEETS};
use eframe::egui::{self, Align2, Color32, FontId, Id, Painter, Pos2, Rect, TextureHandle, vec2};
use resvg::{tiny_skia, usvg};
use std::{collections::HashMap, fmt::Write};

const ART_WIDTH: u32 = 176;
const ART_HEIGHT: u32 = 148;
const MAX_TEXTURES: usize = 112;
const FRONT: &str = "M48 96 H199 C217 96 226 105 238 119 L253 138 Q265 150 281 150 H392 C410 150 422 163 419 180 L406 311 C404 328 393 340 376 340 H64 C47 340 37 330 35 313 L20 126 C18 109 30 96 48 96 Z";

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Appearance {
    color: Option<[u8; 3]>,
    light: bool,
    sheets: [Option<FileKind>; MAX_SHEETS],
    nested_folders: u8,
    lift: u8,
}

#[derive(Clone, Default)]
struct Textures {
    updated: u64,
    entries: HashMap<Appearance, (u64, TextureHandle)>,
}

pub fn paint(
    painter: &Painter, center: Pos2, size: f32, color: Option<[u8; 3]>,
    preview: Option<FolderPreview>, lift: f32,
) {
    let preview = preview.unwrap_or_default();
    let sheets = preview.sheets;
    let nested_folders = if preview.file_count == 0 { preview.folder_count } else { 0 };
    let lift = if preview.file_count > 0 || nested_folders > 0 {
        (lift.clamp(0.0, 1.0) * 9.0).round() as u8
    } else {
        0
    };
    let light = !painter.ctx().style().visuals.dark_mode;
    let appearance = Appearance { color, light, sheets, nested_folders: nested_folders.min(MAX_SHEETS) as u8, lift };
    if let Some(texture) = texture(painter.ctx(), appearance) {
        let rect = Rect::from_center_size(center, vec2(size * 1.10, size * 0.925));
        painter.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }

    let extra = (preview.file_count + nested_folders).saturating_sub(MAX_SHEETS);
    if extra > 0 && size >= 40.0 {
        let label = if extra < 1000 { format!("+{extra}") } else { "999+".into() };
        let [r, g, b, _] = palette(appearance).front_bottom.to_array().map(u16::from);
        let bright = (54 * r + 183 * g + 19 * b) / 256 >= 145;
        painter.text(center + vec2(0.36 * size, 0.34 * size), Align2::RIGHT_BOTTOM, label,
            FontId::proportional((size * 0.16).clamp(8.0, 11.0)),
            if bright { Color32::from_gray(31) } else { Color32::from_white_alpha(235) });
    }
}

fn texture(ctx: &egui::Context, appearance: Appearance) -> Option<TextureHandle> {
    let id = Id::new("folder-art-textures");
    let cached = ctx.data_mut(|data| {
        let cache = data.get_temp_mut_or_default::<Textures>(id);
        cache.updated += 1;
        let (last_used, texture) = cache.entries.get_mut(&appearance)?;
        *last_used = cache.updated;
        Some(texture.clone())
    });
    if cached.is_some() {
        return cached;
    }

    let artwork = render(appearance)?;
    let pixels = egui::ColorImage::from_rgba_premultiplied(
        [ART_WIDTH as usize, ART_HEIGHT as usize], artwork.data(),
    );
    let texture = ctx.load_texture("folder-glass", pixels, egui::TextureOptions::LINEAR);
    ctx.data_mut(|data| {
        let cache = data.get_temp_mut_or_default::<Textures>(id);
        if cache.entries.len() >= MAX_TEXTURES
            && let Some(oldest) = cache.entries.iter().min_by_key(|(_, (used, _))| used).map(|(key, _)| *key)
        {
            cache.entries.remove(&oldest);
        }
        cache.entries.insert(appearance, (cache.updated, texture.clone()));
    });
    Some(texture)
}

struct Palette {
    rear_top: Color32,
    rear_body: Color32,
    front_top: Color32,
    front_body: Color32,
    front_bottom: Color32,
    side: f32,
    shadow: f32,
}

fn palette(appearance: Appearance) -> Palette {
    let light = appearance.light;
    if let Some([r, g, b]) = appearance.color {
        let selected = Color32::from_rgb(r, g, b);
        let base = if light { selected.lerp_to_gamma(Color32::WHITE, 0.12) }
            else { selected.lerp_to_gamma(Color32::BLACK, 0.16) };
        let shade = |amount| base.lerp_to_gamma(Color32::BLACK, amount);
        return Palette {
            rear_top: shade(if light { 0.08 } else { 0.15 }),
            rear_body: shade(if light { 0.19 } else { 0.30 }),
            front_top: base.lerp_to_gamma(Color32::WHITE, if light { 0.14 } else { 0.13 }),
            front_body: shade(if light { 0.035 } else { 0.08 }),
            front_bottom: shade(if light { 0.19 } else { 0.28 }),
            side: if light { 0.15 } else { 0.29 },
            shadow: if light { 0.28 } else { 0.57 },
        };
    }
    if light {
        Palette {
            rear_top: Color32::from_rgb(195, 204, 213), rear_body: Color32::from_rgb(152, 165, 179),
            front_top: Color32::from_rgb(216, 224, 231), front_body: Color32::from_rgb(181, 192, 204),
            front_bottom: Color32::from_rgb(152, 165, 180), side: 0.19, shadow: 0.28,
        }
    } else {
        Palette {
            rear_top: Color32::from_gray(61), rear_body: Color32::from_gray(37),
            front_top: Color32::from_gray(69), front_body: Color32::from_gray(43),
            front_bottom: Color32::from_gray(31), side: 0.48, shadow: 0.66,
        }
    }
}

fn render(appearance: Appearance) -> Option<tiny_skia::Pixmap> {
    let contents = contents(appearance);
    let palette = palette(appearance);
    let svg_rgb = |color: Color32| {
        let [r, g, b, _] = color.to_array();
        format!("rgb({r},{g},{b})")
    };
    let [rear_top, rear_body, front_top, front_body, front_bottom] = [
        palette.rear_top, palette.rear_body, palette.front_top, palette.front_body, palette.front_bottom,
    ].map(svg_rgb);
    let (side, shadow) = (palette.side, palette.shadow);
    let svg = format!(r##"
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"
     width="{ART_WIDTH}" height="{ART_HEIGHT}" viewBox="0 0 440 370">
  <defs>
    <path id="front" d="{FRONT}"/>
    <clipPath id="face"><use xlink:href="#front"/></clipPath>
    <g id="contents">{contents}</g>
    <linearGradient id="back" x2="0" y2="1">
      <stop stop-color="{rear_top}"/><stop offset=".12" stop-color="{rear_body}"/>
      <stop offset="1" stop-color="{front_bottom}"/>
    </linearGradient>
    <linearGradient id="face-base" x2="0" y2="1">
      <stop stop-color="{front_top}"/><stop offset=".55" stop-color="{front_body}"/>
      <stop offset="1" stop-color="{front_bottom}"/>
    </linearGradient>
    <linearGradient id="frost" gradientUnits="userSpaceOnUse" x1="0" y1="96" x2="0" y2="341">
      <stop stop-color="white" stop-opacity=".71"/><stop offset=".34" stop-color="white" stop-opacity=".63"/>
      <stop offset=".72" stop-color="white" stop-opacity=".45"/>
      <stop offset="1" stop-color="white" stop-opacity=".04"/>
    </linearGradient>
    <linearGradient id="sides">
      <stop stop-color="#080808" stop-opacity="{side}"/><stop offset=".16" stop-color="#080808" stop-opacity="0"/>
      <stop offset=".83" stop-color="#080808" stop-opacity="0"/><stop offset="1" stop-color="#080808" stop-opacity="{side}"/>
    </linearGradient>
    <linearGradient id="paper" x2="0" y2="1">
      <stop stop-color="#f9f9f8"/><stop offset="1" stop-color="#dededc"/>
    </linearGradient>
    <linearGradient id="nested-folder" x2="0" y2="1">
      <stop stop-color="#ffe7ac"/><stop offset=".50" stop-color="#e7b866"/>
      <stop offset="1" stop-color="#b47e41"/>
    </linearGradient>
    <mask id="transmission" maskUnits="userSpaceOnUse" x="0" y="96" width="440" height="245">
      <rect x="0" y="96" width="440" height="245" fill="url(#frost)"/>
    </mask>
    <filter id="diffusion" filterUnits="userSpaceOnUse" x="0" y="0" width="440" height="370" color-interpolation-filters="sRGB">
      <feGaussianBlur stdDeviation="7.5"/>
    </filter>
    <filter id="shadow" filterUnits="userSpaceOnUse" x="0" y="0" width="440" height="370">
      <feGaussianBlur stdDeviation="11"/>
    </filter>
  </defs>
  <rect x="40" y="71" width="365" height="272" rx="35" fill="#080808" opacity="{shadow}" filter="url(#shadow)"/>
  <rect x="40" y="36" width="360" height="281" rx="28" fill="url(#back)"/>
  <use xlink:href="#contents"/>
  <use xlink:href="#front" fill="url(#face-base)"/>
  <g clip-path="url(#face)">
    <g mask="url(#transmission)"><g filter="url(#diffusion)"><use xlink:href="#contents"/></g></g>
    <rect x="20" y="96" width="400" height="244" fill="url(#sides)"/>
  </g>
</svg>"##);
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(ART_WIDTH, ART_HEIGHT)?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    Some(pixmap)
}

fn contents(appearance: Appearance) -> String {
    let lift = f32::from(appearance.lift) * 2.8;
    let mut markup = String::new();
    let folders = usize::from(appearance.nested_folders);
    if folders > 0 {
        let positions = [(83.0, 43.0, -8), (134.0, 48.0, 0), (186.0, 59.0, 9)];
        for &(x, y, angle) in positions[..folders].iter().rev() {
            let x = if folders == 1 { 119.0 } else { x };
            let y = y - lift;
            let _ = write!(markup, r##"
              <g transform="translate({x} {y}) rotate({angle} 97 91)">
                <path d="M17 0 H67 Q76 0 84 8 L98 24 H178 Q194 24 194 41 V175
                         Q194 191 178 191 H16 Q0 191 0 175 V17 Q0 0 17 0 Z"
                      fill="url(#nested-folder)" stroke="#fff3ca" stroke-opacity=".75" stroke-width="2"/>
                <path d="M4 58 Q4 46 18 46 H176 Q190 46 190 58 V174 Q190 187 176 187 H18
                         Q4 187 4 174 Z" fill="#ffdb8f" fill-opacity=".38"/>
              </g>"##);
        }
        return markup;
    }
    let count = appearance.sheets.iter().flatten().count();
    let specs = [(68.0, 42.0, 188, -9.5), (151.0, 50.0, 163, 0.0), (211.0, 72.0, 165, 9.0)];
    for (index, kind) in appearance.sheets.iter().enumerate().rev() {
        let Some(kind) = kind else { continue };
        let (mut x, y, width, angle) = specs[index];
        if count == 1 { x += 32.0; }
        let y = y - lift;
        let middle_x = width / 2;
        let (_, [r, g, b]) = kind.style();
        let _ = write!(markup, r##"
          <g transform="translate({x} {y}) rotate({angle} {middle_x} 123)">
            <rect width="{width}" height="246" rx="19" fill="url(#paper)" stroke="#fff" stroke-opacity=".8" stroke-width="1.6"/>
            <rect x="23" y="32" width="128" height="10" rx="5" fill="#cfd0cf"/>
            <rect x="23" y="32" width="128" height="10" rx="5" fill="rgb({r},{g},{b})" opacity=".14"/>
            <path d="M28 72h117 M28 91h80 M28 110h110 M28 129h94 M28 148h113"
                  fill="none" stroke="#b2b3b2" stroke-opacity=".76" stroke-width="6.4" stroke-linecap="round"/>
          </g>"##);
    }
    markup
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_glass_softens_the_papers_below_its_lip() {
        let appearance = Appearance {
            color: None,
            light: false,
            sheets: [Some(FileKind::Document), Some(FileKind::Pdf), Some(FileKind::Text)],
            nested_folders: 0,
            lift: 0,
        };
        let art = render(appearance).unwrap();
        let sample = |x, y| art.pixel(x, y).unwrap().red();
        assert_eq!(art.pixel(0, 0).unwrap().alpha(), 0);
        let paper = sample(64, 26);
        let frost = sample(64, 68);
        let base = sample(64, 130);
        assert!(paper > frost && frost > base, "{paper}, {frost}, {base}");
        let empty = render(Appearance { sheets: [None; 3], ..appearance }).unwrap();
        assert!(frost > empty.pixel(64, 68).unwrap().red() + 25);
        let light = render(Appearance { light: true, sheets: [None; 3], ..appearance }).unwrap();
        assert!(light.pixel(64, 68).unwrap().red() > 155);
        let colored = render(Appearance { color: Some([145, 70, 202]), ..appearance }).unwrap();
        let edge = colored.pixel(65, 128).unwrap();
        assert!(edge.blue() > edge.red() && edge.red() > edge.green());
    }

    #[test]
    fn nested_folder_tabs_are_visible_and_lift_above_the_glass() {
        for light in [false, true] {
            let appearance = Appearance { color: None, light, sheets: [None; MAX_SHEETS], nested_folders: 2, lift: 0 };
            let empty = render(Appearance { nested_folders: 0, ..appearance }).unwrap();
            let nested = render(appearance).unwrap();
            let lifted = render(Appearance { lift: 9, ..appearance }).unwrap();
            let tab = nested.pixel(62, 27).unwrap();
            assert!(tab.red() > tab.blue() + 35);
            assert_ne!(tab, empty.pixel(62, 27).unwrap());
            assert!(lifted.pixel(62, 11).unwrap().alpha() > nested.pixel(62, 11).unwrap().alpha());
        }
    }

    #[test]
    fn custom_white_stays_bright_and_colors_adapt_to_the_theme() {
        let white = Appearance { color: Some([255; 3]), light: true, sheets: [None; 3], nested_folders: 0, lift: 0 };
        let sample = |appearance| render(appearance).unwrap().pixel(85, 83).unwrap();
        let light = sample(white);
        let dark = sample(Appearance { light: false, ..white });
        assert!(light.red() >= 225 && light.red() == light.blue());
        assert!(light.red() > dark.red().saturating_add(20));
        for light in [false, true] {
            let blue = sample(Appearance { color: Some([39, 105, 219]), light, ..white });
            assert!(blue.blue() > blue.green() && blue.green() > blue.red());
        }
    }
}
