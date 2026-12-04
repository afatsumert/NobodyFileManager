use crate::{glass, i18n::{text as tr, interpolate as trf}, icons::{self, Icon}};
use eframe::egui::{self, Context, Id};
use serde::{Deserialize, Serialize};
use std::{fs, io::{self, Write}, path::Path};

pub(crate) const DIMENSIONS: std::ops::RangeInclusive<u16> = 100..=4096;
const PIXEL_RATIO: std::ops::RangeInclusive<f32> = 1.0..=5.0;
const FILE: &str = "web-devices.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Device {
    pub id: u64,
    pub name: String,
    pub width: u16,
    pub height: u16,
    pub dpr: f32,
    pub mobile: bool,
}

impl Device {
    pub fn label(&self) -> &str {
        if self.id == 5 && self.name == "Laptop" { tr("responsive_laptop") } else { &self.name }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Catalog {
    next_id: u64,
    devices: Vec<Device>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            next_id: 6,
            devices: [
                (1, "iPhone 15", 393, 852, 3.0, true),
                (2, "Pixel 7", 412, 915, 2.625, true),
                (3, "Galaxy S22", 360, 780, 3.0, true),
                (4, "iPad Air", 820, 1180, 2.0, true),
                (5, "Laptop", 1440, 900, 1.0, false),
            ].into_iter().map(|(id, name, width, height, dpr, mobile)| {
                Device { id, name: name.into(), width, height, dpr, mobile }
            }).collect(),
        }
    }
}

pub(crate) fn defaults() -> Vec<Device> { Catalog::default().devices }

impl Catalog {
    fn validate(&mut self) -> io::Result<()> {
        let mut ids = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        for device in &mut self.devices {
            device.name = device.name.trim().to_owned();
            if device.name.is_empty() || !names.insert(device.name.to_lowercase()) {
                return Err(io::Error::other(tr("responsive_device_unique_name")));
            }
            if !ids.insert(device.id) || !DIMENSIONS.contains(&device.width)
                || !DIMENSIONS.contains(&device.height) || !PIXEL_RATIO.contains(&device.dpr)
            {
                return Err(io::Error::other(tr("responsive_device_invalid")));
            }
        }
        self.next_id = self.next_id.max(self.devices.iter().map(|device| device.id).max().unwrap_or(5).saturating_add(1));
        Ok(())
    }

    fn read(directory: &Path) -> io::Result<Self> {
        match fs::read(directory.join(FILE)) {
            Ok(bytes) => {
                let mut catalog: Self = serde_json::from_slice(&bytes)?;
                catalog.validate()?;
                Ok(catalog)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn save(&mut self, directory: &Path) -> io::Result<()> {
        self.validate()?;
        fs::create_dir_all(directory)?;
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(&mut temporary, self)?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        temporary.persist(directory.join(FILE)).map_err(|error| error.error)?;
        Ok(())
    }
}

fn catalog_key() -> Id { Id::new("web-device-catalog") }
fn manager_key() -> Id { Id::new("web-device-manager") }

fn catalog(ctx: &Context) -> Catalog {
    ctx.data_mut(|data| data.get_temp_mut_or_default::<Catalog>(catalog_key()).clone())
}

pub(crate) fn load(ctx: &Context, directory: &Path) -> io::Result<()> {
    let loaded = Catalog::read(directory)?;
    ctx.data_mut(|data| data.insert_temp(catalog_key(), loaded));
    Ok(())
}

pub(crate) fn profiles(ctx: &Context) -> Vec<Device> { catalog(ctx).devices }

#[derive(Clone)]
struct Manager {
    draft: Catalog,
    selected: Option<u64>,
    error: Option<String>,
}

pub(crate) fn open(ctx: &Context, selected: Option<u64>) {
    let draft = catalog(ctx);
    let selected = selected.or_else(|| draft.devices.first().map(|device| device.id));
    ctx.data_mut(|data| data.insert_temp(manager_key(), Manager { draft, selected, error: None }));
}

pub(crate) fn is_open(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<Manager>(manager_key()).is_some())
}

pub(crate) fn show(ctx: &Context, directory: Option<&Path>) {
    let Some(mut manager) = ctx.data(|data| data.get_temp::<Manager>(manager_key())) else { return };
    let ((save, cancel), close) = glass::modal(ctx, manager_key(), 525.0, |ui| {
        ui.heading(tr("responsive_manage_devices"));
        ui.columns(2, |columns| {
            let list = &mut columns[0];
            list.horizontal(|ui| {
                if icons::button(ui, Icon::Add, tr("responsive_add_device"), None, true, false).clicked() {
                    let id = manager.draft.next_id;
                    manager.draft.next_id = id.saturating_add(1);
                    manager.draft.devices.push(Device {
                        id, name: trf("responsive_new_device", &[("id", id.to_string())]),
                        width: 390, height: 844, dpr: 1.0, mobile: true,
                    });
                    manager.selected = Some(id);
                }
                if icons::button(ui, Icon::Delete, tr("responsive_remove_device"), None, manager.selected.is_some(), false).clicked()
                    && let Some(id) = manager.selected
                {
                    manager.draft.devices.retain(|device| device.id != id);
                    manager.selected = manager.draft.devices.first().map(|device| device.id);
                }
                if icons::button(ui, Icon::Refresh, tr("responsive_restore_devices"), None, true, false).clicked() {
                    let mut restored = defaults();
                    manager.draft.devices.retain(|device| {
                        !restored.iter().any(|default| default.id == device.id)
                    });
                    restored.append(&mut manager.draft.devices);
                    manager.draft.devices = restored;
                    manager.selected = Some(1);
                }
            });
            egui::ScrollArea::vertical().max_height(190.0).show(list, |ui| {
                for device in &manager.draft.devices {
                    ui.selectable_value(&mut manager.selected, Some(device.id), device.label());
                }
            });
            let editor = &mut columns[1];
            if let Some(device) = manager.draft.devices.iter_mut().find(|device| Some(device.id) == manager.selected) {
                editor.label(tr("responsive_device_name"));
                editor.text_edit_singleline(&mut device.name);
                egui::Grid::new("responsive-device-properties").num_columns(2).show(editor, |ui| {
                    ui.label(tr("responsive_width"));
                    ui.add(egui::DragValue::new(&mut device.width).range(DIMENSIONS).suffix(" px"));
                    ui.end_row();
                    ui.label(tr("responsive_height"));
                    ui.add(egui::DragValue::new(&mut device.height).range(DIMENSIONS).suffix(" px"));
                    ui.end_row();
                    ui.label("DPR");
                    ui.add(egui::DragValue::new(&mut device.dpr).range(PIXEL_RATIO).speed(0.125));
                    ui.end_row();
                });
                editor.checkbox(&mut device.mobile, tr("responsive_mobile_touch"));
            }
        });
        if let Some(error) = &manager.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.separator();
        ui.horizontal(|ui| {
            (ui.button(tr("save")).clicked(), ui.button(tr("cancel")).clicked())
        }).inner
    });

    if close || cancel {
        ctx.data_mut(|data| data.remove::<Manager>(manager_key()));
    } else if save {
        let result = directory.ok_or_else(|| io::Error::other(tr("the_settings_folder_was_not_found")))
            .and_then(|directory| manager.draft.save(directory));
        match result {
            Ok(()) => ctx.data_mut(|data| {
                data.insert_temp(catalog_key(), manager.draft);
                data.remove::<Manager>(manager_key());
            }),
            Err(error) => {
                manager.error = Some(error.to_string());
                ctx.data_mut(|data| data.insert_temp(manager_key(), manager));
            }
        }
    } else {
        ctx.data_mut(|data| data.insert_temp(manager_key(), manager));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_edited_and_added_devices_and_preserves_deletions() {
        let directory = tempfile::tempdir().unwrap();
        let mut catalog = Catalog::read(directory.path()).unwrap();
        catalog.devices[0].width = 414;
        catalog.devices.remove(1);
        catalog.devices.push(Device {
            id: 6, name: "Custom test".into(), width: 1024, height: 680, dpr: 1.5, mobile: false,
        });
        catalog.save(directory.path()).unwrap();
        catalog.devices.last_mut().unwrap().height = 720;
        catalog.save(directory.path()).unwrap();
        let persisted = Catalog::read(directory.path()).unwrap();
        assert_eq!(persisted.devices[0].width, 414);
        assert!(!persisted.devices.iter().any(|device| device.id == 2));
        assert_eq!(persisted.devices.last().unwrap().name, "Custom test");
        assert_eq!(persisted.devices.last().unwrap().height, 720);
        assert_eq!(persisted.next_id, 7);
    }
}
