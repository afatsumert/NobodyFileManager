use crate::i18n::{text as tr, interpolate as trf};
use crate::{browser::SortField, chrome, glass, icons::{self, Icon}, theme};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Id,
    Layout, Margin, Pos2, RichText, Stroke, Ui, ViewportBuilder, ViewportClass, ViewportCommand,
    ViewportId, vec2,
};

pub const SETTINGS_WINDOW_SIZE: [f32; 2] = [440.0, 560.0];
const SETTINGS_WINDOW_MIN_SIZE: [f32; 2] = [360.0, 420.0];

// Ayrı Ayarlar penceresinin kalıcı viewport kimliğini döndürür.
pub fn settings_viewport_id() -> ViewportId {
    ViewportId::from_hash_of("nfm-settings-window")
}

// Ayrı Ayarlar penceresinin etkin dile uygun başlığını döndürür.
pub fn settings_window_title() -> String {
    format!("{} — NobodyFileManager", tr("settings"))
}
use std::{collections::BTreeMap, env, fs, io, io::Write, path::{Path, PathBuf}};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    List,
    Details,
    #[default]
    Grid,
}

impl View {
    const OPTIONS: [Self; 3] = [Self::List, Self::Details, Self::Grid];

    fn label(self) -> &'static str {
        match self {
            Self::List => tr("list"),
            Self::Details => tr("details"),
            Self::Grid => tr("icons"),
        }
    }

    pub fn read(path: Option<&Path>) -> Self {
        match path.and_then(|path| fs::read_to_string(path).ok()).as_deref().map(str::trim) {
            Some("grid") => Self::Grid,
            Some("details") => Self::Details,
            Some("list") => Self::List,
            _ => Self::default(),
        }
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, match self {
            Self::List => "list",
            Self::Details => "details",
            Self::Grid => "grid",
        })
    }

    fn icon(self) -> Icon {
        match self {
            Self::List => Icon::List,
            Self::Details => Icon::Details,
            Self::Grid => Icon::Grid,
        }
    }

    pub fn picker(&mut self, ui: &mut Ui) {
        icons::popup_button(ui, "quick-view", self.icon(), &trf("view", &[("0", format!("{}", self.label()))]), |ui| {
            ui.set_width(175.0);
            for option in Self::OPTIONS {
                let selected = if *self == option { "✓" } else { "" };
                if icons::menu_item(ui, option.icon(), option.label(), selected, true).clicked() {
                    *self = option;
                }
            }
        });
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FileFont {
    #[default]
    Default,
    SegoeUi,
    Arial,
    Consolas,
}

impl FileFont {
    const OPTIONS: [Self; 4] = [Self::Default, Self::SegoeUi, Self::Arial, Self::Consolas];

    fn label(self) -> &'static str {
        match self {
            Self::Default => tr("default"),
            Self::SegoeUi => "Segoe UI",
            Self::Arial => "Arial",
            Self::Consolas => "Consolas",
        }
    }

    fn file(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::SegoeUi => Some("segoeui.ttf"),
            Self::Arial => Some("arial.ttf"),
            Self::Consolas => Some("consola.ttf"),
        }
    }

    fn family(self) -> FontFamily {
        if let Some(file) = self.file() { FontFamily::Name(file.into()) } else { FontFamily::Proportional }
    }
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let directory = env::var_os("WINDIR").map(PathBuf::from).map(|path| path.join("Fonts"));
    for option in FileFont::OPTIONS {
        let Some(file) = option.file() else { continue };
        let mut family = fonts.families[&FontFamily::Proportional].clone();
        if let Some(bytes) = directory.as_ref().and_then(|path| fs::read(path.join(file)).ok()) {
            fonts.font_data.insert(file.into(), FontData::from_owned(bytes).into());
            family.insert(0, file.into());
        }
        fonts.families.insert(option.family(), family);
    }
    ctx.set_fonts(fonts);
}

const MIN_ICON: u16 = 16;
const MAX_ICON: u16 = 256;
pub const DEFAULT_ICON: u16 = 72;
const ZOOM_STEP: u16 = 8;
const LARGE_ZOOM_STEP: u16 = 16;
const MIN_TEXT: u8 = 11;
const MAX_TEXT: u8 = 21;
const MIN_CLIPBOARD_HISTORY: u8 = 5;
const MAX_CLIPBOARD_HISTORY: u8 = 100;
const DEFAULT_CLIPBOARD_HISTORY: u8 = 20;

// Ayrıntılı liste görünümünde kullanıcı tarafından açılıp kapatılabilen ve sıralanabilen sütunlar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DetailColumn {
    Name,
    Modified,
    Created,
    Type,
    Size,
}

impl DetailColumn {
    pub const ALL: [Self; 5] = [Self::Name, Self::Modified, Self::Created, Self::Type, Self::Size];
    pub const DEFAULT_ORDER: [Self; 4] = [Self::Name, Self::Modified, Self::Type, Self::Size];

    pub fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Modified => "modified",
            Self::Created => "created",
            Self::Type => "type",
            Self::Size => "size",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "name" => Some(Self::Name),
            "modified" => Some(Self::Modified),
            "created" => Some(Self::Created),
            "type" => Some(Self::Type),
            "size" => Some(Self::Size),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => tr("name"),
            Self::Modified => tr("date_modified"),
            Self::Created => tr("date_created"),
            Self::Type => tr("type"),
            Self::Size => tr("size"),
        }
    }

    pub fn sort_field(self) -> SortField {
        match self {
            Self::Name => SortField::Name,
            Self::Modified => SortField::Modified,
            Self::Created => SortField::Created,
            Self::Type => SortField::Type,
            Self::Size => SortField::Size,
        }
    }

    pub fn default_width(self) -> u16 {
        match self {
            Self::Name => 240,
            Self::Modified => 150,
            Self::Created => 150,
            Self::Type => 110,
            Self::Size => 90,
        }
    }

    pub fn min_width(self) -> u16 {
        match self {
            Self::Name => 120,
            Self::Modified => 90,
            Self::Created => 90,
            Self::Type => 70,
            Self::Size => 64,
        }
    }

    pub fn is_required(self) -> bool {
        self == Self::Name
    }
}

pub fn step_zoom(view: &mut View, icon_size: &mut u16, steps: i32) -> bool {
    let before = (*view, *icon_size);
    if steps > 0 {
        for _ in 0..steps {
            match *view {
                View::List => *view = View::Details,
                View::Details => {
                    *view = View::Grid;
                    *icon_size = MIN_ICON;
                }
                View::Grid => {
                    // Büyük boyutlarda kullanıcıya daha akıcı ölçekleme sunmak için adım 16 px'e çıkar.
                    let step = if *icon_size >= 96 { LARGE_ZOOM_STEP } else { ZOOM_STEP };
                    *icon_size = icon_size.saturating_add(step).min(MAX_ICON);
                }
            }
        }
    } else if steps < 0 {
        for _ in 0..steps.unsigned_abs() {
            match *view {
                View::Grid if *icon_size > MIN_ICON => {
                    let step = if *icon_size > 96 { LARGE_ZOOM_STEP } else { ZOOM_STEP };
                    *icon_size = icon_size.saturating_sub(step).max(MIN_ICON);
                }
                View::Grid => *view = View::Details,
                View::Details => *view = View::List,
                View::List => {}
            }
        }
    }
    before != (*view, *icon_size)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayOptions {
    pub language: crate::i18n::Language,
    pub dismissed_update: Option<String>,
    pub show_extensions: bool,
    pub show_hidden: bool,
    pub single_line_names: bool,
    pub icon_size: u16,
    pub sidebar_collapsed: bool,
    pub details_pane: bool,
    pub web_bookmarks_collapsed: bool,
    pub favorites_collapsed: bool,
    pub places_collapsed: bool,
    pub ftp_collapsed: bool,
    pub light_theme: bool,
    pub startup_path: String,
    pub detail_columns: Vec<DetailColumn>,
    pub detail_widths: BTreeMap<DetailColumn, u16>,
    pub clipboard_history_limit: u8,
    font: FileFont,
    text_size: u8,
}

impl Default for DisplayOptions {
    fn default() -> Self {
        Self {
            language: crate::i18n::Language::default(),
            dismissed_update: None,
            show_extensions: true, show_hidden: false, single_line_names: true,
            icon_size: DEFAULT_ICON, sidebar_collapsed: false,
            details_pane: false,
            web_bookmarks_collapsed: false, favorites_collapsed: false, places_collapsed: false, ftp_collapsed: false,
            light_theme: false, startup_path: String::new(),
            detail_columns: DetailColumn::DEFAULT_ORDER.to_vec(),
            detail_widths: BTreeMap::new(),
            clipboard_history_limit: DEFAULT_CLIPBOARD_HISTORY,
            font: FileFont::Default, text_size: 14,
        }
    }
}

impl DisplayOptions {
    pub fn startup_folder(&self) -> Option<PathBuf> {
        let trimmed = self.startup_path.trim().trim_matches('"');
        (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
    }

    pub fn column_width(&self, column: DetailColumn) -> f32 {
        f32::from(*self.detail_widths.get(&column).unwrap_or(&column.default_width()))
    }

    pub fn set_detail_width(&mut self, column: DetailColumn, width: f32) {
        let clamped = width.round().clamp(f32::from(column.min_width()), 640.0) as u16;
        self.detail_widths.insert(column, clamped);
    }

    pub fn toggle_detail_column(&mut self, column: DetailColumn) {
        if column.is_required() {
            return;
        }
        if let Some(index) = self.detail_columns.iter().position(|item| *item == column) {
            self.detail_columns.remove(index);
        } else {
            self.detail_columns.push(column);
        }
    }

    pub fn swap_detail_columns(&mut self, a: usize, b: usize) {
        if a < self.detail_columns.len() && b < self.detail_columns.len() && a != b {
            self.detail_columns.swap(a, b);
        }
    }

    pub fn reset_detail_columns(&mut self) {
        self.detail_columns = DetailColumn::DEFAULT_ORDER.to_vec();
        self.detail_widths.clear();
    }

    pub fn read(file: &Path) -> io::Result<Self> {
        let data = match fs::read(file) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let saved: serde_json::Value = serde_json::from_slice(&data)?;
        let defaults = Self::default();
        let bounded_u8 = |key: &str, minimum: u8, maximum: u8, fallback: u8| {
            saved[key].as_u64().map_or(fallback, |value| value.clamp(minimum.into(), maximum.into()) as u8)
        };
        let bounded_u16 = |key: &str, minimum: u16, maximum: u16, fallback: u16| {
            saved[key].as_u64().map_or(fallback, |value| value.clamp(minimum.into(), maximum.into()) as u16)
        };
        let mut detail_columns = Vec::new();
        if let Some(items) = saved["detail_columns"].as_array() {
            for item in items {
                if let Some(column) = item.as_str().and_then(DetailColumn::from_key)
                    && !detail_columns.contains(&column)
                {
                    detail_columns.push(column);
                }
            }
        }
        if detail_columns.is_empty() {
            detail_columns = defaults.detail_columns.clone();
        } else if !detail_columns.contains(&DetailColumn::Name) {
            detail_columns.insert(0, DetailColumn::Name);
        }
        let mut detail_widths = BTreeMap::new();
        if let Some(map) = saved["detail_widths"].as_object() {
            for (key, value) in map {
                if let (Some(column), Some(width)) = (DetailColumn::from_key(key), value.as_u64()) {
                    detail_widths.insert(
                        column,
                        width.clamp(u64::from(column.min_width()), 640) as u16,
                    );
                }
            }
        }
        Ok(Self {
            dismissed_update: saved["dismissed_update"].as_str().map(str::to_owned),
            language: saved["language"].as_str().map(crate::i18n::Language::from_code).unwrap_or_default(),
            show_extensions: saved["show_extensions"].as_bool().unwrap_or(defaults.show_extensions),
            show_hidden: saved["show_hidden"].as_bool().unwrap_or(defaults.show_hidden),
            single_line_names: saved["single_line_names"].as_bool().unwrap_or(defaults.single_line_names),
            icon_size: if saved["layout_version"].as_u64().is_none() && saved["icon_size"].as_u64() == Some(32) {
                DEFAULT_ICON
            } else {
                bounded_u16("icon_size", MIN_ICON, MAX_ICON, defaults.icon_size)
            },
            sidebar_collapsed: saved["sidebar_collapsed"].as_bool().unwrap_or(defaults.sidebar_collapsed),
            details_pane: saved["details_pane"].as_bool().unwrap_or(defaults.details_pane),
            web_bookmarks_collapsed: saved["web_bookmarks_collapsed"].as_bool().unwrap_or(defaults.web_bookmarks_collapsed),
            favorites_collapsed: saved["favorites_collapsed"].as_bool().unwrap_or(defaults.favorites_collapsed),
            places_collapsed: saved["places_collapsed"].as_bool().unwrap_or(defaults.places_collapsed),
            ftp_collapsed: saved["ftp_collapsed"].as_bool().unwrap_or(defaults.ftp_collapsed),
            light_theme: saved["light_theme"].as_bool().unwrap_or(defaults.light_theme),
            startup_path: saved["startup_path"].as_str().unwrap_or("").trim().to_owned(),
            detail_columns,
            detail_widths,
            clipboard_history_limit: bounded_u8(
                "clipboard_history_limit",
                MIN_CLIPBOARD_HISTORY,
                MAX_CLIPBOARD_HISTORY,
                defaults.clipboard_history_limit,
            ),
            font: FileFont::OPTIONS.into_iter()
                .find(|font| saved["font"].as_str() == font.file()).unwrap_or_default(),
            text_size: bounded_u8("text_size", MIN_TEXT, MAX_TEXT, defaults.text_size),
        })
    }

    pub fn save(&self, directory: &Path) -> io::Result<()> {
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        let columns: Vec<&'static str> = self.detail_columns.iter().map(|column| column.key()).collect();
        let widths: serde_json::Map<String, serde_json::Value> = self
            .detail_widths
            .iter()
            .map(|(column, width)| (column.key().to_owned(), serde_json::json!(width)))
            .collect();
        serde_json::to_writer_pretty(file.as_file_mut(), &serde_json::json!({
            "language": self.language.code(),
            "dismissed_update": self.dismissed_update,
            "show_extensions": self.show_extensions,
            "show_hidden": self.show_hidden,
            "single_line_names": self.single_line_names,
            "icon_size": self.icon_size,
            "layout_version": 1,
            "sidebar_collapsed": self.sidebar_collapsed,
            "details_pane": self.details_pane,
            "web_bookmarks_collapsed": self.web_bookmarks_collapsed,
            "favorites_collapsed": self.favorites_collapsed,
            "places_collapsed": self.places_collapsed,
            "ftp_collapsed": self.ftp_collapsed,
            "light_theme": self.light_theme,
            "startup_path": self.startup_path.trim(),
            "detail_columns": columns,
            "detail_widths": widths,
            "clipboard_history_limit": self.clipboard_history_limit,
            "font": self.font.file(),
            "text_size": self.text_size,
        }))?;
        file.write_all(b"\n")?;
        file.persist(directory.join("display.json")).map_err(|error| error.error)?;
        Ok(())
    }

    pub fn font(&self) -> FontId {
        FontId::new(f32::from(self.text_size), self.font.family())
    }

    // Ayarları ayrı bir işletim sistemi penceresinde (test ortamında gömülü pencerede) gösterir.
    pub fn show_window(
        &mut self,
        ctx: &egui::Context,
        open: &mut bool,
        initial_pos: Option<Pos2>,
        view: &mut View,
        current_folder: Option<&Path>,
    ) {
        if !*open {
            return;
        }
        let mut builder = ViewportBuilder::default()
            .with_title(settings_window_title())
            .with_inner_size(SETTINGS_WINDOW_SIZE)
            .with_min_inner_size(SETTINGS_WINDOW_MIN_SIZE)
            .with_resizable(true)
            .with_decorations(false)
            .with_icon(glass::application_icon());
        if let Some(pos) = initial_pos {
            builder = builder.with_position(pos);
        }

        ctx.show_viewport_immediate(settings_viewport_id(), builder, |ctx, class| {
            if class == ViewportClass::Embedded {
                // Çoklu pencere desteklemeyen ortamlarda (ör. başsız birim testleri) gömülü pencere kullanılır.
                let mut window_open = *open;
                egui::Window::new(tr("settings"))
                    .id(Id::new("display-settings-window"))
                    .open(&mut window_open)
                    .resizable(true)
                    .default_width(SETTINGS_WINDOW_SIZE[0])
                    .show(ctx, |ui| {
                        self.settings_contents(ui, view, current_folder);
                    });
                if !window_open {
                    *open = false;
                }
                return;
            }

            if ctx.input(|input| input.viewport().close_requested()) {
                *open = false;
                return;
            }
            if !ctx.wants_keyboard_input() && ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                *open = false;
                return;
            }

            let surfaces = theme::surfaces(self.light_theme);
            chrome::title_bar(ctx, tr("settings"), surfaces.window);
            egui::CentralPanel::default()
                .frame(Frame::new().fill(surfaces.window).inner_margin(Margin::same(18)))
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            self.settings_contents(ui, view, current_folder);
                        });
                });
            chrome::resize_border(ctx);
        });
    }

    // Ayarlar penceresinin bölümlendirilmiş içeriğini çizer.
    fn settings_contents(&mut self, ui: &mut Ui, view: &mut View, current_folder: Option<&Path>) {
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;

            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    theme::theme_toggle(ui, &mut self.light_theme);
                });
            });

            // Dil seçimi kartı
            settings_card(ui, |ui| {
                ui.label(RichText::new(tr("language")).size(12.0).color(theme::muted(ui)));
                ui.horizontal(|ui| {
                    let gap = ui.spacing().item_spacing.x;
                    let width = ((ui.available_width() - gap) / 2.0).max(1.0);
                    for (option, label) in [
                        (crate::i18n::Language::Turkish, "Türkçe"),
                        (crate::i18n::Language::English, "English"),
                    ] {
                        if glass::segment_button(ui, label, self.language == option, width).clicked() {
                            self.language = option;
                        }
                    }
                });
            });

            // Görünüm ve tipografi kartı
            settings_card(ui, |ui| {
                ui.label(RichText::new(tr("view_2")).size(12.0).color(theme::muted(ui)));
                ui.horizontal(|ui| {
                    let gap = ui.spacing().item_spacing.x;
                    let width = ((ui.available_width() - gap * 2.0) / 3.0).max(1.0);
                    for option in View::OPTIONS {
                        if glass::segment_button(ui, option.label(), *view == option, width).clicked() {
                            *view = option;
                        }
                    }
                });

                ui.add_space(2.0);
                ui.label(RichText::new(tr("font")).size(12.0).color(theme::muted(ui)));
                ui.horizontal(|ui| {
                    let gap = ui.spacing().item_spacing.x;
                    let width = ((ui.available_width() - gap * 3.0) / 4.0).max(1.0);
                    for option in FileFont::OPTIONS {
                        if glass::segment_button(ui, option.label(), self.font == option, width).clicked() {
                            self.font = option;
                        }
                    }
                });

                ui.add_space(4.0);
                egui::Grid::new("display-controls").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
                    ui.label(tr("icon_size"));
                    ui.add(egui::Slider::new(&mut self.icon_size, MIN_ICON..=MAX_ICON).suffix(" px"));
                    ui.end_row();
                    ui.label(tr("text_size"));
                    ui.add(egui::Slider::new(&mut self.text_size, MIN_TEXT..=MAX_TEXT).suffix(" pt"));
                    ui.end_row();
                    ui.label(tr("clipboard_history_limit"));
                    ui.add(egui::Slider::new(
                        &mut self.clipboard_history_limit,
                        MIN_CLIPBOARD_HISTORY..=MAX_CLIPBOARD_HISTORY,
                    ));
                    ui.end_row();
                });
            });

            // Dosya listesi tercihleri kartı
            settings_card(ui, |ui| {
                ui.checkbox(&mut self.single_line_names, tr("keep_file_names_on_one_line"));
                ui.checkbox(&mut self.show_extensions, tr("show_file_extensions"));
                ui.checkbox(&mut self.show_hidden, tr("show_hidden_files_and_folders"));
            });

            // Sistem entegrasyonu ve başlangıç klasörü kartı
            settings_card(ui, |ui| {
                folder_default_setting(ui);
                ui.separator();

                ui.label(RichText::new(tr("startup_folder")).size(12.0).color(theme::muted(ui)));
                ui.add(
                    egui::TextEdit::singleline(&mut self.startup_path)
                        .desired_width(ui.available_width())
                        .min_size(vec2(ui.available_width(), 28.0))
                        .hint_text(tr("default_home_folder")),
                );
                ui.horizontal(|ui| {
                    if icons::button(ui, Icon::Folder, tr("current_folder"), None, current_folder.is_some(), false).clicked()
                        && let Some(folder) = current_folder
                    {
                        self.startup_path = folder.display().to_string();
                    }
                    if icons::button(ui, Icon::Home, tr("default_home_folder"), None, !self.startup_path.trim().is_empty(), false).clicked() {
                        self.startup_path.clear();
                    }
                });
                if let Some(folder) = self.startup_folder()
                    && !folder.is_dir()
                {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        tr("folder_not_found_nfm_will_use_the_default_on_startup"),
                    );
                }
            });
        });
    }
}

// Ayarlar penceresindeki ilgili seçenek grupları için kart yüzeyi çizer.
fn settings_card(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let dark = ui.visuals().dark_mode;
    let fill = if dark { Color32::from_gray(54) } else { Color32::from_gray(248) };
    let border = if dark { Color32::from_gray(68) } else { Color32::from_gray(222) };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            content(ui);
        });
}

fn folder_default_setting(ui: &mut Ui) {
    let error_id = ui.id().with("folder-default-error");
    match crate::folder_default::enabled() {
        Ok(mut enabled) => {
            if ui.checkbox(&mut enabled, tr("default_folder_app"))
                .on_hover_text(tr("default_folder_app_hint")).changed()
            {
                let error = crate::folder_default::set_enabled(enabled).err().map(|error| error.to_string());
                ui.data_mut(|data| {
                    data.remove::<String>(error_id);
                    if let Some(error) = error {
                        data.insert_temp(error_id, error);
                    }
                });
            }
            if let Some(error) = ui.data(|data| data.get_temp::<String>(error_id)) {
                ui.colored_label(ui.visuals().error_fg_color,
                    trf("default_folder_app_error", &[("error", error)]));
            }
        }
        Err(error) => {
            ui.colored_label(ui.visuals().error_fg_color,
                trf("default_folder_app_error", &[("error", error.to_string())]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_settings_survive_reopening() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("display.json");
        assert_eq!(DisplayOptions::read(&file).unwrap(), DisplayOptions::default());
        let mut detail_widths = BTreeMap::new();
        detail_widths.insert(DetailColumn::Name, 310);
        detail_widths.insert(DetailColumn::Created, 175);
        let saved = DisplayOptions {
            language: crate::i18n::Language::English,
            dismissed_update: Some("v0.1.0".into()),
            show_extensions: false, show_hidden: true, single_line_names: false,
            icon_size: 224, sidebar_collapsed: true,
            details_pane: true,
            web_bookmarks_collapsed: true, favorites_collapsed: true, places_collapsed: true, ftp_collapsed: true,
            light_theme: true, startup_path: r"C:\Projeler".into(),
            detail_columns: vec![DetailColumn::Created, DetailColumn::Name, DetailColumn::Size],
            detail_widths,
            clipboard_history_limit: 35,
            font: FileFont::Consolas, text_size: 18,
        };
        saved.save(directory.path()).unwrap();
        let loaded = DisplayOptions::read(&file).unwrap();
        assert_eq!(loaded, saved);
        assert_eq!(loaded.startup_folder(), Some(PathBuf::from(r"C:\Projeler")));
        let view = directory.path().join("view.txt");
        View::Details.save(&view).unwrap();
        assert_eq!(View::read(Some(&view)), View::Details);
    }

    #[test]
    fn ctrl_wheel_zoom_transitions_between_list_details_and_grid_sizes() {
        let mut view = View::List;
        let mut icon = 72;

        // En küçük hal Liste'dir; daha fazla küçültme değişim yapmamalıdır.
        assert!(!step_zoom(&mut view, &mut icon, -1));
        assert_eq!((view, icon), (View::List, 72));

        // Büyütme sırası: Liste -> Ayrıntılı liste -> Simge (16) -> 24 -> ... -> 256.
        assert!(step_zoom(&mut view, &mut icon, 1));
        assert_eq!(view, View::Details);
        assert!(step_zoom(&mut view, &mut icon, 1));
        assert_eq!((view, icon), (View::Grid, MIN_ICON));
        assert!(step_zoom(&mut view, &mut icon, 1));
        assert_eq!((view, icon), (View::Grid, MIN_ICON + ZOOM_STEP));

        // 256 px üst sınırına kadar büyütme ve sabit kalma kontrolü.
        assert!(step_zoom(&mut view, &mut icon, 30));
        assert_eq!((view, icon), (View::Grid, MAX_ICON));
        assert!(!step_zoom(&mut view, &mut icon, 1));

        // Küçültme sırası: 256 -> 240 -> ... -> 16 -> Ayrıntılı liste -> Liste.
        assert!(step_zoom(&mut view, &mut icon, -1));
        assert_eq!((view, icon), (View::Grid, MAX_ICON - LARGE_ZOOM_STEP));
        assert!(step_zoom(&mut view, &mut icon, -20));
        assert_eq!(view, View::Details);
        assert!(step_zoom(&mut view, &mut icon, -1));
        assert_eq!(view, View::List);
    }

    #[test]
    fn detail_columns_can_be_toggled_reordered_and_never_drop_name() {
        let mut options = DisplayOptions::default();
        assert_eq!(options.detail_columns, DetailColumn::DEFAULT_ORDER);

        // Ad sütunu devre dışı bırakılamamalıdır.
        options.toggle_detail_column(DetailColumn::Name);
        assert!(options.detail_columns.contains(&DetailColumn::Name));

        // Oluşturulma tarihi eklenebilir ve sıra değiştirilebilir.
        options.toggle_detail_column(DetailColumn::Created);
        assert!(options.detail_columns.contains(&DetailColumn::Created));
        let last = options.detail_columns.len() - 1;
        options.swap_detail_columns(0, last);
        assert_eq!(options.detail_columns[0], DetailColumn::Created);
        assert_eq!(options.detail_columns[last], DetailColumn::Name);

        // Sıfırlama varsayılan sütun düzenini ve genişliklerini geri yüklemelidir.
        options.set_detail_width(DetailColumn::Name, 400.0);
        options.reset_detail_columns();
        assert_eq!(options.detail_columns, DetailColumn::DEFAULT_ORDER);
        assert!(options.detail_widths.is_empty());
    }

    fn text_position(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(shape) if shape.galley.text() == text => Some(shape.pos),
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_position(shape, text)),
            _ => None,
        }
    }

    #[test]
    fn language_switch_keeps_settings_window_open() {
        let ctx = egui::Context::default();
        let mut options = DisplayOptions::default();
        assert_eq!(options.language, crate::i18n::Language::Turkish);
        let mut view = View::Grid;
        let mut open = true;

        let mut run = |time, events| {
            ctx.run(egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 760.0))),
                events,
                ..Default::default()
            }, |ctx| {
                options.show_window(ctx, &mut open, None, &mut view, None);
            })
        };

        let _ = run(0.0, Vec::new());
        let initial = run(0.05, Vec::new());
        let english_pos = initial.shapes.iter()
            .find_map(|s| text_position(&s.shape, "English"))
            .expect("English dil düğmesi bulunamadı") + vec2(4.0, 4.0);

        let _ = run(0.1, vec![
            egui::Event::PointerMoved(english_pos),
            egui::Event::PointerButton {
                pos: english_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        let _ = run(0.15, vec![egui::Event::PointerButton {
            pos: english_pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);

        assert_eq!(options.language, crate::i18n::Language::English);
        assert!(open);
    }

    #[test]
    fn closed_settings_window_renders_nothing() {
        let ctx = egui::Context::default();
        let mut options = DisplayOptions::default();
        let mut view = View::Grid;
        let mut open = false;

        let output = ctx.run(egui::RawInput {
            time: Some(0.0),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 760.0))),
            ..Default::default()
        }, |ctx| {
            options.show_window(ctx, &mut open, None, &mut view, None);
        });

        assert!(!open);
        assert!(output.shapes.iter().all(|s| text_position(&s.shape, "English").is_none()));
    }
}
