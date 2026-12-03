use crate::i18n::{text as tr, interpolate as trf};
use super::screen::Screen;
use eframe::egui::Context;
use std::{
    ffi::OsStr, fs::File, io::{self, Read, Write}, mem::{size_of, zeroed},
    os::windows::{ffi::{OsStrExt, OsStringExt}, io::{AsRawHandle, FromRawHandle, OwnedHandle}, process::CommandExt},
    path::{Path, PathBuf}, process::{Command, Stdio}, ptr::{null, null_mut}, sync::{Arc, Mutex, mpsc},
    thread, time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::{
        Console::{ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON},
        Pipes::CreatePipe,
        SystemInformation::GetSystemDirectoryW,
        Threading::{CREATE_NO_WINDOW, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
            InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESHOWWINDOW, STARTUPINFOEXW, TerminateProcess,
            UpdateProcThreadAttribute, WaitForSingleObject},
    },
    UI::WindowsAndMessaging::SW_HIDE,
};

pub enum Control {
    Input(Vec<u8>),
    Resize(i16, i16),
}

pub struct State {
    pub screen: Screen,
    pub message: String,
    pub finished: bool,
    pub line_input: bool,
    received: bool,
}

impl State {
    pub fn new(columns: i16, rows: i16) -> Self {
        Self { screen: Screen::new(columns, rows), message: tr("starting_powershell").into(),
            finished: false, line_input: false, received: false }
    }
}

pub fn run(
    folder: &Path, shared: &Arc<Mutex<State>>, ctx: &Context, commands: mpsc::Receiver<Control>,
) {
    let mut result = session(folder, shared, ctx, &commands);
    if result.is_err() && !shared.lock().unwrap().received {
        result = line_session(folder, shared, ctx, &commands);
    }
    let mut state = shared.lock().unwrap();
    state.finished = true;
    state.message = match result {
        Ok(()) => tr("the_terminal_session_ended").into(),
        Err(error) => trf("could_not_start_the_terminal", &[("error", format!("{}", error))]),
    };
    ctx.request_repaint();
}

fn session(
    folder: &Path, shared: &Arc<Mutex<State>>, ctx: &Context, commands: &mpsc::Receiver<Control>,
) -> io::Result<()> {
    let (console_input, host_input) = pipe()?;
    let (host_output, console_output) = pipe()?;
    let (columns, rows) = shared.lock().unwrap().screen.size();
    let mut handle = 0;
    let status = unsafe {
        CreatePseudoConsole(COORD { X: columns, Y: rows }, console_input.as_raw_handle(),
            console_output.as_raw_handle(), 0, &mut handle)
    };
    if status < 0 {
        return Err(io::Error::other(format!("ConPTY: 0x{:08X}", status as u32)));
    }
    let console = Console(handle);
    drop(console_input);
    drop(console_output);

    let reader = read_output(File::from(host_output), shared, ctx)?;
    let result = {
        let console = console;
        drive(&console, folder, shared, ctx, commands, host_input)
    };
    let _ = reader.join();
    result
}

fn drive(
    console: &Console, folder: &Path, shared: &Arc<Mutex<State>>, ctx: &Context,
    commands: &mpsc::Receiver<Control>, host_input: OwnedHandle,
) -> io::Result<()> {
    let process = spawn_shell(console.0, folder)?;
    let input = write_input(File::from(host_input))?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let exited = unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } == WAIT_OBJECT_0;
        if exited || Instant::now() >= deadline && !shared.lock().unwrap().received {
            if !shared.lock().unwrap().received {
                if !exited { unsafe { TerminateProcess(process.as_raw_handle(), 1) }; }
                return Err(io::Error::other(tr("could_not_read_conpty_output")));
            }
            break;
        }
        match commands.recv_timeout(Duration::from_millis(100)) {
            Ok(Control::Input(bytes)) => { let _ = input.send(bytes); }
            Ok(Control::Resize(columns, rows)) => {
                if unsafe { ResizePseudoConsole(console.0, COORD { X: columns, Y: rows }) } >= 0 {
                    shared.lock().unwrap().screen.resize(columns, rows);
                    ctx.request_repaint();
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

fn read_output(stream: impl Read + Send + 'static, shared: &Arc<Mutex<State>>, ctx: &Context) -> io::Result<thread::JoinHandle<()>> {
    let output = shared.clone();
    let ctx = ctx.clone();
    thread::Builder::new().name("nfm-terminal-output".into()).spawn(move || {
        let mut stream = stream;
        let mut bytes = [0; 8192];
        while let Ok(count) = stream.read(&mut bytes) {
            if count == 0 { break; }
            let mut state = output.lock().unwrap();
            state.screen.feed(&bytes[..count]);
            state.received |= state.screen.printed_text;
            if state.received { state.message.clear(); }
            drop(state);
            ctx.request_repaint();
        }
    })
}

fn write_input(stream: impl Write + Send + 'static) -> io::Result<mpsc::Sender<Vec<u8>>> {
    let (input, queued) = mpsc::channel::<Vec<u8>>();
    thread::Builder::new().name("nfm-terminal-input".into()).spawn(move || {
        let mut stream = stream;
        while let Ok(bytes) = queued.recv() {
            if stream.write_all(&bytes).is_err() { break; }
        }
    })?;
    Ok(input)
}

// The line host remains usable where a process cannot attach to the pseudoconsole.
const LINE_HOST: &str = r#"
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
while ($true) {
    [Console]::Write("PS $($ExecutionContext.SessionState.Path.CurrentLocation)> ")
    $line = [Console]::ReadLine()
    if ($null -eq $line) { break }
    try { Invoke-Expression -Command $line | Out-Host } catch { $_ | Out-Host }
}
"#;

fn line_session(
    folder: &Path, shared: &Arc<Mutex<State>>, ctx: &Context, commands: &mpsc::Receiver<Control>,
) -> io::Result<()> {
    let mut child = Command::new(executable()?).current_dir(folder)
        .args(["-NoLogo", "-NoProfile", "-Command", LINE_HOST])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    {
        let mut state = shared.lock().unwrap();
        let (columns, rows) = state.screen.size();
        state.screen = Screen::new(columns, rows);
        state.line_input = true;
    }
    ctx.request_repaint();
    let result = (|| {
        let input = write_input(child.stdin.take().unwrap())?;
        let output = read_output(child.stdout.take().unwrap(), shared, ctx)?;
        let errors = read_output(child.stderr.take().unwrap(), shared, ctx)?;
        while child.try_wait()?.is_none() {
            match commands.recv_timeout(Duration::from_millis(100)) {
                Ok(Control::Input(bytes)) => {
                    let mut state = shared.lock().unwrap();
                    let line = bytes.strip_suffix(b"\r").or_else(|| bytes.strip_suffix(b"\n")).unwrap_or(&bytes);
                    state.screen.feed(line);
                    state.screen.feed(b"\r\n");
                    drop(state);
                    let _ = input.send([line, b"\r\n"].concat());
                    ctx.request_repaint();
                }
                Ok(Control::Resize(columns, rows)) => shared.lock().unwrap().screen.resize(columns, rows),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => { let _ = child.kill(); break; }
            }
        }
        child.wait()?;
        let _ = output.join();
        let _ = errors.join();
        Ok(())
    })();
    if result.is_err() { let _ = child.kill(); let _ = child.wait(); }
    result
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut input = null_mut();
    let mut output = null_mut();
    if unsafe { CreatePipe(&mut input, &mut output, null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { (OwnedHandle::from_raw_handle(input), OwnedHandle::from_raw_handle(output)) })
}

struct Console(HPCON);

impl Drop for Console {
    fn drop(&mut self) { unsafe { ClosePseudoConsole(self.0) }; }
}

struct Attributes(LPPROC_THREAD_ATTRIBUTE_LIST);

impl Drop for Attributes {
    fn drop(&mut self) { unsafe { DeleteProcThreadAttributeList(self.0) }; }
}

fn wide(text: &OsStr) -> Vec<u16> { text.encode_wide().chain([0]).collect() }

fn executable() -> io::Result<PathBuf> {
    let mut system = [0; 1024];
    let length = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    if length == 0 || length >= system.len() { return Err(io::Error::last_os_error()); }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&system[..length]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe"))
}

fn spawn_shell(console: HPCON, folder: &Path) -> io::Result<OwnedHandle> {
    let executable = wide(executable()?.as_os_str());
    let mut arguments = wide(OsStr::new("powershell.exe -NoLogo -NoProfile"));
    let folder = wide(folder.as_os_str());

    let mut bytes = 0;
    unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
    let mut memory = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
    let list = memory.as_mut_ptr().cast();
    if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut bytes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let attributes = Attributes(list);
    if unsafe { UpdateProcThreadAttribute(attributes.0, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
        console as _, size_of::<HPCON>(), null_mut(), null()) } == 0 {
        return Err(io::Error::last_os_error());
    }

    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESHOWWINDOW;
    startup.StartupInfo.wShowWindow = SW_HIDE as u16;
    startup.lpAttributeList = attributes.0;
    let mut process: PROCESS_INFORMATION = unsafe { zeroed() };
    if unsafe { CreateProcessW(executable.as_ptr(), arguments.as_mut_ptr(), null(), null(), 0,
        EXTENDED_STARTUPINFO_PRESENT, null(), folder.as_ptr(), &startup.StartupInfo, &mut process) } == 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        drop(OwnedHandle::from_raw_handle(process.hThread));
        Ok(OwnedHandle::from_raw_handle(process.hProcess))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Instant};

    #[test]
    fn starts_powershell_in_the_requested_folder_and_runs_input() {
        let temporary = tempfile::tempdir().unwrap();
        let folder = temporary.path().join("Türkçe klasör");
        fs::create_dir(&folder).unwrap();
        let ctx = Context::default();
        let state = Arc::new(Mutex::new(State::new(160, 18)));
        let worker_state = state.clone();
        let (commands, input) = mpsc::channel();
        let worker = thread::spawn(move || run(&folder, &worker_state, &ctx, input));
        let wait_for = |text: &str| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                {
                    let state = state.lock().unwrap();
                    let output = (0..state.screen.len()).map(|index| {
                        state.screen.row(index).iter().map(|cell| cell.ch).collect::<String>()
                    }).collect::<Vec<_>>().join("\n");
                    if output.contains(text) { return; }
                    assert!(!state.finished && Instant::now() < deadline, "{}\n{output}", state.message);
                }
                thread::sleep(Duration::from_millis(25));
            }
        };
        wait_for("Türkçe klasör>");
        commands.send(Control::Input(b"'KLASOR-' + (Get-Location).Path.Split([char]92)[-1]\r".to_vec())).unwrap();
        wait_for("KLASOR-Türkçe klasör");
        drop(commands);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !worker.is_finished() {
            assert!(Instant::now() < deadline, "ConPTY session did not shut down");
            thread::sleep(Duration::from_millis(25));
        }
        worker.join().unwrap();
    }
}
