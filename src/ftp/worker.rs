use crate::i18n::{text as tr, interpolate as trf};
use super::Profile;
use crate::python_runtime::python;
use eframe::egui::Context;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    io::{self, BufRead, BufReader, Write},
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

#[derive(Clone, Deserialize)]
pub struct Entry {
    pub name: String,
    pub directory: bool,
    pub size: Option<u64>,
    #[serde(default)]
    pub modified: Option<String>,
}

#[derive(Deserialize)]
pub struct Listing {
    pub path: String,
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub notice: Option<String>,
}

pub enum Request {
    List(String),
    Download { remote: String, name: String, folder: PathBuf, open: bool },
    DownloadTree { remote: String, name: String, folder: PathBuf },
    Upload { directory: String, view: String, paths: Vec<PathBuf> },
    Mkdir(String),
    Rename { from: String, to: String },
    Delete { path: String, directory: bool },
}

pub enum Reply {
    Listing(Listing),
    Downloaded(PathBuf),
    Opened(PathBuf),
}

pub struct Worker {
    pub requests: mpsc::Sender<Request>,
    pub replies: mpsc::Receiver<io::Result<Reply>>,
}

impl Worker {
    pub fn start(profile: Profile, ctx: Context) -> io::Result<Self> {
        let (requests, input) = mpsc::channel();
        let (output, replies) = mpsc::channel();
        thread::Builder::new().name("nfm-ftp".into()).spawn(move || {
            if let Err(error) = run(profile, input, &output, &ctx) {
                let _ = output.send(Err(error));
                ctx.request_repaint();
            }
        })?;
        Ok(Self { requests, replies })
    }
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run(profile: Profile, requests: mpsc::Receiver<Request>, replies: &mpsc::Sender<io::Result<Reply>>, ctx: &Context) -> io::Result<()> {
    let password = profile.password().map_err(|error| io::Error::other(trf("could_not_read_the_saved_password", &[("error", format!("{}", error))])))?;
    let mut process = Process(Command::new(python()?).args(["-I", "-X", "utf8", "-u", "-c", include_str!("client.py")])
        .creation_flags(CREATE_NO_WINDOW).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?);
    let mut input = process.0.stdin.take().unwrap();
    let mut output = BufReader::new(process.0.stdout.take().unwrap());
    // Kimlik bilgileri komut satırı argümanı yerine özel bir boru üzerinden gönderilir.
    send(&mut input, &json!({
        "host": profile.host,
        "port": profile.port,
        "user": profile.user,
        "password": password,
        "tls": profile.tls,
        "allow_invalid_cert": profile.allow_invalid_cert,
    }))?;
    let mut exchange = |mut request: Value| -> io::Result<Value> {
        request["messages"] = json!(crate::i18n::python_messages());
        send(&mut input, &request)?;
        loop {
            let mut line = String::new();
            if output.read_line(&mut line)? == 0 { return Err(io::Error::new(io::ErrorKind::UnexpectedEof, tr("the_ftp_session_ended"))); }
            let value: Value = serde_json::from_str(&line)?;
            if let Some(conflict) = value.get("conflict") {
                let choice = super::conflicts::resolve(ctx, serde_json::from_value(conflict.clone())?)?;
                send(&mut input, &json!({"choice": choice.code()}))?;
                continue;
            }
            if let Some(message) = value["error"].as_str() { return Err(io::Error::other(message)); }
            return Ok(value);
        }
    };
    for request in requests {
        let result = match request {
            Request::List(path) => parse_listing(exchange(json!({"op": "list", "path": path}))),
            Request::Download { remote, name, folder, open } => {
                download(&folder, &name, &remote, &mut exchange)
                    .map(|path| if open { Reply::Opened(path) } else { Reply::Downloaded(path) })
            }
            Request::DownloadTree { remote, name, folder } => {
                download_tree(&folder, &name, &remote, &mut exchange).map(Reply::Downloaded)
            }
            Request::Upload { directory, view, paths } => {
                parse_listing(upload(&directory, &view, &paths, &mut exchange))
            }
            Request::Mkdir(path) => parse_listing(exchange(json!({"op": "mkdir", "path": path}))),
            Request::Rename { from, to } => parse_listing(exchange(json!({"op": "rename", "from": from, "to": to}))),
            Request::Delete { path, directory } => parse_listing(exchange(json!({"op": "delete", "path": path, "directory": directory}))),
        };
        let closed = result.as_ref().is_err_and(|error| matches!(error.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::UnexpectedEof));
        if replies.send(result).is_err() { break; }
        ctx.request_repaint();
        if closed { break; }
    }
    Ok(())
}

fn parse_listing(reply: io::Result<Value>) -> io::Result<Reply> {
    reply.and_then(|value| serde_json::from_value(value).map(Reply::Listing).map_err(io::Error::from))
}

fn send(output: &mut impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *output, value)?;
    output.write_all(b"\n")?;
    output.flush()
}

fn upload(directory: &str, view: &str, paths: &[PathBuf], exchange: &mut impl FnMut(Value) -> io::Result<Value>) -> io::Result<Value> {
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let metadata = path.symlink_metadata()?;
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 || (!metadata.is_file() && !metadata.is_dir()) {
            return Err(io::Error::other(tr("links_and_redirected_items_cannot_be_transferred")));
        }
        let name = path.file_name().and_then(OsStr::to_str)
            .ok_or_else(|| io::Error::other(tr("the_file_name_cannot_be_sent_to_the_ftp_server")))?;
        crate::file_ops::validate_name(name)?;
        files.push(json!({"name": name, "local": path}));
    }
    exchange(json!({"op": "upload", "directory": directory, "view": view, "files": files}))
}

fn download(folder: &Path, name: &str, remote: &str, exchange: &mut impl FnMut(Value) -> io::Result<Value>) -> io::Result<PathBuf> {
    crate::file_ops::validate_name(name)?;
    std::fs::create_dir_all(folder)?;
    let mut stage = tempfile::Builder::new().prefix(".nfm-ftp-").tempfile_in(folder)?.into_temp_path();
    let destination = stage.to_str().ok_or_else(|| io::Error::other(tr("the_local_download_path_cannot_be_converted_to_utf_8")))?;
    exchange(json!({"op": "download", "path": remote, "destination": destination}))?;
    let name_path = Path::new(name);
    let stem = name_path.file_stem().unwrap_or(OsStr::new(tr("file")));
    let extension = name_path.extension().map(|part| format!(".{}", part.to_string_lossy())).unwrap_or_default();
    for n in 0.. {
        let destination = if n == 0 { folder.join(name) } else {
            let copy = format!("{} ({n}){extension}", stem.to_string_lossy());
            if OsStr::new(&copy).encode_wide().count() > 255 {
                folder.join(trf("ftp_file", &[("n", format!("{}", n)), ("extension", format!("{}", extension))]))
            } else { folder.join(copy) }
        };
        match stage.persist_noclobber(&destination) {
            Ok(()) => return Ok(destination),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => stage = error.path,
            Err(error) => return Err(error.error),
        }
    }
    unreachable!()
}

fn download_tree(folder: &Path, name: &str, remote: &str, exchange: &mut impl FnMut(Value) -> io::Result<Value>) -> io::Result<PathBuf> {
    crate::file_ops::validate_name(name)?;
    std::fs::create_dir_all(folder)?;
    let stage = tempfile::Builder::new().prefix(".nfm-ftp-").tempdir_in(folder)?;
    let mut pending = vec![(remote.to_owned(), stage.path().to_path_buf(), Vec::<String>::new())];
    while let Some((remote, local, mut ancestors)) = pending.pop() {
        let listing: Listing = serde_json::from_value(exchange(json!({"op": "list", "path": remote}))?)?;
        if ancestors.contains(&listing.path) || ancestors.len() >= 128 {
            return Err(io::Error::other(tr("the_ftp_folder_contains_a_loop_or_is_nested_too_deeply")));
        }
        ancestors.push(listing.path);
        for entry in listing.entries {
            crate::file_ops::validate_name(&entry.name)?;
            let child = super::child_path(&remote, &entry.name);
            if entry.directory {
                let subfolder = local.join(&entry.name);
                std::fs::create_dir(&subfolder)?;
                pending.push((child, subfolder, ancestors.clone()));
            } else {
                download(&local, &entry.name, &child, exchange)?;
            }
        }
    }
    let from: Vec<_> = stage.path().as_os_str().encode_wide().chain([0]).collect();
    for number in 0..10000 {
        let filename = if number == 0 { name.into() } else { format!("{name} ({number})") };
        let destination = folder.join(filename);
        let to: Vec<_> = destination.as_os_str().encode_wide().chain([0]).collect();
        if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileW(from.as_ptr(), to.as_ptr()) } != 0 {
            return Ok(destination);
        }
        let error = io::Error::last_os_error();
        if !destination.exists() { return Err(error); }
    }
    Err(io::Error::other(tr("could_not_find_an_available_name_for_the_local_copy")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ftp_download_keeps_existing_file_and_removes_failed_staging_file() {
        let folder = tempfile::tempdir().unwrap();
        let existing = folder.path().join("Örnek.bin");
        std::fs::write(&existing, b"original").unwrap();
        let payload = [0, 10, 13, 255];
        let mut exchange = |request: Value| {
            let stage = request["destination"].as_str().unwrap();
            std::fs::write(stage, payload)?;
            Ok(json!({}))
        };
        let copied = download(folder.path(), "Örnek.bin", "/Örnek.bin", &mut exchange).unwrap();
        assert_eq!(copied.file_name().unwrap(), "Örnek (1).bin");
        assert_eq!(std::fs::read(copied).unwrap(), payload);
        assert_eq!(std::fs::read(existing).unwrap(), b"original");
        assert!(download(folder.path(), "Fail.bin", "/Fail.bin", &mut |request| {
            std::fs::write(request["destination"].as_str().unwrap(), [0])?;
            Err(io::Error::other("interrupted"))
        }).is_err());
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[test]
    fn ftp_upload_sends_files_and_folders_to_the_requested_directory() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("report.bin");
        let subfolder = folder.path().join("Documents");
        std::fs::write(&file, [0, 255]).unwrap();
        std::fs::create_dir(&subfolder).unwrap();
        upload("/target", "/", &[file.clone(), subfolder.clone()], &mut |request| {
            assert_eq!(request["directory"], "/target");
            assert_eq!(request["view"], "/");
            assert_eq!(request["files"][0]["name"], "report.bin");
            assert_eq!(request["files"][1]["name"], "Documents");
            assert_eq!(Path::new(request["files"][0]["local"].as_str().unwrap()), file);
            assert_eq!(Path::new(request["files"][1]["local"].as_str().unwrap()), subfolder);
            Ok(json!({}))
        }).unwrap();
    }

    #[test]
    fn ftp_download_tree_copies_nested_and_empty_folders_without_overwriting() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("Documents")).unwrap();
        std::fs::write(folder.path().join("Documents/original.txt"), b"original").unwrap();
        let mut exchange = |request: Value| {
            let path = request["path"].as_str().unwrap();
            let folder = |name| json!({"name": name, "directory": true});
            match (request["op"].as_str().unwrap(), path) {
                ("list", "/Documents") => Ok(json!({"path": path, "entries": [folder("Nested"), folder("Empty")]})),
                ("list", "/Documents/Nested") => Ok(json!({"path": path, "entries": [
                    {"name": "report.bin", "directory": false, "size": 3}
                ]})),
                ("list", "/Documents/Empty") => Ok(json!({"path": path, "entries": []})),
                ("download", "/Documents/Nested/report.bin") => {
                    std::fs::write(request["destination"].as_str().unwrap(), [0, 128, 255])?;
                    Ok(json!({}))
                }
                _ => panic!("unexpected FTP request {request}"),
            }
        };
        let copied = download_tree(folder.path(), "Documents", "/Documents", &mut exchange).unwrap();
        assert_eq!(copied.file_name().unwrap(), "Documents (1)");
        assert_eq!(std::fs::read(copied.join("Nested/report.bin")).unwrap(), [0, 128, 255]);
        assert_eq!(std::fs::read_dir(copied.join("Empty")).unwrap().count(), 0);
        assert_eq!(std::fs::read(folder.path().join("Documents/original.txt")).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[test]
    fn ftp_delete_directory_removes_nested_and_hidden_entries() {
        let Ok(python) = crate::python_runtime::python() else {
            return;
        };
        let client_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ftp/client.py");
        let script = r#"
import ftplib, importlib.util, posixpath, sys

spec = importlib.util.spec_from_file_location("nfm_ftp_client", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

class FakeFTP:
    def __init__(self):
        self.cwd_path = "/root"
        self.dirs = {
            "/root",
            "/root/empty",
            "/root/full",
            "/root/full/nested",
        }
        self.files = {
            "/root/keep.txt": b"1",
            "/root/full/a.txt": b"2",
            "/root/full/.htaccess": b"3",
            "/root/full/nested/b.txt": b"4",
        }

    def _norm(self, path):
        if path.startswith("/"):
            return posixpath.normpath(path)
        return posixpath.normpath(posixpath.join(self.cwd_path, path))

    def pwd(self):
        return self.cwd_path

    def cwd(self, path):
        target = self._norm(path)
        if target not in self.dirs:
            raise ftplib.error_perm("550 Not a directory")
        self.cwd_path = target

    def mlsd(self, facts=None):
        raise ftplib.error_perm("500 MLSD not supported")

    def retrlines(self, cmd, callback):
        show_hidden = cmd == "LIST -a"
        prefix = self.cwd_path.rstrip("/") + "/"
        for d in sorted(self.dirs):
            if d != self.cwd_path and posixpath.dirname(d) == self.cwd_path:
                name = posixpath.basename(d)
                callback(f"drwxr-xr-x 1 user group 0 Jan 1 12:00 {name}")
        for f in sorted(self.files):
            if posixpath.dirname(f) == self.cwd_path:
                name = posixpath.basename(f)
                if not show_hidden and name.startswith("."):
                    continue
                callback(f"-rw-r--r-- 1 user group 1 Jan 1 12:00 {name}")

    def delete(self, path):
        target = self._norm(path)
        if target not in self.files:
            raise ftplib.error_perm("550 File not found")
        del self.files[target]

    def rmd(self, path):
        target = self._norm(path)
        if target not in self.dirs:
            raise ftplib.error_perm("550 Directory not found")
        has_child_dir = any(d != target and posixpath.dirname(d) == target for d in self.dirs)
        has_child_file = any(posixpath.dirname(f) == target for f in self.files)
        if has_child_dir or has_child_file:
            raise ftplib.error_perm("550 Can't remove directory: Directory not empty")
        self.dirs.remove(target)

ftp = FakeFTP()
mod.delete_directory(ftp, "/root/empty")
assert "/root/empty" not in ftp.dirs
assert ftp.pwd() == "/root"

mod.delete_directory(ftp, "/root/full")
assert "/root/full" not in ftp.dirs
assert "/root/full/nested" not in ftp.dirs
assert list(ftp.files.keys()) == ["/root/keep.txt"]
assert ftp.pwd() == "/root"
"#;
        let output = std::process::Command::new(python)
            .arg("-c")
            .arg(script)
            .arg(client_path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "Python FTP test hatası:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
