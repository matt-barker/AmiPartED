use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use anyhow::{bail, Context, Result};
use super::{DiskAccess, SECTOR_SIZE};

pub struct ImageDisk {
    file: File,
    path: PathBuf,
    sector_count: u64,
    writable: bool,
}

impl ImageDisk {
    pub fn open(path: &Path, writable: bool) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(writable)
            .open(path)
            .with_context(|| format!("opening {}", path.display()))?;

        let meta = file.metadata()?;
        let size = meta.len();
        if size % SECTOR_SIZE as u64 != 0 {
            bail!(
                "image size {} is not a multiple of {} bytes",
                size,
                SECTOR_SIZE
            );
        }

        Ok(Self {
            file,
            path: path.to_owned(),
            sector_count: size / SECTOR_SIZE as u64,
            writable,
        })
    }

    pub fn create(path: &Path, sector_count: u64) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .with_context(|| format!("creating {}", path.display()))?;

        file.set_len(sector_count * SECTOR_SIZE as u64)?;

        Ok(Self {
            file,
            path: path.to_owned(),
            sector_count,
            writable: true,
        })
    }
}

impl DiskAccess for ImageDisk {
    fn read_sectors(&mut self, lba: u64, count: u32, buf: &mut [u8]) -> Result<()> {
        let expected = count as usize * SECTOR_SIZE;
        assert_eq!(buf.len(), expected, "buffer size mismatch");
        self.file.seek(SeekFrom::Start(lba * SECTOR_SIZE as u64))?;
        self.file.read_exact(buf)?;
        Ok(())
    }

    fn write_sectors(&mut self, lba: u64, count: u32, buf: &[u8]) -> Result<()> {
        if !self.writable {
            bail!("disk opened read-only");
        }
        let expected = count as usize * SECTOR_SIZE;
        assert_eq!(buf.len(), expected, "buffer size mismatch");
        self.file.seek(SeekFrom::Start(lba * SECTOR_SIZE as u64))?;
        self.file.write_all(buf)?;
        self.file.flush()?;
        Ok(())
    }

    fn sector_count(&self) -> u64 {
        self.sector_count
    }

    fn is_writable(&self) -> bool {
        self.writable
    }

    fn label(&self) -> &str {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image")
    }
}
