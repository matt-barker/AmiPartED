pub mod ofs_ffs;
pub mod pfs3;

use anyhow::Result;
use std::time::SystemTime;

/// A single directory entry as presented to the GUI.
#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Filesystem-specific key (block number, inode, etc.)
    pub key: u64,
}

/// Unified filesystem interface over a partition slice.
pub trait FileSystem: Send + Sync {
    fn name(&self) -> &str;
    fn list_dir(&mut self, dir_key: u64) -> Result<Vec<DirEntry>>;
    fn root_key(&self) -> u64;
    fn read_file(&mut self, key: u64) -> Result<Vec<u8>>;
    fn write_file(&mut self, dir_key: u64, name: &str, data: &[u8]) -> Result<u64>;
    fn delete_entry(&mut self, parent_key: u64, key: u64) -> Result<()>;
    fn create_dir(&mut self, parent_key: u64, name: &str) -> Result<u64>;
    fn flush(&mut self) -> Result<()>;
}
