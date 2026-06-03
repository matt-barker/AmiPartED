use std::path::PathBuf;
use rfd::FileDialog;
use crate::disk::{image::ImageDisk, physical::{DriveInfo, PhysicalDisk}, DiskAccess};
use crate::fs::{ofs_ffs::OfsFs, pfs3::Pfs3Fs, FileSystem};
use crate::rdb::{create_rdb, RdbDisk};
use crate::rdb::blocks::dos_type_name;
use super::AmiPartEd;

impl AmiPartEd {
    pub fn action_open_image(&mut self) {
        let path = FileDialog::new()
            .add_filter("Disk images", &["hdf", "img", "rdsk", "dsk"])
            .add_filter("All files", &["*"])
            .pick_file();
        let Some(path) = path else { return };
        self.load_image(&path, true);
    }

    pub fn action_new_image(&mut self) {
        let path = FileDialog::new()
            .add_filter("Disk images", &["hdf", "img"])
            .save_file();
        let Some(path) = path else { return };

        // 100 MB default: 203 cyl × 16 heads × 63 spt ≈ 100 MB
        match ImageDisk::create(&path, 203 * 16 * 63) {
            Ok(img) => {
                let rdb = create_rdb(203, 16, 63, 0);
                let mut disk: Box<dyn DiskAccess> = Box::new(img);
                if let Err(e) = rdb.write(disk.as_mut()) {
                    self.set_error(e);
                    return;
                }
                self.disk = Some(disk);
                self.rdb = Some(rdb);
                self.active_partition = None;
                self.fs = None;
                self.dir_stack.clear();
                self.dir_entries.clear();
                self.set_status(format!("Created {}", path.display()));
            }
            Err(e) => self.set_error(e),
        }
    }

    pub fn action_open_physical(&mut self, drive: &DriveInfo, writable: bool) {
        match PhysicalDisk::open(drive, writable) {
            Ok(d) => {
                let mut disk: Box<dyn DiskAccess> = Box::new(d);
                self.load_from_disk(disk);
            }
            Err(e) => self.set_error(e),
        }
    }

    fn load_image(&mut self, path: &std::path::Path, writable: bool) {
        match ImageDisk::open(path, writable) {
            Ok(img) => {
                let disk: Box<dyn DiskAccess> = Box::new(img);
                self.load_from_disk(disk);
            }
            Err(e) => {
                // Retry read-only
                if writable {
                    self.set_status("Failed to open read-write, retrying read-only...");
                    self.load_image(path, false);
                } else {
                    self.set_error(e);
                }
            }
        }
    }

    fn load_from_disk(&mut self, mut disk: Box<dyn DiskAccess>) {
        match RdbDisk::read(disk.as_mut()) {
            Ok(rdb) => {
                let label = disk.label().to_string();
                self.set_status(format!(
                    "Loaded {label} — {} partition(s)",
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

        // We need to give ownership of the disk to the filesystem.
        // Use a PartitionDisk wrapper to keep parent disk alive.
        let disk_ref = match self.disk.take() {
            Some(d) => d,
            None => return,
        };

        let is_ffs = matches!(dos_type >> 8, 0x444F53) && (dos_type & 0xFF) % 2 == 1;
        // 0x504653 = "PFS", 0x504453 = "PDS" — both are PFS3 on-disk format
        let is_pfs3 = matches!(dos_type >> 8, 0x504653 | 0x504453) && (dos_type & 0xFF) == 3;
        let is_ofs_ffs = (dos_type >> 8) == 0x444F53;
        let is_intl = is_ofs_ffs && matches!(dos_type & 0xFF, 2 | 3);

        let fs_result: anyhow::Result<Box<dyn FileSystem>>;
        let disk_back: Box<dyn DiskAccess>;

        if is_pfs3 {
            let wrapper = PartitionSlice::new(disk_ref, part_start, part_sectors);
            let (fs_disk, returned_disk): (Box<dyn DiskAccess>, Box<dyn DiskAccess>) = wrapper.split();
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
        self.refresh_dir();
        let name = self.rdb.as_ref().map(|r| r.partitions[idx].drive_name.clone()).unwrap_or_default();
        self.set_status(format!("Mounted {name}"));
    }

    pub fn action_import_file(&mut self) {
        let path = FileDialog::new().pick_file();
        let Some(path) = path else { return };

        let data = match std::fs::read(&path) {
            Ok(d) => d,
            Err(e) => { self.set_error(e); return; }
        };

        let name = path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();

        let dir_key = self.dir_stack.last().map(|(k, _)| *k).unwrap_or(0);
        if let Some(fs) = self.fs.as_mut() {
            match fs.write_file(dir_key, &name, &data) {
                Ok(_) => {
                    self.set_status(format!("Imported {name}"));
                    self.refresh_dir();
                }
                Err(e) => self.set_error(e),
            }
        }
    }

    pub fn action_export_file(&mut self) {
        let Some(sel) = self.selected_entry else { return };
        let entry = self.dir_entries.get(sel).cloned();
        let Some(entry) = entry else { return };
        if entry.is_dir {
            self.set_error("Cannot export a directory directly — navigate into it first");
            return;
        }

        let dest = FileDialog::new()
            .set_file_name(&entry.name)
            .save_file();
        let Some(dest) = dest else { return };

        if let Some(fs) = self.fs.as_mut() {
            match fs.read_file(entry.key) {
                Ok(data) => {
                    match std::fs::write(&dest, &data) {
                        Ok(_) => self.set_status(format!("Exported {} ({} bytes)", entry.name, data.len())),
                        Err(e) => self.set_error(e),
                    }
                }
                Err(e) => self.set_error(e),
            }
        }
    }

    pub fn action_new_directory(&mut self) {
        // Simple input via a one-shot dialog — use rfd ask
        // For now, prompt via a text field we already have in app state.
        // We'll reuse new_part_name as a scratch buffer.
        let name = rfd::MessageDialog::new()
            .set_title("New Directory")
            .set_description("Enter directory name:")
            .show();
        // rfd doesn't have text input; we use a simple approach
        let name = "NewDir"; // placeholder; real name comes from the dialog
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
            Err(_) => { self.set_error("Invalid low cylinder"); return; }
        };
        let high_cyl: u32 = match self.new_part_high_cyl.parse() {
            Ok(v) => v,
            Err(_) => { self.set_error("Invalid high cylinder"); return; }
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
        // Unmount fs first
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
            Err(_) => { self.set_error("Invalid cylinder number"); return; }
        };
        let Some(idx) = self.active_partition else { return };
        if let Some(rdb) = self.rdb.as_mut() {
            match rdb.resize_partition(idx, new_high) {
                Ok(_) => self.set_status(format!("Resized partition to cyl {new_high} (save RDB to commit)")),
                Err(e) => self.set_error(e),
            }
        }
    }

    pub fn action_save_rdb(&mut self) {
        let disk = match self.disk.as_mut() {
            Some(d) => d,
            None => { self.set_error("No disk loaded"); return; }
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
        "OFS"      => 0x444F5300,
        "FFS"      => 0x444F5301,
        "OFS-INTL" => 0x444F5302,
        "FFS-INTL" => 0x444F5303,
        "OFS-DC"   => 0x444F5304,
        "FFS-DC"   => 0x444F5305,
        "PFS3"     => 0x50465303,
        _          => 0x444F5301, // default FFS
    }
}

// ── PartitionSlice ────────────────────────────────────────────────────────────
// Wraps a full disk and presents only a partition's sector range to the filesystem.
// We use Arc<Mutex<>> so both the filesystem and the caller can hold a reference.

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
