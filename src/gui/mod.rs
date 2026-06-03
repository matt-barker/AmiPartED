pub mod disk_panel;
pub mod partition_panel;
pub mod file_browser;
pub mod dialogs;
pub mod actions;

use std::path::PathBuf;
use eframe::egui;
use crate::disk::{DiskAccess, physical::DriveInfo};
use crate::rdb::RdbDisk;
use crate::fs::{DirEntry, FileSystem};

/// Top-level application state.
pub struct AmiPartEd {
    pub disk: Option<Box<dyn DiskAccess>>,
    pub rdb: Option<RdbDisk>,
    pub active_partition: Option<usize>,
    pub fs: Option<Box<dyn FileSystem>>,
    pub dir_stack: Vec<(u64, String)>, // (key, name) breadcrumb stack
    pub dir_entries: Vec<DirEntry>,
    pub selected_entry: Option<usize>,
    pub status: String,
    pub error: Option<String>,
    pub physical_drives: Vec<DriveInfo>,

    // Dialog state
    pub show_open_dialog: bool,
    pub show_new_partition_dialog: bool,
    pub show_resize_dialog: bool,
    pub new_part_name: String,
    pub new_part_low_cyl: String,
    pub new_part_high_cyl: String,
    pub new_part_dos_type: String,
    pub new_part_boot_pri: String,
    pub resize_high_cyl: String,
}

impl Default for AmiPartEd {
    fn default() -> Self {
        Self {
            disk: None,
            rdb: None,
            active_partition: None,
            fs: None,
            dir_stack: Vec::new(),
            dir_entries: Vec::new(),
            selected_entry: None,
            status: "No disk loaded. Open an image or physical drive to begin.".to_string(),
            error: None,
            physical_drives: crate::disk::list_physical_drives(),
            show_open_dialog: false,
            show_new_partition_dialog: false,
            show_resize_dialog: false,
            new_part_name: String::new(),
            new_part_low_cyl: String::new(),
            new_part_high_cyl: String::new(),
            new_part_dos_type: "FFS".to_string(),
            new_part_boot_pri: "0".to_string(),
            resize_high_cyl: String::new(),
        }
    }
}

impl AmiPartEd {
    pub fn set_error(&mut self, e: impl std::fmt::Display) {
        self.error = Some(e.to_string());
    }

    pub fn clear_error(&mut self) {
        self.error = None;
    }

    pub fn set_status(&mut self, s: impl Into<String>) {
        self.status = s.into();
    }

    pub fn refresh_dir(&mut self) {
        let key = self.dir_stack.last().map(|(k, _)| *k);
        if let (Some(fs), Some(key)) = (self.fs.as_mut(), key) {
            match fs.list_dir(key) {
                Ok(entries) => {
                    self.dir_entries = entries;
                    self.selected_entry = None;
                }
                Err(e) => self.set_error(e),
            }
        }
    }

    pub fn navigate_into(&mut self, entry: &DirEntry) {
        if !entry.is_dir {
            return;
        }
        self.dir_stack.push((entry.key, entry.name.clone()));
        self.refresh_dir();
    }

    pub fn navigate_up(&mut self) {
        if self.dir_stack.len() > 1 {
            self.dir_stack.pop();
            self.refresh_dir();
        }
    }
}

impl eframe::App for AmiPartEd {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.draw_menu(ctx);
        self.draw_error_popup(ctx);

        egui::SidePanel::left("disk_panel")
            .min_width(260.0)
            .show(ctx, |ui| {
                disk_panel::show(ui, self);
            });

        egui::TopBottomPanel::bottom("status_bar")
            .min_height(22.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(&self.status);
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.active_partition.is_some() && self.fs.is_some() {
                file_browser::show(ui, self);
            } else if self.rdb.is_some() {
                partition_panel::show(ui, self);
            } else {
                ui.centered_and_justified(|ui| {
                    ui.heading("Open a disk image or physical drive to begin");
                });
            }
        });

        // Dialogs
        if self.show_new_partition_dialog {
            dialogs::new_partition(ctx, self);
        }
        if self.show_resize_dialog {
            dialogs::resize_partition(ctx, self);
        }
    }
}

impl AmiPartEd {
    fn draw_menu(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("menu_bar").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("Open image\u{2026}").clicked() {
                        ui.close_menu();
                        self.action_open_image();
                    }
                    if ui.button("New image\u{2026}").clicked() {
                        ui.close_menu();
                        self.action_new_image();
                    }
                    ui.separator();
                    if ui.button("Quit").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.menu_button("Partition", |ui| {
                    let has_rdb = self.rdb.is_some();
                    if ui.add_enabled(has_rdb, egui::Button::new("New partition\u{2026}")).clicked() {
                        ui.close_menu();
                        self.show_new_partition_dialog = true;
                    }
                    let has_sel = self.active_partition.is_some();
                    if ui.add_enabled(has_sel, egui::Button::new("Resize\u{2026}")).clicked() {
                        ui.close_menu();
                        if let Some(idx) = self.active_partition {
                            if let Some(rdb) = &self.rdb {
                                self.resize_high_cyl = rdb.partitions[idx].high_cyl.to_string();
                            }
                        }
                        self.show_resize_dialog = true;
                    }
                    if ui.add_enabled(has_sel, egui::Button::new("Delete")).clicked() {
                        ui.close_menu();
                        self.action_delete_partition();
                    }
                });
                ui.menu_button("File system", |ui| {
                    let has_fs = self.fs.is_some();
                    if ui.add_enabled(has_fs, egui::Button::new("Import file\u{2026}")).clicked() {
                        ui.close_menu();
                        self.action_import_file();
                    }
                    if ui.add_enabled(has_fs && self.selected_entry.is_some(), egui::Button::new("Export file\u{2026}")).clicked() {
                        ui.close_menu();
                        self.action_export_file();
                    }
                    if ui.add_enabled(has_fs, egui::Button::new("New directory\u{2026}")).clicked() {
                        ui.close_menu();
                        self.action_new_directory();
                    }
                    if ui.add_enabled(has_fs && self.selected_entry.is_some(), egui::Button::new("Delete")).clicked() {
                        ui.close_menu();
                        self.action_delete_entry();
                    }
                });
            });
        });
    }

    fn draw_error_popup(&mut self, ctx: &egui::Context) {
        if let Some(msg) = self.error.clone() {
            egui::Window::new("Error")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(&msg);
                    if ui.button("OK").clicked() {
                        self.error = None;
                    }
                });
        }
    }
}
