use std::rc::Rc;

use glib::clone;
use gtk4::prelude::*;
use gtk4::{ApplicationWindow, gio, glib};

use crate::disk::{image::ImageDisk, physical::{DriveInfo, PhysicalDisk}, DiskAccess};
use crate::fs::{ofs_ffs::OfsFs, pfs3::Pfs3Fs, FileSystem};
use crate::rdb::{create_rdb, RdbDisk};
use crate::rdb::blocks::dos_type_name;
use super::{AppState, AppWidgets, StateHandle, dialogs, refresh_ui};

// ── Window actions registered on ApplicationWindow ────────────────────────────

pub fn connect_window_actions(
    window: &ApplicationWindow,
    state: &StateHandle,
    widgets: &AppWidgets,
) {
    macro_rules! action {
        ($name:expr, $enabled:expr, $body:expr) => {{
            let a = gio::SimpleAction::new($name, None);
            a.set_enabled($enabled);
            a.connect_activate($body);
            window.add_action(&a);
        }};
    }

    action!("open-image", true, clone!(@strong state, @strong widgets => move |_, _| {
        action_open_image(Rc::clone(&state), widgets.clone());
    }));

    action!("new-image", true, clone!(@strong state, @strong widgets => move |_, _| {
        action_new_image(Rc::clone(&state), widgets.clone());
    }));

    action!("new-partition", false, clone!(@strong state, @strong widgets => move |_, _| {
        dialogs::show_new_partition(&widgets.window, &state, &widgets);
    }));

    action!("resize-partition", false, clone!(@strong state, @strong widgets => move |_, _| {
        let high = {
            let s = state.borrow();
            s.active_partition
                .and_then(|i| s.rdb.as_ref().map(|r| r.partitions[i].high_cyl.to_string()))
                .unwrap_or_default()
        };
        state.borrow_mut().resize_high_cyl = high;
        dialogs::show_resize_partition(&widgets.window, &state, &widgets);
    }));

    action!("delete-partition", false, clone!(@strong state, @strong widgets => move |_, _| {
        state.borrow_mut().action_delete_partition();
        if let Some(err) = state.borrow_mut().take_error() {
            dialogs::show_error(&widgets.window, &err);
        }
        refresh_ui(&state.borrow(), &widgets);
    }));

    action!("import-file", false, clone!(@strong state, @strong widgets => move |_, _| {
        action_import_file(Rc::clone(&state), widgets.clone());
    }));

    action!("export-file", false, clone!(@strong state, @strong widgets => move |_, _| {
        action_export_file(Rc::clone(&state), widgets.clone());
    }));

    action!("new-directory", false, clone!(@strong state, @strong widgets => move |_, _| {
        let w = widgets.clone();
        let s = Rc::clone(&state);
        dialogs::show_input_dialog(
            &widgets.window,
            "New Directory",
            "Directory name:",
            move |name| {
                if name.is_empty() { return; }
                s.borrow_mut().action_new_directory(&name);
                if let Some(err) = s.borrow_mut().take_error() {
                    dialogs::show_error(&w.window, &err);
                }
                refresh_ui(&s.borrow(), &w);
            },
        );
    }));

    action!("delete-entry", false, clone!(@strong state, @strong widgets => move |_, _| {
        state.borrow_mut().action_delete_entry();
        if let Some(err) = state.borrow_mut().take_error() {
            dialogs::show_error(&widgets.window, &err);
        }
        refresh_ui(&state.borrow(), &widgets);
    }));
}

// ── File dialog helpers (async, run on the GLib main loop) ───────────────────

pub fn action_open_image(state: StateHandle, widgets: AppWidgets) {
    let filter = gtk4::FileFilter::new();
    filter.add_pattern("*.hdf");
    filter.add_pattern("*.img");
    filter.add_pattern("*.rdsk");
    filter.add_pattern("*.dsk");
    filter.set_name(Some("Disk images"));

    let all = gtk4::FileFilter::new();
    all.add_pattern("*");
    all.set_name(Some("All files"));

    let filters = gio::ListStore::new::<gtk4::FileFilter>();
    filters.append(&filter);
    filters.append(&all);

    let dialog = gtk4::FileDialog::builder()
        .title("Open disk image")
        .filters(&filters)
        .build();

    glib::spawn_future_local(clone!(@strong state, @strong widgets => async move {
        match dialog.open_future(Some(&widgets.window)).await {
            Ok(file) => {
                if let Some(path) = file.path() {
                    state.borrow_mut().load_image(&path, true);
                    if let Some(err) = state.borrow_mut().take_error() {
                        dialogs::show_error(&widgets.window, &err);
                    }
                    refresh_ui(&state.borrow(), &widgets);
                }
            }
            Err(e) if !is_dismissed(&e) => {
                dialogs::show_error(&widgets.window, &e.to_string());
            }
            _ => {}
        }
    }));
}

pub fn action_new_image(state: StateHandle, widgets: AppWidgets) {
    let filter = gtk4::FileFilter::new();
    filter.add_pattern("*.hdf");
    filter.add_pattern("*.img");
    filter.set_name(Some("Disk images"));

    let filters = gio::ListStore::new::<gtk4::FileFilter>();
    filters.append(&filter);

    let dialog = gtk4::FileDialog::builder()
        .title("Create new disk image")
        .filters(&filters)
        .initial_name("new_disk.hdf")
        .build();

    glib::spawn_future_local(clone!(@strong state, @strong widgets => async move {
        match dialog.save_future(Some(&widgets.window)).await {
            Ok(file) => {
                if let Some(path) = file.path() {
                    // 100 MB default: 203 cyl × 16 heads × 63 spt ≈ 100 MB
                    match ImageDisk::create(&path, 203 * 16 * 63) {
                        Ok(img) => {
                            let rdb = create_rdb(203, 16, 63, 0);
                            let mut disk: Box<dyn DiskAccess> = Box::new(img);
                            if let Err(e) = rdb.write(disk.as_mut()) {
                                dialogs::show_error(&widgets.window, &e.to_string());
                                return;
                            }
                            let label = format!("Created {}", path.display());
                            {
                                let mut s = state.borrow_mut();
                                s.disk = Some(disk);
                                s.rdb = Some(rdb);
                                s.active_partition = None;
                                s.fs = None;
                                s.dir_stack.clear();
                                s.dir_entries.clear();
                                s.set_status(label);
                            }
                            refresh_ui(&state.borrow(), &widgets);
                        }
                        Err(e) => dialogs::show_error(&widgets.window, &e.to_string()),
                    }
                }
            }
            Err(e) if !is_dismissed(&e) => {
                dialogs::show_error(&widgets.window, &e.to_string());
            }
            _ => {}
        }
    }));
}

pub fn action_import_file(state: StateHandle, widgets: AppWidgets) {
    let dialog = gtk4::FileDialog::builder()
        .title("Import file")
        .build();

    glib::spawn_future_local(clone!(@strong state, @strong widgets => async move {
        match dialog.open_future(Some(&widgets.window)).await {
            Ok(file) => {
                if let Some(path) = file.path() {
                    let data = match std::fs::read(&path) {
                        Ok(d) => d,
                        Err(e) => {
                            dialogs::show_error(&widgets.window, &e.to_string());
                            return;
                        }
                    };
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("file")
                        .to_string();
                    let dir_key = state.borrow().dir_stack.last().map(|(k, _)| *k).unwrap_or(0);
                    if let Some(fs) = state.borrow_mut().fs.as_mut() {
                        match fs.write_file(dir_key, &name, &data) {
                            Ok(_) => {}
                            Err(e) => {
                                dialogs::show_error(&widgets.window, &e.to_string());
                                return;
                            }
                        }
                    }
                    let status = format!("Imported {name}");
                    state.borrow_mut().set_status(status);
                    state.borrow_mut().refresh_dir();
                    if let Some(err) = state.borrow_mut().take_error() {
                        dialogs::show_error(&widgets.window, &err);
                    }
                    refresh_ui(&state.borrow(), &widgets);
                }
            }
            Err(e) if !is_dismissed(&e) => {
                dialogs::show_error(&widgets.window, &e.to_string());
            }
            _ => {}
        }
    }));
}

pub fn action_export_file(state: StateHandle, widgets: AppWidgets) {
    let (entry_name, entry_key, is_dir) = {
        let s = state.borrow();
        let Some(sel) = s.selected_entry else { return };
        let Some(entry) = s.dir_entries.get(sel) else { return };
        (entry.name.clone(), entry.key, entry.is_dir)
    };

    if is_dir {
        dialogs::show_error(
            &widgets.window,
            "Cannot export a directory directly \u{2014} navigate into it first.",
        );
        return;
    }

    let dialog = gtk4::FileDialog::builder()
        .title("Export file")
        .initial_name(&entry_name)
        .build();

    glib::spawn_future_local(clone!(@strong state, @strong widgets => async move {
        match dialog.save_future(Some(&widgets.window)).await {
            Ok(dest_file) => {
                if let Some(dest) = dest_file.path() {
                    let data = match state.borrow_mut().fs.as_mut() {
                        Some(fs) => match fs.read_file(entry_key) {
                            Ok(d) => d,
                            Err(e) => {
                                dialogs::show_error(&widgets.window, &e.to_string());
                                return;
                            }
                        },
                        None => return,
                    };
                    match std::fs::write(&dest, &data) {
                        Ok(_) => {
                            let status = format!(
                                "Exported {} ({} bytes)",
                                entry_name,
                                data.len()
                            );
                            state.borrow_mut().set_status(status);
                            refresh_ui(&state.borrow(), &widgets);
                        }
                        Err(e) => dialogs::show_error(&widgets.window, &e.to_string()),
                    }
                }
            }
            Err(e) if !is_dismissed(&e) => {
                dialogs::show_error(&widgets.window, &e.to_string());
            }
            _ => {}
        }
    }));
}

// ── Pure state mutations (no GUI dependencies) ────────────────────────────────

impl AppState {
    pub fn load_image(&mut self, path: &std::path::Path, writable: bool) {
        match ImageDisk::open(path, writable) {
            Ok(img) => self.load_from_disk(Box::new(img)),
            Err(_) if writable => {
                self.set_status("Failed to open read-write, retrying read-only\u{2026}");
                self.load_image(path, false);
            }
            Err(e) => self.set_error(e),
        }
    }

    fn load_from_disk(&mut self, mut disk: Box<dyn DiskAccess>) {
        match RdbDisk::read(disk.as_mut()) {
            Ok(rdb) => {
                let label = disk.label().to_string();
                self.set_status(format!(
                    "Loaded {label} \u{2014} {} partition(s)",
                    rdb.partitions.len()
                ));
                self.disk = Some(disk);
                self.rdb = Some(rdb);
                self.active_partition = None;
                self.fs = None;
                self.dir_stack.clear();
                self.dir_entries.clear();
            }
            Err(e) => self.set_error(format!("RDB error: {e}")),
        }
    }

    pub fn action_open_physical(&mut self, drive: &DriveInfo, writable: bool) {
        match PhysicalDisk::open(drive, writable) {
            Ok(d) => self.load_from_disk(Box::new(d)),
            Err(e) => self.set_error(e),
        }
    }

    pub fn action_mount_partition(&mut self, idx: usize) {
        let (part_start, part_sectors, dos_type) = {
            let rdb = match &self.rdb {
                Some(r) => r,
                None => return,
            };
            let part = &rdb.partitions[idx];
            let cyl_blocks = rdb.cyl_blocks();
            let start = part.start_lba(cyl_blocks);
            let end = part.end_lba(cyl_blocks);
            (start, end - start + 1, part.dos_type)
        };

        let disk_ref = match self.disk.take() {
            Some(d) => d,
            None => return,
        };

        let is_ffs = matches!(dos_type >> 8, 0x444F53) && (dos_type & 0xFF) % 2 == 1;
        let is_pfs3 = matches!(dos_type >> 8, 0x504653 | 0x504453) && (dos_type & 0xFF) == 3;
        let is_ofs_ffs = (dos_type >> 8) == 0x444F53;
        let is_intl = is_ofs_ffs && matches!(dos_type & 0xFF, 2 | 3);

        if is_pfs3 {
            let wrapper = PartitionSlice::new(disk_ref, part_start, part_sectors);
            let (fs_disk, returned_disk) = wrapper.split();
            match Pfs3Fs::open(fs_disk, 0, part_sectors) {
                Ok(fs) => {
                    self.fs = Some(Box::new(fs));
                    self.disk = Some(returned_disk);
                }
                Err(e) => {
                    self.disk = Some(returned_disk);
                    self.set_error(e);
                    return;
                }
            }
        } else if is_ofs_ffs {
            let wrapper = PartitionSlice::new(disk_ref, part_start, part_sectors);
            let (fs_disk, returned_disk) = wrapper.split();
            match OfsFs::open(fs_disk, 0, part_sectors, is_ffs, is_intl) {
                Ok(fs) => {
                    self.fs = Some(Box::new(fs));
                    self.disk = Some(returned_disk);
                }
                Err(e) => {
                    self.disk = Some(returned_disk);
                    self.set_error(e);
                    return;
                }
            }
        } else {
            self.disk = Some(disk_ref);
            self.set_error(format!(
                "Unsupported filesystem type: {} ({:#010x})",
                dos_type_name(dos_type),
                dos_type
            ));
            return;
        }

        let root_key = self.fs.as_ref().map(|f| f.root_key()).unwrap_or(0);
        self.dir_stack = vec![(root_key, "/".to_string())];
        self.active_partition = Some(idx);
        self.refresh_dir();
        let name = self
            .rdb
            .as_ref()
            .map(|r| r.partitions[idx].drive_name.clone())
            .unwrap_or_default();
        self.set_status(format!("Mounted {name}"));
    }

    pub fn action_new_directory(&mut self, name: &str) {
        let dir_key = self.dir_stack.last().map(|(k, _)| *k).unwrap_or(0);
        if let Some(fs) = self.fs.as_mut() {
            match fs.create_dir(dir_key, name) {
                Ok(_) => {
                    self.set_status(format!("Created directory {name}"));
                    self.refresh_dir();
                }
                Err(e) => self.set_error(e),
            }
        }
    }

    pub fn action_delete_entry(&mut self) {
        let Some(sel) = self.selected_entry else { return };
        let entry = self.dir_entries.get(sel).cloned();
        let Some(entry) = entry else { return };
        let dir_key = self.dir_stack.last().map(|(k, _)| *k).unwrap_or(0);
        if let Some(fs) = self.fs.as_mut() {
            match fs.delete_entry(dir_key, entry.key) {
                Ok(_) => {
                    self.set_status(format!("Deleted {}", entry.name));
                    self.refresh_dir();
                }
                Err(e) => self.set_error(e),
            }
        }
    }

    pub fn action_create_partition(&mut self) {
        let low_cyl: u32 = match self.new_part_low_cyl.parse() {
            Ok(v) => v,
            Err(_) => {
                self.set_error("Invalid low cylinder");
                return;
            }
        };
        let high_cyl: u32 = match self.new_part_high_cyl.parse() {
            Ok(v) => v,
            Err(_) => {
                self.set_error("Invalid high cylinder");
                return;
            }
        };
        let boot_pri: i32 = self.new_part_boot_pri.parse().unwrap_or(0);
        let dos_type = parse_dos_type(&self.new_part_dos_type);
        let name = self.new_part_name.clone();

        if let Some(rdb) = self.rdb.as_mut() {
            match rdb.add_partition(&name, low_cyl, high_cyl, dos_type, boot_pri) {
                Ok(_) => self.set_status(format!("Added partition {name}")),
                Err(e) => self.set_error(e),
            }
        }
    }

    pub fn action_delete_partition(&mut self) {
        let Some(idx) = self.active_partition else { return };
        self.fs = None;
        self.dir_stack.clear();
        self.dir_entries.clear();
        self.active_partition = None;
        if let Some(rdb) = self.rdb.as_mut() {
            rdb.remove_partition(idx);
            self.set_status("Partition deleted (save RDB to commit)");
        }
    }

    pub fn action_resize_partition(&mut self) {
        let new_high: u32 = match self.resize_high_cyl.parse() {
            Ok(v) => v,
            Err(_) => {
                self.set_error("Invalid cylinder number");
                return;
            }
        };
        let Some(idx) = self.active_partition else { return };
        if let Some(rdb) = self.rdb.as_mut() {
            match rdb.resize_partition(idx, new_high) {
                Ok(_) => self.set_status(format!(
                    "Resized partition to cyl {new_high} (save RDB to commit)"
                )),
                Err(e) => self.set_error(e),
            }
        }
    }

    pub fn action_save_rdb(&mut self) {
        let disk = match self.disk.as_mut() {
            Some(d) => d,
            None => {
                self.set_error("No disk loaded");
                return;
            }
        };
        if let Some(rdb) = &self.rdb {
            match rdb.write(disk.as_mut()) {
                Ok(_) => self.set_status("RDB written to disk"),
                Err(e) => self.set_error(e),
            }
        }
    }
}

fn parse_dos_type(s: &str) -> u32 {
    match s {
        "OFS" => 0x444F5300,
        "FFS" => 0x444F5301,
        "OFS-INTL" => 0x444F5302,
        "FFS-INTL" => 0x444F5303,
        "OFS-DC" => 0x444F5304,
        "FFS-DC" => 0x444F5305,
        "PFS3" => 0x50465303,
        _ => 0x444F5301,
    }
}

fn is_dismissed(e: &glib::Error) -> bool {
    e.matches(gtk4::DialogError::Dismissed)
}

// ── PartitionSlice — wraps a full disk, exposes only the partition range ───────

use std::sync::{Arc, Mutex};

struct PartitionSlice {
    inner: Arc<Mutex<Box<dyn DiskAccess>>>,
    start: u64,
    sectors: u64,
}

struct PartitionSliceView {
    inner: Arc<Mutex<Box<dyn DiskAccess>>>,
    start: u64,
    sectors: u64,
    label: String,
    writable: bool,
}

struct DiskHandle {
    inner: Arc<Mutex<Box<dyn DiskAccess>>>,
    total_sectors: u64,
    label: String,
    writable: bool,
}

impl PartitionSlice {
    fn new(disk: Box<dyn DiskAccess>, start: u64, sectors: u64) -> Self {
        Self {
            inner: Arc::new(Mutex::new(disk)),
            start,
            sectors,
        }
    }

    fn split(self) -> (Box<dyn DiskAccess>, Box<dyn DiskAccess>) {
        let label = self.inner.lock().unwrap().label().to_string();
        let writable = self.inner.lock().unwrap().is_writable();
        let total = self.inner.lock().unwrap().sector_count();
        let view = PartitionSliceView {
            inner: Arc::clone(&self.inner),
            start: self.start,
            sectors: self.sectors,
            label: label.clone(),
            writable,
        };
        let handle = DiskHandle {
            inner: self.inner,
            total_sectors: total,
            label,
            writable,
        };
        (Box::new(view), Box::new(handle))
    }
}

impl DiskAccess for PartitionSliceView {
    fn read_sectors(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> anyhow::Result<()> {
        self.inner.lock().unwrap().read_sectors(self.start + lba, count, buf)
    }
    fn write_sectors(&mut self, lba: u64, count: u32, buf: &[u8]) -> anyhow::Result<()> {
        self.inner.lock().unwrap().write_sectors(self.start + lba, count, buf)
    }
    fn sector_count(&self) -> u64 { self.sectors }
    fn is_writable(&self) -> bool { self.writable }
    fn label(&self) -> &str { &self.label }
}

impl DiskAccess for DiskHandle {
    fn read_sectors(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> anyhow::Result<()> {
        self.inner.lock().unwrap().read_sectors(lba, count, buf)
    }
    fn write_sectors(&mut self, lba: u64, count: u32, buf: &[u8]) -> anyhow::Result<()> {
        self.inner.lock().unwrap().write_sectors(lba, count, buf)
    }
    fn sector_count(&self) -> u64 { self.total_sectors }
    fn is_writable(&self) -> bool { self.writable }
    fn label(&self) -> &str { &self.label }
}
