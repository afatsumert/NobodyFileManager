use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

pub fn read(file: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read(file) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

pub fn update(file: &Path, folder: &Path, add: bool) -> io::Result<Vec<PathBuf>> {
    let parent = file.parent().expect("favorites file is under the settings directory");
    fs::create_dir_all(parent)?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join("favorites.lock"))?;
    lock.try_lock().map_err(io::Error::from)?;

    let mut paths = read(file)?;
    if add {
        if !paths.iter().any(|path| path == folder) {
            paths.push(folder.to_path_buf());
        }
    } else {
        paths.retain(|path| path != folder);
    }

    write_locked(file, parent, &paths)?;
    Ok(paths)
}

pub fn save(file: &Path, ordered: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let parent = file.parent().expect("favorites file is under the settings directory");
    fs::create_dir_all(parent)?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join("favorites.lock"))?;
    lock.try_lock().map_err(io::Error::from)?;

    let mut unique = Vec::with_capacity(ordered.len());
    for path in ordered {
        if !unique.iter().any(|existing| existing == path) {
            unique.push(path.clone());
        }
    }
    write_locked(file, parent, &unique)?;
    Ok(unique)
}

fn write_locked(file: &Path, parent: &Path, paths: &[PathBuf]) -> io::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(temp.as_file_mut(), paths)?;
    temp.write_all(b"\n")?;
    temp.as_file().sync_all()?;
    temp.persist(file).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_persist_without_duplicates_and_can_be_removed() {
        let settings = tempfile::tempdir().unwrap();
        let file = settings.path().join("favorites.json");
        let folder = Path::new(r"C:\Çalışmalar\Görseller");

        assert!(read(&file).unwrap().is_empty());
        update(&file, folder, true).unwrap();
        update(&file, folder, true).unwrap();
        assert_eq!(read(&file).unwrap(), [folder]);
        update(&file, folder, false).unwrap();
        assert!(read(&file).unwrap().is_empty());
    }

    #[test]
    fn favorites_save_preserves_custom_order() {
        let settings = tempfile::tempdir().unwrap();
        let file = settings.path().join("favorites.json");
        let first = PathBuf::from(r"C:\Alfa");
        let second = PathBuf::from(r"C:\Beta");
        let third = PathBuf::from(r"C:\Gamma");
        update(&file, &first, true).unwrap();
        update(&file, &second, true).unwrap();
        update(&file, &third, true).unwrap();

        let reordered = vec![third.clone(), first.clone(), second.clone()];
        save(&file, &reordered).unwrap();
        assert_eq!(read(&file).unwrap(), reordered);
    }
}
