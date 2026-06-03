use anyhow::{bail, Context, Result};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};

use super::{DiskAccess, SECTOR_SIZE};

#[derive(Debug, Clone)]
pub struct DriveInfo {
    pub path: String,
    pub label: String,
    pub size_bytes: u64,
    pub removable: bool,
}

pub struct PhysicalDisk {
    file: File,
    info: DriveInfo,
    writable: bool,
}

impl PhysicalDisk {
    pub fn open(info: &DriveInfo, writable: bool) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(writable)
            .open(&info.path)
            .with_context(|| format!("opening physical drive {}", info.path))?;

        Ok(Self {
            file,
            info: info.clone(),
            writable,
        })
    }
}

impl DiskAccess for PhysicalDisk {
    fn read_sectors(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> Result<()> {
        let expected = count as usize * SECTOR_SIZE;
        assert_eq!(buf.len(), expected);
        self.file.seek(SeekFrom::Start(lba * SECTOR_SIZE as u64))?;
        self.file.read_exact(buf)?;
        Ok(())
    }

    fn write_sectors(&mut self, lba: u64, count: u32, buf: &[u8]) -> Result<()> {
        if !self.writable {
            bail!("disk opened read-only");
        }
        let expected = count as usize * SECTOR_SIZE;
        assert_eq!(buf.len(), expected);
        self.file.seek(SeekFrom::Start(lba * SECTOR_SIZE as u64))?;
        self.file.write_all(buf)?;
        self.file.flush()?;
        Ok(())
    }

    fn sector_count(&self) -> u64 {
        self.info.size_bytes / SECTOR_SIZE as u64
    }

    fn is_writable(&self) -> bool {
        self.writable
    }

    fn label(&self) -> &str {
        &self.info.label
    }
}

// ── Platform enumeration ──────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
pub fn enumerate() -> Vec<DriveInfo> {
    use std::fs;
    let mut drives = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/block") else {
        return drives;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // skip loop, ram, dm devices
        if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("dm-") {
            continue;
        }
        let dev_path = format!("/dev/{name}");
        let size_path = format!("/sys/block/{name}/size");
        let removable_path = format!("/sys/block/{name}/removable");

        let sectors: u64 = fs::read_to_string(&size_path)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);

        let removable: bool = fs::read_to_string(&removable_path)
            .ok()
            .map(|s| s.trim() == "1")
            .unwrap_or(false);

        let size_bytes = sectors * 512;
        let label = format!(
            "/dev/{name} ({:.1} GB{})",
            size_bytes as f64 / 1e9,
            if removable { ", removable" } else { "" }
        );

        drives.push(DriveInfo {
            path: dev_path,
            label,
            size_bytes,
            removable,
        });
    }
    drives.sort_by(|a, b| a.path.cmp(&b.path));
    drives
}

#[cfg(target_os = "windows")]
pub fn enumerate() -> Vec<DriveInfo> {
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_NO_BUFFERING, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::core::PCWSTR;

    let mut drives = Vec::new();
    for i in 0..16u32 {
        let path = format!(r"\\.\PhysicalDrive{i}");
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_NO_BUFFERING,
                None,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            continue;
        }
        unsafe { windows::Win32::Foundation::CloseHandle(handle).ok() };

        drives.push(DriveInfo {
            path: path.clone(),
            label: format!("PhysicalDrive{i}"),
            size_bytes: 0, // TODO: IOCTL_DISK_GET_LENGTH_INFO
            removable: false,
        });
    }
    drives
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn enumerate() -> Vec<DriveInfo> {
    vec![]
}
