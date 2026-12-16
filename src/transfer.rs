use crate::{
    chrome, file_art, folder_art, glass, theme,
    file_layout::format_size,
    folder_previews::{FileKind, FolderPreview},
    i18n::{interpolate as trf, text as tr},
    icons::{self, Icon},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};

pub enum Operation {
    Copy(PathBuf),
    Move(PathBuf),
    Delete,
}

impl Operation {
    fn title(&self) -> &'static str {
        match self {
            Self::Copy(_) => tr("transfer_copying"),
            Self::Move(_) => tr("transfer_moving"),
            Self::Delete => tr("transfer_deleting"),
        }
    }
}
use eframe::egui::{self, ViewportBuilder, ViewportClass, ViewportId};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::CoTaskMemFree,
        UI::Shell::{
            COPYENGINE_E_CANCELLED, COPYENGINE_E_USER_CANCELLED, IOperationsProgressDialog,
            IOperationsProgressDialog_Impl, IShellItem, PDM_ERRORSBLOCKING,
            PDM_INDETERMINATE, PDM_PREFLIGHT, SIGDN_NORMALDISPLAY, SPACTION,
            PropertiesSystem::{PDOPS_CANCELLED, PDOPS_RUNNING, PDOPSTATUS},
        },
    },
    core::{HRESULT, Result, implement},
};

pub struct Transfer {
    started_at: Instant,
    source: Option<PathBuf>,
    operation: Operation,
    animate: bool,
    progress: Mutex<Progress>,
    resumed: Condvar,
}

#[derive(Clone, Default)]
struct Progress {
    item: String,
    points: (u64, u64),
    bytes: (u64, u64),
    items: (u64, u64),
    mode: u32,
    running: bool,
    paused: bool,
    cancelled: bool,
    timer_start: Option<Instant>,
    timer_pause: Option<Instant>,
    completed: Option<Instant>,
    dismissed: bool,
    folder_item: bool,
}

impl Progress {
    fn pause_timer(&mut self) {
        self.timer_pause.get_or_insert_with(Instant::now);
    }

    fn resume_timer(&mut self) {
        let paused = self.timer_pause.take();
        if let (Some(start), Some(paused)) = (&mut self.timer_start, paused) {
            *start += paused.elapsed();
        }
    }

    fn elapsed(&self) -> Duration {
        self.timer_start.map_or(Duration::ZERO, |start| {
            self.timer_pause.unwrap_or_else(Instant::now).saturating_duration_since(start)
        })
    }

    fn speed(&self) -> Option<u64> {
        let seconds = self.elapsed().as_secs_f64();
        (self.bytes.0 > 0 && seconds >= 1.0)
            .then(|| (self.bytes.0 as f64 / seconds) as u64)
            .filter(|&speed| speed > 0)
    }

    fn remaining(&self) -> Option<u64> {
        let remaining = self.bytes.1.checked_sub(self.bytes.0)?;
        Some(remaining.div_ceil(self.speed()?))
    }

    fn fraction(&self) -> Option<f32> {
        if self.mode & (PDM_PREFLIGHT.0 | PDM_INDETERMINATE.0) as u32 != 0 {
            return None;
        }
        let (done, total) = [self.points, self.bytes, self.items].into_iter().find(|&(_, total)| total > 0)?;
        Some((done as f64 / total as f64).min(1.0) as f32)
    }
}

impl Transfer {
    pub fn new(paths: &[PathBuf], operation: Operation) -> Self {
        let item = if let [path] = paths {
            path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
        } else {
            String::new()
        };
        let source = paths.first().and_then(|path| path.parent())
            .filter(|source| paths.iter().all(|path| path.parent() == Some(*source)));
        let mut animate = 1_i32;
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut animate as *mut i32).cast(), 0) };
        Self {
            started_at: Instant::now(),
            source: source.map(Path::to_path_buf),
            operation,
            animate: animate != 0,
            progress: Mutex::new(Progress { item, ..Progress::default() }),
            resumed: Condvar::new(),
        }
    }

    pub fn cancelled(&self) -> bool {
        self.progress.lock().unwrap().cancelled
    }

    pub fn cancel(&self) {
        let mut progress = self.progress.lock().unwrap();
        if progress.completed.is_some() {
            progress.dismissed = true;
        } else {
            progress.cancelled = true;
        }
        self.resumed.notify_all();
    }

    pub fn complete(&self) {
        self.progress.lock().unwrap().completed = Some(Instant::now());
    }

    pub fn set_folder_item(&self) {
        self.progress.lock().unwrap().folder_item = true;
    }

    pub fn expired(&self) -> bool {
        let progress = self.progress.lock().unwrap();
        progress.dismissed || progress.completed.is_some_and(|time| time.elapsed() >= Duration::from_millis(950))
    }

    fn toggle_pause(&self) {
        let mut progress = self.progress.lock().unwrap();
        progress.paused = !progress.paused;
        if progress.paused {
            progress.pause_timer();
        } else {
            progress.resume_timer();
            self.resumed.notify_all();
        }
    }

    fn wait_while_paused<'a>(&'a self, progress: MutexGuard<'a, Progress>) -> MutexGuard<'a, Progress> {
        // The shell invokes these callbacks on the background operation, so waiting
        // here leaves the UI thread available to resume or cancel.
        self.resumed.wait_while(progress, |progress| progress.paused && !progress.cancelled).unwrap()
    }

    pub fn show(&self, ctx: &egui::Context, light: bool) {
        let title = self.operation.title();
        let builder = ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([470.0, 345.0])
            .with_min_inner_size([400.0, 345.0])
            .with_decorations(false)
            .with_icon(glass::application_icon());
        ctx.show_viewport_immediate(viewport_id(), builder, |ctx, class| {
            let progress = self.progress.lock().unwrap().clone();
            if class == ViewportClass::Embedded {
                egui::Window::new(title).collapsible(false).show(ctx, |ui| {
                    self.contents(ui, &progress);
                    self.buttons(ui, &progress);
                });
                return;
            }
            if ctx.input(|input| input.viewport().close_requested()) {
                self.cancel();
                ctx.request_repaint();
            }
            let fill = theme::surfaces(light).window;
            chrome::title_bar(ctx, title, fill);
            egui::TopBottomPanel::bottom("transfer-buttons")
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(16, 10)))
                .show(ctx, |ui| self.buttons(ui, &progress));
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(16, 8)))
                .show(ctx, |ui| self.contents(ui, &progress));
            chrome::resize_border(ctx);
            ctx.request_repaint_after(Duration::from_millis(100));
        });
    }

    fn contents(&self, ui: &mut egui::Ui, progress: &Progress) {
        let completed = progress.completed.is_some();
        let fraction = if completed { Some(1.0) } else { progress.fraction() };
        let status = if completed {
            tr("transfer_finished").to_owned()
        } else if progress.cancelled {
            tr("transfer_cancelling").to_owned()
        } else if progress.paused {
            tr("transfer_paused").to_owned()
        } else if progress.mode & PDM_ERRORSBLOCKING.0 as u32 != 0 {
            tr("transfer_waiting").to_owned()
        } else if let Some(fraction) = fraction {
            trf("transfer_percent", &[("percent", format!("{:.0}", (fraction * 100.0).floor()))])
        } else {
            tr("transfer_preparing").to_owned()
        };

        self.illustration(ui, progress);
        ui.add_space(7.0);
        ui.label(egui::RichText::new(status).size(20.0).strong());
        ui.add_space(4.0);
        if let Some(fraction) = fraction {
            ui.add(egui::ProgressBar::new(fraction)
                .fill(theme::accent(ui.visuals().dark_mode)).desired_height(8.0));
        } else {
            ui.add(egui::ProgressBar::new(0.0)
                .fill(theme::accent(ui.visuals().dark_mode)).desired_height(8.0).animate(true));
        }
        ui.add_space(8.0);
        if let Some(source) = &self.source {
            path_row(ui, source, true);
        }
        if let Operation::Copy(folder) | Operation::Move(folder) = &self.operation {
            path_row(ui, folder, false);
        }
        if !progress.item.is_empty() {
            ui.add(egui::Label::new(progress.item.as_str()).truncate()).on_hover_text(&progress.item);
        }
        let mut details = Vec::new();
        if progress.bytes.1 > 0 {
            details.push(format!("{} / {}", format_size(progress.bytes.0), format_size(progress.bytes.1)));
        }
        if progress.items.1 > 0 {
            details.push(trf("transfer_items", &[("done", progress.items.0.to_string()), ("total", progress.items.1.to_string())]));
        }
        if !completed && !progress.cancelled && !progress.paused && fraction.is_some()
            && let (Some(speed), Some(seconds)) = (progress.speed(), progress.remaining())
        {
            details.push(trf("transfer_rate", &[("size", format_size(speed))]));
            let time = if seconds >= 3600 {
                format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
            } else {
                format!("{}:{:02}", seconds / 60, seconds % 60)
            };
            details.push(trf("transfer_remaining", &[("time", time)]));
        }
        if !details.is_empty() {
            ui.label(egui::RichText::new(details.join("  ·  ")).color(theme::muted(ui)));
        }
    }

    fn illustration(&self, ui: &mut egui::Ui, progress: &Progress) {
        let (area, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 101.0), egui::Sense::hover());
        let paint = ui.painter_at(area);
        let dark = ui.visuals().dark_mode;
        paint.rect_filled(area, 10, theme::surfaces(!dark).files);
        let center = area.center();
        let span = area.width().min(430.0) * 0.31;
        let left = center + egui::vec2(-span, 12.0);
        let right = center + egui::vec2(span, 12.0);
        let accent = theme::accent(dark);
        let deleting = matches!(self.operation, Operation::Delete);
        let blue_folder = Some([99, 164, 221]);
        let kind = FileKind::for_path(Path::new(&progress.item));
        let sheet = if progress.folder_item {
            FolderPreview { folder_count: 1, ..Default::default() }
        } else {
            FolderPreview { file_count: 1, sheets: [Some(kind), None, None], ..Default::default() }
        };
        let finishing = progress.completed.map(|time| time.elapsed().as_secs_f32());
        let finished = finishing.is_some_and(|time| !self.animate || time >= 0.42);
        let waiting = progress.mode & PDM_ERRORSBLOCKING.0 as u32 != 0;
        let moving = self.animate && !finished && !waiting && !progress.paused && !progress.cancelled
            && ui.input(|input| input.viewport().minimized != Some(true));
        let phase = if finished {
            1.0
        } else if let Some(seconds) = finishing {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
            0.44 + seconds / 0.42 * 0.56
        } else if moving {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
            (self.started_at.elapsed().as_secs_f32() / 1.35).fract()
        } else {
            0.5
        };
        let eased = phase * phase * (3.0 - 2.0 * phase);
        for dot in 1..10 {
            let point = left.lerp(right, dot as f32 / 10.0);
            let color = if dot as f32 / 10.0 <= eased {
                accent
            } else {
                theme::gray(ui, 89, 171)
            };
            paint.circle_filled(point, 2.0, color);
        }
        let source_preview = (matches!(self.operation, Operation::Copy(_)) || eased < 0.2).then_some(sheet);
        folder_art::paint(&paint, left, 62.0, None, source_preview, 0.0);
        if deleting {
            let bg = if dark { egui::Color32::from_rgb(78, 46, 50) } else { egui::Color32::from_rgb(248, 222, 225) };
            let fg = if dark { egui::Color32::from_rgb(245, 135, 145) } else { egui::Color32::from_rgb(157, 48, 65) };
            paint.rect_filled(egui::Rect::from_center_size(right, egui::vec2(48.0, 48.0)), 12, bg);
            icons::paint(&paint, right, Icon::Delete, 27.0, fg);
        } else {
            let arrived = (finished || eased > 0.87).then_some(sheet);
            folder_art::paint(&paint, right, 62.0, blue_folder, arrived, 0.0);
        }
        if !finished && eased < 0.94 {
            let lift = (std::f32::consts::PI * eased).sin() * 36.0 + 8.0;
            let point = left.lerp(right, eased) - egui::vec2(0.0, lift);
            let size = 32.0 - if deleting { eased * 9.0 } else { 0.0 };
            if progress.folder_item {
                folder_art::paint(&paint, point, size, blue_folder, None, 0.0);
            } else {
                file_art::paint(&paint, point, size, kind, None);
            }
        }
    }

    fn buttons(&self, ui: &mut egui::Ui, progress: &Progress) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if progress.completed.is_some() {
                if glass::secondary_button(ui, tr("close"), true).clicked() {
                    self.cancel();
                }
                return;
            }
            if glass::secondary_button(ui, tr("cancel"), !progress.cancelled).clicked() {
                self.cancel();
            }
            let control = tr(if progress.paused { "transfer_resume" } else { "transfer_pause" });
            let can_pause = !progress.cancelled && (progress.paused
                || (progress.running && progress.mode & PDM_ERRORSBLOCKING.0 as u32 == 0));
            if glass::secondary_button(ui, control, can_pause).clicked() {
                self.toggle_pause();
            }
        });
    }
}

fn path_row(ui: &mut egui::Ui, path: &Path, source: bool) {
    let full = path.to_string_lossy();
    let name = path.file_name().map_or_else(|| full.clone(), |part| part.to_string_lossy());
    let text = if source {
        trf("transfer_source", &[("folder", name.into_owned())])
    } else {
        trf("transfer_destination", &[("folder", name.into_owned())])
    };
    ui.add(egui::Label::new(text).truncate()).on_hover_text(full.as_ref());
}

pub fn viewport_id() -> ViewportId {
    ViewportId::from_hash_of("nfm-transfer")
}

pub fn is_cancellation(code: HRESULT) -> bool {
    matches!(code, COPYENGINE_E_CANCELLED | COPYENGINE_E_USER_CANCELLED)
        || code == HRESULT::from_win32(ERROR_CANCELLED.0)
}

pub fn shell_dialog(transfer: Arc<Transfer>) -> IOperationsProgressDialog {
    ShellDialog(transfer).into()
}

#[implement(IOperationsProgressDialog)]
struct ShellDialog(Arc<Transfer>);

impl IOperationsProgressDialog_Impl for ShellDialog_Impl {
    fn StartProgressDialog(&self, _: HWND, _: u32) -> Result<()> {
        self.0.progress.lock().unwrap().running = true;
        Ok(())
    }

    fn StopProgressDialog(&self) -> Result<()> { Ok(()) }

    fn SetOperation(&self, _: SPACTION) -> Result<()> { Ok(()) }

    fn SetMode(&self, mode: u32) -> Result<()> {
        self.0.progress.lock().unwrap().mode = mode;
        Ok(())
    }

    fn UpdateProgress(&self, done: u64, total: u64, bytes: u64, total_bytes: u64, items: u64, total_items: u64) -> Result<()> {
        let mut progress = self.0.progress.lock().unwrap();
        if bytes > 0 && progress.timer_start.is_none() {
            progress.timer_start = Some(Instant::now());
        }
        progress.points = (done, total);
        progress.bytes = (bytes, total_bytes);
        progress.items = (items, total_items);
        progress.running = true;
        drop(self.0.wait_while_paused(progress));
        Ok(())
    }

    fn UpdateLocations(&self, _: Option<&IShellItem>, _: Option<&IShellItem>, item: Option<&IShellItem>) -> Result<()> {
        if let Some(item) = item
            && let Ok(name) = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }
        {
            // Shell display names are allocated with the COM task allocator.
            let text = unsafe { name.to_string() };
            unsafe { CoTaskMemFree(Some(name.0.cast())) };
            if let Ok(text) = text {
                self.0.progress.lock().unwrap().item = text;
            }
        }
        Ok(())
    }

    fn ResetTimer(&self) -> Result<()> {
        let mut progress = self.0.progress.lock().unwrap();
        progress.timer_start = Some(Instant::now());
        progress.timer_pause = None;
        Ok(())
    }

    fn PauseTimer(&self) -> Result<()> {
        self.0.progress.lock().unwrap().pause_timer();
        Ok(())
    }

    fn ResumeTimer(&self) -> Result<()> {
        let mut progress = self.0.progress.lock().unwrap();
        if !progress.paused {
            progress.resume_timer();
        }
        Ok(())
    }

    fn GetMilliseconds(&self, elapsed: *mut u64, remaining: *mut u64) -> Result<()> {
        let progress = self.0.progress.lock().unwrap();
        // The COM caller provides writable storage for each non-null out parameter.
        unsafe {
            if let Some(elapsed) = elapsed.as_mut() {
                *elapsed = progress.elapsed().as_millis() as u64;
            }
            if let Some(remaining) = remaining.as_mut() {
                *remaining = progress.remaining().map_or(0, |seconds| seconds.saturating_mul(1000));
            }
        }
        Ok(())
    }

    fn GetOperationStatus(&self) -> Result<PDOPSTATUS> {
        let progress = self.0.wait_while_paused(self.0.progress.lock().unwrap());
        Ok(if progress.cancelled {
            PDOPS_CANCELLED
        } else {
            PDOPS_RUNNING
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_ops::{Job, Pending};
    use std::{fs, io::Write, thread};

    #[test]
    fn windows_copy_reports_progress_to_the_app() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.bin");
        let destination = root.path().join("destination");
        fs::create_dir(&destination).unwrap();
        let mut file = fs::File::create(&source).unwrap();
        let block = vec![0xAB; 1024 * 1024];
        for _ in 0..16 {
            file.write_all(&block).unwrap();
        }
        drop(file);

        let pending = Pending::start(0, Job::Transfer {
            paths: vec![source],
            folder: destination.clone(),
            cut: false,
            sequence: None,
        }).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let result = loop {
            if let Some(result) = pending.poll() {
                break result.unwrap();
            }
            assert!(Instant::now() < deadline, "Windows copy did not finish");
            thread::sleep(Duration::from_millis(10));
        };
        assert!(result);
        assert_eq!(fs::metadata(destination.join("source.bin")).unwrap().len(), 16 * 1024 * 1024);
        let progress = pending.transfer.as_ref().unwrap().progress.lock().unwrap();
        assert!(progress.points.1 > 0 || progress.bytes.1 > 0 || progress.items.1 > 0);
    }
}
