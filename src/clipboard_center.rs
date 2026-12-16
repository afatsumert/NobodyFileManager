use crate::{
    backdrop,
    file_layout::format_size,
    file_ops, glass,
    i18n::{interpolate as trf, text as tr},
    icons::{self, Icon},
    theme,
};
use chrono::Local;
use clipboard_win::{Clipboard, formats::CF_HDROP, raw};
use eframe::egui::{
    self, Align, Area, Button, Color32, ColorImage, CornerRadius, Frame, Id, Key, Layout, Margin,
    Order, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, TextEdit, TextureHandle,
    TextureOptions, Ui, pos2, vec2,
};
use image::{DynamicImage, GenericImageView, ImageFormat, RgbaImage, imageops::FilterType};
use std::{
    ffi::c_void,
    fs::{self, OpenOptions},
    io::{self, Cursor, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tempfile::NamedTempFile;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const CF_DIB: u32 = 8;
const CF_WAVE: u32 = 12;
const CF_UNICODETEXT: u32 = 13;
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const THUMB_MAX_W: u32 = 160;
const THUMB_MAX_H: u32 = 100;

/// Panodaki metnin kaydedilebileceği dosya biçimleri.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextExportFormat {
    Txt,
    Docx,
    Json,
    Xml,
    Html,
}

impl TextExportFormat {
    pub const ALL: [Self; 5] = [Self::Txt, Self::Docx, Self::Json, Self::Xml, Self::Html];

    pub fn extension(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Docx => "docx",
            Self::Json => "json",
            Self::Xml => "xml",
            Self::Html => "html",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Txt => "TXT",
            Self::Docx => "Word",
            Self::Json => "JSON",
            Self::Xml => "XML",
            Self::Html => "HTML",
        }
    }

    pub fn menu_label_key(self) -> &'static str {
        match self {
            Self::Txt => "format_txt",
            Self::Docx => "format_docx",
            Self::Json => "format_json",
            Self::Xml => "format_xml",
            Self::Html => "format_html",
        }
    }
}

fn clipboard_error(error: clipboard_win::ErrorCode) -> io::Error {
    io::Error::from_raw_os_error(error.raw_code() as i32)
}

fn png_clipboard_formats() -> [Option<NonZeroU32>; 2] {
    [
        clipboard_win::register_format("PNG"),
        clipboard_win::register_format("image/png"),
    ]
}

/// Sistem panosunda yapıştırılabilir bir görsel (PNG veya DIB bitmap) olup olmadığını döndürür.
pub fn can_paste_image() -> bool {
    if clipboard_win::is_format_avail(CF_DIB) {
        return true;
    }
    png_clipboard_formats()
        .into_iter()
        .flatten()
        .any(|format| clipboard_win::is_format_avail(format.get()))
}

/// Sistem panosunda yapıştırılabilir Unicode metin olup olmadığını döndürür.
pub fn can_paste_text() -> bool {
    clipboard_win::is_format_avail(CF_UNICODETEXT)
}

/// Verilen dosya yolunun desteklenen bir ses dosyası olup olmadığını döndürür.
fn is_audio_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("mp3" | "wav" | "m4a" | "wma" | "aac" | "flac" | "ogg")
    )
}

/// Verilen dosya yolunun önizlenebilir bir görsel dosyası olup olmadığını döndürür.
fn is_image_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "ico")
    )
}

/// Windows DIB (CF_DIB / BITMAPINFOHEADER) ham baytlarını RGBA görsele dönüştürür.
pub fn decode_dib_to_rgba(dib: &[u8]) -> io::Result<RgbaImage> {
    if dib.len() < 40 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Geçersiz DIB başlığı."));
    }
    let header_size = u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]) as usize;
    if header_size < 40 || header_size > dib.len() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Bozuk DIB başlık boyutu."));
    }
    let width = i32::from_le_bytes([dib[4], dib[5], dib[6], dib[7]]);
    let height_raw = i32::from_le_bytes([dib[8], dib[9], dib[10], dib[11]]);
    let bit_count = u16::from_le_bytes([dib[14], dib[15]]);
    let compression = u32::from_le_bytes([dib[16], dib[17], dib[18], dib[19]]);
    let clr_used = u32::from_le_bytes([dib[32], dib[33], dib[34], dib[35]]) as usize;

    if width <= 0 || height_raw == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Geçersiz DIB boyutları."));
    }
    let width_u = width as u32;
    let top_down = height_raw < 0;
    let height_u = height_raw.unsigned_abs();
    if width_u > 16_384 || height_u > 16_384 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "DIB görsel boyutu çok büyük."));
    }

    let extra_masks = if compression == BI_BITFIELDS && header_size == 40 { 12 } else { 0 };
    let palette_bytes = if bit_count <= 8 {
        (if clr_used == 0 { 1usize << bit_count } else { clr_used }) * 4
    } else {
        clr_used * 4
    };
    let pixel_offset = header_size + extra_masks + palette_bytes;
    if pixel_offset >= dib.len() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "DIB piksel verisi eksik."));
    }
    let pixels = &dib[pixel_offset..];

    let row_stride = ((width_u as usize) * (bit_count as usize)).div_ceil(32) * 4;
    let needed = row_stride
        .checked_mul(height_u as usize)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "DIB boyut taşması."))?;
    if pixels.len() < needed {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "DIB piksel verisi kesilmiş."));
    }

    // BI_BITFIELDS maskeleri varsa okur (varsayılan: BGRA).
    let (r_mask, g_mask, b_mask, a_mask) = if compression == BI_BITFIELDS && header_size + extra_masks >= 52 {
        let m_off = if header_size == 40 { 40 } else { 40 };
        let rm = u32::from_le_bytes([dib[m_off], dib[m_off + 1], dib[m_off + 2], dib[m_off + 3]]);
        let gm = u32::from_le_bytes([dib[m_off + 4], dib[m_off + 5], dib[m_off + 6], dib[m_off + 7]]);
        let bm = u32::from_le_bytes([dib[m_off + 8], dib[m_off + 9], dib[m_off + 10], dib[m_off + 11]]);
        let am = if header_size >= 56 {
            u32::from_le_bytes([dib[52], dib[53], dib[54], dib[55]])
        } else {
            0
        };
        (rm, gm, bm, am)
    } else {
        (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000)
    };

    let extract_channel = |word: u32, mask: u32| -> u8 {
        if mask == 0 {
            return 0;
        }
        let shift = mask.trailing_zeros();
        let max_val = mask >> shift;
        if max_val == 0 {
            return 0;
        }
        let val = (word & mask) >> shift;
        ((u64::from(val) * 255) / u64::from(max_val)) as u8
    };

    let mut out = vec![0_u8; (width_u as usize) * (height_u as usize) * 4];
    let mut any_non_zero_alpha = false;

    match (bit_count, compression) {
        (32, BI_RGB | BI_BITFIELDS) => {
            for y in 0..height_u as usize {
                let src_y = if top_down { y } else { (height_u as usize) - 1 - y };
                let src_row = &pixels[src_y * row_stride..(src_y + 1) * row_stride];
                let dst_row = &mut out[y * (width_u as usize) * 4..(y + 1) * (width_u as usize) * 4];
                for x in 0..width_u as usize {
                    let i = x * 4;
                    let (r, g, b, a) = if compression == BI_BITFIELDS {
                        let word = u32::from_le_bytes([src_row[i], src_row[i + 1], src_row[i + 2], src_row[i + 3]]);
                        let alpha = if a_mask != 0 { extract_channel(word, a_mask) } else { 255 };
                        (
                            extract_channel(word, r_mask),
                            extract_channel(word, g_mask),
                            extract_channel(word, b_mask),
                            alpha,
                        )
                    } else {
                        (src_row[i + 2], src_row[i + 1], src_row[i], src_row[i + 3])
                    };
                    if a != 0 {
                        any_non_zero_alpha = true;
                    }
                    dst_row[i] = r;
                    dst_row[i + 1] = g;
                    dst_row[i + 2] = b;
                    dst_row[i + 3] = a;
                }
            }
            // Eski GDI uygulamaları 32-bit DIB'de tüm alfa kanallarını 0 bırakabildiği için opaklaştırılır.
            if !any_non_zero_alpha {
                for px in out.chunks_exact_mut(4) {
                    px[3] = 255;
                }
            }
        }
        (24, BI_RGB) => {
            for y in 0..height_u as usize {
                let src_y = if top_down { y } else { (height_u as usize) - 1 - y };
                let src_row = &pixels[src_y * row_stride..(src_y + 1) * row_stride];
                let dst_row = &mut out[y * (width_u as usize) * 4..(y + 1) * (width_u as usize) * 4];
                for x in 0..width_u as usize {
                    let s = x * 3;
                    let d = x * 4;
                    dst_row[d] = src_row[s + 2];
                    dst_row[d + 1] = src_row[s + 1];
                    dst_row[d + 2] = src_row[s];
                    dst_row[d + 3] = 255;
                }
            }
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("Desteklenmeyen DIB biçimi ({bit_count}-bit, sıkıştırma {compression})."),
            ));
        }
    }

    RgbaImage::from_raw(width_u, height_u, out)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "RGBA görsel oluşturulamadı."))
}

/// RGBA görseli Windows CF_DIB (32-bit bottom-up BGRA) biçimine kodlar.
fn encode_rgba_to_dib(rgba: &RgbaImage) -> Vec<u8> {
    let (w, h) = rgba.dimensions();
    let mut dib = Vec::with_capacity(40 + (w as usize) * (h as usize) * 4);
    dib.extend_from_slice(&40_u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(w as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&(h as i32).to_le_bytes()); // biHeight (bottom-up)
    dib.extend_from_slice(&1_u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32_u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&BI_RGB.to_le_bytes()); // biCompression
    dib.extend_from_slice(&((w * h * 4) as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0_i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0_i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0_u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0_u32.to_le_bytes()); // biClrImportant
    for y in (0..h).rev() {
        for x in 0..w {
            let p = rgba.get_pixel(x, y).0;
            dib.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    dib
}

fn encode_rgba_to_png(rgba: &RgbaImage) -> io::Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(rgba.clone())
        .write_to(&mut out, ImageFormat::Png)
        .map_err(io::Error::other)?;
    Ok(out.into_inner())
}

fn make_thumbnail(dynamic: &DynamicImage) -> ColorImage {
    let resized = dynamic.resize(THUMB_MAX_W, THUMB_MAX_H, FilterType::Triangle).to_rgba8();
    let (w, h) = resized.dimensions();
    ColorImage::from_rgba_unmultiplied([w as usize, h as usize], resized.as_raw())
}

/// Açık sistem panosundan görsel okuyup PNG baytları ile (genişlik, yükseklik) döndürür.
fn read_open_clipboard_image_png() -> io::Result<(Vec<u8>, u32, u32, ColorImage)> {
    // Önce kayıtlı PNG formatlarını dener (şeffaflığı ve tam kaliteyi korur).
    for format in png_clipboard_formats().into_iter().flatten() {
        if clipboard_win::is_format_avail(format.get()) {
            let mut bytes = Vec::new();
            if raw::get_vec(format.get(), &mut bytes).is_ok()
                && !bytes.is_empty()
                && let Ok(img) = image::load_from_memory(&bytes)
            {
                let (w, h) = img.dimensions();
                let thumb = make_thumbnail(&img);
                let png = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                    bytes
                } else {
                    encode_rgba_to_png(&img.to_rgba8())?
                };
                return Ok((png, w, h, thumb));
            }
        }
    }
    // PNG yoksa CF_DIB bitmap verisini çözüp PNG'ye kodlar.
    let mut dib = Vec::new();
    raw::get_vec(CF_DIB, &mut dib).map_err(clipboard_error)?;
    let rgba = decode_dib_to_rgba(&dib)?;
    let (w, h) = rgba.dimensions();
    let dynamic = DynamicImage::ImageRgba8(rgba.clone());
    let thumb = make_thumbnail(&dynamic);
    let png = encode_rgba_to_png(&rgba)?;
    Ok((png, w, h, thumb))
}

/// Sistem panosundaki görseli PNG baytları ve boyutlarıyla okur.
pub fn read_clipboard_image_png(owner: isize) -> io::Result<(Vec<u8>, u32, u32)> {
    let _clip = Clipboard::new_for(owner as *mut _).map_err(clipboard_error)?;
    let (png, w, h, _) = read_open_clipboard_image_png()?;
    Ok((png, w, h))
}

/// Açık sistem panosundan UTF-16 Unicode metin okur.
fn read_open_clipboard_text() -> io::Result<String> {
    let mut bytes = Vec::new();
    raw::get_vec(CF_UNICODETEXT, &mut bytes).map_err(clipboard_error)?;
    if bytes.len() < 2 {
        return Ok(String::new());
    }
    let wide: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    Ok(String::from_utf16_lossy(&wide))
}

/// Sistem panosundaki metni okur.
pub fn read_clipboard_text(owner: isize) -> io::Result<String> {
    let _clip = Clipboard::new_for(owner as *mut _).map_err(clipboard_error)?;
    read_open_clipboard_text()
}

/// PNG görseli hem "PNG" hem de CF_DIB biçiminde sistem panosuna yazar.
pub fn write_image_to_clipboard(owner: isize, png_bytes: &[u8]) -> io::Result<()> {
    let img = image::load_from_memory(png_bytes).map_err(io::Error::other)?;
    let dib = encode_rgba_to_dib(&img.to_rgba8());
    let _clip = Clipboard::new_for(owner as *mut _).map_err(clipboard_error)?;
    clipboard_win::empty().map_err(clipboard_error)?;
    if let Some(png_fmt) = clipboard_win::register_format("PNG") {
        let _ = raw::set_without_clear(png_fmt.get(), png_bytes);
    }
    raw::set_without_clear(CF_DIB, &dib).map_err(clipboard_error)?;
    Ok(())
}

/// Unicode metni sistem panosuna yazar.
pub fn write_text_to_clipboard(owner: isize, text: &str) -> io::Result<()> {
    let wide_bytes: Vec<u8> = text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    let _clip = Clipboard::new_for(owner as *mut _).map_err(clipboard_error)?;
    clipboard_win::empty().map_err(clipboard_error)?;
    raw::set_without_clear(CF_UNICODETEXT, &wide_bytes).map_err(clipboard_error)?;
    Ok(())
}

/// XML ve HTML özel karakterlerini güvenli biçimde kaçırır.
fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Metni seçilen belge biçimine (TXT, gerçek OpenXML DOCX, JSON, XML, HTML) dönüştürür.
pub fn encode_text_document(text: &str, format: TextExportFormat) -> io::Result<Vec<u8>> {
    match format {
        TextExportFormat::Txt => Ok(text.as_bytes().to_vec()),
        TextExportFormat::Docx => encode_docx(text),
        TextExportFormat::Json => {
            let trimmed = text.trim();
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
                serde_json::to_vec_pretty(&value).map_err(io::Error::other)
            } else if trimmed.starts_with('{') || trimmed.starts_with('[') {
                Ok(text.as_bytes().to_vec())
            } else {
                serde_json::to_vec_pretty(&serde_json::json!({ "text": text })).map_err(io::Error::other)
            }
        }
        TextExportFormat::Xml => {
            if text.trim_start().starts_with('<') {
                Ok(text.as_bytes().to_vec())
            } else {
                let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<document>\n");
                for line in text.lines() {
                    xml.push_str("  <line>");
                    xml.push_str(&escape_xml(line));
                    xml.push_str("</line>\n");
                }
                xml.push_str("</document>\n");
                Ok(xml.into_bytes())
            }
        }
        TextExportFormat::Html => {
            let lower = text.to_ascii_lowercase();
            if lower.contains("<!doctype html") || lower.contains("<html") {
                Ok(text.as_bytes().to_vec())
            } else {
                let escaped = escape_xml(text);
                let html = format!(
                    "<!DOCTYPE html>\n<html lang=\"tr\">\n<head>\n  <meta charset=\"UTF-8\">\n  <title>Belge</title>\n</head>\n<body>\n<pre>{escaped}</pre>\n</body>\n</html>\n"
                );
                Ok(html.into_bytes())
            }
        }
    }
}

/// Gerçek OpenXML (.docx) ZIP paketi oluşturur (Microsoft Word / LibreOffice uyumlu).
fn encode_docx(text: &str) -> io::Result<Vec<u8>> {
    let cursor = Cursor::new(Vec::new());
    let mut writer = ZipWriter::new(cursor);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;

    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

    let mut body = String::new();
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut wrote_any = false;
    for line in normalized.split('\n') {
        wrote_any = true;
        if line.is_empty() {
            body.push_str("    <w:p/>\n");
        } else {
            body.push_str("    <w:p><w:r><w:t xml:space=\"preserve\">");
            body.push_str(&escape_xml(line));
            body.push_str("</w:t></w:r></w:p>\n");
        }
    }
    if !wrote_any {
        body.push_str("    <w:p/>\n");
    }

    let document_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\n\
  <w:body>\n\
{body}\
  </w:body>\n\
</w:document>\n"
    );

    writer.start_file("[Content_Types].xml", options).map_err(io::Error::other)?;
    writer.write_all(content_types.as_bytes())?;
    writer.start_file("_rels/.rels", options).map_err(io::Error::other)?;
    writer.write_all(rels.as_bytes())?;
    writer.start_file("word/document.xml", options).map_err(io::Error::other)?;
    writer.write_all(document_xml.as_bytes())?;

    let finished = writer.finish().map_err(io::Error::other)?;
    Ok(finished.into_inner())
}

/// Hedef klasörde çakışmayan benzersiz bir dosya adı önerir (ör. `pano_gorseli (2).png`).
pub fn suggest_unique_name(folder: &Path, desired_name: &str) -> String {
    if !folder.join(desired_name).exists() {
        return desired_name.to_owned();
    }
    let path = Path::new(desired_name);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(desired_name);
    let ext = path.extension().and_then(|e| e.to_str());
    for index in 2..=9999 {
        let candidate = match ext {
            Some(ext) if !ext.is_empty() => format!("{stem} ({index}).{ext}"),
            _ => format!("{stem} ({index})"),
        };
        if !folder.join(&candidate).exists() {
            return candidate;
        }
    }
    desired_name.to_owned()
}

/// Dosya adının uzantısını verilen biçime uyarlar.
fn apply_extension(name: &str, ext: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return format!("{}.{ext}", tr("clipboard_text_default_stem"));
    }
    let path = Path::new(trimmed);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed);
    format!("{stem}.{ext}")
}

/// Baytları diske güvenli şekilde yazar (`overwrite == false` ise var olan dosyayı korumak için `create_new` kullanır).
pub fn write_file_bytes(folder: &Path, name: &str, bytes: &[u8], overwrite: bool) -> io::Result<PathBuf> {
    file_ops::validate_name(name)?;
    let target = folder.join(name);
    let mut file = if overwrite {
        OpenOptions::new().write(true).create(true).truncate(true).open(&target)?
    } else {
        OpenOptions::new().write(true).create_new(true).open(&target)?
    };
    file.write_all(bytes)?;
    Ok(target)
}

// --- Windows winmm.dll MCI Ses Oynatıcı ---

#[link(name = "winmm")]
unsafe extern "system" {
    fn mciSendStringW(
        lpsz_command: *const u16,
        lpsz_return_string: *mut u16,
        cch_return: u32,
        hwnd_callback: *mut c_void,
    ) -> u32;
}

const MCI_ALIAS: &str = "nfm_clip_audio";

fn mci_send(command: &str) -> Result<String, u32> {
    let wide: Vec<u16> = command.encode_utf16().chain([0]).collect();
    let mut ret = [0_u16; 128];
    let code = unsafe { mciSendStringW(wide.as_ptr(), ret.as_mut_ptr(), ret.len() as u32, std::ptr::null_mut()) };
    if code == 0 {
        let len = ret.iter().position(|&c| c == 0).unwrap_or(ret.len());
        Ok(String::from_utf16_lossy(&ret[..len]))
    } else {
        Err(code)
    }
}

enum AudioSource<'a> {
    Path(&'a Path),
    WaveBytes(&'a [u8]),
}

#[derive(Default)]
struct AudioPlayer {
    playing_id: Option<u64>,
    temp_wav: Option<NamedTempFile>,
}

impl AudioPlayer {
    fn stop(&mut self) {
        if self.playing_id.is_some() {
            let _ = mci_send(&format!("stop {MCI_ALIAS}"));
            let _ = mci_send(&format!("close {MCI_ALIAS}"));
            self.playing_id = None;
            self.temp_wav = None;
        }
    }

    fn toggle(&mut self, item_id: u64, source: AudioSource<'_>) -> Result<bool, String> {
        if self.playing_id == Some(item_id) {
            self.stop();
            return Ok(false);
        }
        self.stop();
        let target_path = match source {
            AudioSource::Path(path) => path.to_path_buf(),
            AudioSource::WaveBytes(bytes) => {
                let mut temp = tempfile::Builder::new()
                    .prefix("nfm-clip-")
                    .suffix(".wav")
                    .tempfile()
                    .map_err(|e| e.to_string())?;
                temp.write_all(bytes).map_err(|e| e.to_string())?;
                temp.flush().map_err(|e| e.to_string())?;
                let path = temp.path().to_path_buf();
                self.temp_wav = Some(temp);
                path
            }
        };
        let escaped = target_path.to_string_lossy().replace('"', "");
        let open_cmd = format!("open \"{escaped}\" alias {MCI_ALIAS}");
        if mci_send(&open_cmd).is_err() {
            // MP3/M4A gibi dosyalar için MPEGVideo sürücüsü ile tekrar dener.
            let mpeg_cmd = format!("open \"{escaped}\" type mpegvideo alias {MCI_ALIAS}");
            mci_send(&mpeg_cmd).map_err(|code| format!("Ses dosyası açılamadı (MCI {code})."))?;
        }
        if let Err(code) = mci_send(&format!("play {MCI_ALIAS}")) {
            let _ = mci_send(&format!("close {MCI_ALIAS}"));
            self.temp_wav = None;
            return Err(format!("Ses oynatılamadı (MCI {code})."));
        }
        self.playing_id = Some(item_id);
        Ok(true)
    }

    fn is_playing(&mut self, item_id: u64) -> bool {
        if self.playing_id != Some(item_id) {
            return false;
        }
        match mci_send(&format!("status {MCI_ALIAS} mode")) {
            Ok(mode) if mode.trim().eq_ignore_ascii_case("playing") => true,
            _ => {
                self.stop();
                false
            }
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

// --- Pano Geçmişi Veri Yapıları ---

#[derive(Clone)]
enum HistoryData {
    Image {
        png: Arc<Vec<u8>>,
        width: u32,
        height: u32,
        thumb: ColorImage,
        fingerprint: (usize, u64),
    },
    AudioFiles {
        paths: Vec<PathBuf>,
        primary_name: String,
        size: Option<u64>,
    },
    WaveMemory {
        wav: Arc<Vec<u8>>,
        fingerprint: (usize, u64),
    },
    ImageFiles {
        paths: Vec<PathBuf>,
        primary_name: String,
        thumb: Option<ColorImage>,
    },
    Files {
        paths: Vec<PathBuf>,
        summary: String,
    },
    Text {
        content: String,
        preview_lines: String,
        line_count: usize,
        char_count: usize,
    },
}

impl HistoryData {
    fn same_content(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Image { fingerprint: a, .. }, Self::Image { fingerprint: b, .. }) => a == b,
            (Self::WaveMemory { fingerprint: a, .. }, Self::WaveMemory { fingerprint: b, .. }) => a == b,
            (Self::AudioFiles { paths: a, .. }, Self::AudioFiles { paths: b, .. })
            | (Self::ImageFiles { paths: a, .. }, Self::ImageFiles { paths: b, .. })
            | (Self::Files { paths: a, .. }, Self::Files { paths: b, .. }) => a == b,
            (Self::Text { content: a, .. }, Self::Text { content: b, .. }) => a == b,
            _ => false,
        }
    }
}

fn byte_fingerprint(bytes: &[u8]) -> (usize, u64) {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let step = (bytes.len() / 256).max(1);
    for &b in bytes.iter().step_by(step) {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (bytes.len(), hash)
}

fn make_text_preview(text: &str) -> (String, usize, usize) {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    let line_count = lines.len().max(1);
    let char_count = text.chars().count();
    let mut preview = String::new();
    for (i, line) in lines.iter().take(4).enumerate() {
        if i > 0 {
            preview.push('\n');
        }
        let clipped: String = line.chars().take(120).collect();
        preview.push_str(&clipped);
    }
    if lines.len() > 4 {
        preview.push_str("\n…");
    }
    (preview, line_count, char_count)
}

#[derive(Clone)]
struct HistoryItem {
    id: u64,
    copied_at: String,
    data: HistoryData,
}

/// Pano açılır penceresinden ana uygulamaya dönen kullanıcı eylemleri.
pub enum PopupAction {
    SaveImage { png: Arc<Vec<u8>> },
    SaveText { text: String, format: TextExportFormat },
    PastePaths { paths: Vec<PathBuf> },
    Notice(String),
}

/// Sistem panosunu izleyen, geçmişi saklayan ve cam açılır listeyi yöneten merkez.
#[derive(Default)]
pub struct ClipboardCenter {
    last_seq: Option<NonZeroU32>,
    ignore_seq: Option<NonZeroU32>,
    next_id: u64,
    items: Vec<HistoryItem>,
    open: bool,
    audio: AudioPlayer,
}

impl ClipboardCenter {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle_open(&mut self) {
        self.open = !self.open;
        if !self.open {
            self.audio.stop();
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.audio.stop();
    }

    pub fn count(&self) -> usize {
        self.items.len()
    }

    pub fn on_exit(&mut self) {
        self.audio.stop();
    }

    /// Yeni bir öğeyi geçmişin en üstüne ekler, varsa kopyasını siler ve sınırı uygular.
    fn push_item(&mut self, data: HistoryData, limit: usize) {
        self.items.retain(|existing| !existing.data.same_content(&data));
        self.next_id += 1;
        let copied_at = Local::now().format("%H:%M:%S").to_string();
        self.items.insert(
            0,
            HistoryItem {
                id: self.next_id,
                copied_at,
                data,
            },
        );
        self.items.truncate(limit.max(1));
    }

    /// Sistem panosu değişim sayacını (`GetClipboardSequenceNumber`) düşük maliyetle yoklar.
    pub fn poll(&mut self, owner: isize, limit: usize) {
        let limit = limit.max(1);
        if self.items.len() > limit {
            self.items.truncate(limit);
        }
        let current_seq = clipboard_win::seq_num();
        if current_seq == self.last_seq {
            return;
        }
        self.last_seq = current_seq;
        if current_seq.is_some() && current_seq == self.ignore_seq {
            self.ignore_seq = None;
            return;
        }

        let Ok(_clip) = Clipboard::new_for(owner as *mut _) else {
            return;
        };

        // 1. Kopyalanan dosya/klasör yolları (ses, görsel veya genel dosyalar)
        if clipboard_win::is_format_avail(CF_HDROP) {
            let mut paths = Vec::new();
            if raw::get_file_list_path(&mut paths).is_ok() && !paths.is_empty() {
                let first = &paths[0];
                let first_name = first
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| first.display().to_string());
                if paths.iter().all(|p| is_audio_file(p)) {
                    let size = fs::metadata(first).ok().map(|m| m.len());
                    self.push_item(
                        HistoryData::AudioFiles {
                            paths,
                            primary_name: first_name,
                            size,
                        },
                        limit,
                    );
                } else if paths.len() == 1 && is_image_file(first) {
                    let thumb = fs::read(first)
                        .ok()
                        .and_then(|bytes| image::load_from_memory(&bytes).ok())
                        .map(|img| make_thumbnail(&img));
                    self.push_item(
                        HistoryData::ImageFiles {
                            paths,
                            primary_name: first_name,
                            thumb,
                        },
                        limit,
                    );
                } else {
                    let summary = if paths.len() == 1 {
                        first_name
                    } else {
                        format!("{first_name} (+{})", paths.len() - 1)
                    };
                    self.push_item(HistoryData::Files { paths, summary }, limit);
                }
                return;
            }
        }

        // 2. Doğrudan panoya kopyalanan görseller (ekran görüntüsü / web görseli)
        if can_paste_image()
            && let Ok((png, width, height, thumb)) = read_open_clipboard_image_png()
        {
            let fingerprint = byte_fingerprint(&png);
            self.push_item(
                HistoryData::Image {
                    png: Arc::new(png),
                    width,
                    height,
                    thumb,
                    fingerprint,
                },
                limit,
            );
            return;
        }

        // 3. Bellekteki WAV ses verisi
        if clipboard_win::is_format_avail(CF_WAVE) {
            let mut wav = Vec::new();
            if raw::get_vec(CF_WAVE, &mut wav).is_ok() && !wav.is_empty() {
                let fingerprint = byte_fingerprint(&wav);
                self.push_item(
                    HistoryData::WaveMemory {
                        wav: Arc::new(wav),
                        fingerprint,
                    },
                    limit,
                );
                return;
            }
        }

        // 4. Metin verisi
        if can_paste_text()
            && let Ok(content) = read_open_clipboard_text()
            && !content.trim().is_empty()
        {
            let (preview_lines, line_count, char_count) = make_text_preview(&content);
            self.push_item(
                HistoryData::Text {
                    content,
                    preview_lines,
                    line_count,
                    char_count,
                },
                limit,
            );
        }
    }

    /// Kopyalama panosu açılır listesini cam popup olarak çizer.
    pub fn show_popup(
        &mut self,
        ctx: &egui::Context,
        anchor: Option<Rect>,
        has_target_folder: bool,
        limit: &mut u8,
        owner: isize,
    ) -> Option<PopupAction> {
        if !self.open {
            return None;
        }
        if ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.close();
            return None;
        }

        let screen = ctx.screen_rect();
        let popup_width = 456.0_f32.min((screen.width() - 24.0).max(320.0));
        let pos = if let Some(anchor) = anchor {
            let x = (anchor.right() - popup_width)
                .clamp(screen.left() + 8.0, (screen.right() - popup_width - 8.0).max(screen.left() + 8.0));
            let y = (anchor.bottom() + 6.0).min(screen.bottom() - 220.0);
            pos2(x, y)
        } else {
            pos2(screen.right() - popup_width - 12.0, screen.top() + 44.0)
        };
        let available_below = (screen.bottom() - pos.y - 12.0).max(260.0);
        let max_height = available_below.min(760.0);
        let previous_limit = *limit;

        let mut action: Option<PopupAction> = None;
        let mut remove_id: Option<u64> = None;
        let mut clear_all = false;
        let mut copy_back_idx: Option<usize> = None;
        let mut toggle_audio: Option<(u64, usize)> = None;
        let mut any_audio_playing = false;

        let dark = ctx.style().visuals.dark_mode;
        let area_resp = Area::new(Id::new("clipboard-history-popup"))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                let slot = ui.painter().add(Shape::Noop);
                Frame::NONE
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(popup_width - 24.0);
                        ui.visuals_mut().override_text_color = Some(theme::gray(ui, 246, 24));

                        // Üst başlık: Kopyalama panosu, sayaç ve Tümünü temizle
                        ui.horizontal(|ui| {
                            icons::paint(
                                ui.painter(),
                                pos2(ui.cursor().left() + 9.0, ui.cursor().top() + 10.0),
                                Icon::Clipboard,
                                16.0,
                                theme::accent(dark),
                            );
                            ui.add_space(22.0);
                            ui.label(RichText::new(tr("clipboard_history")).size(14.0).strong());
                            ui.label(
                                RichText::new(format!("({} / {})", self.items.len(), *limit))
                                    .size(12.0)
                                    .color(theme::muted(ui)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !self.items.is_empty()
                                    && ui
                                        .add(
                                            Button::new(
                                                RichText::new(tr("clipboard_clear_all"))
                                                    .size(11.5)
                                                    .color(theme::muted(ui)),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                {
                                    clear_all = true;
                                }
                            });
                        });
                        ui.add_space(6.0);

                        // Doğrudan pano penceresi içinden geçmiş sınırı (5..=100) ayarı
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr("clipboard_history_limit"))
                                    .size(12.0)
                                    .color(theme::muted(ui)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                if step_button(ui, "+").clicked() {
                                    *limit = limit.saturating_add(5).min(100);
                                }
                                ui.add(
                                    egui::DragValue::new(limit)
                                        .range(5..=100)
                                        .speed(0.25),
                                );
                                if step_button(ui, "−").clicked() {
                                    *limit = limit.saturating_sub(5).max(5);
                                }
                            });
                        });
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);

                        let scroll_max_h = (max_height - 108.0).max(200.0);
                        let scroll_min_h = scroll_max_h.min(460.0);

                        if self.items.is_empty() {
                            ui.add_space(48.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(tr("clipboard_empty"))
                                        .size(13.0)
                                        .color(theme::muted(ui)),
                                );
                            });
                            ui.add_space(56.0);
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("clipboard-history-scroll")
                                .min_scrolled_height(scroll_min_h)
                                .max_height(scroll_max_h)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 8.0;
                                    let card_fill = if dark {
                                        Color32::from_rgba_unmultiplied(46, 50, 58, 196)
                                    } else {
                                        Color32::from_rgba_unmultiplied(248, 250, 253, 226)
                                    };
                                    let card_border = Stroke::new(
                                        1.0_f32,
                                        if dark {
                                            Color32::from_white_alpha(20)
                                        } else {
                                            Color32::from_black_alpha(20)
                                        },
                                    );

                                    for (idx, item) in self.items.iter().enumerate() {
                                        let playing = self.audio.is_playing(item.id);
                                        if playing {
                                            any_audio_playing = true;
                                        }
                                        Frame::new()
                                            .fill(card_fill)
                                            .stroke(card_border)
                                            .corner_radius(CornerRadius::same(9))
                                            .inner_margin(Margin::same(9))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                match &item.data {
                                                    HistoryData::Image { png, width, height, thumb, .. } => {
                                                        // Görsel başlığı ve zaman
                                                        ui.horizontal(|ui| {
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "{} · {width}×{height}",
                                                                    tr("clipboard_image_title")
                                                                ))
                                                                .size(12.0)
                                                                .strong(),
                                                            );
                                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                if small_icon_btn(ui, Icon::Close, tr("delete")).clicked() {
                                                                    remove_id = Some(item.id);
                                                                }
                                                                ui.label(
                                                                    RichText::new(&item.copied_at)
                                                                        .size(11.0)
                                                                        .color(theme::muted(ui)),
                                                                );
                                                            });
                                                        });
                                                        ui.add_space(4.0);
                                                        paint_thumb(ui, item.id, thumb);
                                                        ui.add_space(6.0);
                                                        ui.horizontal(|ui| {
                                                            if has_target_folder
                                                                && mini_chip(ui, tr("clipboard_save_here"), true).clicked()
                                                            {
                                                                action = Some(PopupAction::SaveImage {
                                                                    png: Arc::clone(png),
                                                                });
                                                            }
                                                            if mini_chip(ui, tr("clipboard_copy_again"), false).clicked() {
                                                                copy_back_idx = Some(idx);
                                                            }
                                                        });
                                                    }
                                                    HistoryData::ImageFiles { paths, primary_name, thumb } => {
                                                        ui.horizontal(|ui| {
                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(primary_name).size(12.5).strong(),
                                                                )
                                                                .truncate(),
                                                            );
                                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                if small_icon_btn(ui, Icon::Close, tr("delete")).clicked() {
                                                                    remove_id = Some(item.id);
                                                                }
                                                                ui.label(
                                                                    RichText::new(&item.copied_at)
                                                                        .size(11.0)
                                                                        .color(theme::muted(ui)),
                                                                );
                                                            });
                                                        });
                                                        if let Some(thumb) = thumb {
                                                            ui.add_space(4.0);
                                                            paint_thumb(ui, item.id, thumb);
                                                        }
                                                        ui.add_space(6.0);
                                                        ui.horizontal(|ui| {
                                                            if has_target_folder
                                                                && mini_chip(ui, tr("paste_here"), true).clicked()
                                                            {
                                                                action = Some(PopupAction::PastePaths {
                                                                    paths: paths.clone(),
                                                                });
                                                            }
                                                            if mini_chip(ui, tr("clipboard_copy_again"), false).clicked() {
                                                                copy_back_idx = Some(idx);
                                                            }
                                                        });
                                                    }
                                                    HistoryData::AudioFiles { paths, primary_name, size } => {
                                                        ui.horizontal(|ui| {
                                                            let title = if paths.len() > 1 {
                                                                format!("{primary_name} (+{})", paths.len() - 1)
                                                            } else {
                                                                primary_name.clone()
                                                            };
                                                            ui.add(
                                                                egui::Label::new(RichText::new(title).size(12.5).strong())
                                                                    .truncate(),
                                                            );
                                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                if small_icon_btn(ui, Icon::Close, tr("delete")).clicked() {
                                                                    remove_id = Some(item.id);
                                                                }
                                                                ui.label(
                                                                    RichText::new(&item.copied_at)
                                                                        .size(11.0)
                                                                        .color(theme::muted(ui)),
                                                                );
                                                            });
                                                        });
                                                        if let Some(bytes) = size {
                                                            ui.label(
                                                                RichText::new(format_size(*bytes))
                                                                    .size(11.0)
                                                                    .color(theme::muted(ui)),
                                                            );
                                                        }
                                                        ui.add_space(5.0);
                                                        ui.horizontal(|ui| {
                                                            let audio_label = if playing {
                                                                format!("■ {}", tr("clipboard_stop_audio"))
                                                            } else {
                                                                format!("▶ {}", tr("clipboard_listen"))
                                                            };
                                                            if mini_chip(ui, &audio_label, playing).clicked() {
                                                                toggle_audio = Some((item.id, idx));
                                                            }
                                                            if has_target_folder
                                                                && mini_chip(ui, tr("paste_here"), false).clicked()
                                                            {
                                                                action = Some(PopupAction::PastePaths {
                                                                    paths: paths.clone(),
                                                                });
                                                            }
                                                            if mini_chip(ui, tr("clipboard_copy_again"), false).clicked() {
                                                                copy_back_idx = Some(idx);
                                                            }
                                                        });
                                                    }
                                                    HistoryData::WaveMemory { wav, .. } => {
                                                        ui.horizontal(|ui| {
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "WAV · {}",
                                                                    format_size(wav.len() as u64)
                                                                ))
                                                                .size(12.5)
                                                                .strong(),
                                                            );
                                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                if small_icon_btn(ui, Icon::Close, tr("delete")).clicked() {
                                                                    remove_id = Some(item.id);
                                                                }
                                                                ui.label(
                                                                    RichText::new(&item.copied_at)
                                                                        .size(11.0)
                                                                        .color(theme::muted(ui)),
                                                                );
                                                            });
                                                        });
                                                        ui.add_space(5.0);
                                                        ui.horizontal(|ui| {
                                                            let audio_label = if playing {
                                                                format!("■ {}", tr("clipboard_stop_audio"))
                                                            } else {
                                                                format!("▶ {}", tr("clipboard_listen"))
                                                            };
                                                            if mini_chip(ui, &audio_label, playing).clicked() {
                                                                toggle_audio = Some((item.id, idx));
                                                            }
                                                        });
                                                    }
                                                    HistoryData::Files { paths, summary } => {
                                                        ui.horizontal(|ui| {
                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(summary).size(12.5).strong(),
                                                                )
                                                                .truncate(),
                                                            );
                                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                if small_icon_btn(ui, Icon::Close, tr("delete")).clicked() {
                                                                    remove_id = Some(item.id);
                                                                }
                                                                ui.label(
                                                                    RichText::new(&item.copied_at)
                                                                        .size(11.0)
                                                                        .color(theme::muted(ui)),
                                                                );
                                                            });
                                                        });
                                                        ui.add_space(5.0);
                                                        ui.horizontal(|ui| {
                                                            if has_target_folder
                                                                && mini_chip(ui, tr("paste_here"), true).clicked()
                                                            {
                                                                action = Some(PopupAction::PastePaths {
                                                                    paths: paths.clone(),
                                                                });
                                                            }
                                                            if mini_chip(ui, tr("clipboard_copy_again"), false).clicked() {
                                                                copy_back_idx = Some(idx);
                                                            }
                                                        });
                                                    }
                                                    HistoryData::Text {
                                                        content,
                                                        preview_lines,
                                                        line_count,
                                                        char_count,
                                                    } => {
                                                        ui.horizontal(|ui| {
                                                            ui.label(
                                                                RichText::new(trf(
                                                                    "clipboard_lines_chars",
                                                                    &[
                                                                        ("lines", line_count.to_string()),
                                                                        ("chars", char_count.to_string()),
                                                                    ],
                                                                ))
                                                                .size(11.5)
                                                                .color(theme::muted(ui)),
                                                            );
                                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                if small_icon_btn(ui, Icon::Close, tr("delete")).clicked() {
                                                                    remove_id = Some(item.id);
                                                                }
                                                                ui.label(
                                                                    RichText::new(&item.copied_at)
                                                                        .size(11.0)
                                                                        .color(theme::muted(ui)),
                                                                );
                                                            });
                                                        });
                                                        ui.add_space(4.0);
                                                        let preview_bg = if dark {
                                                            Color32::from_rgba_unmultiplied(24, 27, 33, 190)
                                                        } else {
                                                            Color32::from_rgba_unmultiplied(234, 239, 245, 210)
                                                        };
                                                        Frame::new()
                                                            .fill(preview_bg)
                                                            .corner_radius(CornerRadius::same(6))
                                                            .inner_margin(Margin::symmetric(8, 6))
                                                            .show(ui, |ui| {
                                                                ui.set_width(ui.available_width());
                                                                ui.label(
                                                                    RichText::new(preview_lines)
                                                                        .size(11.5)
                                                                        .monospace(),
                                                                );
                                                            });
                                                        ui.add_space(6.0);
                                                        ui.horizontal_wrapped(|ui| {
                                                            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                                                            if has_target_folder {
                                                                for fmt in TextExportFormat::ALL {
                                                                    if mini_chip(ui, fmt.short_label(), false).clicked() {
                                                                        action = Some(PopupAction::SaveText {
                                                                            text: content.clone(),
                                                                            format: fmt,
                                                                        });
                                                                    }
                                                                }
                                                            }
                                                            if mini_chip(ui, tr("clipboard_copy_again"), true).clicked() {
                                                                copy_back_idx = Some(idx);
                                                            }
                                                        });
                                                    }
                                                }
                                            });
                                    }
                                });
                        }
                    });
                let bounds = ui.min_rect();
                let bg_shape = if let Some(blur) = backdrop::Backdrop::shape(ctx, bounds, 12, !dark) {
                    blur
                } else {
                    let tint = if dark {
                        Color32::from_rgba_unmultiplied(32, 34, 39, 242)
                    } else {
                        Color32::from_rgba_unmultiplied(242, 246, 251, 245)
                    };
                    Shape::rect_filled(bounds, 12, tint)
                };
                ui.painter().set(slot, bg_shape);
                let border = Stroke::new(
                    1.0_f32,
                    if dark {
                        Color32::from_white_alpha(28)
                    } else {
                        Color32::from_black_alpha(28)
                    },
                );
                ui.painter().rect_stroke(bounds, 12, border, StrokeKind::Inside);
            });

        if *limit != previous_limit {
            self.items.truncate(usize::from(*limit));
            ctx.request_repaint();
        }

        if any_audio_playing {
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        if let Some((item_id, idx)) = toggle_audio
            && let Some(item) = self.items.get(idx)
        {
            let res = match &item.data {
                HistoryData::AudioFiles { paths, .. } => {
                    self.audio.toggle(item_id, AudioSource::Path(&paths[0]))
                }
                HistoryData::WaveMemory { wav, .. } => {
                    self.audio.toggle(item_id, AudioSource::WaveBytes(wav))
                }
                _ => Ok(false),
            };
            if let Err(err) = res {
                action = Some(PopupAction::Notice(err));
            }
            ctx.request_repaint();
        }

        if let Some(idx) = copy_back_idx
            && let Some(item) = self.items.get(idx).cloned()
        {
            let write_res = match &item.data {
                HistoryData::Image { png, .. } => write_image_to_clipboard(owner, png),
                HistoryData::Text { content, .. } => write_text_to_clipboard(owner, content),
                HistoryData::AudioFiles { paths, .. }
                | HistoryData::ImageFiles { paths, .. }
                | HistoryData::Files { paths, .. } => file_ops::copy(owner, paths, false),
                HistoryData::WaveMemory { .. } => Ok(()),
            };
            match write_res {
                Ok(()) => {
                    self.ignore_seq = clipboard_win::seq_num();
                    action = Some(PopupAction::Notice(tr("clipboard_copied_to_system").to_owned()));
                }
                Err(error) => {
                    action = Some(PopupAction::Notice(trf(
                        "could_not_write_to_the_clipboard",
                        &[("error", error.to_string())],
                    )));
                }
            }
        }

        if clear_all {
            self.audio.stop();
            self.items.clear();
            ctx.request_repaint();
        } else if let Some(id) = remove_id {
            if self.audio.playing_id == Some(id) {
                self.audio.stop();
            }
            self.items.retain(|item| item.id != id);
            ctx.request_repaint();
        }

        if action.is_some()
            && !matches!(action, Some(PopupAction::Notice(_)))
        {
            self.close();
        }

        // Açılır pencere veya buton dışına tıklanırsa kapatır.
        let popup_rect = area_resp.response.rect;
        let clicked_outside = ctx.input(|input| {
            input.pointer.any_pressed()
                && input.pointer.interact_pos().is_some_and(|point| {
                    !popup_rect.contains(point) && !anchor.is_some_and(|a| a.contains(point))
                })
        });
        if clicked_outside {
            self.close();
        }

        action
    }
}

fn paint_thumb(ui: &mut Ui, id: u64, thumb: &ColorImage) {
    let ctx = ui.ctx();
    let tex_key = Id::new(("clipboard-thumb-tex", id));
    let texture = ctx.data(|data| data.get_temp::<TextureHandle>(tex_key)).unwrap_or_else(|| {
        let handle = ctx.load_texture(format!("clip-thumb-{id}"), thumb.clone(), TextureOptions::LINEAR);
        ctx.data_mut(|data| data.insert_temp(tex_key, handle.clone()));
        handle
    });
    let tex_size = texture.size_vec2();
    let max_w = ui.available_width().min(404.0);
    let max_h = 136.0;
    let scale = (max_w / tex_size.x.max(1.0)).min(max_h / tex_size.y.max(1.0)).min(1.0);
    let draw_size = tex_size * scale;
    let (rect, _) = ui.allocate_exact_size(draw_size, Sense::hover());
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn mini_chip(ui: &mut Ui, label: &str, primary: bool) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let (fill, text_color) = if primary {
        (theme::accent(dark), Color32::WHITE)
    } else if dark {
        (Color32::from_rgba_unmultiplied(64, 68, 76, 215), Color32::from_gray(236))
    } else {
        (Color32::from_rgba_unmultiplied(226, 232, 240, 235), Color32::from_gray(32))
    };
    ui.add(
        Button::new(RichText::new(label).size(11.5).color(text_color))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(6)
            .min_size(vec2(38.0, 22.0)),
    )
}

fn step_button(ui: &mut Ui, label: &str) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let fill = if dark {
        Color32::from_rgba_unmultiplied(64, 68, 76, 215)
    } else {
        Color32::from_rgba_unmultiplied(226, 232, 240, 235)
    };
    let text_color = if dark {
        Color32::from_gray(236)
    } else {
        Color32::from_gray(32)
    };
    ui.add(
        Button::new(RichText::new(label).size(12.5).strong().color(text_color))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(5)
            .min_size(vec2(22.0, 20.0)),
    )
}

fn small_icon_btn(ui: &mut Ui, icon: Icon, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 5, theme::gray(ui, 66, 216));
    }
    icons::paint(ui.painter(), rect.center(), icon, 13.0, theme::muted(ui));
    resp.on_hover_text(tip)
}

// --- Doğrudan Yapıştırma ve Çakışma Uyarı Modalları ---

pub enum PasteDialogOutcome {
    Pending,
    Cancelled,
    Saved { folder: PathBuf, file_name: String },
}

pub enum PasteDialog {
    ImageConflict {
        folder: PathBuf,
        png: Arc<Vec<u8>>,
        original_name: String,
        new_name: String,
        error: Option<String>,
        focus: bool,
    },
    TextSave {
        folder: PathBuf,
        text: String,
        preview_lines: String,
        format: TextExportFormat,
        file_name: String,
        error: Option<String>,
        focus: bool,
    },
}

/// Görseli hedef klasöre doğrudan kaydetmeyi dener; aynı isimde dosya varsa çakışma modalı döndürür.
pub fn save_image_or_conflict(
    folder: PathBuf,
    png: Arc<Vec<u8>>,
) -> Result<Result<String, PasteDialog>, String> {
    let default_name = tr("clipboard_image_default_name").to_owned();
    if folder.join(&default_name).exists() {
        let suggested = suggest_unique_name(&folder, &default_name);
        return Ok(Err(PasteDialog::ImageConflict {
            folder,
            png,
            original_name: default_name,
            new_name: suggested,
            error: None,
            focus: true,
        }));
    }
    write_file_bytes(&folder, &default_name, &png, false)
        .map(|_| Ok(default_name))
        .map_err(|err| err.to_string())
}

/// Metni seçili biçimle doğrudan kaydetmeyi dener (format `None` ise veya dosya çakışırsa modal açar).
pub fn save_text_or_prompt(
    folder: PathBuf,
    text: String,
    format: Option<TextExportFormat>,
) -> Result<Result<String, PasteDialog>, String> {
    let chosen = format.unwrap_or(TextExportFormat::Txt);
    let default_name = format!("{}.{}", tr("clipboard_text_default_stem"), chosen.extension());
    let (preview_lines, _, _) = make_text_preview(&text);

    // Format açıkça seçildiyse ve aynı isimde dosya yoksa doğrudan kaydeder.
    if let Some(fmt) = format
        && !folder.join(&default_name).exists()
    {
        let bytes = encode_text_document(&text, fmt).map_err(|err| err.to_string())?;
        write_file_bytes(&folder, &default_name, &bytes, false).map_err(|err| err.to_string())?;
        return Ok(Ok(default_name));
    }

    Ok(Err(PasteDialog::TextSave {
        folder,
        text,
        preview_lines,
        format: chosen,
        file_name: default_name,
        error: None,
        focus: true,
    }))
}

impl PasteDialog {
    pub fn show(&mut self, ctx: &egui::Context) -> PasteDialogOutcome {
        let dark = ctx.style().visuals.dark_mode;
        match self {
            Self::ImageConflict {
                folder,
                png,
                original_name,
                new_name,
                error,
                focus,
            } => {
                let (outcome, should_close) =
                    glass::modal(ctx, Id::new("clipboard-image-conflict"), 400.0, |ui| {
                        ui.label(RichText::new(tr("paste_image")).size(16.0).strong());
                        ui.add_space(6.0);
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            trf("clipboard_file_exists_warning", &[("name", original_name.clone())]),
                        );
                        ui.add_space(10.0);
                        ui.label(RichText::new(tr("new_name")).size(12.0).color(theme::muted(ui)));
                        let edit = ui.add(
                            TextEdit::singleline(new_name)
                                .desired_width(ui.available_width())
                                .min_size(vec2(ui.available_width(), 28.0)),
                        );
                        if std::mem::take(focus) {
                            edit.request_focus();
                        }
                        if let Some(err) = error.as_deref() {
                            ui.add_space(6.0);
                            ui.colored_label(ui.visuals().error_fg_color, err);
                        }
                        ui.add_space(14.0);
                        let enter = ui.input(|i| i.key_pressed(Key::Enter));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if glass::primary_button(ui, tr("clipboard_save_as_new"), true).clicked() || enter {
                                let trimmed = new_name.trim().to_owned();
                                let final_name = if trimmed.to_ascii_lowercase().ends_with(".png") {
                                    trimmed
                                } else {
                                    format!("{trimmed}.png")
                                };
                                match write_file_bytes(folder, &final_name, png, false) {
                                    Ok(_) => PasteDialogOutcome::Saved {
                                        folder: folder.clone(),
                                        file_name: final_name,
                                    },
                                    Err(err) => {
                                        *error = Some(err.to_string());
                                        PasteDialogOutcome::Pending
                                    }
                                }
                            } else if glass::danger_button(ui, tr("overwrite"), true).clicked() {
                                match write_file_bytes(folder, original_name, png, true) {
                                    Ok(_) => PasteDialogOutcome::Saved {
                                        folder: folder.clone(),
                                        file_name: original_name.clone(),
                                    },
                                    Err(err) => {
                                        *error = Some(err.to_string());
                                        PasteDialogOutcome::Pending
                                    }
                                }
                            } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                                PasteDialogOutcome::Cancelled
                            } else {
                                PasteDialogOutcome::Pending
                            }
                        })
                        .inner
                    });
                if should_close && matches!(outcome, PasteDialogOutcome::Pending) {
                    PasteDialogOutcome::Cancelled
                } else {
                    outcome
                }
            }
            Self::TextSave {
                folder,
                text,
                preview_lines,
                format,
                file_name,
                error,
                focus,
            } => {
                let (outcome, should_close) =
                    glass::modal(ctx, Id::new("clipboard-text-save"), 430.0, |ui| {
                        ui.label(RichText::new(tr("clipboard_text_modal_title")).size(16.0).strong());
                        ui.add_space(10.0);

                        // Format seçici segment butonları: TXT, Word, JSON, XML, HTML
                        ui.horizontal(|ui| {
                            let gap = ui.spacing().item_spacing.x;
                            let count = TextExportFormat::ALL.len() as f32;
                            let btn_w = ((ui.available_width() - gap * (count - 1.0)) / count).max(54.0);
                            for option in TextExportFormat::ALL {
                                if glass::segment_button(ui, option.short_label(), *format == option, btn_w).clicked()
                                {
                                    *format = option;
                                    *file_name = apply_extension(file_name, option.extension());
                                    *error = None;
                                }
                            }
                        });

                        ui.add_space(10.0);
                        ui.label(RichText::new(tr("name")).size(12.0).color(theme::muted(ui)));
                        let edit = ui.add(
                            TextEdit::singleline(file_name)
                                .desired_width(ui.available_width())
                                .min_size(vec2(ui.available_width(), 28.0)),
                        );
                        if std::mem::take(focus) {
                            edit.request_focus();
                        }

                        // Metnin ilk 4 satırlık canlı önizlemesi
                        ui.add_space(8.0);
                        let preview_bg = if dark {
                            Color32::from_rgba_unmultiplied(28, 31, 38, 210)
                        } else {
                            Color32::from_rgba_unmultiplied(236, 240, 246, 220)
                        };
                        Frame::new()
                            .fill(preview_bg)
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(preview_lines.as_str()).size(11.5).monospace());
                            });

                        let candidate = file_name.trim();
                        let exists = !candidate.is_empty() && folder.join(candidate).exists();
                        if exists {
                            ui.add_space(8.0);
                            ui.colored_label(
                                ui.visuals().warn_fg_color,
                                trf("clipboard_file_exists_warning", &[("name", candidate.to_owned())]),
                            );
                        }
                        if let Some(err) = error.as_deref() {
                            ui.add_space(6.0);
                            ui.colored_label(ui.visuals().error_fg_color, err);
                        }

                        ui.add_space(14.0);
                        let enter = ui.input(|i| i.key_pressed(Key::Enter));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let submit = if exists {
                                glass::danger_button(ui, tr("overwrite"), true).clicked()
                            } else {
                                glass::primary_button(ui, tr("save"), !candidate.is_empty()).clicked() || enter
                            };
                            if submit && !candidate.is_empty() {
                                let final_name = if Path::new(candidate).extension().is_some() {
                                    candidate.to_owned()
                                } else {
                                    format!("{candidate}.{}", format.extension())
                                };
                                match encode_text_document(text, *format)
                                    .and_then(|bytes| write_file_bytes(folder, &final_name, &bytes, exists))
                                {
                                    Ok(_) => PasteDialogOutcome::Saved {
                                        folder: folder.clone(),
                                        file_name: final_name,
                                    },
                                    Err(err) => {
                                        *error = Some(err.to_string());
                                        PasteDialogOutcome::Pending
                                    }
                                }
                            } else if exists
                                && glass::primary_button(ui, tr("clipboard_save_as_new"), true).clicked()
                            {
                                let unique = suggest_unique_name(folder, candidate);
                                match encode_text_document(text, *format)
                                    .and_then(|bytes| write_file_bytes(folder, &unique, &bytes, false))
                                {
                                    Ok(_) => PasteDialogOutcome::Saved {
                                        folder: folder.clone(),
                                        file_name: unique,
                                    },
                                    Err(err) => {
                                        *error = Some(err.to_string());
                                        PasteDialogOutcome::Pending
                                    }
                                }
                            } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                                PasteDialogOutcome::Cancelled
                            } else {
                                PasteDialogOutcome::Pending
                            }
                        })
                        .inner
                    });
                if should_close && matches!(outcome, PasteDialogOutcome::Pending) {
                    PasteDialogOutcome::Cancelled
                } else {
                    outcome
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use zip::ZipArchive;

    fn make_dib_header(w: i32, h: i32, bits: u16) -> Vec<u8> {
        let mut dib = Vec::new();
        dib.extend_from_slice(&40_u32.to_le_bytes());
        dib.extend_from_slice(&w.to_le_bytes());
        dib.extend_from_slice(&h.to_le_bytes());
        dib.extend_from_slice(&1_u16.to_le_bytes());
        dib.extend_from_slice(&bits.to_le_bytes());
        dib.extend_from_slice(&BI_RGB.to_le_bytes());
        dib.extend_from_slice(&0_u32.to_le_bytes());
        dib.extend_from_slice(&0_i32.to_le_bytes());
        dib.extend_from_slice(&0_i32.to_le_bytes());
        dib.extend_from_slice(&0_u32.to_le_bytes());
        dib.extend_from_slice(&0_u32.to_le_bytes());
        dib
    }

    #[test]
    fn decodes_24bit_and_32bit_zero_alpha_dib_into_valid_png() {
        // 32-bit DIB (tüm alpha=0 -> otomatik 255 opaklaştırılmalı)
        let mut dib32 = make_dib_header(2, 2, 32);
        // 4 piksel BGRA (kırmızı = [0, 0, 255, 0])
        for _ in 0..4 {
            dib32.extend_from_slice(&[0, 0, 255, 0]);
        }
        let rgba32 = decode_dib_to_rgba(&dib32).unwrap();
        assert_eq!(rgba32.dimensions(), (2, 2));
        assert_eq!(rgba32.get_pixel(0, 0).0, [255, 0, 0, 255]);
        let png = encode_rgba_to_png(&rgba32).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

        // 24-bit DIB (top-down, satır 4-bayt hizalamalı: 2*3=6 -> 8 bayt stride)
        let mut dib24 = make_dib_header(2, -1, 24);
        dib24.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0]); // Mavi, Yeşil + 2 padding bayt
        let rgba24 = decode_dib_to_rgba(&dib24).unwrap();
        assert_eq!(rgba24.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(rgba24.get_pixel(1, 0).0, [0, 255, 0, 255]);
    }

    #[test]
    fn encodes_all_text_formats_including_valid_openxml_docx() {
        let sample = "Merhaba <Dünya> & Test\nİkinci satır";

        let txt = encode_text_document(sample, TextExportFormat::Txt).unwrap();
        assert_eq!(String::from_utf8(txt).unwrap(), sample);

        // Gerçek .docx ZIP arşivi olarak açılıp word/document.xml doğrulanır.
        let docx = encode_text_document(sample, TextExportFormat::Docx).unwrap();
        let mut archive = ZipArchive::new(Cursor::new(docx)).unwrap();
        let mut doc_xml = String::new();
        archive.by_name("word/document.xml").unwrap().read_to_string(&mut doc_xml).unwrap();
        assert!(doc_xml.contains("Merhaba &lt;Dünya&gt; &amp; Test"));
        assert!(doc_xml.contains("İkinci satır"));

        let json_plain = encode_text_document(sample, TextExportFormat::Json).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&json_plain).unwrap();
        assert_eq!(parsed["text"], sample);

        let json_valid = encode_text_document(r#"{"a":1,"b":[2,3]}"#, TextExportFormat::Json).unwrap();
        let pretty = String::from_utf8(json_valid).unwrap();
        assert!(pretty.contains("\"a\": 1"));

        let xml = String::from_utf8(encode_text_document(sample, TextExportFormat::Xml).unwrap()).unwrap();
        assert!(xml.contains("<?xml version=\"1.0\""));
        assert!(xml.contains("&lt;Dünya&gt;"));

        let html = String::from_utf8(encode_text_document(sample, TextExportFormat::Html).unwrap()).unwrap();
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("&lt;Dünya&gt;"));
    }

    #[test]
    fn conflict_detection_unique_name_and_history_limit_work() {
        let dir = tempfile::tempdir().unwrap();
        let png = Arc::new(encode_rgba_to_png(&RgbaImage::new(2, 2)).unwrap());

        // İlk kayıt doğrudan başarılı olur.
        let first = save_image_or_conflict(dir.path().to_path_buf(), Arc::clone(&png)).unwrap();
        let saved_name = match first {
            Ok(name) => name,
            Err(_) => panic!("ilk görsel çakışmasız kaydedilmeli"),
        };
        assert!(dir.path().join(&saved_name).is_file());

        // Aynı klasöre ikinci kayıt çakışma modalı döndürür ve benzersiz alternatif ad önerir.
        let second = save_image_or_conflict(dir.path().to_path_buf(), Arc::clone(&png)).unwrap();
        assert!(matches!(second, Err(PasteDialog::ImageConflict { .. })));
        let unique = suggest_unique_name(dir.path(), &saved_name);
        assert!(unique.contains("(2)"));
        assert!(!dir.path().join(&unique).exists());

        // Geçmiş sınırı ve tekrarlı öğeyi en başa taşıma testi.
        let mut center = ClipboardCenter::default();
        for i in 1..=6 {
            let text = format!("not {i}");
            let (preview_lines, line_count, char_count) = make_text_preview(&text);
            center.push_item(
                HistoryData::Text {
                    content: text,
                    preview_lines,
                    line_count,
                    char_count,
                },
                3,
            );
        }
        assert_eq!(center.count(), 3);
        // "not 4" tekrar eklendiğinde kopya oluşturmadan en başa taşınmalı.
        let (preview_lines, line_count, char_count) = make_text_preview("not 4");
        center.push_item(
            HistoryData::Text {
                content: "not 4".into(),
                preview_lines,
                line_count,
                char_count,
            },
            3,
        );
        assert_eq!(center.count(), 3);
        assert!(matches!(&center.items[0].data, HistoryData::Text { content, .. } if content == "not 4"));
    }
}
