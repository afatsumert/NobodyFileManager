use crate::{folder_previews::FileKind, icons::{self, Icon}};
use eframe::egui::{self, Align2, Color32, FontId, Id, Painter, Pos2, Rect, Shape, Stroke, TextureHandle, epaint::{Mesh, Vertex}, pos2, vec2};

pub fn paint(
    painter: &Painter, center: Pos2, size: f32, kind: FileKind, preview: Option<&TextureHandle>,
) {
    let dark = painter.ctx().style().visuals.dark_mode;
    if let Some(preview) = preview {
        paint_photo_page(painter, center, size, preview, dark);
        return;
    }
    if let Some(page) = page_texture(painter.ctx(), dark) {
        let page_rect = Rect::from_center_size(center, vec2(size, size));
        let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        painter.image(page.id(), page_rect, uv, Color32::WHITE);
    }

    let (label, [r, g, b]) = kind.style();
    let accent = Color32::from_rgb(r, g, b).lerp_to_gamma(
        if dark { Color32::WHITE } else { Color32::BLACK }, if dark { 0.64 } else { 0.36 },
    );
    let icon = match kind {
        FileKind::Pdf | FileKind::Document | FileKind::Text | FileKind::Other => Icon::FileText,
        FileKind::Spreadsheet => Icon::Sheet,
        FileKind::Presentation => Icon::Presentation,
        FileKind::Image => Icon::Picture,
        FileKind::Video => Icon::Film,
        FileKind::Audio => Icon::Music,
        FileKind::Archive => Icon::Archive,
        FileKind::Code => Icon::Code,
    };
    let caption = size >= 40.0 && !label.is_empty();
    let offset = if caption { -0.02 } else { 0.075 };
    icons::paint(painter, center + vec2(0.0, offset * size), icon, size * 0.51, accent);
    if caption {
        painter.text(center + vec2(0.0, size * 0.32), Align2::CENTER_CENTER,
            label, FontId::monospace((size * 0.14).clamp(8.0, 13.0)), accent);
    }
}

fn photo_face(rect: Rect) -> ([Pos2; 11], [Pos2; 3]) {
    let edge = rect.width().min(rect.height());
    let round = edge * 0.075;
    let fold = edge * 0.27;
    let (x, y, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let crease = [pos2(right - fold, y), pos2(right, y + fold), pos2(right - fold, y + fold)];
    let outline = [
        pos2(x + round, y), crease[0], crease[1],
        pos2(right, bottom - round), pos2(right - round * 0.3, bottom - round * 0.3),
        pos2(right - round, bottom), pos2(x + round, bottom),
        pos2(x + round * 0.3, bottom - round * 0.3), pos2(x, bottom - round),
        pos2(x, y + round), pos2(x + round * 0.3, y + round * 0.3),
    ];
    (outline, crease)
}

fn paint_photo_page(painter: &Painter, center: Pos2, size: f32, preview: &TextureHandle, dark: bool) {
    let dimensions = preview.size_vec2();
    let scale = size * 0.88 / dimensions.x.max(dimensions.y);
    let rect = Rect::from_center_size(center, dimensions * scale);
    let (outline, crease) = photo_face(rect);
    let backing = if dark { Color32::from_gray(58) } else { Color32::from_gray(223) };
    painter.add(Shape::convex_polygon(outline.to_vec(), backing, Stroke::NONE));

    let mut face = Mesh::with_texture(preview.id());
    for point in outline {
        let relative = point - rect.min;
        face.vertices.push(Vertex {
            pos: point,
            uv: pos2(relative.x / rect.width(), relative.y / rect.height()),
            color: Color32::WHITE,
        });
    }
    for index in 1..outline.len() as u32 - 1 {
        face.add_triangle(0, index, index + 1);
    }
    painter.add(Shape::mesh(face));

    let mut fold = Mesh::default();
    let colors = if dark {
        [Color32::from_gray(204), Color32::from_gray(161), Color32::from_gray(128)]
    } else {
        [Color32::from_gray(250), Color32::from_gray(222), Color32::from_gray(186)]
    };
    for (point, color) in crease.into_iter().zip(colors) {
        fold.colored_vertex(point, color);
    }
    fold.add_triangle(0, 1, 2);
    painter.add(Shape::mesh(fold));
}

fn page_texture(ctx: &egui::Context, dark: bool) -> Option<TextureHandle> {
    let id = Id::new(("file-glass-page", dark));
    if let Some(texture) = ctx.data(|data| data.get_temp(id)) { return Some(texture); }

    let (top, base, fold, shadow) = if dark { ("#555f6d", "#333941", "#8995a4", 0.55) }
        else { ("#f1f4f8", "#ced8e4", "#fafcff", 0.27) };
    // 256 px'e kadar keskin simge ölçeklemesi için yüksek çözünürlüklü sayfa dokusu üretilir.
    let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 100 100">
      <defs>
        <path id="page" d="M25 6 H60 Q64 6 67 9 L83 25 Q86 28 86 32 V84 Q86 92 78 92 H25 Q17 92 17 84 V14 Q17 6 25 6 Z"/>
        <linearGradient id="body" x2="0" y2="1"><stop stop-color="{top}"/><stop offset="1" stop-color="{base}"/></linearGradient>
        <linearGradient id="corner" x2="1" y2="1"><stop stop-color="{fold}"/><stop offset="1" stop-color="{top}"/></linearGradient>
        <filter id="shadow" x="-.3" y="-.3" width="1.6" height="1.6"><feGaussianBlur stdDeviation="3"/></filter>
      </defs>
      <rect x="20" y="14" width="63" height="78" rx="9" fill="#15191e" opacity="{shadow}" filter="url(#shadow)"/>
      <use xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="#page" fill="url(#body)"/>
      <path d="M62 6 Q65 7 67 9 L83 25 Q86 28 86 31 H70 Q62 31 62 23 Z" fill="url(#corner)"/>
      <path d="M23 16 Q23 11 28 11 H56" fill="none" stroke="white" stroke-opacity=".29" stroke-width="1.4" stroke-linecap="round"/>
    </svg>"##);
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(256, 256)?;
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    let image = egui::ColorImage::from_rgba_premultiplied([256, 256], pixmap.data());
    let texture = ctx.load_texture("file-glass-page", image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
    Some(texture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photo_page_fills_a_portrait_or_landscape_face_with_a_corner_fold() {
        let ctx = egui::Context::default();
        for dimensions in [[160, 80], [80, 160]] {
            let expected = vec2(dimensions[0] as f32, dimensions[1] as f32) * 0.55;
            let center = pos2(64.0, 64.0);
            let output = ctx.run(Default::default(), |ctx| {
                let photo = ctx.load_texture("photo-test", egui::ColorImage::new(dimensions, Color32::RED),
                    egui::TextureOptions::LINEAR);
                let painter = ctx.layer_painter(egui::LayerId::background());
                paint_photo_page(&painter, center, 100.0, &photo, true);
            });
            let meshes: Vec<_> = output.shapes.iter().filter_map(|item| {
                if let Shape::Mesh(mesh) = &item.shape { Some(mesh) } else { None }
            }).collect();
            assert_eq!(meshes.len(), 2);
            let bounds = meshes[0].calc_bounds();
            assert_eq!(bounds.center(), center);
            assert_eq!(bounds.size(), expected);
            assert_eq!(meshes[0].vertices[1].uv.y, 0.0);
            assert_eq!(meshes[0].vertices[2].uv.x, 1.0);
            assert_eq!(meshes[0].vertices[5].uv.y, 1.0);
            assert_eq!(meshes[0].vertices[8].uv.x, 0.0);
            assert_eq!(meshes[1].vertices[0].pos, meshes[0].vertices[1].pos);
            assert_eq!(meshes[1].vertices[1].pos, meshes[0].vertices[2].pos);
        }
    }
}
