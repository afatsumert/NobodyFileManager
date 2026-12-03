use crate::browser::Entry;
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use resvg::{tiny_skia, usvg};
use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::SystemTime,
};

const EDGE: u32 = 160;
const CACHE_SIZE: usize = 256;
const SVG_BYTE_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileVersion {
    modified: Option<SystemTime>,
    size: Option<u64>,
}

struct Work {
    path: PathBuf,
    version: FileVersion,
}

struct Cached {
    version: FileVersion,
    texture: Option<TextureHandle>,
    last_seen: u64,
}

pub struct ImagePreviews {
    requests: SyncSender<Work>,
    results: Receiver<(Work, Option<ColorImage>)>,
    cache: HashMap<PathBuf, Cached>,
    frame: u64,
}

impl ImagePreviews {
    pub fn new(ctx: &Context) -> Self {
        let (requests, work) = mpsc::sync_channel::<Work>(16);
        let (finished, results) = mpsc::channel();
        let ctx = ctx.clone();
        let _ = thread::Builder::new().name("nfm-image-preview".into()).spawn(move || {
            for request in work {
                let image = thumbnail(&request.path);
                if finished.send((request, image)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self { requests, results, cache: HashMap::new(), frame: 0 }
    }

    pub fn begin_frame(&mut self, ctx: &Context) {
        self.frame += 1;
        while let Ok((work, result)) = self.results.try_recv() {
            if let Some(entry) = self.cache.get_mut(&work.path) && entry.version == work.version {
                entry.texture = result.map(|image| ctx.load_texture("image-thumbnail", image, TextureOptions::LINEAR));
            }
        }
        if self.cache.len() > CACHE_SIZE {
            let mut oldest: Vec<_> = self.cache.iter().map(|(path, entry)| (path.clone(), entry.last_seen)).collect();
            oldest.sort_unstable_by_key(|(_, last_seen)| *last_seen);
            let excess = self.cache.len() - CACHE_SIZE;
            for (path, _) in oldest.into_iter().take(excess) {
                self.cache.remove(&path);
            }
        }
    }

    pub fn get(&mut self, file: &Entry) -> Option<&TextureHandle> {
        let version = FileVersion { modified: file.modified, size: file.size };
        if self.cache.get(&file.path).is_none_or(|entry| entry.version != version) {
            let request = Work { path: file.path.clone(), version };
            if self.requests.try_send(request).is_err() {
                return None;
            }
            self.cache.insert(file.path.clone(), Cached { version, texture: None, last_seen: self.frame });
        }
        let entry = self.cache.get_mut(&file.path)?;
        entry.last_seen = self.frame;
        entry.texture.as_ref()
    }
}

fn thumbnail(path: &Path) -> Option<ColorImage> {
    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("svg")) {
        return svg_thumbnail(path);
    }

    let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().ok()?;
    limits.reserve(decoder.total_bytes()).ok()?;
    decoder.set_limits(limits).ok()?;
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).ok()?.thumbnail(EDGE, EDGE);
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    let image = image.into_rgba8();
    Some(ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize], image.as_raw(),
    ))
}

fn svg_thumbnail(path: &Path) -> Option<ColorImage> {
    let mut text = String::new();
    File::open(path).ok()?.take(SVG_BYTE_LIMIT + 1).read_to_string(&mut text).ok()?;
    if text.len() as u64 > SVG_BYTE_LIMIT {
        return None;
    }
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, _, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(&text, &options).ok()?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let scale = EDGE as f32 / width.max(height);
    let mut pixels = tiny_skia::Pixmap::new(
        (width * scale).round().max(1.0) as u32, (height * scale).round().max(1.0) as u32,
    )?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixels.as_mut());
    Some(ColorImage::from_rgba_premultiplied(
        [pixels.width() as usize, pixels.height() as usize], pixels.data(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_keep_actual_image_pixels_and_aspect_ratio() {
        let folder = tempfile::tempdir().unwrap();
        let jpeg = folder.path().join("photo.JPG");
        image::RgbImage::from_pixel(320, 160, image::Rgb([230, 37, 80])).save(&jpeg).unwrap();
        let photo = thumbnail(&jpeg).unwrap();
        assert_eq!(photo.size, [160, 80]);
        assert!(photo.pixels[0].r() > 220 && photo.pixels[0].g() < 50);

        let png = folder.path().join("portrait.png");
        let mut portrait = image::RgbaImage::from_pixel(160, 320, image::Rgba([0, 92, 200, 255]));
        for (_, y, pixel) in portrait.enumerate_pixels_mut() {
            if y < 80 { *pixel = image::Rgba([0, 0, 0, 0]); }
        }
        portrait.save(&png).unwrap();
        let portrait = thumbnail(&png).unwrap();
        assert_eq!(portrait.size, [80, 160]);
        assert_eq!(portrait.pixels[0].a(), 0);
        assert_eq!(portrait.pixels[80 * 80].b(), 200);

        let svg = folder.path().join("vector.svg");
        std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="30"><rect width="60" height="30" fill="red"/></svg>"#).unwrap();
        let vector = thumbnail(&svg).unwrap();
        assert_eq!(vector.size, [160, 80]);
        assert_eq!(vector.pixels[80], eframe::egui::Color32::RED);

        std::fs::write(&jpeg, b"invalid image").unwrap();
        assert!(thumbnail(&jpeg).is_none());
    }
}
