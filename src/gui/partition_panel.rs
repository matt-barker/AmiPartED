use eframe::egui;
use crate::rdb::blocks::dos_type_name;
use super::AmiPartEd;

pub fn show(ui: &mut egui::Ui, app: &mut AmiPartEd) {
    let Some(rdb) = &app.rdb else { return };

    ui.heading("Partition details");
    ui.label("Select a partition from the left panel to mount it, or use the Partition menu to create one.");
    ui.separator();

    egui::Grid::new("rdb_info")
        .num_columns(2)
        .striped(true)
        .show(ui, |ui| {
            ui.label("Cylinders");
            ui.label(rdb.rdb.cylinders.to_string());
            ui.end_row();
            ui.label("Heads");
            ui.label(rdb.rdb.heads.to_string());
            ui.end_row();
            ui.label("Sectors/track");
            ui.label(rdb.rdb.sectors.to_string());
            ui.end_row();
            ui.label("Total size");
            let mb = rdb.rdb.total_sectors() * 512 / (1024 * 1024);
            ui.label(format!("{mb} MB"));
            ui.end_row();
            if !rdb.rdb.disk_product.is_empty() {
                ui.label("Product");
                ui.label(&rdb.rdb.disk_product);
                ui.end_row();
            }
        });

    ui.separator();
    ui.heading("Partition table");

    let cyl_blocks = rdb.cyl_blocks();
    let partitions = rdb.partitions.clone();

    egui::Grid::new("partition_table")
        .num_columns(6)
        .striped(true)
        .min_col_width(80.0)
        .show(ui, |ui| {
            ui.strong("Name");
            ui.strong("Type");
            ui.strong("Low cyl");
            ui.strong("High cyl");
            ui.strong("Size");
            ui.strong("Boot pri");
            ui.end_row();

            for part in &partitions {
                ui.label(&part.drive_name);
                ui.label(dos_type_name(part.dos_type));
                ui.label(part.low_cyl.to_string());
                ui.label(part.high_cyl.to_string());
                let mb = part.size_bytes(cyl_blocks) / (1024 * 1024);
                ui.label(format!("{mb} MB"));
                ui.label(part.boot_pri.to_string());
                ui.end_row();
            }
        });

    if partitions.is_empty() {
        ui.label("No partitions found. Use Partition → New partition to create one.");
    }
}
