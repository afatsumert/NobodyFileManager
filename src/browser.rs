use crate::i18n::{text as tr, interpolate as trf};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    os::windows::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::SystemTime,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortField {
    #[default]
    Name,
    Type,
    Size,
    Modified,
    Created,
}

fn default_folders_first() -> bool {
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sort {
    pub field: SortField,
    #[serde(default)]
    pub descending: bool,
    // Açıkken klasörler daima üstte gruplanır; kapalıyken klasörler dosyalarla birlikte sıralanır.
    #[serde(default = "default_folders_first")]
    pub folders_first: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            field: SortField::Name,
            descending: false,
            folders_first: true,
        }
    }
}

impl Sort {
    // Sıralama alanı değiştirildiğinde tarih sıralamalarında klasörleri dosyalarla birlikte ele alır.
    pub fn with_field(self, field: SortField) -> Self {
        let folders_first = if field != self.field
            && matches!(field, SortField::Modified | SortField::Created)
        {
            false
        } else {
            self.folders_first
        };
        Self {
            field,
            descending: self.descending,
            folders_first,
        }
    }

    // Ayrıntılar görünümünde sütun başlığına tıklandığında yönü veya alanı günceller.
    pub fn toggle_column(self, field: SortField) -> Self {
        if field == self.field {
            Self {
                descending: !self.descending,
                ..self
            }
        } else {
            Self {
                descending: false,
                ..self.with_field(field)
            }
        }
    }
}

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_hidden: bool,
    sort_name: String,
    extension: String,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
}

impl Entry {
    // Sanal liste kaynakları (ör. arşiv içi gezinme) için uyumlu dosya/klasör kaydı oluşturur.
    pub fn virtual_entry(
        name: String,
        path: PathBuf,
        is_dir: bool,
        size: Option<u64>,
        modified: Option<SystemTime>,
    ) -> Self {
        let extension = if !is_dir {
            path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
        } else {
            String::new()
        };
        Self {
            sort_name: name.to_lowercase(),
            name,
            path,
            is_dir,
            is_hidden: false,
            extension,
            size,
            modified,
            created: modified,
        }
    }

    pub fn starts_with(&self, prefix: &str) -> bool {
        self.sort_name.starts_with(prefix)
            || (self.name.contains(['İ', 'ı']) && crate::type_ahead::fold(&self.name).starts_with(prefix))
    }

    pub fn matches(&self, query: &str) -> bool {
        self.sort_name.contains(query)
    }

    pub fn display_name(&self, show_extensions: bool) -> &str {
        if !show_extensions && !self.is_dir {
            self.path.file_stem().and_then(|name| name.to_str()).unwrap_or(&self.name)
        } else {
            &self.name
        }
    }
}

struct Folder {
    path: PathBuf,
    entries: Vec<Entry>,
    skipped: usize,
}

#[derive(Clone, Copy)]
enum Navigation {
    Visit,
    History(usize),
    Refresh,
}

struct Pending {
    path: PathBuf,
    navigation: Navigation,
    result: Receiver<io::Result<Folder>>,
    cancelled: Arc<AtomicBool>,
    sort: Sort,
    reread: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    Folder(PathBuf),
    Computer,
}

pub fn is_drive_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    path.is_absolute() && matches!(path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
}

#[derive(Default)]
pub struct Browser {
    folder: Option<Folder>,
    pending: Option<Pending>,
    history: Vec<Location>,
    location_changed: bool,
    position: usize,
    pub error: Option<String>,
    pub sort: Sort,
}

impl Browser {
    pub fn path(&self) -> Option<&Path> {
        self.folder.as_ref().map(|folder| folder.path.as_path())
    }

    pub fn loading(&self) -> Option<&Path> {
        self.pending.as_ref().map(|pending| pending.path.as_path())
    }

    pub fn entries(&self) -> &[Entry] {
        self.folder.as_ref().map_or(&[], |folder| &folder.entries)
    }

    pub fn skipped(&self) -> usize {
        self.folder.as_ref().map_or(0, |folder| folder.skipped)
    }

    pub fn visit(&mut self, path: PathBuf) {
        self.start(path, Navigation::Visit);
    }

    pub fn can_go_back(&self) -> bool {
        self.position > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.position + 1 < self.history.len()
    }

    pub fn back(&mut self) {
        if self.can_go_back() {
            self.go_to_history(self.position - 1);
        }
    }

    pub fn forward(&mut self) {
        if self.can_go_forward() {
            self.go_to_history(self.position + 1);
        }
    }

    pub fn is_computer(&self) -> bool {
        matches!(self.history.get(self.position), Some(Location::Computer))
    }

    pub fn visit_computer(&mut self) {
        self.show_computer(Navigation::Visit);
    }

    pub fn can_go_up(&self) -> bool {
        self.path().is_some_and(|path| path.parent().is_some() || is_drive_path(path))
    }

    pub fn up(&mut self) {
        if let Some(path) = self.path() {
            if let Some(parent) = path.parent() {
                self.visit(parent.to_path_buf());
            } else if is_drive_path(path) {
                self.visit_computer();
            }
        }
    }

    fn show_computer(&mut self, navigation: Navigation) {
        if matches!(navigation, Navigation::Visit) && !self.is_computer() {
            self.record_visit(Location::Computer);
        } else if let Navigation::History(position) = navigation {
            self.position = position;
        }
        self.folder = None;
        self.pending = None;
        self.error = None;
        self.location_changed = true;
    }

    fn record_visit(&mut self, location: Location) {
        self.history.truncate(self.position + 1);
        self.history.push(location);
        self.position = self.history.len() - 1;
    }

    pub fn refresh(&mut self) {
        if let Some(path) = self.path() {
            self.start(path.to_path_buf(), Navigation::Refresh);
        }
    }

    pub fn set_sort(&mut self, sort: Sort) {
        if self.sort != sort {
            self.sort = sort;
            if let Some(folder) = &mut self.folder {
                sort_entries(&mut folder.entries, sort);
            } else if self.pending.is_none() {
                self.refresh();
            }
        }
    }

    // Klasör değiştirildiğinde diskten yeniden okumadan kayıtlı sıralamayı anında uygular.
    pub fn apply_sort_in_memory(&mut self, sort: Sort) {
        if self.sort != sort {
            self.sort = sort;
            if let Some(folder) = &mut self.folder {
                sort_entries(&mut folder.entries, sort);
            }
        }
    }

    pub fn refresh_changed(&mut self, folders: &[PathBuf]) {
        let changed = |path: &Path| folders.iter()
            .any(|folder| path.as_os_str().eq_ignore_ascii_case(folder.as_os_str()));
        if let Some(pending) = &mut self.pending {
            pending.reread |= changed(&pending.path);
        } else if self.path().is_some_and(changed) {
            self.refresh();
        }
    }

    fn go_to_history(&mut self, position: usize) {
        let navigation = Navigation::History(position);
        match self.history[position].clone() {
            Location::Folder(path) => self.start(path, navigation),
            Location::Computer => self.show_computer(navigation),
        }
    }

    fn start(&mut self, path: PathBuf, navigation: Navigation) {
        self.pending = None;
        self.error = None;
        let (send, result) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let worker_path = path.clone();
        let sort = self.sort;
        let worker = thread::Builder::new()
            .name("nfm-folder".into())
            .spawn(move || {
                let _ = send.send(read_folder(&worker_path, &worker_cancelled, sort));
            });

        match worker {
            Ok(_) => {
                self.pending = Some(Pending {
                    path,
                    navigation,
                    result,
                    cancelled,
                    sort,
                    reread: false,
                });
            }
            Err(error) => self.error = Some(trf("could_not_start_reading_the_folder", &[("error", format!("{}", error))])),
        }
    }

    // Returns true when a complete folder has replaced the previous folder.
    pub fn poll(&mut self) -> bool {
        let location_changed = std::mem::take(&mut self.location_changed);
        let Some(pending) = &self.pending else {
            return location_changed;
        };
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(io::Error::other(tr("reading_stopped_unexpectedly"))),
        };

        let navigation = pending.navigation;
        let reread = pending.reread || self.sort != pending.sort;
        match result {
            Ok(folder) => {
                match navigation {
                    Navigation::Visit if self.path() != Some(&folder.path) => {
                        self.record_visit(Location::Folder(folder.path.clone()));
                    }
                    Navigation::History(position) => self.position = position,
                    _ => {}
                }
                self.folder = Some(folder);
                self.pending = None;
                if reread {
                    self.refresh();
                }
                true
            }
            Err(error) => {
                self.error = Some(trf("could_not_open_folder", &[("0", format!("{}", pending.path.display())), ("error", format!("{}", error))]));
                self.pending = None;
                false
            }
        }
    }
}

fn read_folder(path: &Path, cancelled: &AtomicBool, sort: Sort) -> io::Result<Folder> {
    let path = std::path::absolute(path)?;
    let mut entries = Vec::new();
    let mut skipped = 0;

    for item in fs::read_dir(&path)? {
        if cancelled.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let Ok(item) = item else {
            skipped += 1;
            continue;
        };
        let Ok(kind) = item.file_type() else {
            skipped += 1;
            continue;
        };
        let name = item.file_name().to_string_lossy().into_owned();
        let path = item.path();
        let is_dir = kind.is_dir() || kind.is_symlink_dir();
        let metadata = item.metadata().ok();
        let is_hidden = metadata.as_ref()
            .is_some_and(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0);
        let extension = if !is_dir {
            path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
        } else {
            String::new()
        };
        entries.push(Entry {
            sort_name: name.to_lowercase(),
            name,
            path,
            is_dir,
            is_hidden,
            extension,
            size: metadata.as_ref().filter(|_| !is_dir).map(fs::Metadata::len),
            created: metadata.as_ref().and_then(|metadata| metadata.created().ok()),
            modified: metadata.and_then(|metadata| metadata.modified().ok()),
        });
    }

    sort_entries(&mut entries, sort);
    Ok(Folder { path, entries, skipped })
}

// Dosya listesini klasör önceliği seçeneğine göre seçilen alana göre sıralar.
pub fn sort_entries(entries: &mut [Entry], sort: Sort) {
    entries.sort_unstable_by(|left, right| {
        let group = if sort.folders_first {
            right.is_dir.cmp(&left.is_dir)
        } else {
            std::cmp::Ordering::Equal
        };
        group.then_with(|| {
            let order = match sort.field {
                SortField::Name => left.sort_name.cmp(&right.sort_name),
                SortField::Type => left.extension.cmp(&right.extension),
                SortField::Size => left.size.cmp(&right.size),
                SortField::Modified => left.modified.cmp(&right.modified),
                SortField::Created => left.created.cmp(&right.created),
            }
            .then_with(|| left.sort_name.cmp(&right.sort_name))
            .then_with(|| left.name.cmp(&right.name));
            if sort.descending { order.reverse() } else { order }
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_root_opens_computer_and_computer_has_history() {
        let path = PathBuf::from(r"C:\");
        assert!(is_drive_path(&path));
        assert!(!is_drive_path(Path::new(r"\\server\share\")));
        let mut browser = Browser {
            folder: Some(Folder { path: path.clone(), entries: Vec::new(), skipped: 0 }),
            history: vec![Location::Folder(path), Location::Computer],
            position: 0,
            ..Browser::default()
        };
        assert!(browser.can_go_up());
        browser.up();
        assert!(browser.is_computer());
        assert!(browser.can_go_back());
        assert!(!browser.can_go_up());
        assert!(browser.path().is_none());
        assert!(browser.poll());
        browser.visit_computer();
        assert_eq!(browser.history.len(), 2);
    }

    use std::time::{Duration, Instant};

    fn finish(browser: &mut Browser) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while browser.loading().is_some() {
            browser.poll();
            assert!(Instant::now() < deadline, "Folder read timed out");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn failed_visit_preserves_current_folder_and_forward_history() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let source = root.join("src");
        let mut browser = Browser::default();

        browser.visit(root.clone());
        finish(&mut browser);
        browser.visit(source.clone());
        finish(&mut browser);
        browser.back();
        finish(&mut browser);

        browser.visit(root.join("Cargo.toml"));
        finish(&mut browser);
        assert_eq!(browser.path(), Some(root.as_path()));
        assert!(browser.error.is_some());
        assert!(browser.can_go_forward());

        browser.forward();
        finish(&mut browser);
        assert_eq!(browser.path(), Some(source.as_path()));
        assert!(browser.error.is_none());
    }

    #[test]
    fn latest_visit_wins_and_lists_directories_before_files() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let mut browser = Browser::default();
        browser.visit(root.join("src"));
        browser.visit(root.clone());
        finish(&mut browser);
        assert_eq!(browser.path(), Some(root.as_path()));
        assert!(!browser.can_go_back());

        let entries = browser.entries();
        let folder = entries.iter().position(|item| item.name == "src").unwrap();
        let file = entries.iter().position(|item| item.name == "Cargo.toml").unwrap();
        assert!(folder < file);
        assert!(entries[folder].is_dir);
        assert!(entries[file].matches("cargo"));
    }

    #[test]
    fn descending_size_sort_keeps_folders_first() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("folder")).unwrap();
        fs::write(folder.path().join("small.txt"), b"1").unwrap();
        fs::write(folder.path().join("large.txt"), b"1234").unwrap();
        let mut browser = Browser::default();
        browser.visit(folder.path().into());
        browser.set_sort(Sort {
            field: SortField::Size,
            descending: true,
            folders_first: true,
        });
        finish(&mut browser);
        let names: Vec<_> = browser.entries().iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["folder", "large.txt", "small.txt"]);
    }

    #[test]
    fn modified_sort_mixes_folders_and_files_when_folders_first_is_disabled() {
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut entries = vec![
            Entry::virtual_entry("eski_klasor".into(), PathBuf::from("eski_klasor"), true, None, Some(base)),
            Entry::virtual_entry("yeni_dosya.txt".into(), PathBuf::from("yeni_dosya.txt"), false, Some(10), Some(base + Duration::from_secs(300))),
            Entry::virtual_entry("orta_klasor".into(), PathBuf::from("orta_klasor"), true, None, Some(base + Duration::from_secs(200))),
            Entry::virtual_entry("ilk_dosya.txt".into(), PathBuf::from("ilk_dosya.txt"), false, Some(5), Some(base + Duration::from_secs(100))),
        ];

        // Değiştirme tarihine geçildiğinde varsayılan olarak klasörler dosyalarla birlikte sıralanır.
        let mixed = Sort::default().with_field(SortField::Modified);
        assert!(!mixed.folders_first);
        sort_entries(&mut entries, Sort { descending: true, ..mixed });
        let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["yeni_dosya.txt", "orta_klasor", "ilk_dosya.txt", "eski_klasor"]);

        // Kullanıcı "Klasörleri üstte tut" seçeneğini açarsa klasörler yeniden en üste alınır.
        sort_entries(&mut entries, Sort { field: SortField::Modified, descending: true, folders_first: true });
        let grouped: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(grouped, ["orta_klasor", "eski_klasor", "yeni_dosya.txt", "ilk_dosya.txt"]);
    }
}
