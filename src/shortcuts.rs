use crate::i18n::{text as tr, interpolate as trf};
use std::{
    env, fs, io,
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::null,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};
use windows::{
    Win32::{
        Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, WIN32_FIND_DATAW},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ},
        UI::Shell::{GPFIDL_DEFAULT, IShellLinkW, SHGetPathFromIDListEx, ShellLink},
    },
    core::{Interface, PCWSTR},
};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

pub struct Apartment;

impl Apartment {
    pub fn new() -> io::Result<Self> {
        // This worker thread owns the COM apartment until the guard is dropped.
        let result = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        if result < 0 {
            return Err(io::Error::other(trf("com_error_0x", &[("0:08X", format!("{:08X}", result as u32))])));
        }
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub fn is_shortcut(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("lnk"))
}

pub fn create(paths: &[PathBuf], folder: &Path) -> io::Result<()> {
    let _apartment = Apartment::new()?;
    for target in paths {
        fs::metadata(target)?;
        let native_target: Vec<_> = target.as_os_str().encode_wide().chain([0]).collect();
        let mut temporary = tempfile::Builder::new().prefix(".nfm-link-").suffix(".lnk")
            .tempfile_in(folder)?.into_temp_path();
        let staged: Vec<_> = temporary.as_os_str().encode_wide().chain([0]).collect();
        let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
            .map_err(io::Error::other)?;
        let persist: IPersistFile = link.cast().map_err(io::Error::other)?;
        unsafe {
            link.SetPath(PCWSTR(native_target.as_ptr())).map_err(io::Error::other)?;
            persist.Save(PCWSTR(staged.as_ptr()), windows::Win32::Foundation::BOOL(0)).map_err(io::Error::other)?;
        }
        let name: Vec<_> = target.file_name().filter(|name| !name.is_empty()).unwrap_or(OsStr::new(tr("location")))
            .encode_wide().take(210).collect();
        let mut base = OsString::from_wide(&name);
        base.push(tr("shortcut"));
        for number in 1.. {
            let mut filename = base.clone();
            if number > 1 { filename.push(format!(" ({number})")); }
            filename.push(".lnk");
            match temporary.persist_noclobber(folder.join(filename)) {
                Ok(()) => break,
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => temporary = error.path,
                Err(error) => return Err(error.error),
            }
        }
    }
    Ok(())
}

pub struct PendingShortcut {
    pub path: PathBuf,
    result: Receiver<io::Result<Option<PathBuf>>>,
}

impl PendingShortcut {
    pub fn start(path: PathBuf) -> io::Result<Self> {
        let (send, result) = mpsc::channel();
        let worker_path = path.clone();
        thread::Builder::new().name("nfm-shortcut".into()).spawn(move || {
            let _ = send.send(folder_target(&worker_path));
        })?;
        Ok(Self { path, result })
    }

    pub fn poll(&self) -> Option<io::Result<Option<PathBuf>>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(io::Error::other(tr("shortcut_reading_stopped")))),
        }
    }
}

// None leaves file and application shortcuts to Windows with their original arguments.
fn folder_target(file: &Path) -> io::Result<Option<PathBuf>> {
    let _apartment = Apartment::new()?;
    let wide: Vec<_> = file.as_os_str().encode_wide().chain([0]).collect();
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(io::Error::other)?;
    let persist: IPersistFile = link.cast().map_err(io::Error::other)?;
    unsafe { persist.Load(PCWSTR(wide.as_ptr()), STGM_READ) }.map_err(io::Error::other)?;

    let mut buffer = [0; 260];
    let mut data = WIN32_FIND_DATAW::default();
    let target = unsafe { link.GetPath(&mut buffer, &mut data, 0) }.ok()
        .and_then(|_| path_from_buffer(&buffer)).or_else(|| pidl_path(&link));
    let Some(target) = target else {
        return Ok(None);
    };

    if system_explorer(&target) {
        let mut args = vec![0; 32768];
        unsafe { link.GetArguments(&mut args) }.map_err(io::Error::other)?;
        return explorer_folder(&args).map(Some);
    }
    if data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0
        || fs::metadata(&target).is_ok_and(|metadata| metadata.is_dir())
    {
        return Ok(Some(target));
    }
    Ok(None)
}

fn path_from_buffer(buffer: &[u16]) -> Option<PathBuf> {
    let end = buffer.iter().position(|&unit| unit == 0)?;
    (end > 0).then(|| PathBuf::from(OsString::from_wide(&buffer[..end])))
}

fn pidl_path(link: &IShellLinkW) -> Option<PathBuf> {
    let pidl = unsafe { link.GetIDList() }.ok()?;
    if pidl.is_null() {
        return None;
    }
    let mut buffer = vec![0; 32768];
    let ok = unsafe { SHGetPathFromIDListEx(pidl, &mut buffer, GPFIDL_DEFAULT) }.as_bool();
    unsafe { CoTaskMemFree(Some(pidl.cast())) };
    if ok { path_from_buffer(&buffer) } else { None }
}

fn system_explorer(target: &Path) -> bool {
    env::var_os("WINDIR").is_some_and(|directory| {
        let explorer = PathBuf::from(directory).join("explorer.exe");
        target.as_os_str().eq_ignore_ascii_case(explorer.as_os_str())
    })
}

fn explorer_folder(args: &[u16]) -> io::Result<PathBuf> {
    let arguments = path_from_buffer(args).unwrap_or_default();
    let arguments = arguments.as_os_str().to_string_lossy();
    let arguments = arguments.trim();
    let path = if arguments.is_empty() {
        env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default()
    } else {
        let (_, value) = arguments.split_once(',').filter(|(switch, _)| {
            switch.trim().eq_ignore_ascii_case("/e") || switch.trim().eq_ignore_ascii_case("/root")
        }).unwrap_or(("", arguments));
        PathBuf::from(value.trim().trim_matches('"'))
    };
    if path.is_absolute() && fs::metadata(&path).is_ok_and(|metadata| metadata.is_dir()) {
        Ok(path)
    } else {
        Err(io::Error::other(tr("the_shortcut_does_not_point_to_an_accessible_folder")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_file_and_folder_links_without_overwriting_an_existing_file() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Örnek");
        let document = root.path().join("Belge.txt");
        fs::create_dir(&directory).unwrap();
        fs::write(&document, b"Original document").unwrap();
        let occupied = root.path().join("Örnek - Kısayol.lnk");
        fs::write(&occupied, b"Already here").unwrap();

        create(&[directory.clone(), document.clone()], root.path()).unwrap();

        assert_eq!(fs::read(occupied).unwrap(), b"Already here");
        let created = root.path().join("Örnek - Kısayol (2).lnk");
        assert_eq!(folder_target(&created).unwrap().unwrap().canonicalize().unwrap(), directory.canonicalize().unwrap());
        let created = root.path().join("Belge.txt - Kısayol.lnk");
        assert!(created.is_file());
        assert_eq!(folder_target(&created).unwrap(), None);
        assert_eq!(fs::read(document).unwrap(), b"Original document");
    }
    use windows::Win32::Foundation::BOOL;

    fn make_link(file: &Path, target: &Path, args: &str) -> windows::core::Result<()> {
        let _apartment = Apartment::new().unwrap();
        let target: Vec<_> = target.as_os_str().encode_wide().chain([0]).collect();
        let link_file: Vec<_> = file.as_os_str().encode_wide().chain([0]).collect();
        let arguments: Vec<_> = args.encode_utf16().chain([0]).collect();
        let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)? };
        let persist: IPersistFile = link.cast()?;
        unsafe {
            link.SetPath(PCWSTR(target.as_ptr()))?;
            link.SetArguments(PCWSTR(arguments.as_ptr()))?;
            persist.Save(PCWSTR(link_file.as_ptr()), BOOL(1))
        }
    }

    #[test]
    fn resolves_windows_folder_shortcuts_but_keeps_file_shortcuts_external() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Örnek klasör");
        let document = root.path().join("Belge.txt");
        fs::create_dir(&directory).unwrap();
        fs::write(&document, b"example").unwrap();
        let folder_link = root.path().join("Folder.lnk");
        let file_link = root.path().join("File.lnk");
        let explorer_link = root.path().join("Explorer.lnk");
        let explorer = PathBuf::from(env::var_os("WINDIR").unwrap()).join("explorer.exe");
        make_link(&folder_link, &directory, "").unwrap();
        make_link(&file_link, &document, "").unwrap();
        make_link(&explorer_link, &explorer, &format!("\"{}\"", directory.display())).unwrap();

        let expected = directory.canonicalize().unwrap();
        for link in [folder_link, explorer_link] {
            let target = folder_target(&link).unwrap().unwrap();
            assert_eq!(target.canonicalize().unwrap(), expected);
        }
        assert_eq!(folder_target(&file_link).unwrap(), None);
    }
}
