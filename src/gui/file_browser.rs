use eframe::egui;
use super::AmiPartEd;

pub fn show(ui: &mut egui::Ui, app: &mut AmiPartEd) {
    let fs_name = app.fs.as_ref().map(|f| f.name().to_string()).unwrap_or_default();
    let part_name = app
        .active_partition
        .and_then(|i| app.rdb.as_ref().map(|r| r.partitions[i].drive_name.clone()))
        .unwrap_or_default();

    ui.horizontal(|ui| {
        ui.heading(format!("{part_name} [{fs_name}]"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Import\u{2026}").clicked() {
                app.action_import_file();
            }
            if ui
                .add_enabled(app.selected_entry.is_some(), egui::Button::new("Export\u{2026}"))
                .clicked()
            {
                app.action_export_file();
            }
            if ui.button("New dir\u{2026}").clicked() {
                app.action_new_directory();
            }
        });
    });

    // Breadcrumb navigation
    ui.horizontal(|ui| {
        if ui.small_button("^").clicked() {
            app.navigate_up();
        }
        let breadcrumb: Vec<String> = app
            .dir_stack
            .iter()
            .map(|(_, name)| name.clone())
            .collect();
        ui.label(breadcrumb.join(" / "));
    });

    ui.separator();

    let entries = app.dir_entries.clone();

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("file_list")
            .num_columns(4)
            .striped(true)
            .min_col_width(120.0)
            .show(ui, |ui| {
                ui.strong("Name");
                ui.strong("Type");
                ui.strong("Size");
                ui.strong("Modified");
                ui.end_row();

                for (i, entry) in entries.iter().enumerate() {
                    let selected = app.selected_entry == Some(i);
                    let icon = if entry.is_dir { "\u{1F4C1}" } else { "\u{1F4C4}" };
                    let label = format!("{icon} {}", entry.name);

                    let response = ui.selectable_label(selected, &label);
                    if response.double_clicked() && entry.is_dir {
                        app.navigate_into(entry);
                        break;
                    } else if response.clicked() {
                        app.selected_entry = Some(i);
                    }

                    ui.label(if entry.is_dir { "Directory" } else { "File" });
                    if entry.is_dir {
                        ui.label("-");
                    } else {
                        ui.label(human_size(entry.size));
                    }
                    if let Some(t) = entry.modified {
                        if let Ok(dur) = t.duration_since(std::time::UNIX_EPOCH) {
                            let secs = dur.as_secs();
                            let days = secs / 86400;
                            // rough date since epoch
                            ui.label(format!("day {days}"));
                        } else {
                            ui.label("-");
                        }
                    } else {
                        ui.label("-");
                    }
                    ui.end_row();
                }
            });
    });

    if entries.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.label("(empty directory)");
        });
    }
}

fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}
