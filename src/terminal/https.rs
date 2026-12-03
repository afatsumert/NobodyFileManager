use crate::i18n::{interpolate as trf, text as tr};
use crate::python_runtime::python;
use eframe::egui::Context;
use std::{
    io::{self, BufRead, BufReader}, os::windows::process::CommandExt, path::Path,
    process::{Command, Stdio}, sync::{Arc, Mutex, mpsc}, thread, time::Duration,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const SCRIPT: &str = include_str!("localhost.py");

#[derive(Clone)]
pub enum Status {
    Starting,
    Ready(u16),
    Failed(String),
}

pub struct Server {
    status: Arc<Mutex<Status>>,
    stop: Option<mpsc::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Server {
    pub fn start(folder: &Path, ctx: &Context) -> io::Result<Self> {
        let (stop, closed) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::Starting));
        let update = status.clone();
        let folder = folder.to_owned();
        let ctx = ctx.clone();
        let worker = thread::Builder::new().name("nfm-localhost-https".into()).spawn(move || {
            if let Err(error) = serve(&folder, &closed, &update, &ctx) {
                *update.lock().unwrap() = Status::Failed(error.to_string());
                ctx.request_repaint();
            }
        })?;
        Ok(Self { status, stop: Some(stop), worker: Some(worker) })
    }

    pub fn status(&self) -> Status { self.status.lock().unwrap().clone() }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

fn serve(folder: &Path, closed: &mpsc::Receiver<()>, status: &Arc<Mutex<Status>>, ctx: &Context) -> io::Result<()> {
    let mut child = Command::new(python()?).args(["-I", "-X", "utf8", "-u", "-c", SCRIPT]).current_dir(folder)
        .env("NFM_HTTPS_CRYPTO_ERROR", tr("python_https_missing_cryptography"))
        .creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn()?;
    let output = BufReader::new(child.stdout.take().unwrap());
    let update = status.clone();
    let repaint = ctx.clone();
    let reader = thread::Builder::new().name("nfm-https-status".into()).spawn(move || {
        for line in output.lines().map_while(Result::ok) {
            if let Some(port) = line.strip_prefix("READY ").and_then(|port| port.parse::<u16>().ok()) {
                *update.lock().unwrap() = Status::Ready(port);
            } else if let Some(error) = line.strip_prefix("ERROR ") {
                *update.lock().unwrap() = Status::Failed(error.to_owned());
            }
            repaint.request_repaint();
        }
    });
    let result = (|| {
        let reader = reader?;
        loop {
            if let Some(code) = child.try_wait()? {
                let _ = reader.join();
                if matches!(*status.lock().unwrap(), Status::Failed(_)) { return Ok(()); }
                return Err(io::Error::other(trf("python_https_exited", &[("code", format!("{}", code))])));
            }
            if closed.recv_timeout(Duration::from_millis(45)) != Err(mpsc::RecvTimeoutError::Timeout) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Ok(());
            }
        }
    })();
    if result.is_err() { let _ = child.kill(); let _ = child.wait(); }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpStream, time::Instant};

    #[test]
    #[ignore = "requires Python with cryptography and permission to bind loopback"]
    fn starts_and_stops_the_python_listener() {
        let folder = tempfile::tempdir().unwrap();
        let server = Server::start(folder.path(), &Context::default()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(6);
        let port = loop {
            match server.status() {
                Status::Ready(port) => break port,
                Status::Failed(error) => panic!("{error}"),
                Status::Starting => assert!(Instant::now() < deadline, "Python HTTPS did not start"),
            }
            thread::sleep(Duration::from_millis(25));
        };
        assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
        drop(server);
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    }
}
