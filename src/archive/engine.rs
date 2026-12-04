use chrono::{Local, NaiveDateTime, TimeZone};
use sevenz_rust2::{ArchiveReader, Error as SevenZError, Password};
use std::{
    collections::HashSet,
    env, fmt,
    fs::{self, File},
    hash::{Hash, Hasher},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    time::SystemTime,
};
use tempfile::NamedTempFile;
use zip::{
    CompressionMethod, ZipArchive, ZipWriter,
    result::ZipError,
    write::{FileOptions, SimpleFileOptions},
};

/// Desteklenen dahili arşiv biçimleri.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    Rar,
    SevenZ,
}

impl Format {
    /// Arşiv biçiminin kısa etiketini döndürür.
    pub fn label(self) -> &'static str {
        match self {
            Self::Zip => "ZIP",
            Self::Rar => "RAR",
            Self::SevenZ => "7z",
        }
    }
}

/// Dosya uzantısına göre desteklenen arşiv biçimini belirler.
pub fn detect(path: &Path) -> Option<Format> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "zip" => Some(Format::Zip),
        "rar" => Some(Format::Rar),
        "7z" => Some(Format::SevenZ),
        _ => None,
    }
}

/// Verilen yolun dahili olarak açılabilen bir arşiv dosyası olup olmadığını döndürür.
pub fn is_archive(path: &Path) -> bool {
    detect(path).is_some()
}

/// Arşiv içindeki tek bir dosya veya klasör kaydını temsil eder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveEntry {
    pub inner_path: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub compressed_size: u64,
    pub modified: Option<SystemTime>,
    pub encrypted: bool,
}

/// Arşiv okuma, çıkarma ve oluşturma sırasında oluşabilecek hatalar.
#[derive(Debug)]
pub enum ArchiveError {
    PasswordRequired,
    InvalidPassword,
    Unsupported(String),
    Io(io::Error),
    Other(String),
}

impl ArchiveError {
    /// Kullanıcı arayüzünde gösterilecek çevrilmiş hata metnini üretir.
    pub fn to_message(&self) -> String {
        match self {
            Self::PasswordRequired => crate::i18n::text("archive_password_required").to_owned(),
            Self::InvalidPassword => crate::i18n::text("archive_invalid_password").to_owned(),
            Self::Unsupported(detail) => {
                crate::i18n::interpolate("archive_unsupported", &[("error", detail.clone())])
            }
            Self::Io(err) => err.to_string(),
            Self::Other(detail) => detail.clone(),
        }
    }
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_message())
    }
}

impl From<io::Error> for ArchiveError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Arşiv içi yolu normalize eder; Zip Slip / yol aşımı girişimlerini reddeder.
pub fn normalize_inner_path(raw: &str) -> Option<String> {
    let replaced = raw.replace('\\', "/");
    let trimmed = replaced.trim_matches('/');
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let mut parts = Vec::new();
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') || part.chars().any(char::is_control) {
            return None;
        }
        parts.push(part);
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Normalize edilmiş arşiv içi yolu hedef klasörün dışına taşmayacak şekilde birleştirir.
pub fn safe_join(dest: &Path, inner_path: &str) -> Option<PathBuf> {
    let normalized = normalize_inner_path(inner_path)?;
    let mut out = dest.to_path_buf();
    for part in normalized.split('/') {
        let candidate = Path::new(part);
        let mut comps = candidate.components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(seg)), None) => out.push(seg),
            _ => return None,
        }
    }
    Some(out)
}

/// Bir kaydın verilen seçim ön ekleriyle eşleşip eşleşmediğini kontrol eder.
fn matches_selection(inner: &str, selected: Option<&[String]>) -> bool {
    let Some(prefixes) = selected else {
        return true;
    };
    prefixes.iter().any(|prefix| {
        let Some(norm) = normalize_inner_path(prefix) else {
            return false;
        };
        inner == norm || inner.starts_with(&format!("{norm}/"))
    })
}

/// Sadece dosya yolları içeren arşivlerde eksik üst klasör kayıtlarını otomatik üretir.
fn ensure_synthetic_parents(raw_entries: Vec<ArchiveEntry>) -> Vec<ArchiveEntry> {
    let mut seen_dirs: HashSet<String> = HashSet::new();
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut result = Vec::with_capacity(raw_entries.len());

    for entry in raw_entries {
        if entry.is_dir {
            if seen_dirs.insert(entry.inner_path.clone()) {
                result.push(entry);
            }
        } else if seen_files.insert(entry.inner_path.clone()) {
            result.push(entry);
        }
    }

    let existing = result.clone();
    for entry in &existing {
        let mut current = entry.inner_path.as_str();
        while let Some((parent, _)) = current.rsplit_once('/') {
            if seen_dirs.insert(parent.to_owned()) {
                let name = parent.rsplit('/').next().unwrap_or(parent).to_owned();
                result.push(ArchiveEntry {
                    inner_path: parent.to_owned(),
                    name,
                    is_dir: true,
                    size: 0,
                    compressed_size: 0,
                    modified: entry.modified,
                    encrypted: entry.encrypted,
                });
            }
            current = parent;
        }
    }

    result
}

/// Verilen sanal klasör yolunun (`""` kök) hemen altındaki öğeleri döndürür.
pub fn children_at(all: &[ArchiveEntry], current_dir: &str) -> Vec<ArchiveEntry> {
    let prefix = if current_dir.is_empty() {
        String::new()
    } else {
        format!("{}/", current_dir.trim_matches('/'))
    };

    all.iter()
        .filter(|entry| {
            let Some(rest) = entry.inner_path.strip_prefix(&prefix) else {
                return false;
            };
            !rest.is_empty() && !rest.contains('/')
        })
        .cloned()
        .collect()
}

/// MS-DOS tarih/saat bileşenlerini yerel `SystemTime` değerine dönüştürür.
fn naive_to_system_time(naive: NaiveDateTime) -> Option<SystemTime> {
    Local
        .from_local_datetime(&naive)
        .earliest()
        .or_else(|| Local.from_local_datetime(&naive).latest())
        .map(SystemTime::from)
}

fn dos_time_to_system_time(dos_time: u32) -> Option<SystemTime> {
    if dos_time == 0 {
        return None;
    }
    let date = (dos_time >> 16) as u16;
    let time = (dos_time & 0xFFFF) as u16;
    let dt = zip::DateTime::try_from_msdos(date, time).ok()?;
    let naive = NaiveDateTime::try_from(dt).ok()?;
    naive_to_system_time(naive)
}

/// Arşiv içindeki dosya ve klasör kayıtlarını listeler.
pub fn list_entries(archive: &Path, password: Option<&str>) -> Result<Vec<ArchiveEntry>, ArchiveError> {
    let format = detect(archive).ok_or_else(|| {
        ArchiveError::Unsupported(
            archive
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("unknown")
                .to_owned(),
        )
    })?;
    let raw = match format {
        Format::Zip => list_zip(archive)?,
        Format::Rar => list_rar(archive, password)?,
        Format::SevenZ => list_7z(archive, password)?,
    };
    Ok(ensure_synthetic_parents(raw))
}

fn list_zip(archive: &Path) -> Result<Vec<ArchiveEntry>, ArchiveError> {
    let file = File::open(archive)?;
    let mut reader = ZipArchive::new(file).map_err(map_zip_error)?;
    let mut entries = Vec::with_capacity(reader.len());
    for index in 0..reader.len() {
        let item = reader.by_index_raw(index).map_err(map_zip_error)?;
        let raw_name = item.name().map_err(map_zip_error)?;
        let Some(inner_path) = normalize_inner_path(&raw_name) else {
            continue;
        };
        let is_dir = item.is_dir();
        let name = inner_path.rsplit('/').next().unwrap_or(&inner_path).to_owned();
        let modified = item
            .last_modified()
            .and_then(|dt| NaiveDateTime::try_from(dt).ok())
            .and_then(naive_to_system_time);
        entries.push(ArchiveEntry {
            inner_path,
            name,
            is_dir,
            size: item.size(),
            compressed_size: item.compressed_size(),
            modified,
            encrypted: item.encrypted(),
        });
    }
    Ok(entries)
}

fn list_rar(archive: &Path, password: Option<&str>) -> Result<Vec<ArchiveEntry>, ArchiveError> {
    let mut entries = Vec::new();
    let archive_handle = match password {
        Some(pw) => unrar::Archive::with_password(archive, pw),
        None => unrar::Archive::new(archive),
    };
    let mut cursor = archive_handle
        .open_for_listing()
        .map_err(|e| map_unrar_error(e, password.is_some()))?;
    while let Some(header) = cursor
        .read_header()
        .map_err(|e| map_unrar_error(e, password.is_some()))?
    {
        let meta = header.entry();
        let raw_name = meta.filename.to_string_lossy();
        if let Some(inner_path) = normalize_inner_path(&raw_name) {
            let name = inner_path.rsplit('/').next().unwrap_or(&inner_path).to_owned();
            entries.push(ArchiveEntry {
                inner_path,
                name,
                is_dir: meta.is_directory(),
                size: meta.unpacked_size,
                compressed_size: meta.unpacked_size,
                modified: dos_time_to_system_time(meta.file_time),
                encrypted: meta.is_encrypted(),
            });
        }
        cursor = header
            .skip()
            .map_err(|e| map_unrar_error(e, password.is_some()))?;
    }
    Ok(entries)
}

fn list_7z(archive: &Path, password: Option<&str>) -> Result<Vec<ArchiveEntry>, ArchiveError> {
    let pw = password.map(Password::new).unwrap_or_else(Password::empty);
    let reader = ArchiveReader::open(archive, pw).map_err(|e| map_7z_error(e, password.is_some()))?;
    let mut entries = Vec::with_capacity(reader.archive().files.len());
    for item in &reader.archive().files {
        let Some(inner_path) = normalize_inner_path(item.name()) else {
            continue;
        };
        let name = inner_path.rsplit('/').next().unwrap_or(&inner_path).to_owned();
        let modified = item
            .has_last_modified_date
            .then(|| item.last_modified_date.into());
        entries.push(ArchiveEntry {
            inner_path,
            name,
            is_dir: item.is_directory(),
            size: item.size(),
            compressed_size: item.size(),
            modified,
            encrypted: password.is_some(),
        });
    }
    Ok(entries)
}

/// Arşivi (veya `selected` ile belirtilen öğeleri) hedef klasöre çıkarır ve çıkarılan dosya sayısını döndürür.
pub fn extract(
    archive: &Path,
    dest: &Path,
    selected: Option<&[String]>,
    password: Option<&str>,
) -> Result<usize, ArchiveError> {
    let format = detect(archive).ok_or_else(|| {
        ArchiveError::Unsupported(
            archive
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("unknown")
                .to_owned(),
        )
    })?;
    fs::create_dir_all(dest)?;
    match format {
        Format::Zip => extract_zip(archive, dest, selected, password),
        Format::Rar => extract_rar(archive, dest, selected, password),
        Format::SevenZ => extract_7z(archive, dest, selected, password),
    }
}

fn extract_zip(
    archive: &Path,
    dest: &Path,
    selected: Option<&[String]>,
    password: Option<&str>,
) -> Result<usize, ArchiveError> {
    let file = File::open(archive)?;
    let mut reader = ZipArchive::new(file).map_err(map_zip_error)?;
    let mut extracted = 0usize;

    for index in 0..reader.len() {
        let (raw_name, is_dir, encrypted) = {
            let probe = reader.by_index_raw(index).map_err(map_zip_error)?;
            let name = probe.name().map_err(map_zip_error)?.into_owned();
            (name, probe.is_dir(), probe.encrypted())
        };
        let Some(inner_path) = normalize_inner_path(&raw_name) else {
            continue;
        };
        if !matches_selection(&inner_path, selected) {
            continue;
        }
        let Some(target) = safe_join(dest, &inner_path) else {
            continue;
        };
        if is_dir {
            fs::create_dir_all(&target)?;
            continue;
        }
        if encrypted && password.is_none() {
            return Err(ArchiveError::PasswordRequired);
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut zip_entry = if let Some(pw) = password {
            reader
                .by_index_decrypt(index, pw.as_bytes())
                .map_err(map_zip_error)?
        } else {
            reader.by_index(index).map_err(map_zip_error)?
        };
        let mut out = File::create(&target)?;
        io::copy(&mut zip_entry, &mut out).map_err(|err| {
            // ZipCrypto / AES doğrulama hatası okuma sırasında IO hatası olarak dönebilir.
            if encrypted && password.is_some() {
                let text = err.to_string().to_lowercase();
                if text.contains("password") || text.contains("crc") || text.contains("invalid") {
                    return ArchiveError::InvalidPassword;
                }
            }
            ArchiveError::Io(err)
        })?;
        extracted += 1;
    }

    Ok(extracted)
}

fn extract_rar(
    archive: &Path,
    dest: &Path,
    selected: Option<&[String]>,
    password: Option<&str>,
) -> Result<usize, ArchiveError> {
    let archive_handle = match password {
        Some(pw) => unrar::Archive::with_password(archive, pw),
        None => unrar::Archive::new(archive),
    };
    let mut cursor = archive_handle
        .open_for_processing()
        .map_err(|e| map_unrar_error(e, password.is_some()))?;
    let mut extracted = 0usize;

    while let Some(header) = cursor
        .read_header()
        .map_err(|e| map_unrar_error(e, password.is_some()))?
    {
        let meta = header.entry();
        let raw_name = meta.filename.to_string_lossy().into_owned();
        let is_dir = meta.is_directory();
        let encrypted = meta.is_encrypted();

        let target = normalize_inner_path(&raw_name)
            .filter(|inner| matches_selection(inner, selected))
            .and_then(|inner| safe_join(dest, &inner));

        if let Some(target_path) = target {
            if is_dir {
                fs::create_dir_all(&target_path)?;
                cursor = header
                    .skip()
                    .map_err(|e| map_unrar_error(e, password.is_some()))?;
            } else {
                if encrypted && password.is_none() {
                    return Err(ArchiveError::PasswordRequired);
                }
                if let Some(parent) = target_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                cursor = header
                    .extract_to(&target_path)
                    .map_err(|e| map_unrar_error(e, password.is_some() || encrypted))?;
                extracted += 1;
            }
        } else {
            cursor = header
                .skip()
                .map_err(|e| map_unrar_error(e, password.is_some()))?;
        }
    }

    Ok(extracted)
}

fn extract_7z(
    archive: &Path,
    dest: &Path,
    selected: Option<&[String]>,
    password: Option<&str>,
) -> Result<usize, ArchiveError> {
    let pw = password.map(Password::new).unwrap_or_else(Password::empty);
    let mut reader =
        ArchiveReader::open(archive, pw).map_err(|e| map_7z_error(e, password.is_some()))?;
    let mut extracted = 0usize;

    reader
        .for_each_entries(|entry, stream| {
            let Some(inner_path) = normalize_inner_path(entry.name()) else {
                let _ = io::copy(stream, &mut io::sink())?;
                return Ok(true);
            };
            if !matches_selection(&inner_path, selected) {
                if !entry.is_directory() {
                    let _ = io::copy(stream, &mut io::sink())?;
                }
                return Ok(true);
            }
            let Some(target) = safe_join(dest, &inner_path) else {
                return Ok(true);
            };
            if entry.is_directory() {
                fs::create_dir_all(&target)?;
            } else {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut out = File::create(&target)?;
                io::copy(stream, &mut out)?;
                extracted += 1;
            }
            Ok(true)
        })
        .map_err(|e| map_7z_error(e, password.is_some()))?;

    Ok(extracted)
}

/// Önizleme / açma amacıyla arşivdeki tek bir dosyayı geçici klasöre çıkarır ve çıkarılan yolu döndürür.
pub fn extract_single_to_temp(
    archive: &Path,
    inner_path: &str,
    password: Option<&str>,
) -> Result<PathBuf, ArchiveError> {
    let norm = normalize_inner_path(inner_path)
        .ok_or_else(|| ArchiveError::Other("Geçersiz arşiv yolu".into()))?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    archive.hash(&mut hasher);
    if let Ok(meta) = fs::metadata(archive) {
        meta.len().hash(&mut hasher);
        if let Ok(modified) = meta.modified() {
            modified.hash(&mut hasher);
        }
    }
    let root = env::temp_dir()
        .join("nfm-archive-preview")
        .join(format!("{:016x}", hasher.finish()));
    let expected = safe_join(&root, &norm)
        .ok_or_else(|| ArchiveError::Other("Geçersiz hedef yolu".into()))?;
    if expected.is_file() {
        return Ok(expected);
    }
    let selected = [norm];
    let count = extract(archive, &root, Some(&selected), password)?;
    if count == 0 || !expected.is_file() {
        return Err(ArchiveError::Other(
            crate::i18n::text("archive_entry_not_found").to_owned(),
        ));
    }
    Ok(expected)
}

/// Seçili dosya ve klasörlerden yeni bir `.zip` arşivi (isteğe bağlı AES-256 parolalı) oluşturur.
pub fn create_zip(
    sources: &[PathBuf],
    output_zip: &Path,
    password: Option<&str>,
) -> Result<usize, ArchiveError> {
    let parent = output_zip
        .parent()
        .ok_or_else(|| io::Error::other("Geçersiz çıktı yolu"))?;
    fs::create_dir_all(parent)?;
    let temp = NamedTempFile::new_in(parent)?;
    let mut file_count = 0usize;

    {
        let mut writer = ZipWriter::new(temp.as_file());
        let password = password.filter(|pw| !pw.is_empty());
        let base_options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let options = match password {
            Some(pw) => base_options.with_aes_encryption(zip::AesMode::Aes256, pw),
            None => base_options,
        };

        let mut buffer = vec![0u8; 64 * 1024];
        let output_abs = std::path::absolute(output_zip).ok();

        for source in sources {
            let root_name = source
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "item".to_owned());
            if source.is_dir() {
                write_dir_recursive(
                    source,
                    &root_name,
                    &mut writer,
                    options,
                    output_abs.as_deref(),
                    &mut buffer,
                    &mut file_count,
                )?;
            } else if source.is_file() {
                if output_abs.as_deref() == std::path::absolute(source).ok().as_deref() {
                    continue;
                }
                write_file_to_zip(source, &root_name, &mut writer, options, &mut buffer)?;
                file_count += 1;
            }
        }
        writer.finish().map_err(map_zip_error)?;
        temp.as_file().sync_all()?;
    }

    temp.persist(output_zip).map_err(|err| err.error)?;
    Ok(file_count)
}

fn write_dir_recursive<'pw, W: Write + io::Seek>(
    dir: &Path,
    archive_prefix: &str,
    writer: &mut ZipWriter<W>,
    options: FileOptions<'pw, 'static, ()>,
    output_abs: Option<&Path>,
    buffer: &mut [u8],
    file_count: &mut usize,
) -> Result<(), ArchiveError> {
    let dir_name = format!("{archive_prefix}/");
    // Boş klasörlerin korunması için klasör kaydını şifresiz temel seçeneklerle yazarız.
    writer
        .add_directory(
            dir_name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )
        .map_err(map_zip_error)?;

    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let child = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_archive_path = format!("{archive_prefix}/{name}");
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            write_dir_recursive(
                &child,
                &child_archive_path,
                writer,
                options,
                output_abs,
                buffer,
                file_count,
            )?;
        } else if file_type.is_file() {
            if output_abs == std::path::absolute(&child).ok().as_deref() {
                continue;
            }
            write_file_to_zip(&child, &child_archive_path, writer, options, buffer)?;
            *file_count += 1;
        }
    }
    Ok(())
}

fn write_file_to_zip<'pw, W: Write + io::Seek>(
    source: &Path,
    archive_path: &str,
    writer: &mut ZipWriter<W>,
    options: FileOptions<'pw, 'static, ()>,
    buffer: &mut [u8],
) -> Result<(), ArchiveError> {
    writer.start_file(archive_path, options).map_err(map_zip_error)?;
    let mut input = File::open(source)?;
    loop {
        let read = input.read(buffer)?;
        if read == 0 {
            break;
        }
        writer.write_all(&buffer[..read])?;
    }
    Ok(())
}

fn map_zip_error(error: ZipError) -> ArchiveError {
    match error {
        ZipError::Io(err) => ArchiveError::Io(err),
        ZipError::InvalidPassword => ArchiveError::InvalidPassword,
        ZipError::UnsupportedArchive(msg) => {
            if msg.to_ascii_lowercase().contains("password") {
                ArchiveError::PasswordRequired
            } else {
                ArchiveError::Unsupported(msg.to_owned())
            }
        }
        ZipError::InvalidArchive(msg) => ArchiveError::Other(msg.into_owned()),
        other => ArchiveError::Other(other.to_string()),
    }
}

fn map_unrar_error(error: unrar::error::UnrarError, had_password: bool) -> ArchiveError {
    use unrar::error::Code;
    match error.code {
        Code::MissingPassword => ArchiveError::PasswordRequired,
        Code::BadPassword => ArchiveError::InvalidPassword,
        Code::BadData | Code::UnknownFormat if had_password => ArchiveError::InvalidPassword,
        Code::EOpen | Code::ERead | Code::ECreate | Code::EWrite | Code::EClose => {
            ArchiveError::Io(io::Error::other(error.to_string()))
        }
        Code::UnknownFormat => ArchiveError::Unsupported(error.to_string()),
        _ => ArchiveError::Other(error.to_string()),
    }
}

fn map_7z_error(error: SevenZError, had_password: bool) -> ArchiveError {
    match error {
        SevenZError::PasswordRequired => ArchiveError::PasswordRequired,
        SevenZError::MaybeBadPassword(_) => {
            if had_password {
                ArchiveError::InvalidPassword
            } else {
                ArchiveError::PasswordRequired
            }
        }
        SevenZError::Io(err, _) | SevenZError::FileOpen(err, _) => ArchiveError::Io(err),
        SevenZError::UnsupportedCompressionMethod(msg) => ArchiveError::Unsupported(msg),
        SevenZError::Unsupported(msg) => ArchiveError::Unsupported(msg.into_owned()),
        other => ArchiveError::Other(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_recognizes_zip_rar_and_7z_extensions() {
        assert_eq!(detect(Path::new("paket.zip")), Some(Format::Zip));
        assert_eq!(detect(Path::new("ARSIV.RAR")), Some(Format::Rar));
        assert_eq!(detect(Path::new("yedek.7z")), Some(Format::SevenZ));
        assert_eq!(detect(Path::new("notlar.txt")), None);
    }

    #[test]
    fn normalize_and_safe_join_blocks_path_traversal() {
        let dest = Path::new(r"C:\Temp\Hedef");
        assert_eq!(normalize_inner_path(r"\klasor\dosya.txt"), Some("klasor/dosya.txt".into()));
        assert_eq!(normalize_inner_path("../kotu.txt"), None);
        assert_eq!(normalize_inner_path("klasor/../../kotu.txt"), None);
        assert_eq!(normalize_inner_path("C:/Windows/win.ini"), None);

        assert_eq!(
            safe_join(dest, "klasor/alt/dosya.txt"),
            Some(dest.join("klasor").join("alt").join("dosya.txt"))
        );
        assert_eq!(safe_join(dest, "../disari.txt"), None);
    }

    #[test]
    fn zip_create_list_browse_and_extract_roundtrip() {
        let src_dir = tempfile::tempdir().unwrap();
        let sub_dir = src_dir.path().join("Belgeler");
        let empty_dir = src_dir.path().join("BosKlasor");
        fs::create_dir_all(&sub_dir).unwrap();
        fs::create_dir_all(&empty_dir).unwrap();
        let file_a = src_dir.path().join("kok.txt");
        let file_b = sub_dir.join("not.md");
        fs::write(&file_a, b"merhaba zip").unwrap();
        fs::write(&file_b, b"ic dosya").unwrap();

        let out_dir = tempfile::tempdir().unwrap();
        let zip_path = out_dir.path().join("test.zip");
        let count = create_zip(&[file_a.clone(), sub_dir.clone(), empty_dir.clone()], &zip_path, None).unwrap();
        assert_eq!(count, 2);

        let all = list_entries(&zip_path, None).unwrap();
        let root = children_at(&all, "");
        assert_eq!(root.len(), 3);
        let nested = children_at(&all, "Belgeler");
        assert_eq!(nested.len(), 1);
        assert_eq!(nested[0].name, "not.md");

        let single_temp = extract_single_to_temp(&zip_path, "Belgeler/not.md", None).unwrap();
        assert_eq!(fs::read(&single_temp).unwrap(), b"ic dosya");

        let partial_dest = tempfile::tempdir().unwrap();
        extract(&zip_path, partial_dest.path(), Some(&["Belgeler".into()]), None).unwrap();
        assert!(partial_dest.path().join("Belgeler").join("not.md").is_file());
        assert!(!partial_dest.path().join("kok.txt").exists());

        let full_dest = tempfile::tempdir().unwrap();
        extract(&zip_path, full_dest.path(), None, None).unwrap();
        assert_eq!(fs::read(full_dest.path().join("kok.txt")).unwrap(), b"merhaba zip");
        assert_eq!(fs::read(full_dest.path().join("Belgeler").join("not.md")).unwrap(), b"ic dosya");
        assert!(full_dest.path().join("BosKlasor").is_dir());
    }

    #[test]
    fn encrypted_zip_requires_password_rejects_wrong_and_extracts_with_correct() {
        let src_dir = tempfile::tempdir().unwrap();
        let fixture = src_dir.path().join("fixture.txt");
        let contents = b"Archive roundtrip fixture";
        fs::write(&fixture, contents).unwrap();

        let out_dir = tempfile::tempdir().unwrap();
        let zip_path = out_dir.path().join("sifreli.zip");
        let fixture_password = src_dir.path().file_name().unwrap().to_str().unwrap();
        let wrong_password = out_dir.path().file_name().unwrap().to_str().unwrap();
        create_zip(&[fixture], &zip_path, Some(fixture_password)).unwrap();

        let list = list_entries(&zip_path, None).unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].encrypted);

        let dest = tempfile::tempdir().unwrap();
        assert!(matches!(
            extract(&zip_path, dest.path(), None, None),
            Err(ArchiveError::PasswordRequired)
        ));
        assert!(matches!(
            extract(&zip_path, dest.path(), None, Some(wrong_password)),
            Err(ArchiveError::InvalidPassword)
        ));
        let count = extract(&zip_path, dest.path(), None, Some(fixture_password)).unwrap();
        assert_eq!(count, 1);
        assert_eq!(fs::read(dest.path().join("fixture.txt")).unwrap(), contents);
    }

    #[test]
    fn invalid_rar_and_7z_return_clean_errors() {
        let dir = tempfile::tempdir().unwrap();
        let bad_rar = dir.path().join("bozuk.rar");
        let bad_7z = dir.path().join("bozuk.7z");
        fs::write(&bad_rar, b"gecersiz rar verisi").unwrap();
        fs::write(&bad_7z, b"gecersiz 7z verisi").unwrap();

        assert!(list_entries(&bad_rar, None).is_err());
        assert!(list_entries(&bad_7z, None).is_err());
    }
}
