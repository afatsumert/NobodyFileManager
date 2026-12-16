use crate::i18n::{text as tr};
use crate::shortcuts::Apartment;
use crate::transfer::{Operation, Transfer};
use clipboard_win::{Clipboard, formats::CF_HDROP, raw};
use std::{
    ffi::OsStr,
    fs::{self, OpenOptions},
    io,
    num::NonZeroU32,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Arc, mpsc::{self, Receiver, TryRecvError}},
    thread,
};
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            FOF_ALLOWUNDO, FOF_RENAMEONCOLLISION, FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD,
            FOFX_PRESERVEFILEEXTENSIONS, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
            IShellItem, SHCreateItemFromParsingName,
        },
    },
    core::PCWSTR,
};
use windows_sys::Win32::UI::{
    Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW, ShellExecuteExW},
    WindowsAndMessaging::SW_SHOWNORMAL,
};

const DROP_COPY: u32 = 1;
const DROP_MOVE: u32 = 2;

fn clipboard_error(error: clipboard_win::ErrorCode) -> io::Error {
    io::Error::from_raw_os_error(error.raw_code() as i32)
}

pub fn show_properties(owner: isize, path: &Path) -> io::Result<()> {
    let _apartment = Apartment::new()?;
    let verb = wide(OsStr::new("properties"));
    let path = wide(path.as_os_str());
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of_val(&info) as u32;
    info.fMask = SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI;
    info.hwnd = owner as *mut _;
    info.lpVerb = verb.as_ptr();
    info.lpFile = path.as_ptr();
    info.nShow = SW_SHOWNORMAL;
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn can_paste() -> bool {
    clipboard_win::is_format_avail(CF_HDROP)
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct RemoteItem {
    pub path: String,
    pub name: String,
    #[serde(default)]
    pub directory: bool,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct RemoteCopy {
    pub server: String,
    pub endpoint: String,
    pub user: String,
    pub items: Vec<RemoteItem>,
}

fn remote_format() -> io::Result<NonZeroU32> {
    clipboard_win::register_format("NobodyFileManager.FtpFile.v1").ok_or_else(io::Error::last_os_error)
}

pub fn can_paste_remote() -> bool {
    remote_format().is_ok_and(|format| clipboard_win::is_format_avail(format.get()))
}

pub fn copy_remote(owner: isize, entry: &RemoteCopy) -> io::Result<()> {
    let format = remote_format()?;
    let bytes = serde_json::to_vec(entry)?;
    let _clipboard = Clipboard::new_for(owner as *mut _).map_err(clipboard_error)?;
    clipboard_win::empty().map_err(clipboard_error)?;
    raw::set_without_clear(format.get(), &bytes).map_err(clipboard_error)
}

pub fn remote_copy(owner: isize) -> io::Result<RemoteCopy> {
    let format = remote_format()?;
    let _clipboard = Clipboard::new_for(owner as *mut _).map_err(clipboard_error)?;
    let mut bytes = Vec::new();
    raw::get_vec(format.get(), &mut bytes).map_err(clipboard_error)?;
    while bytes.last() == Some(&0) { bytes.pop(); }
    #[derive(serde::Deserialize)]
    struct Legacy { server: String, endpoint: String, user: String, #[serde(flatten)] item: RemoteItem }
    let source: RemoteCopy = serde_json::from_slice(&bytes).or_else(|_| {
        serde_json::from_slice::<Legacy>(&bytes).map(|old| RemoteCopy {
            server: old.server, endpoint: old.endpoint, user: old.user, items: vec![old.item],
        })
    })?;
    if source.items.is_empty() || source.items.iter().any(|item| !item.path.starts_with('/') || item.path.contains(['\r', '\n', '\0'])) {
        return Err(io::Error::other(tr("the_ftp_file_path_on_the_clipboard_is_invalid")));
    }
    for item in &source.items { validate_name(&item.name)?; }
    Ok(source)
}

fn read_paths() -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    raw::get_file_list_path(&mut paths).map_err(clipboard_error)?;
    if paths.is_empty() || paths.iter().any(|path| !path.is_absolute()) {
        return Err(io::Error::other(tr("the_clipboard_contains_no_valid_file_or_folder")));
    }
    Ok(paths)
}

pub fn clipboard_paths(owner: isize) -> io::Result<Vec<PathBuf>> {
    let _clipboard = Clipboard::new_for(owner as *mut _).map_err(clipboard_error)?;
    read_paths()
}

pub fn copy(owner: isize, paths: &[PathBuf], cut: bool) -> io::Result<()> {
    let format = clipboard_win::register_format("Preferred DropEffect")
        .ok_or_else(io::Error::last_os_error)?;
    let data = drop_files(paths);
    let _clipboard = Clipboard::new_for(owner as *mut _).map_err(clipboard_error)?;
    clipboard_win::empty().map_err(clipboard_error)?;
    let effect = if cut { DROP_MOVE } else { DROP_COPY };
    raw::set_without_clear(format.get(), &effect.to_le_bytes()).map_err(clipboard_error)?;
    raw::set_without_clear(CF_HDROP, &data).map_err(clipboard_error)
}

fn drop_files(paths: &[PathBuf]) -> Vec<u8> {
    // DROPFILES header: byte offset, point, non-client flag, UTF-16 flag.
    let mut data: Vec<u8> = [20_u32, 0, 0, 0, 1].into_iter().flat_map(u32::to_le_bytes).collect();
    for path in paths {
        data.extend(path.as_os_str().encode_wide().chain([0]).flat_map(u16::to_le_bytes));
    }
    data.extend_from_slice(&[0, 0]);
    data
}

pub fn paste(owner: isize, folder: PathBuf, shortcut: bool) -> io::Result<Job> {
    let format = clipboard_win::register_format("Preferred DropEffect");
    let _clipboard = Clipboard::new_for(owner as *mut _).map_err(clipboard_error)?;
    let paths = read_paths()?;
    if shortcut { return Ok(Job::CreateShortcuts { paths, folder }); }
    let cut = format.is_some_and(|format| {
        let mut bytes = Vec::new();
        raw::get_vec(format.get(), &mut bytes).is_ok()
            && bytes.get(..4) == Some(&DROP_MOVE.to_le_bytes())
    });
    Ok(Job::Transfer { paths, folder, cut, sequence: clipboard_win::seq_num() })
}

pub fn clear_cut(owner: isize, sequence: NonZeroU32) {
    if let Ok(_clipboard) = Clipboard::new_for(owner as *mut _)
        && clipboard_win::seq_num() == Some(sequence)
    {
        let _ = clipboard_win::empty();
    }
}

pub enum Job {
    FtpDownload { profile: crate::ftp::Profile, source: RemoteCopy, folder: PathBuf },
    Transfer { paths: Vec<PathBuf>, folder: PathBuf, cut: bool, sequence: Option<NonZeroU32> },
    Rename { path: PathBuf, name: String },
    Delete(Vec<PathBuf>),
    Create { folder: PathBuf, name: String, directory: bool },
    CreateShortcuts { paths: Vec<PathBuf>, folder: PathBuf },
}

impl Job {
    fn label(&self) -> &'static str {
        match self {
            Self::FtpDownload { .. } => tr("ftp_copy"),
            Self::Transfer { cut: true, .. } => tr("move"),
            Self::Transfer { .. } => tr("copy_2"),
            Self::Rename { .. } => tr("rename_2"),
            Self::Delete(_) => tr("delete_2"),
            Self::Create { directory: true, .. } => tr("create_folder"),
            Self::Create { .. } => tr("create_file"),
            Self::CreateShortcuts { .. } => tr("create_shortcut"),
        }
    }

    fn affected_folders(&self) -> Vec<PathBuf> {
        match self {
            Self::FtpDownload { folder, .. } => vec![folder.clone()],
            Self::Transfer { paths, folder, cut, .. } => {
                let mut folders = vec![folder.clone()];
                if *cut {
                    folders.extend(paths.iter().filter_map(|path| path.parent().map(Path::to_path_buf)));
                    folders.sort_unstable();
                    folders.dedup();
                }
                folders
            }
            Self::Rename { path, .. } => path.parent().map(Path::to_path_buf).into_iter().collect(),
            Self::Delete(paths) => paths.iter().filter_map(|path| path.parent().map(Path::to_path_buf)).collect(),
            Self::Create { folder, .. } | Self::CreateShortcuts { folder, .. } => vec![folder.clone()],
        }
    }

    // False indicates cancellation or a partially completed native operation.
    fn run(&self, owner: isize, transfer: Option<&Arc<Transfer>>) -> io::Result<bool> {
        if let Self::FtpDownload { profile, source, folder } = self {
            crate::ftp::copy_to_local(profile.clone(), source, folder.clone())?;
            return Ok(true);
        }
        if let Self::CreateShortcuts { paths, folder } = self {
            crate::shortcuts::create(paths, folder)?;
            return Ok(true);
        }
        if let Self::Create { folder, name, directory } = self {
            validate_name(name)?;
            let path = folder.join(name);
            if *directory {
                fs::create_dir(path)?;
            } else {
                OpenOptions::new().write(true).create_new(true).open(path)?;
            }
            return Ok(true);
        }
        match self.run_shell(owner, transfer) {
            Err(error) if transfer.is_some_and(|transfer| transfer.cancelled())
                && crate::transfer::is_cancellation(error.code()) => Ok(false),
            result => result.map_err(io::Error::other),
        }
    }

    fn run_shell(&self, owner: isize, transfer: Option<&Arc<Transfer>>) -> windows::core::Result<bool> {
        let _apartment = Apartment::new().map_err(windows::core::Error::from)?;
        let operation: IFileOperation = unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)? };
        let mut flags = FOF_ALLOWUNDO | FOFX_ADDUNDORECORD;
        if matches!(self, Self::Delete(_)) {
            flags |= FOFX_RECYCLEONDELETE | FOF_WANTNUKEWARNING;
        }
        if let Self::Transfer { paths, folder, cut: false, .. } = self
            && paths.iter().any(|path| same_folder(path.parent(), folder))
        {
            flags |= FOF_RENAMEONCOLLISION | FOFX_PRESERVEFILEEXTENSIONS;
        }

        unsafe {
            operation.SetOperationFlags(flags)?;
            if let Some(transfer) = transfer {
                operation.SetProgressDialog(&crate::transfer::shell_dialog(Arc::clone(transfer)))?;
            }
            if owner != 0 {
                operation.SetOwnerWindow(HWND(owner as *mut _))?;
            }
            match self {
                Self::Transfer { paths, folder, cut, .. } => {
                    let destination = shell_item(folder)?;
                    for source in paths {
                        if *cut && same_folder(source.parent(), folder) {
                            continue;
                        }
                        let item = shell_item(source)?;
                        if *cut {
                            operation.MoveItem(&item, &destination, PCWSTR::null(), None)?;
                        } else {
                            operation.CopyItem(&item, &destination, PCWSTR::null(), None)?;
                        }
                    }
                    if *cut && paths.iter().all(|path| same_folder(path.parent(), folder)) {
                        return Ok(true);
                    }
                }
                Self::Rename { path, name } => {
                    validate_name(name).map_err(windows::core::Error::from)?;
                    if path.file_name() == Some(OsStr::new(name)) {
                        return Ok(true);
                    }
                    let name = wide(OsStr::new(name));
                    operation.RenameItem(&shell_item(path)?, PCWSTR(name.as_ptr()), None)?;
                }
                Self::Delete(paths) => {
                    for path in paths {
                        operation.DeleteItem(&shell_item(path)?, None)?;
                    }
                }
                Self::Create { .. } | Self::CreateShortcuts { .. } | Self::FtpDownload { .. } => unreachable!(),
            }
            operation.PerformOperations()?;
            Ok(!operation.GetAnyOperationsAborted()?.as_bool())
        }
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

fn shell_item(path: &Path) -> windows::core::Result<IShellItem> {
    let path = wide(path.as_os_str());
    unsafe { SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None) }
}

fn same_folder(parent: Option<&Path>, folder: &Path) -> bool {
    parent == Some(folder)
}

pub fn validate_name(name: &str) -> io::Result<()> {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let port = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || port.is_some_and(|port| matches!(port, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"));
    if name.is_empty() || name.ends_with(['.', ' ']) || reserved
        || name.chars().any(|ch| ch.is_control() || "<>:\"/\\|?*".contains(ch))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, tr("enter_a_valid_windows_file_name")));
    }
    Ok(())
}

pub struct Pending {
    pub label: &'static str,
    pub folders: Vec<PathBuf>,
    pub sequence: Option<NonZeroU32>,
    pub renamed_path: Option<(PathBuf, PathBuf)>,
    pub transfer: Option<Arc<Transfer>>,
    result: Receiver<io::Result<bool>>,
}

impl Pending {
    pub fn start(owner: isize, job: Job) -> io::Result<Self> {
        let label = job.label();
        let folders = job.affected_folders();
        let sequence = match &job {
            Job::Transfer { cut: true, sequence, .. } => *sequence,
            _ => None,
        };
        let renamed_path = match &job {
            Job::Rename { path, name } => Some((path.clone(), path.with_file_name(name))),
            _ => None,
        };
        let transfer = match &job {
            Job::Transfer { paths, folder, cut, .. } => {
                let operation = if *cut { Operation::Move(folder.clone()) } else { Operation::Copy(folder.clone()) };
                Some(Arc::new(Transfer::new(paths, operation)))
            }
            Job::Delete(paths) => Some(Arc::new(Transfer::new(paths, Operation::Delete))),
            _ => None,
        };
        let worker_transfer = transfer.clone();
        let (send, result) = mpsc::channel();
        thread::Builder::new().name("nfm-file-operation".into()).spawn(move || {
            if let Some(transfer) = &worker_transfer
                && let Job::Transfer { paths, .. } | Job::Delete(paths) = &job
                && let [path] = paths.as_slice()
                && fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
            {
                transfer.set_folder_item();
            }
            let _ = send.send(job.run(owner, worker_transfer.as_ref()));
        })?;
        Ok(Self { label, folders, sequence, renamed_path, transfer, result })
    }

    pub fn poll(&self) -> Option<io::Result<bool>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(io::Error::other(tr("the_file_operation_stopped_unexpectedly")))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_moves_and_renames_files_through_windows() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let destination = root.path().join("destination");
        for name in ["source", "destination"] {
            assert!(Job::Create {
                folder: root.path().into(), name: name.into(), directory: true,
            }.run(0, None).unwrap());
        }
        let original = source.join("Örnek.txt");
        fs::write(&original, b"NFM").unwrap();
        let transfer = |path: &Path, folder: &Path, cut| {
            let paths = vec![path.to_path_buf()];
            let operation = if cut { Operation::Move(folder.to_path_buf()) } else { Operation::Copy(folder.to_path_buf()) };
            let progress = Arc::new(Transfer::new(&paths, operation));
            Job::Transfer { paths, folder: folder.to_path_buf(), cut, sequence: None }
                .run(0, Some(&progress)).unwrap()
        };

        assert!(transfer(&original, &destination, false));
        assert_eq!(fs::read(destination.join("Örnek.txt")).unwrap(), b"NFM");
        assert!(original.is_file());
        assert!(transfer(&original, &source, false));
        assert_eq!(fs::read_dir(&source).unwrap().count(), 2);

        assert!(Job::Rename { path: original.clone(), name: "Taşınacak.txt".into() }.run(0, None).unwrap());
        let renamed = source.join("Taşınacak.txt");
        assert!(transfer(&renamed, &destination, true));
        assert!(!renamed.exists());
        assert_eq!(fs::read(destination.join("Taşınacak.txt")).unwrap(), b"NFM");
    }

    #[test]
    fn creating_a_file_preserves_existing_content() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("example.txt");
        fs::write(&path, b"original").unwrap();
        let same_name = Job::Create {
            folder: root.path().into(), name: "example.txt".into(), directory: false,
        };
        assert_eq!(same_name.run(0, None).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(path).unwrap(), b"original");
        assert!(validate_name(r"..\out").is_err());
    }

    #[test]
    fn windows_copy_can_be_cancelled_without_removing_the_source() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("cancel.bin");
        let destination = root.path().join("destination");
        fs::create_dir(&destination).unwrap();
        fs::File::create(&source).unwrap().set_len(32 * 1024 * 1024).unwrap();
        let paths = vec![source.clone()];
        let progress = Arc::new(Transfer::new(&paths, Operation::Copy(destination.clone())));
        progress.cancel();
        let job = Job::Transfer { paths, folder: destination.clone(), cut: false, sequence: None };

        assert!(!job.run(0, Some(&progress)).unwrap());
        assert!(source.is_file());
        assert!(!destination.join("cancel.bin").exists());
    }
}
