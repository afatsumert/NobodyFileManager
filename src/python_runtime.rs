use crate::i18n::{text as tr};
use std::{env, io, path::PathBuf};

pub fn python() -> io::Result<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .filter(|folder| folder.is_absolute() && !folder.ends_with("WindowsApps"))
        .map(|folder| folder.join("python.exe"))
        .find(|path| path.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, tr("python_was_not_found_on_path")))
}
