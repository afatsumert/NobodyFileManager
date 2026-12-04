use crate::i18n::{text as tr, interpolate as trf};
use crate::icons::{self, Icon};
use eframe::egui::{self, Align, Id, Key, Modifiers, Rect, Response, Ui, vec2};
use serde::{Deserialize, Serialize};
use std::{fs::{self, OpenOptions}, io::{self, Write}};
use std::{ffi::c_void, os::windows::ffi::OsStrExt, path::Path, ptr::{self, NonNull}, time::Duration};
use windows_sys::Win32::{Foundation::RECT, System::Com::CoTaskMemFree};

unsafe extern "C" {
    fn nfm_web_create(parent: *mut c_void, profile: *const u16, url: *const u16) -> *mut c_void;
    fn nfm_web_destroy(tab: *mut c_void);
    fn nfm_web_status(tab: *mut c_void) -> i32;
    fn nfm_web_place(tab: *mut c_void, bounds: *const RECT);
    fn nfm_web_take_focus(tab: *mut c_void) -> i32;
    fn nfm_web_navigate(tab: *mut c_void, url: *const u16) -> i32;
    fn nfm_web_info(tab: *mut c_void, title: i32) -> *mut u16;
    fn nfm_web_can_go(tab: *mut c_void, forward: i32) -> i32;
    fn nfm_web_go(tab: *mut c_void, direction: i32);
    fn nfm_web_open_devtools(tab: *mut c_void) -> i32;
}

struct Controller(NonNull<c_void>);

impl Controller {
    fn new(parent: isize, profile: &Path, address: &str) -> Option<Self> {
        let profile: Vec<_> = profile.as_os_str().encode_wide().chain([0]).collect();
        let address: Vec<_> = address.encode_utf16().chain([0]).collect();
        NonNull::new(unsafe { nfm_web_create(parent as _, profile.as_ptr(), address.as_ptr()) }).map(Self)
    }

    fn pointer(&self) -> *mut c_void {
        self.0.as_ptr()
    }

    fn status(&self) -> i32 {
        unsafe { nfm_web_status(self.pointer()) }
    }

    fn info(&self, title: bool) -> String {
        let value = unsafe { nfm_web_info(self.pointer(), i32::from(title)) };
        if value.is_null() {
            return String::new();
        }
        let text = unsafe { windows::core::PCWSTR(value).to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(value.cast()) };
        text
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        unsafe { nfm_web_destroy(self.pointer()) };
    }
}

pub const ADDRESS_HEIGHT: f32 = 28.0;
pub const TOOLBAR_PADDING: f32 = 5.0;

#[derive(Clone, Deserialize, Serialize)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
}

impl Bookmark {
    pub fn read(directory: &Path) -> io::Result<Vec<Self>> {
        match fs::read(directory.join("web-bookmarks.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub fn toggle(directory: &Path, bookmark: Self) -> io::Result<Vec<Self>> {
        fs::create_dir_all(directory)?;
        let lock = OpenOptions::new().write(true).create(true).truncate(false)
            .open(directory.join("web-bookmarks.lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        let mut bookmarks = Self::read(directory)?;
        if let Some(index) = bookmarks.iter().position(|item| item.url == bookmark.url) {
            bookmarks.remove(index);
        } else {
            bookmarks.push(bookmark);
        }
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(temporary.as_file_mut(), &bookmarks)?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        temporary.persist(directory.join("web-bookmarks.json")).map_err(|error| error.error)?;
        Ok(bookmarks)
    }
}

pub struct Tab {
    controller: Option<Controller>,
    address: String,
    source: String,
    title: String,
    error: Option<String>,
    focus_address: bool,
    bounds: Option<Rect>,
}

impl Tab {
    pub fn new() -> Self {
        Self {
            controller: None,
            address: String::new(),
            source: String::new(),
            title: String::new(),
            error: None,
            focus_address: true,
            bounds: None,
        }
    }

    pub fn title(&self) -> &str {
        if self.title.is_empty() { tr("web") } else { &self.title }
    }

    pub fn tooltip(&self) -> &str {
        if self.source.is_empty() { self.title() } else { &self.source }
    }

    pub fn poll(&mut self, ctx: &egui::Context, tab_id: u64) {
        if let Some(controller) = &self.controller && controller.status() == 0 {
            let source = controller.info(false);
            if !source.is_empty() && source != "about:blank" && source != self.source {
                let editing = ctx.memory(|memory| {
                    [false, true].into_iter().any(|split| memory.has_focus(Self::address_id(tab_id, split)))
                });
                self.source = source;
                if !editing {
                    self.address.clone_from(&self.source);
                }
            }
            self.title = controller.info(true);
        }
    }

    pub fn bookmark(&self) -> Option<Bookmark> {
        let url = parse_address(&self.source)?;
        let title = if self.title.trim().is_empty() { url.clone() } else { self.title.clone() };
        Some(Bookmark { title, url })
    }

    pub fn open_url(&mut self, parent: isize, profile: Option<&Path>, address: &str) {
        self.address = address.to_owned();
        self.focus_address = false;
        self.navigate(parent, profile, false);
    }

    fn address_id(tab_id: u64, split: bool) -> Id {
        Id::new(("web-address", tab_id, split))
    }

    fn address_field(&mut self, ui: &mut Ui, id: Id, width: f32, busy: bool) -> (Response, Option<bool>) {
        let focused = ui.memory(|memory| memory.has_focus(id));
        let submit = if focused && !busy {
            ui.input_mut(|input| {
                if input.consume_key(Modifiers::CTRL, Key::Enter) {
                    Some(true)
                } else {
                    input.consume_key(Modifiers::NONE, Key::Enter).then_some(false)
                }
            })
        } else {
            None
        };
        let width = (width - 12.0).max(1.0);
        let edit = egui::TextEdit::singleline(&mut self.address).id(id)
            .margin(egui::Margin::symmetric(6, 0))
            .hint_text(tr("enter_web_address")).vertical_align(Align::Center)
            .desired_width(width).min_size(vec2(width, ADDRESS_HEIGHT));
        let response = ui.add_enabled(!busy, edit);
        if submit.is_some() {
            response.surrender_focus();
        }
        (response, submit)
    }

    pub fn toolbar(
        &mut self, ui: &mut Ui, tab_id: u64, parent: isize, profile: Option<&Path>,
        busy: bool, bookmarks: &[Bookmark], split: bool,
    ) -> Option<Bookmark> {
        let id = Self::address_id(tab_id, false);
        if !busy && !split && (std::mem::take(&mut self.focus_address)
            || ui.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::L)))
        {
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        let bookmark = self.bookmark();
        let saved = bookmark.as_ref().is_some_and(|page| bookmarks.iter().any(|item| item.url == page.url));
        let devtools_ready = !busy && self.controller.as_ref().is_some_and(|controller| controller.status() == 0);
        let mut open_devtools = devtools_ready && ui.input_mut(|input| {
            input.consume_key(Modifiers::NONE, Key::F12)
                || input.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::I)
        });
        let (mut toggle, mut submit) = (None, None);
        ui.add_space(TOOLBAR_PADDING);
        ui.horizontal(|ui| {
            for (direction, icon, label) in [(-1, Icon::Back, tr("back")), (1, Icon::Forward, tr("forward")), (0, Icon::Refresh, tr("refresh"))] {
                let controller = self.controller.as_ref().filter(|controller| controller.status() == 0);
                let can_go = !busy && controller.is_some_and(|controller| {
                    direction == 0 || unsafe { nfm_web_can_go(controller.pointer(), i32::from(direction > 0)) != 0 }
                });
                if icons::button(ui, icon, label, None, can_go, false).clicked()
                    && let Some(controller) = controller
                {
                    unsafe { nfm_web_go(controller.pointer(), direction) };
                }
            }
            let (icon, tip) = if saved { (Icon::BookmarkSaved, tr("remove_web_bookmark_2")) }
                else { (Icon::Bookmark, tr("add_web_bookmark")) };
            if icons::button(ui, icon, tip, None, bookmark.is_some() && !busy, false).clicked() {
                toggle = bookmark;
            }
            let response = icons::button(ui, Icon::Code, tr("developer_tools"), Some("F12"), devtools_ready, false);
            open_devtools |= response.clicked();
            let width = (ui.available_width() - 54.0).max(1.0);
            submit = self.address_field(ui, id, width, busy).1;
            if ui.add_enabled(!busy, egui::Button::new(tr("go")).min_size(vec2(40.0, ADDRESS_HEIGHT))).clicked() {
                submit = Some(false);
            }
        });
        ui.add_space(TOOLBAR_PADDING);
        if open_devtools && let Some(controller) = &self.controller {
            unsafe { nfm_web_open_devtools(controller.pointer()) };
        }
        if let Some(complete) = submit {
            self.navigate(parent, profile, complete);
        }
        toggle
    }

    pub fn split_address(&mut self, ui: &mut Ui, tab_id: u64, parent: isize, profile: Option<&Path>,
        busy: bool, active: bool) -> bool {
        let id = Self::address_id(tab_id, true);
        if active && !busy && (std::mem::take(&mut self.focus_address)
            || ui.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::L)))
        {
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        let (response, submit) = self.address_field(ui, id, ui.available_width().max(1.0), busy);
        if let Some(complete) = submit {
            self.navigate(parent, profile, complete);
        }
        response.clicked() || response.has_focus() || submit.is_some()
    }

    fn navigate(&mut self, parent: isize, profile: Option<&Path>, complete: bool) {
        let text = if complete { complete_domain(&self.address) } else { self.address.clone() };
        let Some(address) = parse_address(&text) else {
            self.error = Some(tr("enter_a_valid_http_or_https_address").into());
            return;
        };
        self.error = None;
        self.address.clone_from(&address);
        match self.controller.as_ref() {
            Some(controller) if matches!(controller.status(), 0 | 1) => {
                let wide: Vec<_> = address.encode_utf16().chain([0]).collect();
                let result = unsafe { nfm_web_navigate(controller.pointer(), wide.as_ptr()) };
                if result < 0 {
                    self.error = Some(trf("could_not_open_the_page_0x", &[("0:08X", format!("{:08X}", result as u32))]));
                }
            }
            _ => {
                let Some(profile) = profile else {
                    self.error = Some(tr("the_webview2_profile_folder_was_not_found").into());
                    return;
                };
                self.controller = Controller::new(parent, &profile.join("web-profile"), &address);
                if self.controller.is_none() {
                    self.error = Some(tr("could_not_start_webview2").into());
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let status = self.controller.as_ref().map(Controller::status);
        if self.error.is_none() && status == Some(0) {
            self.bounds = Some(ui.available_rect_before_wrap().intersect(ui.clip_rect()));
        } else if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        } else if status == Some(1) {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("starting_webview2"));
            });
        } else if let Some(error) = status {
            ui.label(trf("could_not_start_webview2_0x_check_the_microsoft_edge_webview2_runtime_installation", &[("0:08X", format!("{:08X}", error as u32))]));
        } else {
            ui.weak(tr("enter_an_address_to_open_a_web_page"));
        }
        if matches!(status, Some(0 | 1)) {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
    }

    pub fn present(&mut self, allowed: bool, pixels_per_point: f32) -> bool {
        let bounds = self.bounds.take().filter(|bounds| allowed && bounds.is_positive()).map(|bounds| {
            let rect = bounds * pixels_per_point;
            RECT { left: rect.left().ceil() as i32, top: rect.top().ceil() as i32,
                right: rect.right().floor() as i32, bottom: rect.bottom().floor() as i32 }
        }).filter(|rect| rect.right > rect.left && rect.bottom > rect.top);
        self.controller.as_ref().is_some_and(|controller| unsafe {
            nfm_web_place(controller.pointer(), bounds.as_ref().map_or(ptr::null(), ptr::from_ref));
            nfm_web_take_focus(controller.pointer()) != 0 && bounds.is_some()
        })
    }
}

fn complete_domain(text: &str) -> String {
    let text = text.trim();
    if !text.is_empty() && !text.eq_ignore_ascii_case("localhost")
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        format!("https://www.{text}.com/")
    } else {
        text.to_owned()
    }
}

fn parse_address(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() || text.chars().any(char::is_whitespace) || text.contains('\\') {
        return None;
    }
    let candidate = if text.contains("://") { text.to_owned() } else { format!("https://{text}") };
    let url = url::Url::parse(&candidate).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host().is_some()
        && url.username().is_empty() && url.password().is_none()).then(|| url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the WebView2 Runtime, a Windows desktop and loopback sockets"]
    fn webview_loads_a_loopback_page_in_a_native_child() {
        use std::{io::{Read, Write}, net::TcpListener, thread, time::Instant};
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
            TranslateMessage, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
        };

        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        server.set_nonblocking(true).unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        let server_thread = thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(15);
            while Instant::now() < until {
                if let Ok((mut stream, _)) = server.accept() {
                    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                    let mut request = [0; 8192];
                    if !stream.read(&mut request).is_ok_and(|count| count > 0) {
                        continue;
                    }
                    let body = "<title>NFM WebView2 Test</title><main>Loopback</main>";
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                    return true;
                }
                thread::sleep(Duration::from_millis(20));
            }
            false
        });

        let profile = tempfile::tempdir().unwrap();
        let title: Vec<_> = "STATIC".encode_utf16().chain([0]).collect();
        let result = unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let window = CreateWindowExW(0, title.as_ptr(), ptr::null(), WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                0, 0, 600, 400, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            assert!(!window.is_null());
            let view = Controller::new(window as isize, profile.path(), &url).unwrap();
            let until = Instant::now() + Duration::from_secs(14);
            let mut message = std::mem::MaybeUninit::<MSG>::uninit();
            let mut loaded = false;
            while Instant::now() < until && view.status() >= 0 {
                while PeekMessageW(message.as_mut_ptr(), ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(message.as_ptr());
                    DispatchMessageW(message.as_ptr());
                }
                if view.status() == 0 {
                    let bounds = RECT { left: 4, top: 4, right: 580, bottom: 360 };
                    nfm_web_place(view.pointer(), &bounds);
                    if view.info(true) == "NFM WebView2 Test" {
                        assert!(nfm_web_open_devtools(view.pointer()) >= 0, "WebView2 did not open DevTools");
                        loaded = view.info(false) == url;
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(20));
            }
            let status = view.status();
            let source = view.info(false);
            let title = view.info(true);
            drop(view);
            DestroyWindow(window);
            CoUninitialize();
            (loaded, status, source, title)
        };
        let got_request = server_thread.join().unwrap();
        assert!(result.0 && got_request, "WebView2 status {:#010x}, source {:?}, title {:?}, HTTP request: {got_request}",
            result.1 as u32, result.2, result.3);
    }

    #[test]
    fn control_enter_completes_a_domain_in_both_address_fields() {
        for split in [false, true] {
            let ctx = egui::Context::default();
            let mut tab = Tab::new();
            tab.address = "example".to_owned();
            let modifiers = Modifiers::CTRL;
            for events in [vec![], vec![egui::Event::Key {
                key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers,
            }]] {
                let _ = ctx.run(egui::RawInput { events, modifiers, ..Default::default() }, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if split {
                            tab.split_address(ui, 1, 0, None, false, true);
                        } else {
                            tab.toolbar(ui, 1, 0, None, false, &[], false);
                        }
                    });
                });
            }
            assert_eq!(tab.address, "https://www.example.com/");
        }
        assert_eq!(complete_domain("example.org"), "example.org");
        assert_eq!(complete_domain("localhost"), "localhost");
    }

    #[test]
    fn bookmarks_persist_by_url_and_can_be_removed() {
        let directory = tempfile::tempdir().unwrap();
        let bookmark = Bookmark { title: "Example".into(), url: "https://example.com/".into() };
        assert!(Bookmark::read(directory.path()).unwrap().is_empty());
        Bookmark::toggle(directory.path(), bookmark.clone()).unwrap();
        let saved = Bookmark::read(directory.path()).unwrap();
        assert_eq!(saved[0].title, bookmark.title);
        assert_eq!(saved[0].url, bookmark.url);
        Bookmark::toggle(directory.path(), bookmark).unwrap();
        assert!(Bookmark::read(directory.path()).unwrap().is_empty());
    }

    #[test]
    fn web_address_supports_bare_domains_and_localhost_and_rejects_other_schemes() {
        assert_eq!(parse_address("example.com").as_deref(), Some("https://example.com/"));
        assert_eq!(parse_address("http://localhost:8000/index.html").as_deref(), Some("http://localhost:8000/index.html"));
        for invalid in ["", "file:///C:/Windows", "javascript:alert(1)", "ftp://example.com", "https://user@example.com", r"C:\Windows"] {
            assert!(parse_address(invalid).is_none(), "{invalid}");
        }
    }
}
