use crate::browser::Sort;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::Path,
};

const FOLDER_SORTS_FILE: &str = "folder-sorts.json";

// Windows yollarını büyük/küçük harfe duyarsız ve tutarlı anahtar biçimine dönüştürür.
fn normalize_folder_key(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut text = absolute.to_string_lossy().replace('/', "\\");
    // Kök dizin (ör. C:\ veya \\sunucu\paylasim) dışındaki sondaki ters eğik çizgileri temizler.
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    text.to_lowercase()
}

// Her klasör için kullanıcı tarafından seçilen sıralama ayarını kalıcı olarak saklar.
#[derive(Clone, Default)]
pub struct FolderSorts(BTreeMap<String, Sort>);

impl FolderSorts {
    // Kayıtlı klasör sıralama ayarlarını ayarlar klasöründen okur.
    pub fn read(directory: &Path) -> io::Result<Self> {
        let data = match fs::read(directory.join(FOLDER_SORTS_FILE)) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let raw: BTreeMap<String, Sort> = serde_json::from_slice(&data)?;
        let normalized = raw
            .into_iter()
            .map(|(path, sort)| (normalize_folder_key(Path::new(&path)), sort))
            .collect();
        Ok(Self(normalized))
    }

    // Belirtilen klasör için kaydedilmiş özel sıralama varsa döndürür.
    pub fn get(&self, path: &Path) -> Option<Sort> {
        self.0.get(&normalize_folder_key(path)).copied()
    }

    // Klasör için kayıtlı sıralamayı, yoksa varsayılan sıralamayı döndürür.
    pub fn effective(&self, path: &Path) -> Sort {
        self.get(path).unwrap_or_default()
    }

    // Klasör için sıralamayı kaydeder; varsayılan sıralama seçildiyse kaydı temizler.
    pub fn set(&mut self, path: &Path, sort: Sort) {
        let key = normalize_folder_key(path);
        if sort == Sort::default() {
            self.0.remove(&key);
        } else {
            self.0.insert(key, sort);
        }
    }

    // Klasör yeniden adlandırıldığında kendisi ve alt klasörlerinin sıralama kayıtlarını yeni yola taşır.
    pub fn after_rename(&self, from: &Path, to: &Path) -> Option<Self> {
        let from_key = normalize_folder_key(from);
        let to_key = normalize_folder_key(to);
        let prefix = if from_key.ends_with('\\') {
            from_key.clone()
        } else {
            format!("{from_key}\\")
        };
        let changed: Vec<(String, String, Sort)> = self
            .0
            .iter()
            .filter_map(|(key, &sort)| {
                if *key == from_key {
                    Some((key.clone(), to_key.clone(), sort))
                } else if let Some(tail) = key.strip_prefix(&prefix) {
                    let renamed = if to_key.ends_with('\\') {
                        format!("{to_key}{tail}")
                    } else {
                        format!("{to_key}\\{tail}")
                    };
                    Some((key.clone(), renamed, sort))
                } else {
                    None
                }
            })
            .collect();
        if changed.is_empty() {
            return None;
        }
        let mut updated = self.clone();
        for (old_key, _, _) in &changed {
            updated.0.remove(old_key);
        }
        for (_, new_key, sort) in changed {
            updated.0.insert(new_key, sort);
        }
        Some(updated)
    }

    // Klasör sıralama ayarlarını atomik olarak diske yazar.
    pub fn save(&self, directory: &Path) -> io::Result<()> {
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(file.as_file_mut(), &self.0)?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(directory.join(FOLDER_SORTS_FILE))
            .map_err(|error| error.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::SortField;
    use std::path::PathBuf;

    #[test]
    fn folder_sorts_persist_per_folder_and_ignore_case() {
        let dir = tempfile::tempdir().unwrap();
        let mut sorts = FolderSorts::default();
        let folder_a = PathBuf::from(r"C:\Projeler\Belgeler\");
        let folder_b = PathBuf::from(r"C:\Projeler\Muzik");

        let sort_a = Sort {
            field: SortField::Modified,
            descending: true,
            folders_first: false,
        };
        let sort_b = Sort {
            field: SortField::Type,
            descending: false,
            folders_first: true,
        };
        sorts.set(&folder_a, sort_a);
        sorts.set(&folder_b, sort_b);
        sorts.save(dir.path()).unwrap();

        let loaded = FolderSorts::read(dir.path()).unwrap();
        assert_eq!(loaded.get(Path::new(r"c:\projeler\belgeler")), Some(sort_a));
        assert_eq!(loaded.get(Path::new(r"C:\PROJELER\MUZIK\")), Some(sort_b));
        assert_eq!(loaded.effective(Path::new(r"C:\Baska")), Sort::default());

        // Varsayılan sıralamaya dönüldüğünde gereksiz kayıt silinir.
        let mut reset = loaded.clone();
        reset.set(Path::new(r"C:\Projeler\Belgeler"), Sort::default());
        assert_eq!(reset.get(Path::new(r"C:\Projeler\Belgeler")), None);
    }

    #[test]
    fn folder_sorts_follow_renamed_folder_and_children() {
        let mut sorts = FolderSorts::default();
        let custom = Sort {
            field: SortField::Modified,
            descending: true,
            folders_first: false,
        };
        sorts.set(Path::new(r"C:\Eski"), custom);
        sorts.set(Path::new(r"C:\Eski\Alt"), custom);
        sorts.set(Path::new(r"C:\EskiDiger"), custom);

        let renamed = sorts
            .after_rename(Path::new(r"c:\eski"), Path::new(r"C:\Yeni"))
            .unwrap();
        assert_eq!(renamed.get(Path::new(r"C:\Eski")), None);
        assert_eq!(renamed.get(Path::new(r"C:\Yeni")), Some(custom));
        assert_eq!(renamed.get(Path::new(r"C:\Yeni\Alt")), Some(custom));
        assert_eq!(renamed.get(Path::new(r"C:\EskiDiger")), Some(custom));
    }
}
