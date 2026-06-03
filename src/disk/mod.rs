pub mod image;
pub mod physical;

use anyhow::Result;

pub const SECTOR_SIZE: usize = 512;

/// Unified read/write interface over an image file or physical drive.
pub trait DiskAccess: Send + Sync {
    fn read_sectors(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> Result<()>;
    fn write_sectors(&mut self, lba: u64, count: u32, buf: &[u8]) -> Result<()>;
    fn sector_count(&self) -> u64;
    fn sector_size(&self) -> usize {
        SECTOR_SIZE
    }
    fn is_writable(&self) -> bool;
    fn label(&self) -> &str;
}

pub fn read_block(disk: &mut dyn DiskAccess, lba: u64) -> Result<[u8; 512]> {
    let mut buf = [0u8; 512];
    disk.read_sectors(lba, 1, &mut buf)?;
    Ok(buf)
}

pub fn write_block(disk: &mut dyn DiskAccess, lba: u64, buf: &[u8; 512]) -> Result<()> {
    disk.write_sectors(lba, 1, buf)
}

/// Enumerate available physical drives on the current platform.
pub fn list_physical_drives() -> Vec<physical::DriveInfo> {
    physical::enumerate()
}
