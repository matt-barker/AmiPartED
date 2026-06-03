pub mod blocks;

use anyhow::{Context, Result};
use blocks::{
    FileSysHeaderBlock, PartitionBlock, RdbError, RigidDiskBlock, BLOCK_END, IDNAME_FSHD,
    IDNAME_PART, RDB_LOCATION_LIMIT,
};
use crate::disk::DiskAccess;

#[derive(Debug, Clone)]
pub struct RdbDisk {
    pub rdb: RigidDiskBlock,
    pub partitions: Vec<PartitionBlock>,
    pub filesystems: Vec<FileSysHeaderBlock>,
}

impl RdbDisk {
    /// Scan the first 16 sectors for an RDB and parse the full structure.
    pub fn read(disk: &mut dyn DiskAccess) -> Result<Self> {
        let rdb = find_rdb(disk)?;
        let partitions = read_partition_list(disk, &rdb)?;
        let filesystems = read_fs_list(disk, &rdb)?;
        Ok(Self { rdb, partitions, filesystems })
    }

    /// Write a fresh RDB (with partitions) to disk.
    pub fn write(&self, disk: &mut dyn DiskAccess) -> Result<()> {
        let lba = self.rdb.rdb_lba;
        let buf = self.rdb.serialize();
        disk.write_sectors(lba, 1, &buf)?;

        for part in &self.partitions {
            let buf = part.serialize();
            disk.write_sectors(part.lba, 1, &buf)?;
        }
        Ok(())
    }

    pub fn cyl_blocks(&self) -> u32 {
        self.rdb.heads * self.rdb.sectors
    }

    /// Add a new partition at the given cylinder range with the given DOS type.
    pub fn add_partition(
        &mut self,
        name: &str,
        low_cyl: u32,
        high_cyl: u32,
        dos_type: u32,
        boot_pri: i32,
    ) -> Result<u64> {
        // Find the first free LBA in the RDB reserved area.
        let rdb_hi = self.rdb.rdb_block_hi as u64;
        let used_lbas: std::collections::HashSet<u64> = std::iter::once(self.rdb.rdb_lba)
            .chain(self.partitions.iter().map(|p| p.lba))
            .collect();
        let new_lba = (self.rdb.rdb_block_lo as u64..=rdb_hi)
            .find(|lba| !used_lbas.contains(lba))
            .context("no free LBA in RDB reserved area")?;

        let cyl_blocks = self.cyl_blocks();
        let part = PartitionBlock {
            lba: new_lba,
            next: BLOCK_END,
            flags: 0,
            dev_flags: 0,
            drive_name: name.to_string(),
            table_size: 20,
            size_block: 128,
            sec_org: 0,
            surfaces: self.rdb.heads,
            sectors: self.rdb.sectors,
            blo_cks_per_track: self.rdb.sectors,
            reserved: 2,
            pre_alloc: 0,
            interleave: 0,
            low_cyl,
            high_cyl,
            num_buffer: 30,
            buf_mem_type: 1,
            max_transfer: 0x7FFFFFFF,
            mask: 0xFFFFFFFE,
            boot_pri,
            dos_type,
            baud: 0,
            control: 0,
            boot_blocks: 0,
        };

        // Chain: last existing partition points to new one.
        if let Some(last) = self.partitions.last_mut() {
            last.next = new_lba as u32;
        } else {
            // No partitions yet — RDB partition_list points here.
            // (caller must re-serialize rdb with updated partition_list)
        }
        self.partitions.push(part);
        Ok(new_lba)
    }

    pub fn remove_partition(&mut self, index: usize) {
        if index >= self.partitions.len() {
            return;
        }
        let removed_lba = self.partitions[index].lba;
        let next = self.partitions[index].next;

        if index == 0 {
            self.rdb.partition_list = next;
        } else {
            self.partitions[index - 1].next = next;
        }
        self.partitions.remove(index);
        let _ = removed_lba; // caller should zero that sector
    }

    pub fn resize_partition(&mut self, index: usize, new_high_cyl: u32) -> Result<()> {
        let part = self.partitions.get_mut(index)
            .context("partition index out of range")?;
        part.high_cyl = new_high_cyl;
        Ok(())
    }
}

fn find_rdb(disk: &mut dyn DiskAccess) -> Result<RigidDiskBlock> {
    for lba in 0..RDB_LOCATION_LIMIT {
        let mut buf = [0u8; 512];
        disk.read_sectors(lba, 1, &mut buf)
            .with_context(|| format!("reading sector {lba}"))?;
        match RigidDiskBlock::parse(&buf, lba) {
            Ok(rdb) => return Ok(rdb),
            Err(RdbError::BadId(_, _)) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(RdbError::NotFound.into())
}

fn read_partition_list(
    disk: &mut dyn DiskAccess,
    rdb: &RigidDiskBlock,
) -> Result<Vec<PartitionBlock>> {
    let mut parts = Vec::new();
    let mut next = rdb.partition_list;
    let mut seen = std::collections::HashSet::new();
    while next != BLOCK_END {
        if !seen.insert(next) {
            break; // cycle guard
        }
        let lba = next as u64;
        let mut buf = [0u8; 512];
        disk.read_sectors(lba, 1, &mut buf)
            .with_context(|| format!("reading PART block at {lba}"))?;
        let part = PartitionBlock::parse(&buf, lba)
            .with_context(|| format!("parsing PART at {lba}"))?;
        next = part.next;
        parts.push(part);
    }
    Ok(parts)
}

fn read_fs_list(
    disk: &mut dyn DiskAccess,
    rdb: &RigidDiskBlock,
) -> Result<Vec<FileSysHeaderBlock>> {
    let mut fshds = Vec::new();
    let mut next = rdb.fs_header_list;
    let mut seen = std::collections::HashSet::new();
    while next != BLOCK_END {
        if !seen.insert(next) {
            break;
        }
        let lba = next as u64;
        let mut buf = [0u8; 512];
        disk.read_sectors(lba, 1, &mut buf)
            .with_context(|| format!("reading FSHD at {lba}"))?;

        if blocks::block_id(&buf) != IDNAME_FSHD {
            break;
        }
        let fshd = FileSysHeaderBlock::parse(&buf, lba)
            .with_context(|| format!("parsing FSHD at {lba}"))?;
        next = fshd.next;
        fshds.push(fshd);
    }
    Ok(fshds)
}

/// Create a blank RDB for a new disk image.
pub fn create_rdb(
    cylinders: u32,
    heads: u32,
    sectors_per_track: u32,
    rdb_lba: u64,
) -> RdbDisk {
    let cyl_blocks = heads * sectors_per_track;
    let rdb_block_hi = 1u32; // reserve first 2 sectors for RDB area initially
    RdbDisk {
        rdb: RigidDiskBlock {
            rdb_lba,
            flags: 0,
            bad_block_list: BLOCK_END,
            partition_list: BLOCK_END,
            fs_header_list: BLOCK_END,
            drive_init: BLOCK_END,
            cylinders,
            sectors: sectors_per_track,
            heads,
            interleave: 0,
            park: cylinders,
            write_pre_comp: cylinders,
            reduced_write: cylinders,
            step_rate: 0,
            rdb_block_lo: rdb_lba as u32,
            rdb_block_hi,
            lo_cylinder: 0,
            hi_cylinder: cylinders - 1,
            cyl_blocks,
            auto_park_seconds: 0,
            high_rdb_blk: rdb_block_hi,
            disk_vendor: String::new(),
            disk_product: String::new(),
            disk_revision: String::new(),
            controller_vendor: String::new(),
            controller_product: String::new(),
            controller_revision: String::new(),
        },
        partitions: Vec::new(),
        filesystems: Vec::new(),
    }
}
