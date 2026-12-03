use crate::i18n::{text as tr, interpolate as trf};
use eframe::egui::Context;
use std::{
    collections::HashMap,
    fs, io,
    os::windows::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;

pub const MAX_SHEETS: usize = 3;
const CACHE_SIZE: usize = 512;
const FRESH_FOR: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum FileKind {
    Pdf,
    Document,
    Spreadsheet,
    Presentation,
    Image,
    Video,
    Audio,
    Archive,
    Code,
    Text,
    Other,
}

impl FileKind {
    const ALL: [Self; 11] = [
        Self::Pdf, Self::Document, Self::Spreadsheet, Self::Presentation, Self::Image,
        Self::Video, Self::Audio, Self::Archive, Self::Code, Self::Text, Self::Other,
    ];

    pub fn for_path(path: &Path) -> Self {
        let extension = path.extension().and_then(|value| value.to_str()).unwrap_or_default();
        match extension.to_ascii_lowercase().as_str() {
            "pdf" => Self::Pdf,
            "doc" | "docx" | "odt" | "rtf" | "pages" => Self::Document,
            "xls" | "xlsx" | "ods" | "csv" | "tsv" => Self::Spreadsheet,
            "ppt" | "pptx" | "odp" | "key" => Self::Presentation,
            "png" | "jpg" | "jpeg" | "svg" | "webp" | "gif" | "bmp" | "heic" | "ico" | "tif" | "tiff" => Self::Image,
            "mp4" | "mkv" | "mov" | "avi" | "webm" => Self::Video,
            "mp3" | "flac" | "wav" | "m4a" | "ogg" => Self::Audio,
            "zip" | "7z" | "rar" | "gz" | "tar" => Self::Archive,
            "rs" | "py" | "js" | "ts" | "html" | "css" | "json" | "xml" | "toml"
            | "c" | "cpp" | "cs" | "java" | "gd" | "gdshader" | "ps1" => Self::Code,
            "txt" | "md" | "log" => Self::Text,
            _ => Self::Other,
        }
    }

    pub fn style(self) -> (&'static str, [u8; 3]) {
        match self {
            Self::Pdf => ("PDF", [211, 65, 72]),
            Self::Document => ("DOC", [53, 105, 198]),
            Self::Spreadsheet => ("XLS", [31, 133, 91]),
            Self::Presentation => ("PPT", [199, 95, 54]),
            Self::Image => ("IMG", [69, 133, 166]),
            Self::Video => ("VID", [127, 78, 160]),
            Self::Audio => ("AUD", [148, 67, 126]),
            Self::Archive => ("ZIP", [166, 111, 40]),
            Self::Code => ("</>", [43, 129, 145]),
            Self::Text => ("TXT", [75, 103, 122]),
            Self::Other => ("", [119, 127, 139]),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderPreview {
    pub file_count: usize,
    pub folder_count: usize,
    pub sheets: [Option<FileKind>; MAX_SHEETS],
}

impl FolderPreview {
    pub fn summary(self) -> String {
        match (self.folder_count, self.file_count) {
            (0, 0) => tr("empty").into(),
            (folders, 0) => trf("folders", &[("folders", format!("{}", folders))]),
            (0, files) => trf("files", &[("files", format!("{}", files))]),
            (folders, files) => trf("folders_files", &[("folders", format!("{}", folders)), ("files", format!("{}", files))]),
        }
    }
}

fn scan(path: &Path, show_hidden: bool, cancelled: &AtomicBool) -> io::Result<FolderPreview> {
    let mut counts = [0_usize; FileKind::ALL.len()];
    let mut file_count = 0;
    let mut folder_count = 0;
    for entry in fs::read_dir(path)? {
        if cancelled.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let entry = entry?;
        let kind = entry.file_type()?;
        if !show_hidden && entry.metadata().is_ok_and(|metadata|
            metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
        {
            continue;
        }
        if kind.is_dir() || kind.is_symlink_dir() {
            folder_count += 1;
            continue;
        }
        let kind = FileKind::for_path(Path::new(&entry.file_name()));
        counts[kind as usize] += 1;
        file_count += 1;
    }

    let mut order = FileKind::ALL;
    order.sort_by_key(|kind| std::cmp::Reverse(counts[*kind as usize]));
    let mut sheets = [None; MAX_SHEETS];
    let mut next = 0;
    // Show different file types first, then use repeats to represent additional files.
    for kind in order {
        if next == MAX_SHEETS || counts[kind as usize] == 0 {
            break;
        }
        sheets[next] = Some(kind);
        counts[kind as usize] -= 1;
        next += 1;
    }
    for kind in order {
        let copies = counts[kind as usize].min(MAX_SHEETS - next);
        sheets[next..next + copies].fill(Some(kind));
        next += copies;
    }
    Ok(FolderPreview { file_count, folder_count, sheets })
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct Key {
    path: PathBuf,
    show_hidden: bool,
}

struct Work {
    key: Key,
    serial: u64,
    cancelled: Arc<AtomicBool>,
}

struct ResultMessage {
    key: Key,
    serial: u64,
    preview: Option<FolderPreview>,
}

struct CacheEntry {
    preview: Option<FolderPreview>,
    completed_at: Option<Instant>,
    work: Option<(u64, Arc<AtomicBool>)>,
    last_seen: u64,
}

impl Drop for CacheEntry {
    fn drop(&mut self) {
        if let Some((_, cancelled)) = &self.work {
            cancelled.store(true, Ordering::Relaxed);
        }
    }
}

pub struct FolderPreviews {
    request: SyncSender<Work>,
    results: Receiver<ResultMessage>,
    cache: HashMap<Key, CacheEntry>,
    serial: u64,
    frame: u64,
}

impl FolderPreviews {
    pub fn new(ctx: &Context) -> Self {
        let (request, requests) = mpsc::sync_channel::<Work>(24);
        let (send, results) = mpsc::channel();
        let requests = Arc::new(Mutex::new(requests));
        for worker in 0..2 {
            let (requests, send, ctx) = (requests.clone(), send.clone(), ctx.clone());
            let _ = thread::Builder::new().name(format!("nfm-folder-preview-{worker}")).spawn(move || {
                loop {
                    let work = match requests.lock().ok().and_then(|queue| queue.recv().ok()) {
                        Some(work) => work,
                        None => break,
                    };
                    let preview = if work.cancelled.load(Ordering::Relaxed) {
                        None
                    } else {
                        scan(&work.key.path, work.key.show_hidden, &work.cancelled).ok()
                    };
                    if send.send(ResultMessage { key: work.key, serial: work.serial, preview }).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self { request, results, cache: HashMap::new(), serial: 0, frame: 0 }
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
        while let Ok(message) = self.results.try_recv() {
            if let Some(entry) = self.cache.get_mut(&message.key)
                && entry.work.as_ref().is_some_and(|(serial, _)| *serial == message.serial)
            {
                entry.preview = message.preview;
                entry.completed_at = Some(Instant::now());
                entry.work = None;
            }
        }
        if self.cache.len() > CACHE_SIZE {
            let mut entries: Vec<_> = self.cache.iter().map(|(key, entry)| (key.clone(), entry.last_seen)).collect();
            entries.sort_unstable_by_key(|(_, last_seen)| *last_seen);
            for (key, _) in entries.into_iter().take(self.cache.len() - CACHE_SIZE) {
                self.cache.remove(&key);
            }
        }
    }

    pub fn get(&mut self, path: &Path, show_hidden: bool) -> Option<FolderPreview> {
        let key = Key { path: path.into(), show_hidden };
        let entry = self.cache.entry(key.clone()).or_insert(CacheEntry {
            preview: None, completed_at: None, work: None, last_seen: self.frame,
        });
        entry.last_seen = self.frame;
        if entry.work.is_none()
            && entry.completed_at.is_none_or(|time| time.elapsed() >= FRESH_FOR)
        {
            self.serial += 1;
            let cancelled = Arc::new(AtomicBool::new(false));
            if self.request.try_send(Work { key, serial: self.serial, cancelled: cancelled.clone() }).is_ok() {
                entry.work = Some((self.serial, cancelled));
            }
        }
        entry.preview
    }

    pub fn invalidate(&mut self, path: &Path, include_children: bool) {
        let matches = |other: &Path| other.as_os_str().eq_ignore_ascii_case(path.as_os_str());
        self.cache.retain(|key, _| !matches(&key.path)
            && !(include_children && key.path.parent().is_some_and(matches)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;

    #[test]
    fn preview_counts_direct_files_and_folders_and_respects_hidden_setting() {
        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path();
        let cancelled = AtomicBool::new(false);
        assert_eq!(scan(folder, false, &cancelled).unwrap(), FolderPreview::default());

        fs::create_dir(folder.join("nested")).unwrap();
        fs::write(folder.join("nested/ignored.txt"), b"").unwrap();
        fs::create_dir(folder.join("nested/ignored")).unwrap();
        let only_folders = scan(folder, false, &cancelled).unwrap();
        assert_eq!(only_folders.summary(), "1 klasör");
        assert_eq!(only_folders.file_count, 0);
        assert_eq!(only_folders.sheets, [None; MAX_SHEETS]);
        fs::write(folder.join("Report.PDF"), b"").unwrap();
        fs::write(folder.join("Notes.pdf"), b"").unwrap();
        fs::write(folder.join("Cover.JPG"), b"").unwrap();
        let hidden = folder.join("Table.xlsx");
        fs::write(&hidden, b"").unwrap();
        let hidden_folder = folder.join("hidden-folder");
        fs::create_dir(&hidden_folder).unwrap();
        for hidden in [hidden, hidden_folder] {
            let path: Vec<_> = hidden.as_os_str().encode_wide().chain([0]).collect();
            assert_ne!(unsafe { SetFileAttributesW(path.as_ptr(), FILE_ATTRIBUTE_HIDDEN) }, 0);
        }

        let preview = scan(folder, false, &cancelled).unwrap();
        assert_eq!(preview.summary(), "1 klasör · 3 dosya");
        assert_eq!(preview.sheets, [Some(FileKind::Pdf), Some(FileKind::Image), Some(FileKind::Pdf)]);
        let preview = scan(folder, true, &cancelled).unwrap();
        assert_eq!(preview.summary(), "2 klasör · 4 dosya");
        assert_eq!(preview.sheets, [Some(FileKind::Pdf), Some(FileKind::Spreadsheet), Some(FileKind::Image)]);
    }
}
