/// PFS3 (Professional File System) read-only support.
///
/// Root block layout (all big-endian, offsets in bytes):
///   0  id              – disk type: PFS\1/PFS\2/PFS\3/PDS\3 etc.
///   4  options
///   8  datestamp       – 12 bytes (days/mins/ticks since 1978-01-01)
///  20  diskname        – 32 bytes
///  52  lastreserved    – last reserved block number
///  56  firstreserved   – first reserved block (usually 0)
///  60  reservedblksize – in bytes
///  64  rblkcluster     – in 512-byte sectors
///  68  blocksfree
///  72  alwaysfree
///  76  roving_ptr
///  80  deldir[MAXDELDIR] – MAXDELDIR × 4 bytes (block numbers or 0)
///       then disksize / extension / not_used (12 bytes)
///       then anode_table[…]
///
/// MAXDELDIR varies by PFS release (0, 2, 14, …), so the anode table offset
/// is detected dynamically rather than hardcoded.
use byteorder::{BigEndian, ByteOrder};
use anyhow::{bail, Context, Result};
use std::time::{Duration, UNIX_EPOCH};
use std::collections::HashMap;

use crate::disk::DiskAccess;
use super::{DirEntry, FileSystem};

pub struct Pfs3Fs {
    disk: Box<dyn DiskAccess>,
    part_start: u64,
    #[allow(dead_code)]
    part_sectors: u64,
    cache: HashMap<u32, Vec<u8>>,
    /// Size of one reserved (metadata) block in bytes — may be > 512.
    reserved_blksize: usize,
    /// Number of anodes per anode block.
    anodes_per_blk: usize,
    /// Byte offset of the anode index table inside the root block.
    anode_index_offset: usize,
    /// Sector offset of the crootblock within the partition.
    /// Sectors 0-1 are the standard AmigaDOS boot block; crootblock is usually at sector 2.
    crootblock_lba: u64,
}

fn is_pfs_disktype(id: u32) -> bool {
    matches!(id >> 8, 0x504653 | 0x504453) // "PFS" or "PDS"
}

/// Return (lastreserved, anode_index_offset) from the raw root block bytes.
///
/// `lastreserved` is at offset 52 in PFS3-AIO, but some PFS1/PFS2 variants
/// have firstreserved/lastreserved swapped; we take the larger of the two
/// values at offsets 52 and 56 as lastreserved.
///
/// The anode table offset is found by probing well-known positions first
/// (derived from common MAXDELDIR values), then falling back to a linear scan.
/// deldir slots before the table are typically 0; disksize sits between deldir
/// and the table but is >> lastreserved, so the first in-range value after
/// offset 80 is the table start.
fn detect_layout(buf: &[u8], part_sectors: u64) -> (u32, usize) {
    let v52 = BigEndian::read_u32(&buf[52..56]);
    let v56 = BigEndian::read_u32(&buf[56..60]);
    // lastreserved is always >= firstreserved; both should be < part_sectors
    let lastreserved = match (v52, v56) {
        (a, b) if a > 0 && b > 0 => a.max(b),
        (a, 0) if a > 0 => a,
        (0, b) if b > 0 => b,
        _ => (part_sectors / 20).min(65535) as u32, // fallback: ~5 % of disk
    };

    let limit = buf.len().min(512);

    // Probe fixed offsets derived from known MAXDELDIR values first:
    //   MAXDELDIR=0  → 80 + 0*4 + 12 = 92
    //   MAXDELDIR=2  → 80 + 2*4 + 12 = 100
    //   MAXDELDIR=8  → 80 + 8*4 + 12 = 124
    //   MAXDELDIR=14 → 80 + 14*4 + 12 = 148  (PFS3-AIO default)
    //   MAXDELDIR=16 → 80 + 16*4 + 12 = 156
    for &candidate in &[148usize, 92, 100, 124, 128, 156, 164] {
        if candidate + 4 > limit { continue; }
        let val = BigEndian::read_u32(&buf[candidate..candidate + 4]);
        if val >= 1 && val <= lastreserved {
            return (lastreserved, candidate);
        }
    }

    // Linear scan from offset 80 as last resort.
    let mut pos = 80usize;
    while pos + 4 <= limit {
        let val = BigEndian::read_u32(&buf[pos..pos + 4]);
        if val >= 1 && val <= lastreserved {
            return (lastreserved, pos);
        }
        pos += 4;
    }

    (lastreserved, 148) // couldn't detect — use PFS3-AIO default
}

impl Pfs3Fs {
    pub fn open(disk: Box<dyn DiskAccess>, part_start: u64, part_sectors: u64) -> Result<Self> {
        let mut fs = Pfs3Fs {
            disk,
            part_start,
            part_sectors,
            cache: HashMap::new(),
            reserved_blksize: 512,
            anodes_per_blk: 0,
            anode_index_offset: 148,
            crootblock_lba: 0,
        };

        // Sector 0 of a PFS partition is always the AmigaDOS boot block: the first 4 bytes
        // hold the DOS type identifier ("PFS\1" etc.) and the rest is boot code or zeros.
        // The actual PFS crootblock (with lastreserved, anode table, etc.) sits at sector 2
        // when a standard 2-sector boot block is written, or at sector 0 on older images
        // where the crootblock IS the boot block.  Detect which by finding the first sector
        // that has non-zero content beyond just the disk-type ULONG at offset 0.
        let sector0 = fs.read_raw_sectors(0, 1)?;
        if !is_pfs_disktype(BigEndian::read_u32(&sector0[0..4])) {
            bail!("not a PFS partition (sector 0 id={:#010x})", BigEndian::read_u32(&sector0[0..4]));
        }

        fs.crootblock_lba = fs.find_crootblock_lba(&sector0)?;

        // Read the crootblock (may be multiple sectors if reserved_blksize > 512).
        let croot_buf = fs.read_raw_sectors(fs.crootblock_lba, 1)?;

        // reservedblksize at offset 60 (bytes); rblkcluster at offset 64 (sectors).
        let reservedblksize = BigEndian::read_u32(&croot_buf[60..64]) as usize;
        let rblkcluster     = BigEndian::read_u32(&croot_buf[64..68]) as usize;
        if reservedblksize >= 512 && reservedblksize <= 4096 && reservedblksize % 512 == 0 {
            fs.reserved_blksize = reservedblksize;
        } else if rblkcluster >= 1 && rblkcluster <= 8 {
            fs.reserved_blksize = rblkcluster * 512;
        }

        // Re-read with correct block size if reserved blocks span > 1 sector.
        let full_root = if fs.reserved_blksize > 512 {
            let sectors = (fs.reserved_blksize / 512) as u32;
            fs.read_raw_sectors(fs.crootblock_lba, sectors)?
        } else {
            croot_buf
        };

        let (_lr, offset) = detect_layout(&full_root, part_sectors);
        fs.anode_index_offset = offset;

        fs.anodes_per_blk = (fs.reserved_blksize.saturating_sub(20)) / 12;
        if fs.anodes_per_blk == 0 {
            fs.anodes_per_blk = 1;
        }

        Ok(fs)
    }

    /// Find the LBA (relative to partition start) of the crootblock.
    ///
    /// A sector qualifies as the crootblock when it has a PFS disk type at offset 0
    /// AND has at least one non-zero ULONG in the range offsets 52–79 (the fixed
    /// header fields that are always written: lastreserved, firstreserved, blksize…).
    fn find_crootblock_lba(&mut self, sector0: &[u8]) -> Result<u64> {
        // Check sector 0 first (crootblock == boot block on some images).
        if Self::sector_looks_like_crootblock(sector0) {
            return Ok(0);
        }
        // Scan sectors 1–7; standard PFS puts the crootblock at sector 2.
        for lba in 1u64..8 {
            let buf = self.read_raw_sectors(lba, 1)?;
            if is_pfs_disktype(BigEndian::read_u32(&buf[0..4]))
                && Self::sector_looks_like_crootblock(&buf)
            {
                return Ok(lba);
            }
        }
        // Last resort: try sector 2 even if our heuristic didn't match.
        Ok(2)
    }

    fn sector_looks_like_crootblock(buf: &[u8]) -> bool {
        // The fixed header fields (lastreserved, firstreserved, reservedblksize, …)
        // occupy offsets 52–79.  At least one of them must be non-zero for a
        // properly formatted crootblock.
        buf.len() >= 80
            && (52..80).step_by(4).any(|o| BigEndian::read_u32(&buf[o..o + 4]) != 0)
    }

    fn read_raw_sectors(&mut self, lba_offset: u64, count: u32) -> Result<Vec<u8>> {
        let lba = self.part_start + lba_offset;
        let mut buf = vec![0u8; count as usize * 512];
        self.disk.read_sectors(lba, count, &mut buf)
            .with_context(|| format!("PFS3: reading {count} sector(s) at lba {lba}"))?;
        Ok(buf)
    }

    /// Read one logical PFS3 reserved block (may span multiple 512-byte sectors).
    fn read_blk(&mut self, blk: u32) -> Result<Vec<u8>> {
        if let Some(cached) = self.cache.get(&blk) {
            return Ok(cached.clone());
        }
        let sectors = (self.reserved_blksize / 512) as u32;
        let lba_offset = blk as u64 * sectors as u64;
        let buf = self.read_raw_sectors(lba_offset, sectors)?;
        self.cache.insert(blk, buf.clone());
        Ok(buf)
    }

    /// Read the crootblock (always via its detected LBA, not block number 0).
    fn read_crootblock(&mut self) -> Result<Vec<u8>> {
        let lba = self.crootblock_lba;
        let sectors = (self.reserved_blksize / 512) as u32;
        self.read_raw_sectors(lba, sectors)
    }

    /// Resolve an anode number to the first physical data block it points to.
    fn anode_to_first_block(&mut self, anode_num: u32) -> Result<u32> {
        let root = self.read_crootblock()?;
        let anodes_per = self.anodes_per_blk;
        let idx_off    = self.anode_index_offset;

        let idx_blk = anode_num as usize / anodes_per;
        let idx_in  = anode_num as usize % anodes_per;

        let tbl_end = idx_off + (idx_blk + 1) * 4;
        if tbl_end > root.len() {
            bail!("anode {anode_num}: table offset {tbl_end} exceeds root block ({} bytes)", root.len());
        }
        let ab_num = BigEndian::read_u32(&root[idx_off + idx_blk * 4
                                              ..idx_off + idx_blk * 4 + 4]);
        if ab_num == 0 {
            // Dump every non-zero ULONG in the first 512 bytes of the root block
            // so the exact layout can be determined.
            let nz: Vec<String> = (0usize..root.len().min(512) / 4)
                .filter_map(|i| {
                    let v = BigEndian::read_u32(&root[i * 4..i * 4 + 4]);
                    if v != 0 { Some(format!("[{}]={:#010x}", i * 4, v)) } else { None }
                })
                .collect();
            bail!(
                "PFS3: cannot locate anode table (tried root+{idx_off}). \
                 Non-zero ULONGs in root block:\n{}",
                nz.join("  ")
            );
        }

        let ab = self.read_blk(ab_num)?;
        // Anode block header = 20 bytes; each entry = 12 bytes: [blocknr, clustersize, next]
        let base = 20 + idx_in * 12;
        if base + 4 > ab.len() {
            bail!("anode {anode_num} entry at offset {base} out of anode block bounds");
        }
        Ok(BigEndian::read_u32(&ab[base..base + 4]))
    }

    fn find_root_dirblock(&mut self) -> Result<u32> {
        // Root directory is always anode 1 in PFS3.
        self.anode_to_first_block(1)
    }

    fn list_dirblock(&mut self, blk: u32) -> Result<Vec<DirEntry>> {
        let buf = self.read_blk(blk)?;
        let mut entries = Vec::new();
        // Directory entry stream starts after the 20-byte block header.
        let mut offset = 20usize;
        while offset + 4 < buf.len() {
            let entry_size = BigEndian::read_u16(&buf[offset..offset + 2]) as usize;
            if entry_size == 0 {
                break;
            }
            if offset + entry_size > buf.len() {
                break;
            }
            let entry_type = buf[offset + 2];
            let name_len   = buf[offset + 3] as usize;
            if name_len == 0 || offset + 4 + name_len > buf.len() {
                offset += entry_size;
                continue;
            }
            let name = String::from_utf8_lossy(&buf[offset + 4..offset + 4 + name_len]).to_string();
            let is_dir = entry_type & 0x80 != 0;

            let fixed = offset + 4 + name_len;
            let anode = if fixed + 4 <= buf.len() {
                BigEndian::read_u32(&buf[fixed..fixed + 4])
            } else { 0 };
            let size = if !is_dir && fixed + 8 <= buf.len() {
                BigEndian::read_u32(&buf[fixed + 4..fixed + 8]) as u64
            } else { 0 };
            let modified = if fixed + 20 <= buf.len() {
                let days = BigEndian::read_u32(&buf[fixed + 12..fixed + 16]) as u64;
                UNIX_EPOCH.checked_add(std::time::Duration::from_secs((days + 2922) * 86400))
            } else { None };

            entries.push(DirEntry { name, is_dir, size, modified, key: anode as u64 });
            offset += entry_size;
        }
        Ok(entries)
    }

    fn read_file_data(&mut self, anode_num: u32) -> Result<Vec<u8>> {
        let root = self.read_crootblock()?;
        let anodes_per = self.anodes_per_blk;
        let idx_off    = self.anode_index_offset;
        let mut data = Vec::new();
        let mut current_anode = anode_num;
        let mut seen = std::collections::HashSet::new();

        loop {
            if !seen.insert(current_anode) { break; }

            let idx_blk = current_anode as usize / anodes_per;
            let idx_in  = current_anode as usize % anodes_per;

            let tbl_off = idx_off + idx_blk * 4;
            if tbl_off + 4 > root.len() { break; }
            let ab_num = BigEndian::read_u32(&root[tbl_off..tbl_off + 4]);
            if ab_num == 0 { break; }

            let ab = self.read_blk(ab_num)?;
            let base = 20 + idx_in * 12;
            if base + 12 > ab.len() { break; }

            let first_blk    = BigEndian::read_u32(&ab[base..base + 4]);
            let cluster_size = BigEndian::read_u32(&ab[base + 4..base + 8]) as usize;
            let next_anode   = BigEndian::read_u32(&ab[base + 8..base + 12]);

            let sectors_per = (self.reserved_blksize / 512) as u32;
            for i in 0..cluster_size {
                let lba_off = (first_blk as u64 + i as u64) * sectors_per as u64;
                match self.read_raw_sectors(lba_off, sectors_per) {
                    Ok(blk_data) => data.extend_from_slice(&blk_data),
                    Err(_) => break,
                }
            }

            if next_anode == 0 { break; }
            current_anode = next_anode;
        }
        Ok(data)
    }
}

impl FileSystem for Pfs3Fs {
    fn name(&self) -> &str { "PFS3" }
    fn root_key(&self) -> u64 { 0 }

    fn list_dir(&mut self, dir_key: u64) -> Result<Vec<DirEntry>> {
        let blk = if dir_key == 0 {
            self.find_root_dirblock()?
        } else {
            dir_key as u32
        };
        self.list_dirblock(blk)
    }

    fn read_file(&mut self, key: u64) -> Result<Vec<u8>> {
        self.read_file_data(key as u32)
    }

    fn write_file(&mut self, _dir_key: u64, _name: &str, _data: &[u8]) -> Result<u64> {
        bail!("PFS3 write is not yet supported — export files first, then re-import after converting the partition to FFS")
    }
    fn delete_entry(&mut self, _parent_key: u64, _key: u64) -> Result<()> {
        bail!("PFS3 write is not yet supported")
    }
    fn create_dir(&mut self, _parent_key: u64, _name: &str) -> Result<u64> {
        bail!("PFS3 write is not yet supported")
    }
    fn flush(&mut self) -> Result<()> { Ok(()) }
}
