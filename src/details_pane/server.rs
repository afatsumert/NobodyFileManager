use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{TcpListener, TcpStream},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::SystemTime,
};

/// WebView2 içinde gösterilebilen yerel medya ve belge önizleme türleri.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Pdf,
    Video,
    Audio,
    Model3D,
}

/// Önizleme paneli için yalnızca `127.0.0.1` üzerinde çalışan token korumalı yerel HTTP sunucusu.
pub struct PreviewServer {
    port: u16,
    token: String,
    active_file: Arc<Mutex<Option<PathBuf>>>,
    seq: AtomicU64,
}

impl PreviewServer {
    /// Rastgele boş bir loopback portunda yerel önizleme sunucusunu başlatır.
    pub fn start() -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let token = format!("{:016x}{:016x}", nanos as u64, (nanos >> 64) as u64 ^ u64::from(port) * 0x9E37_79B9);
        let active_file: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
        let server_file = Arc::clone(&active_file);
        let server_token = token.clone();

        thread::Builder::new()
            .name("nfm-preview-http".into())
            .spawn(move || {
                for incoming in listener.incoming() {
                    let Ok(stream) = incoming else { break };
                    let file_ref = Arc::clone(&server_file);
                    let tok = server_token.clone();
                    thread::spawn(move || {
                        let _ = handle_connection(stream, &tok, &file_ref);
                    });
                }
            })?;

        Ok(Self {
            port,
            token,
            active_file,
            seq: AtomicU64::new(1),
        })
    }

    /// Aktif önizlenen yerel dosyayı günceller ve yeni bir önbellek kırma sayacı döndürür.
    pub fn set_active_file(&self, path: Option<PathBuf>) -> u64 {
        if let Ok(mut guard) = self.active_file.lock() {
            *guard = path;
        }
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    /// İstenen medya türü için yerel sunucu URL'sini üretir.
    pub fn url_for(&self, kind: MediaKind, seq: u64, light: bool, path: &Path, turkish: bool) -> String {
        let theme = if light { "light" } else { "dark" };
        let lang = if turkish { "tr" } else { "en" };
        let base = format!("http://127.0.0.1:{}/{}", self.port, self.token);
        match kind {
            MediaKind::Pdf => format!("{base}/file?v={seq}"),
            MediaKind::Video => format!("{base}/video?v={seq}&theme={theme}&lang={lang}"),
            MediaKind::Audio => format!("{base}/audio?v={seq}&theme={theme}&lang={lang}"),
            MediaKind::Model3D => {
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("obj")
                    .to_ascii_lowercase();
                format!("{base}/3d?v={seq}&theme={theme}&lang={lang}&ext={ext}")
            }
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    token: &str,
    active_file: &Mutex<Option<PathBuf>>,
) -> io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    if method != "GET" && method != "HEAD" {
        return write_status(&mut stream, "405 Method Not Allowed");
    }

    let mut range_header = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("Range")
        {
            range_header = Some(value.trim().to_owned());
        }
    }

    let (raw_path, query) = target.split_once('?').unwrap_or((target, ""));
    let expected_prefix = format!("/{token}/");
    let Some(route) = raw_path.strip_prefix(&expected_prefix) else {
        return write_status(&mut stream, "403 Forbidden");
    };

    let head_only = method == "HEAD";
    let current = active_file.lock().ok().and_then(|g| g.clone());
    match route {
        "file" => {
            let Some(path) = current.filter(|p| p.is_file()) else {
                return write_status(&mut stream, "404 Not Found");
            };
            serve_file(&mut stream, &path, range_header.as_deref(), head_only)
        }
        "video" | "audio" => {
            let Some(path) = current else {
                return write_status(&mut stream, "404 Not Found");
            };
            let is_video = route == "video";
            let light = query_param(query, "theme").as_deref() == Some("light");
            let v = query_param(query, "v").unwrap_or_else(|| "1".into());
            let title = crate::folder_name(&path);
            let media_src = format!("/{token}/file?v={v}");
            let html = media_player_html(is_video, light, &title, &media_src);
            write_html(&mut stream, &html, head_only)
        }
        "3d" => {
            let ext = query_param(query, "ext").unwrap_or_else(|| "obj".into());
            let theme = query_param(query, "theme").unwrap_or_else(|| "dark".into());
            let lang = query_param(query, "lang").unwrap_or_else(|| "en".into());
            let v = query_param(query, "v").unwrap_or_else(|| "1".into());
            // viewer3d.html query parametreleriyle kendini besleyebilmesi için gerekirse yönlendirme yerine inline HTML döndürür.
            let _ = (ext, theme, lang, v);
            let html = include_str!("viewer3d.html");
            write_html(&mut stream, html, head_only)
        }
        asset_rel if asset_rel.starts_with("asset/") => {
            let Some(base_file) = current else {
                return write_status(&mut stream, "404 Not Found");
            };
            let Some(base_dir) = base_file.parent() else {
                return write_status(&mut stream, "404 Not Found");
            };
            let rel = percent_decode(asset_rel.trim_start_matches("asset/"));
            let Some(asset_path) = safe_subpath(base_dir, &rel) else {
                return write_status(&mut stream, "403 Forbidden");
            };
            if !asset_path.is_file() {
                return write_status(&mut stream, "404 Not Found");
            }
            serve_file(&mut stream, &asset_path, range_header.as_deref(), head_only)
        }
        _ => write_status(&mut stream, "404 Not Found"),
    }
}

fn serve_file(
    stream: &mut TcpStream,
    path: &Path,
    range_header: Option<&str>,
    head_only: bool,
) -> io::Result<()> {
    let mut file = File::open(path)?;
    let total = file.metadata()?.len();
    let mime = mime_for_path(path);

    if let Some(range_raw) = range_header
        && let Some((start, end)) = parse_byte_range(range_raw, total)
    {
        let length = end - start + 1;
        let header = format!(
            "HTTP/1.1 206 Partial Content\r\n\
             Content-Type: {mime}\r\n\
             Content-Length: {length}\r\n\
             Content-Range: bytes {start}-{end}/{total}\r\n\
             Accept-Ranges: bytes\r\n\
             Cache-Control: no-store\r\n\
             Connection: close\r\n\r\n"
        );
        stream.write_all(header.as_bytes())?;
        if !head_only {
            file.seek(SeekFrom::Start(start))?;
            copy_exact(&mut file, stream, length)?;
        }
        return stream.flush();
    }

    let header = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: {mime}\r\n\
         Content-Length: {total}\r\n\
         Accept-Ranges: bytes\r\n\
         Content-Disposition: inline\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(header.as_bytes())?;
    if !head_only {
        io::copy(&mut file, stream)?;
    }
    stream.flush()
}

fn copy_exact(reader: &mut File, writer: &mut TcpStream, mut remaining: u64) -> io::Result<()> {
    let mut buf = [0u8; 64 * 1024];
    while remaining > 0 {
        let to_read = remaining.min(buf.len() as u64) as usize;
        let read = reader.read(&mut buf[..to_read])?;
        if read == 0 {
            break;
        }
        writer.write_all(&buf[..read])?;
        remaining -= read as u64;
    }
    Ok(())
}

fn write_html(stream: &mut TcpStream, html: &str, head_only: bool) -> io::Result<()> {
    let bytes = html.as_bytes();
    let header = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        bytes.len()
    );
    stream.write_all(header.as_bytes())?;
    if !head_only {
        stream.write_all(bytes)?;
    }
    stream.flush()
}

fn write_status(stream: &mut TcpStream, status: &str) -> io::Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()
}

/// `Range: bytes=start-end` başlığını doğrular ve `(start, end)` kapalı aralığını döndürür.
pub fn parse_byte_range(header: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let spec = header.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (start_str, end_str) = first.split_once('-')?;
    if start_str.is_empty() {
        let suffix: u64 = end_str.trim().parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: u64 = start_str.trim().parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_str.trim().is_empty() {
        total - 1
    } else {
        end_str.trim().parse::<u64>().ok()?.min(total - 1)
    };
    (start <= end).then_some((start, end))
}

fn safe_subpath(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = base.to_path_buf();
    let mut pushed = false;
    for part in rel.replace('\\', "/").split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        let candidate = Path::new(part);
        let mut comps = candidate.components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(seg)), None) => {
                out.push(seg);
                pushed = true;
            }
            _ => return None,
        }
    }
    pushed.then_some(out)
}

fn query_param(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == name
        {
            return Some(percent_decode(v));
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("pdf") => "application/pdf",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("ogv") => "video/ogg",
        Some("mkv") => "video/x-matroska",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("m4a" | "aac") => "audio/mp4",
        Some("opus") => "audio/opus",
        Some("gltf") => "model/gltf+json",
        Some("glb") => "model/gltf-binary",
        Some("bin") => "application/octet-stream",
        _ => "application/octet-stream",
    }
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn media_player_html(video: bool, light: bool, title: &str, src: &str) -> String {
    let bg = if light { "#f1f3f6" } else { "#1e2024" };
    let card = if light { "#ffffff" } else { "#272a30" };
    let text = if light { "#1f2328" } else { "#e8eaed" };
    let border = if light { "rgba(0,0,0,0.10)" } else { "rgba(255,255,255,0.12)" };
    let title_esc = escape_html(title);
    let media_tag = if video {
        format!(
            "<video controls preload=\"metadata\" style=\"width:100%;height:100%;max-height:100%;border-radius:8px;background:#000;outline:none;\" src=\"{src}\"></video>"
        )
    } else {
        format!(
            "<div style=\"width:100%;background:{card};border:1px solid {border};border-radius:10px;padding:14px;box-sizing:border-box;text-align:center;\">\
             <div style=\"font-size:13px;font-weight:600;margin-bottom:10px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;\">{title_esc}</div>\
             <audio controls preload=\"metadata\" style=\"width:100%;outline:none;\" src=\"{src}\"></audio>\
             </div>"
        )
    };
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head>\
         <body style=\"margin:0;padding:8px;width:100vw;height:100vh;box-sizing:border-box;background:{bg};color:{text};font-family:'Segoe UI',sans-serif;display:flex;align-items:center;justify-content:center;overflow:hidden;\">\
         {media_tag}\
         </body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_byte_range_handles_open_and_closed_ranges() {
        assert_eq!(parse_byte_range("bytes=0-4", 10), Some((0, 4)));
        assert_eq!(parse_byte_range("bytes=5-", 10), Some((5, 9)));
        assert_eq!(parse_byte_range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(parse_byte_range("bytes=0-99", 10), Some((0, 9)));
        assert_eq!(parse_byte_range("bytes=10-12", 10), None);
        assert_eq!(parse_byte_range("bytes=0-0", 0), None);
    }

    #[test]
    fn preview_server_serves_range_requests_and_enforces_token() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.bin");
        std::fs::write(&file, b"0123456789").unwrap();

        let server = PreviewServer::start().unwrap();
        let seq = server.set_active_file(Some(file.clone()));

        let read_raw = |req: &str| -> String {
            let mut stream = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
            stream.write_all(req.as_bytes()).unwrap();
            let mut out = Vec::new();
            stream.read_to_end(&mut out).unwrap();
            String::from_utf8_lossy(&out).into_owned()
        };

        let forbidden = read_raw("GET /wrongtoken/file HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(forbidden.starts_with("HTTP/1.1 403 Forbidden"));

        let full = read_raw(&format!(
            "GET /{}/file?v={seq} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            server.token
        ));
        assert!(full.starts_with("HTTP/1.1 200 OK"));
        assert!(full.ends_with("0123456789"));

        let partial = read_raw(&format!(
            "GET /{}/file?v={seq} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=2-5\r\n\r\n",
            server.token
        ));
        assert!(partial.starts_with("HTTP/1.1 206 Partial Content"));
        assert!(partial.contains("Content-Range: bytes 2-5/10"));
        assert!(partial.ends_with("2345"));

        let viewer = read_raw(&format!(
            "GET /{}/3d?v={seq}&ext=obj HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            server.token
        ));
        assert!(viewer.starts_with("HTTP/1.1 200 OK"));
        assert!(viewer.contains("WebGL"));
    }
}
