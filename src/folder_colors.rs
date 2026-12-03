use crate::i18n::{text as tr};
pub use crate::folder_art::paint;
use crate::{folder_previews::FolderPreview, glass, theme};
use eframe::egui::{self, Align, Color32, Id, Layout, RichText, Sense, Stroke, vec2};
use std::{collections::BTreeMap, fs, io, io::Write, path::{Path, PathBuf}};

const DEFAULT_TINT: [u8; 3] = [131, 132, 134];
const PRESET_SWATCHES: [[u8; 3]; 8] = [
    [76, 148, 224],
    [56, 178, 172],
    [72, 187, 120],
    [236, 174, 58],
    [235, 108, 92],
    [148, 108, 224],
    [224, 102, 162],
    [131, 132, 134],
];

#[derive(Clone, Default)]
pub struct FolderColors(BTreeMap<PathBuf, [u8; 3]>);

impl FolderColors {
    pub fn read(directory: &Path) -> io::Result<Self> {
        match fs::read(directory.join("folder-colors.json")) {
            Ok(data) => Ok(Self(serde_json::from_slice(&data)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn get(&self, path: &Path) -> Option<[u8; 3]> {
        self.0.get(path).copied()
    }

    pub fn set(&mut self, path: PathBuf, color: Option<[u8; 3]>) {
        if let Some(color) = color {
            self.0.insert(path, color);
        } else {
            self.0.remove(&path);
        }
    }

    pub fn after_rename(&self, from: &Path, to: &Path) -> Option<Self> {
        let changed: Vec<_> = self.0.iter().filter_map(|(path, color)| {
            let tail = path.strip_prefix(from).ok()?;
            let renamed = if tail.as_os_str().is_empty() { to.to_path_buf() } else { to.join(tail) };
            Some((path.clone(), renamed, *color))
        }).collect();
        if changed.is_empty() {
            return None;
        }
        let mut result = self.clone();
        for (old, new, color) in changed {
            result.set(old, None);
            result.set(new, Some(color));
        }
        Some(result)
    }

    pub fn save(&self, directory: &Path) -> io::Result<()> {
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(file.as_file_mut(), &self.0)?;
        file.write_all(b"\n")?;
        file.persist(directory.join("folder-colors.json")).map_err(|error| error.error)?;
        Ok(())
    }
}

pub struct ColorDialog {
    pub path: PathBuf,
    value: Color32,
    has_color: bool,
}

pub enum ColorAction {
    Pending,
    Cancel,
    Apply(Option<[u8; 3]>),
}

impl ColorDialog {
    pub fn new(path: PathBuf, color: Option<[u8; 3]>) -> Self {
        let [r, g, b] = color.unwrap_or(DEFAULT_TINT);
        Self { path, value: Color32::from_rgb(r, g, b), has_color: color.is_some() }
    }

    pub fn show(&mut self, ctx: &egui::Context, preview: Option<FolderPreview>) -> ColorAction {
        let dark = ctx.style().visuals.dark_mode;
        let (inner, should_close) = glass::modal(ctx, Id::new("folder-color-dialog"), 336.0, |ui| {
            ui.label(RichText::new(tr("folder_color")).size(16.0).strong());
            ui.add(egui::Label::new(RichText::new(super::folder_name(&self.path)).color(theme::muted(ui))).truncate());
            ui.add_space(8.0);

            let [r, g, b, _] = self.value.to_array();
            let custom = self.has_color || [r, g, b] != DEFAULT_TINT;
            let card_bg = if dark {
                Color32::from_white_alpha(12)
            } else {
                Color32::from_black_alpha(10)
            };
            egui::Frame::new()
                .fill(card_bg)
                .corner_radius(10)
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width((ui.available_width() - 4.0).max(1.0));
                    ui.horizontal(|ui| {
                        let (icon_rect, _) = ui.allocate_exact_size(vec2(84.0, 72.0), Sense::hover());
                        paint(ui.painter(), icon_rect.center(), 70.0, custom.then_some([r, g, b]), preview, 0.0);
                        ui.add_space(8.0);
                        ui.vertical(|ui| {
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                let (dot, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                                ui.painter().circle_filled(dot.center(), 6.5, Color32::from_rgb(r, g, b));
                                ui.painter().circle_stroke(
                                    dot.center(),
                                    6.5,
                                    Stroke::new(1.0_f32, if dark { Color32::from_white_alpha(55) } else { Color32::from_black_alpha(45) }),
                                );
                                let code = if custom {
                                    format!("#{r:02X}{g:02X}{b:02X}")
                                } else {
                                    tr("default").into()
                                };
                                ui.label(RichText::new(code).strong());
                            });
                            ui.label(
                                RichText::new(tr("preview_updates_live"))
                                    .size(12.0)
                                    .color(theme::muted(ui)),
                            );
                        });
                    });
                });

            ui.add_space(10.0);
            ui.label(RichText::new(tr("preset_colors")).size(12.0).color(theme::muted(ui)));
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                for [sr, sg, sb] in PRESET_SWATCHES {
                    let color = Color32::from_rgb(sr, sg, sb);
                    let (swatch_rect, response) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                    let selected = [r, g, b] == [sr, sg, sb];
                    let radius = if response.hovered() { 11.5 } else { 10.5 };
                    ui.painter().circle_filled(swatch_rect.center(), radius, color);
                    if selected {
                        let ring = if dark { Color32::WHITE } else { Color32::from_gray(35) };
                        ui.painter().circle_stroke(swatch_rect.center(), 12.8, Stroke::new(2.0_f32, ring));
                    } else if response.hovered() {
                        ui.painter().circle_stroke(
                            swatch_rect.center(),
                            12.5,
                            Stroke::new(1.2_f32, theme::gray(ui, 210, 80)),
                        );
                    }
                    if response.on_hover_text(format!("#{sr:02X}{sg:02X}{sb:02X}")).clicked() {
                        self.value = color;
                    }
                }
            });

            ui.add_space(8.0);
            ui.separator();
            ui.label(RichText::new(tr("custom_color")).size(12.0).color(theme::muted(ui)));
            egui::color_picker::color_picker_color32(ui, &mut self.value, egui::color_picker::Alpha::Opaque);
            ui.add_space(12.0);

            ui.horizontal(|ui| {
                let reset = glass::secondary_button(ui, tr("default_color"), self.has_color);
                let mut action = if reset.clicked() {
                    ColorAction::Apply(None)
                } else {
                    ColorAction::Pending
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if glass::primary_button(ui, tr("apply"), true).clicked() {
                        let [r, g, b, _] = self.value.to_array();
                        action = ColorAction::Apply(Some([r, g, b]));
                    } else if glass::secondary_button(ui, tr("cancel"), true).clicked() {
                        action = ColorAction::Cancel;
                    }
                });
                action
            }).inner
        });
        if should_close { ColorAction::Cancel } else { inner }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_colors_are_independent_and_survive_renaming_and_reopening() {
        let settings = tempfile::tempdir().unwrap();
        let parent = Path::new(r"C:\Projects\Before");
        let renamed = Path::new(r"C:\Projects\After");
        let sibling = Path::new(r"C:\Projects\Sibling");
        let mut colors = FolderColors::default();
        colors.set(parent.into(), Some([120, 80, 200]));
        colors.set(parent.join("Child"), Some([1, 2, 3]));
        colors.set(sibling.into(), Some([70, 80, 90]));
        colors = colors.after_rename(parent, renamed).unwrap();
        colors.save(settings.path()).unwrap();

        let restored = FolderColors::read(settings.path()).unwrap();
        assert_eq!(restored.get(parent), None);
        assert_eq!(restored.get(renamed), Some([120, 80, 200]));
        assert_eq!(restored.get(&renamed.join("Child")), Some([1, 2, 3]));
        assert_eq!(restored.get(sibling), Some([70, 80, 90]));
    }
}
