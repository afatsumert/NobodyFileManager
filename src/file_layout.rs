use crate::i18n::{text as tr, interpolate as trf};
use crate::{
    theme,
    browser::{Entry, Sort},
    display::{DetailColumn, DisplayOptions, View},
    file_art,
    folder_colors::{self, FolderColors},
    folder_previews::{FileKind, FolderPreviews},
    glass,
    image_previews::ImagePreviews,
};
use chrono::{DateTime, Local};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Id, Order, Painter, Pos2, Rect, Response, Sense,
    Stroke, StrokeKind, Ui, pos2, text::LayoutJob, vec2,
};

pub struct FileLayout {
    view: View,
    pub columns: usize,
    pub cell_width: f32,
    pub height: f32,
    pub font: FontId,
    icon: f32,
    line_height: f32,
    name_rows: usize,
    detail_columns: Option<Vec<(DetailColumn, f32)>>,
    show_hidden: bool,
}

pub struct FileVisuals<'a> {
    pub colors: &'a FolderColors,
    pub previews: &'a mut FolderPreviews,
    pub images: &'a mut ImagePreviews,
}

impl FileLayout {
    pub fn new(ui: &Ui, view: View, display: &DisplayOptions) -> Self {
        let font = display.font();
        let line_height = ui.fonts(|fonts| fonts.row_height(&font)).ceil();
        let name_rows = if display.single_line_names { 1 } else { 2 };
        let name_height = line_height * name_rows as f32;
        let width = (ui.available_width() - 14.0).max(1.0);
        let space = ui.spacing().item_spacing.x;
        let grid = view == View::Grid;
        let icon = if grid { f32::from(display.icon_size) }
            else { (f32::from(display.icon_size) * 0.30).round().clamp(15.0, 30.0) };
        let minimum_cell = (icon + 50.0).max(font.size * 8.5).max(114.0);
        let columns = if grid { ((width + space) / (minimum_cell + space)).max(1.0) as usize } else { 1 };
        let cell_width = (width - space * (columns - 1) as f32) / columns as f32;
        let height = if grid { icon + name_height + 39.0 }
            else { (icon + 10.0).max(name_height + 12.0) };
        let detail_columns = (view == View::Details).then(|| {
            let columns = if display.detail_columns.is_empty() {
                DetailColumn::DEFAULT_ORDER.to_vec()
            } else {
                display.detail_columns.clone()
            };
            // Kullanıcı Ad sütunu için özel genişlik belirlemediyse kalan genişliği Ad sütununa ver.
            let mut fixed_other = 0.0_f32;
            for column in &columns {
                if *column != DetailColumn::Name || display.detail_widths.contains_key(column) {
                    fixed_other += display.column_width(*column);
                }
            }
            columns
                .into_iter()
                .map(|column| {
                    let col_width = if column == DetailColumn::Name && !display.detail_widths.contains_key(&column) {
                        (width - fixed_other).max(f32::from(column.min_width()))
                    } else {
                        display.column_width(column)
                    };
                    (column, col_width)
                })
                .collect()
        });
        Self {
            view, columns, cell_width, height, font, icon, line_height, name_rows, detail_columns,
            show_hidden: display.show_hidden,
        }
    }

    fn name_column_bounds(&self, area: Rect) -> (f32, f32) {
        let Some(columns) = &self.detail_columns else {
            return (area.left(), area.width());
        };
        let mut left = area.left();
        for &(column, width) in columns {
            if column == DetailColumn::Name {
                return (left, width);
            }
            left += width;
        }
        (area.left(), area.width())
    }

    fn name_region(&self, area: Rect) -> Rect {
        if self.view == View::Grid {
            let top = area.top() + self.icon + 13.0;
            Rect::from_min_max(pos2(area.left() + 7.0, top), pos2(area.right() - 7.0, area.bottom() - 4.0))
        } else {
            let (col_left, col_width) = self.name_column_bounds(area);
            let left = col_left + self.icon + 14.0;
            let right = col_left + col_width - 8.0;
            Rect::from_min_max(pos2(left, area.top()), pos2(right.max(left + 1.0), area.bottom()))
        }
    }

    pub fn rename_rect(&self, area: Rect) -> Rect {
        let name = self.name_region(area);
        let height = (self.line_height + 9.0).min(name.height());
        let top = if self.view == View::Grid { name.top() } else { name.center().y - height / 2.0 };
        Rect::from_min_size(pos2(name.left(), top), vec2(name.width(), height))
    }

    pub fn header(
        &self,
        ui: &mut Ui,
        sort: Sort,
        display: &mut DisplayOptions,
        dragging_column: &mut Option<usize>,
    ) -> Option<Sort> {
        let columns = self.detail_columns.as_ref()?;
        let (row, _) = ui.allocate_exact_size(vec2(self.cell_width, self.line_height + 11.0), Sense::hover());
        ui.painter().rect_filled(row, 6, ui.visuals().panel_fill);

        let menu_id = ui.id().with("detail-columns-menu");
        let mut opened_now = false;
        let mut action = None;
        let mut sections = Vec::with_capacity(columns.len());
        let mut left = row.left();

        if !ui.input(|input| input.pointer.primary_down()) {
            *dragging_column = None;
        }

        for (index, &(column, width)) in columns.iter().enumerate() {
            let section = Rect::from_min_size(pos2(left, row.top()), vec2(width, row.height()));
            sections.push((index, column, section));
            let section_clip = section.intersect(row);
            let response = ui.interact(
                section,
                ui.id().with(("file-column", column.key())),
                Sense::click_and_drag(),
            );

            // Sütun sağ kenarındaki 6 px tutamaç ile genişlik ayarı.
            let divider_rect = Rect::from_min_size(pos2(section.right() - 3.0, row.top()), vec2(6.0, row.height()));
            let divider = ui
                .interact(
                    divider_rect,
                    ui.id().with(("file-col-resize", column.key())),
                    Sense::drag(),
                )
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            if divider.dragged() {
                *dragging_column = None;
                display.set_detail_width(column, width + divider.drag_delta().x);
            }

            if *dragging_column == Some(index) {
                ui.painter().with_clip_rect(row).rect_filled(section, 4, theme::gray(ui, 68, 212));
            } else if response.hovered() {
                ui.painter().with_clip_rect(row).rect_filled(section, 3, ui.visuals().widgets.hovered.bg_fill);
            }

            let line_color = if divider.hovered() || divider.dragged() {
                ui.visuals().selection.stroke.color
            } else {
                theme::gray(ui, 64, 212)
            };
            ui.painter().with_clip_rect(row).line_segment(
                [pos2(section.right() - 0.5, row.top() + 5.0), pos2(section.right() - 0.5, row.bottom() - 5.0)],
                Stroke::new(1.0_f32, line_color),
            );

            let title = column.label();
            let field = column.sort_field();
            let caption = if field == sort.field {
                format!("{title} {}", if sort.descending { "↓" } else { "↑" })
            } else {
                title.to_owned()
            };
            let align = if column == DetailColumn::Size { Align::Max } else { Align::Min };
            let clipped_painter = ui.painter().with_clip_rect(section_clip);
            self.draw_text(ui, &clipped_painter, section.shrink2(vec2(8.0, 0.0)), &caption, theme::muted(ui), 1, align, false);

            if response.drag_started_by(egui::PointerButton::Primary) && !divider.dragged() {
                *dragging_column = Some(index);
            }
            if response.secondary_clicked()
                && let Some(pos) = response.interact_pointer_pos()
            {
                let global = ui.ctx().layer_transform_to_global(response.layer_id).map_or(pos, |map| map * pos);
                ui.data_mut(|data| data.insert_temp(menu_id, global));
                ui.memory_mut(|memory| memory.open_popup(menu_id));
                opened_now = true;
            }
            if response.on_hover_text(title).clicked() {
                action = Some(Sort { field, descending: field == sort.field && !sort.descending });
            }
            left += width;
        }

        // Başlık sürüklenirken imlecin geçtiği komşu sütunla yer değiştirilir.
        if let Some(active_idx) = *dragging_column
            && let Some(pointer_pos) = ui.input(|input| input.pointer.interact_pos())
        {
            for &(target_idx, _, target_rect) in &sections {
                if (target_idx < active_idx && pointer_pos.x < target_rect.center().x)
                    || (target_idx > active_idx && pointer_pos.x > target_rect.center().x)
                {
                    display.swap_detail_columns(active_idx, target_idx);
                    *dragging_column = Some(target_idx);
                    break;
                }
            }
        }

        // Başlık çubuğuna sağ tıklandığında açılan cam görünümlü sütun seçme menüsü.
        if ui.memory(|memory| memory.is_popup_open(menu_id)) {
            let pos = ui.data(|data| data.get_temp::<Pos2>(menu_id)).unwrap_or(row.left_bottom());
            let mut close_menu = false;
            let area_response = egui::Area::new(menu_id)
                .kind(egui::UiKind::Menu)
                .order(Order::Foreground)
                .fixed_pos(pos)
                .show(ui.ctx(), |ui| {
                    ui.set_style(ui.ctx().style());
                    glass::menu(ui, |ui| {
                        ui.set_min_width(195.0);
                        ui.label(egui::RichText::new(tr("visible_columns")).size(12.0).color(theme::muted(ui)));
                        ui.add_space(2.0);
                        for column in DetailColumn::ALL {
                            let active = display.detail_columns.contains(&column);
                            let mark = if active { "✓  " } else { "    " };
                            let label = format!("{mark}{}", column.label());
                            let response = ui.add_enabled(
                                !column.is_required(),
                                egui::Button::new(label).frame(false),
                            );
                            if response.clicked() {
                                display.toggle_detail_column(column);
                            }
                        }
                        ui.separator();
                        if ui.add(egui::Button::new(tr("default_columns")).frame(false)).clicked() {
                            display.reset_detail_columns();
                            close_menu = true;
                        }
                    });
                })
                .response;
            let clicked_outside = !opened_now
                && ui.input(|input| {
                    input.key_pressed(egui::Key::Escape)
                        || (input.pointer.any_pressed()
                            && input.pointer.interact_pos().is_some_and(|p| !area_response.rect.contains(p)))
                });
            if close_menu || clicked_outside {
                ui.memory_mut(|memory| memory.close_popup());
            }
        }

        action
    }

    pub fn item_rect(&self, visible_index: usize, left: f32, spacing: eframe::egui::Vec2) -> Rect {
        let row = visible_index / self.columns;
        let col = visible_index % self.columns;
        let x = left + col as f32 * (self.cell_width + spacing.x);
        let y = row as f32 * (self.height + spacing.y);
        Rect::from_min_size(pos2(x, y), vec2(self.cell_width, self.height))
    }

    pub fn item(
        &self, ui: &mut Ui, entry: &Entry, name: Option<&str>, visuals: &mut FileVisuals<'_>,
        selected: bool,
    ) -> (Response, Rect) {
        let (area, response) = ui.allocate_exact_size(vec2(self.cell_width, self.height), Sense::click_and_drag());
        let mut label = Rect::NOTHING;
        let mut folder_summary = None;
        let mut clipped_name = false;
        if ui.is_rect_visible(area) {
            let grid = self.view == View::Grid;
            let palette = ui.visuals();
            let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
            if selected && !grid {
                painter.rect_filled(area, 4, palette.selection.bg_fill);
            }
            if grid && (selected || response.hovered()) {
                let tile = area.shrink2(vec2(6.0, 2.0));
                let fill = if selected { theme::gray(ui, 62, 222) } else { theme::gray(ui, 49, 239) };
                painter.rect_filled(tile, 11, fill);
                painter.rect_stroke(tile, 11, Stroke::new(1.0_f32, theme::gray(ui, 54, 218)), StrokeKind::Inside);
            }

            let (name_left, name_width) = if grid {
                (area.left(), area.width())
            } else {
                self.name_column_bounds(area)
            };
            let name_painter = if grid {
                painter.clone()
            } else {
                let name_clip = Rect::from_min_size(pos2(name_left, area.top()), vec2(name_width, area.height()))
                    .intersect(painter.clip_rect());
                painter.with_clip_rect(name_clip)
            };

            let center = if grid { pos2(area.center().x, area.top() + self.icon * 0.5 + 8.0) }
                else { pos2(name_left + self.icon * 0.5 + 7.0, area.center().y) };
            if entry.is_dir {
                let preview = visuals.previews.get(&entry.path, self.show_hidden);
                folder_summary = preview.map(|preview| preview.summary());
                let lift = ui.ctx().animate_bool_with_time(
                    Id::new(("folder-hover", &entry.path, ui.layer_id())), response.hovered(), 0.18,
                );
                folder_colors::paint(
                    &name_painter, center, self.icon, visuals.colors.get(&entry.path), preview, lift,
                );
            } else {
                let kind = FileKind::for_path(&entry.path);
                let preview = if kind == FileKind::Image { visuals.images.get(entry) } else { None };
                file_art::paint(&name_painter, center, self.icon, kind, preview);
            }

            if let Some(name) = name {
                let (bounds, elided) = self.draw_text(ui, &name_painter, self.name_region(area), name,
                    palette.text_color(), self.name_rows, if grid { Align::Center } else { Align::Min }, grid);
                label = bounds.expand(2.0).intersect(area);
                clipped_name = elided;
            }
            if grid && name.is_some() && let Some(summary) = &folder_summary {
                let name_bottom = label.bottom().max(self.name_region(area).top() + self.line_height);
                let center = pos2(area.center().x, name_bottom + 2.0);
                painter.text(center, Align2::CENTER_TOP, summary,
                    FontId::proportional(self.font.size.clamp(11.0, 13.0) - 1.0), theme::muted(ui));
            }
            if let Some(columns) = &self.detail_columns {
                self.draw_details(ui, &painter, area, columns, entry);
            }
        }
        let response = match (name, folder_summary) {
            (Some(name), Some(summary)) => response.on_hover_text(format!("{name}\n{summary}")),
            (Some(name), None) if clipped_name => response.on_hover_text(name),
            _ => response,
        };
        (response, label)
    }

    fn draw_details(&self, ui: &Ui, painter: &Painter, row: Rect, columns: &[(DetailColumn, f32)], entry: &Entry) {
        let mut left = row.left();
        for &(column, width) in columns {
            let rect = Rect::from_min_size(pos2(left, row.top()), vec2(width, row.height())).shrink2(vec2(8.0, 0.0));
            match column {
                DetailColumn::Name => {}
                DetailColumn::Modified => {
                    let text = entry
                        .modified
                        .map(|value| DateTime::<Local>::from(value).format(if crate::i18n::uses_english() { "%Y-%m-%d %H:%M" } else { "%d.%m.%Y %H:%M" }).to_string());
                    self.draw_text(ui, painter, rect, text.as_deref().unwrap_or(""), theme::muted(ui), 1, Align::Min, false);
                }
                DetailColumn::Created => {
                    let text = entry
                        .created
                        .map(|value| DateTime::<Local>::from(value).format(if crate::i18n::uses_english() { "%Y-%m-%d %H:%M" } else { "%d.%m.%Y %H:%M" }).to_string());
                    self.draw_text(ui, painter, rect, text.as_deref().unwrap_or(""), theme::muted(ui), 1, Align::Min, false);
                }
                DetailColumn::Type => {
                    let kind = if entry.is_dir {
                        tr("folder").into()
                    } else {
                        entry.path.extension().map_or_else(|| tr("file").into(), |extension| {
                            trf("file_2", &[("0", format!("{}", extension.to_string_lossy().to_uppercase()))])
                        })
                    };
                    self.draw_text(ui, painter, rect, &kind, theme::muted(ui), 1, Align::Min, false);
                }
                DetailColumn::Size => {
                    let text = entry.size.map(format_size);
                    self.draw_text(ui, painter, rect, text.as_deref().unwrap_or(""), theme::muted(ui), 1, Align::Max, false);
                }
            }
            left += width;
        }
    }

    fn draw_text(
        &self, ui: &Ui, painter: &Painter, rect: Rect, text: &str, color: Color32, rows: usize,
        align: Align, top: bool,
    ) -> (Rect, bool) {
        let mut job = LayoutJob::simple(text.to_owned(), self.font.clone(), color, rect.width().max(1.0));
        job.halign = align;
        job.wrap.max_rows = rows;
        job.wrap.break_anywhere = true;
        let galley = ui.fonts(|fonts| fonts.layout_job(job));
        let origin = pos2(align.to_factor() * rect.width() + rect.left(),
            if top { rect.top() } else { rect.center().y - galley.size().y / 2.0 });
        let bounds = galley.rect.translate(origin.to_vec2()).intersect(rect);
        let elided = galley.elided;
        painter.with_clip_rect(rect.intersect(painter.clip_rect())).galley(origin, galley, color);
        (bounds, elided)
    }
}

pub(crate) fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    for unit in ["KB", "MB", "GB", "TB", "PB"] {
        if value < 1024.0 || unit == "PB" {
            let size = format!("{value:.1} {unit}");
            return if crate::i18n::uses_english() { size } else { size.replace('.', ",") };
        }
        value /= 1024.0;
    }
    unreachable!()
}
