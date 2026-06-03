use eframe::egui;
use super::AmiPartEd;

pub fn new_partition(ctx: &egui::Context, app: &mut AmiPartEd) {
    let mut open = app.show_new_partition_dialog;
    egui::Window::new("New Partition")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            egui::Grid::new("new_part_grid").num_columns(2).show(ui, |ui| {
                ui.label("Device name:");
                ui.text_edit_singleline(&mut app.new_part_name);
                ui.end_row();

                ui.label("Low cylinder:");
                ui.text_edit_singleline(&mut app.new_part_low_cyl);
                ui.end_row();

                ui.label("High cylinder:");
                ui.text_edit_singleline(&mut app.new_part_high_cyl);
                ui.end_row();

                ui.label("DOS type:");
                egui::ComboBox::from_id_salt("dos_type_combo")
                    .selected_text(&app.new_part_dos_type)
                    .show_ui(ui, |ui| {
                        for t in &["OFS", "FFS", "FFS-INTL", "PFS3"] {
                            ui.selectable_value(&mut app.new_part_dos_type, t.to_string(), *t);
                        }
                    });
                ui.end_row();

                ui.label("Boot priority:");
                ui.text_edit_singleline(&mut app.new_part_boot_pri);
                ui.end_row();
            });

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Create").clicked() {
                    app.action_create_partition();
                    app.show_new_partition_dialog = false;
                }
                if ui.button("Cancel").clicked() {
                    app.show_new_partition_dialog = false;
                }
            });
        });
    if !open {
        app.show_new_partition_dialog = false;
    }
}

pub fn resize_partition(ctx: &egui::Context, app: &mut AmiPartEd) {
    let mut open = app.show_resize_dialog;
    egui::Window::new("Resize Partition")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label("New high cylinder (end cylinder, inclusive):");
            ui.text_edit_singleline(&mut app.resize_high_cyl);
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Apply").clicked() {
                    app.action_resize_partition();
                    app.show_resize_dialog = false;
                }
                if ui.button("Cancel").clicked() {
                    app.show_resize_dialog = false;
                }
            });
        });
    if !open {
        app.show_resize_dialog = false;
    }
}
