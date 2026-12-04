use eframe::egui::{self, Context, Ui};
use semver::Version;
use serde::Deserialize;
use std::{
    ffi::c_void, io, mem::size_of_val, ptr::{self, NonNull},
    sync::mpsc::{self, Receiver, TryRecvError}, thread, time::{Duration, Instant},
};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};

const RECHECK: Duration = Duration::from_secs(6 * 60 * 60);
const RELEASES: &str = "https://github.com/afatsumert/NobodyFileManager/releases/tag/";
const API_PATH: &str = "/repos/afatsumert/NobodyFileManager/releases/latest";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

fn newer_release(data: &[u8], current: &Version) -> Option<String> {
    let release: Release = serde_json::from_slice(data).ok()?;
    let version = Version::parse(release.tag_name.strip_prefix('v')?).ok()?;
    (!release.draft && !release.prerelease && version.pre.is_empty()
        && version.cmp_precedence(current).is_gt()).then_some(release.tag_name)
}

pub struct Checker {
    next: Instant,
    pending: Option<Receiver<Option<String>>>,
    available: Option<String>,
}

impl Default for Checker {
    fn default() -> Self {
        Self { next: Instant::now() + Duration::from_secs(2), pending: None, available: None }
    }
}

impl Checker {
    pub fn poll(&mut self, ctx: &Context) {
        if let Some(pending) = &self.pending {
            match pending.try_recv() {
                Ok(Some(tag)) => {
                    self.available = Some(tag);
                    self.pending = None;
                }
                Ok(None) | Err(TryRecvError::Disconnected) => { self.pending = None; }
                Err(TryRecvError::Empty) => return,
            }
        }

        let now = Instant::now();
        if now < self.next {
            ctx.request_repaint_after(self.next - now);
            return;
        }
        self.next = now + RECHECK;
        let (send, receive) = mpsc::channel();
        let ctx = ctx.clone();
        if thread::Builder::new().name("nfm-update-check".into()).spawn(move || {
            let current = Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo version");
            let release = request_latest().ok().flatten().and_then(|data| newer_release(&data, &current));
            let _ = send.send(release);
            ctx.request_repaint();
        }).is_ok() {
            self.pending = Some(receive);
        }
    }

    pub fn notice(&self, ui: &mut Ui, dismissed: &mut Option<String>) {
        let Some(tag) = &self.available else { return };
        if dismissed.as_ref() == Some(tag) { return; }
        ui.horizontal(|ui| {
            ui.label(crate::i18n::interpolate("update_available", &[("version", tag.clone())]));
            if crate::icons::button(ui, crate::icons::Icon::Open, crate::i18n::text("update_open_release"), None, true, false).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(format!("{RELEASES}{tag}")));
            }
            if crate::icons::button(ui, crate::icons::Icon::Close, crate::i18n::text("update_dismiss"), None, true, false).clicked() {
                *dismissed = Some(tag.clone());
            }
        });
    }
}

struct InternetHandle(NonNull<c_void>);

impl InternetHandle {
    fn new(raw: *mut c_void) -> io::Result<Self> {
        NonNull::new(raw).map(Self).ok_or_else(io::Error::last_os_error)
    }

    fn as_ptr(&self) -> *mut c_void {
        self.0.as_ptr()
    }
}

impl Drop for InternetHandle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.as_ptr()) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(result: i32) -> io::Result<()> {
    if result != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn request_latest() -> io::Result<Option<Vec<u8>>> {
    let agent = wide(concat!("NobodyFileManager/", env!("CARGO_PKG_VERSION")));
    let host = wide("api.github.com");
    let path = wide(API_PATH);
    let headers = wide("Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n");
    let response = unsafe {
        let session = InternetHandle::new(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(), ptr::null(), 0))?;
        check(WinHttpSetTimeouts(session.as_ptr(), 2400, 3200, 3200, 4500))?;
        let connection = InternetHandle::new(WinHttpConnect(session.as_ptr(), host.as_ptr(), 443, 0))?;
        let request = InternetHandle::new(WinHttpOpenRequest(connection.as_ptr(), ptr::null(), path.as_ptr(),
            ptr::null(), ptr::null(), ptr::null(), WINHTTP_FLAG_SECURE))?;
        check(WinHttpSendRequest(request.as_ptr(), headers.as_ptr(), (headers.len() - 1) as u32,
            ptr::null(), 0, 0, 0))?;
        check(WinHttpReceiveResponse(request.as_ptr(), ptr::null_mut()))?;
        let mut status = 0_u32;
        let mut size = size_of_val(&status) as u32;
        check(WinHttpQueryHeaders(request.as_ptr(), WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(), ptr::from_mut(&mut status).cast(), &mut size, ptr::null_mut()))?;
        if status != 200 { return Ok(None); }
        let mut payload = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let mut read = 0;
            check(WinHttpReadData(request.as_ptr(), buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut read))?;
            if read == 0 { break; }
            if payload.len() + read as usize > 512 * 1024 { return Ok(None); }
            payload.extend_from_slice(&buffer[..read as usize]);
        }
        payload
    };
    Ok(Some(response))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_only_new_stable_versions() {
        let current = Version::new(0, 1, 9);
        let json = |tag: &str, prerelease| {
            serde_json::json!({"tag_name": tag, "draft": false, "prerelease": prerelease}).to_string()
        };
        assert_eq!(newer_release(json("v0.1.10", false).as_bytes(), &current).as_deref(), Some("v0.1.10"));
        for tag in ["v0.1.8", "v0.1.9", "v0.1.9+build2", "v0.2.0-beta.1", "nightly"] {
            assert!(newer_release(json(tag, false).as_bytes(), &current).is_none(), "{tag}");
        }
        assert!(newer_release(json("v1.0.0", true).as_bytes(), &current).is_none());
    }
}
