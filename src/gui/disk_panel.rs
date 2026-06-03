use eframe::egui;
use crate::rdb::blocks::dos_type_name;
use super::AmiPartEd;

pub fn show(ui: &mut egui::Ui, app: &mut AmiPartEd) {
    ui.heading("Disk");

    if let Some(disk) = &app.disk {
        ui.label(disk.label());
        let mb = disk.sector_count() * 512 / (1024 * 1024);
        ui.label(format!("{mb} MB — {} sectors", disk.sector_count()));
        if !disk.is_writable() {
            ui.colored_label(egui::Color32::YELLOW, "Read-only");
        }
    } else {
        ui.label("No disk loaded");
    }

    ui.separator();

    // Physical drive picker
    if !app.physical_drives.is_empty() {
        ui.collapsing("Physical drives", |ui| {
            let drives = app.physical_drives.clone();
            for drive in &drives {
                ui.horizontal(|ui| {
                    ui.label(&drive.label);
                    if ui.small_button("Open RO").clicked() {
                        app.action_open_physical(drive, false);
                    }
                    if ui.small_button("Open RW").clicked() {
                        app.action_open_physical(drive, true);
                    }
                });
            }
        });
        ui.separator();
    }

    if app.rdb.is_none() {
        return;
    }

    let rdb = app.rdb.as_ref().unwrap();
    let cyl_blocks = rdb.cyl_blocks();

    ui.heading("Partitions");
    ui.label(format!(
        "Geometry: {} cyl × {} heads × {} spt",
        rdb.rdb.cylinders, rdb.rdb.heads, rdb.rdb.sectors
    ));

    let partitions: Vec<_> = rdb.partitions.clone();
    for (i, part) in partitions.iter().enumerate() {
        let selected = app.active_partition == Some(i);
        let label = format!(
            "{}: {} ({}) {:?}..{:?} cyl",
            i,
            part.drive_name,
            dos_type_name(part.dos_type),
            part.low_cyl,
            part.high_cyl,
        );
        if ui.selectable_label(selected, &label).clicked() {
            if selected {
                app.active_partition = None;
                app.fs = None;
                app.dir_stack.clear();
                app.dir_entries.clear();
            } else {
                app.active_partition = Some(i);
                app.action_mount_partition(i);
            }
        }
    }

    ui.separator();
    if ui.button("+ New partition").clicked() {
        app.show_new_partition_dialog = true;
    }
    if let Some(idx) = app.active_partition {
        if ui.button("Resize selected").clicked() {
            if let Some(rdb) = &app.rdb {
                app.resize_high_cyl = rdb.partitions[idx].high_cyl.to_string();
            }
            app.show_resize_dialog = true;
        }
        if ui.button("Delete selected").clicked() {
            app.action_delete_partition();
        }
    }

    ui.separator();
    if app.rdb.is_some() {
        if ui.button("Save RDB to disk").clicked() {
            app.action_save_rdb();
        }
    }
}
