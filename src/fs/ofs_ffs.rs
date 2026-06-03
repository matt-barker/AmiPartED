/// AmigaDOS OFS/FFS filesystem implementation.
///
/// Block layout references:
///   - Root block at partition_size/2
///   - Bitmap blocks track free blocks (1 = free)
///   - File header blocks link to data blocks (FFS) or OFS data blocks
///   - Hash table in root/dir blocks for name lookup
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use byteorder::{BigEndian, ByteOrder};
use anyhow::{bail, Context, Result};

use crate::disk::DiskAccess;
use super::{DirEntry, FileSystem};

// Block type IDs
const T_SHORT: u32 = 2;   // primary type for file header / dir header
const _T_LIST: u32 = 16;
const _T_DATA: u32 = 8;
const ST_ROOT: i32 = 1;
const ST_USERDIR: i32 = 2;
const ST_FILE: i32 = -3;
const _ST_LINKFILE: i32 = -4;
const ST_LINKDIR: i32 = 4;
const HASH_SIZE: usize = 72;

pub struct OfsFs {
    disk: Box<dyn DiskAccess>,
    /// LBA of first sector of this partition
    part_start: u64,
    /// Total blocks in partition
    block_count: u32,
    /// Root block number (relative to partition)
    root_block: u32,
    is_ffs: bool,
    is_intl: bool,
    cache: HashMap<u32, [u8; 512]>,
}

impl OfsFs {
    pub fn open(
        disk: Box<dyn DiskAccess>,
        part_start: u64,
        part_sectors: u64,
        is_ffs: bool,
        is_intl: bool,
    ) -> Result<Self> {
        let block_count = part_sectors as u32;
        let root_block = block_count / 2;
        let mut fs = OfsFs {
            disk,
            part_start,
            block_count,
            root_block,
            is_ffs,
            is_intl,
            cache: HashMap::new(),
        };
        // Validate root block
        let buf = fs.read_block(root_block)?;
        let st = BigEndian::read_i32(&buf[508..512]);
        if st != ST_ROOT {
            bail!("expected ST_ROOT at block {root_block}, got {st}");
        }
        Ok(fs)
    }

    fn read_block(&mut self, blk: u32) -> Result<[u8; 512]> {
        if let Some(cached) = self.cache.get(&blk) {
            return Ok(*cached);
        }
        let lba = self.part_start + blk as u64;
        let mut buf = [0u8; 512];
        self.disk.read_sectors(lba, 1, &mut buf)
            .with_context(|| format!("reading block {blk} at lba {lba}"))?;
        self.cache.insert(blk, buf);
        Ok(buf)
    }

    fn write_block(&mut self, blk: u32, buf: &[u8; 512]) -> Result<()> {
        let lba = self.part_start + blk as u64;
        self.disk.write_sectors(lba, 1, buf)?;
        self.cache.insert(blk, *buf);
        Ok(())
    }

    /// Compute AmigaDOS block checksum (sum of longs == 0).
    fn set_checksum(buf: &mut [u8; 512]) {
        BigEndian::write_u32(&mut buf[20..24], 0);
        let mut sum: u32 = 0;
        for i in 0..128 {
            sum = sum.wrapping_add(BigEndian::read_u32(&buf[i * 4..i * 4 + 4]));
        }
        BigEndian::write_u32(&mut buf[20..24], sum.wrapping_neg());
    }

    fn hash_name(&self, name: &str) -> usize {
        let name = if self.is_intl { name.to_ascii_uppercase() } else { name.to_string() };
        let mut hash = name.len() as u32;
        for b in name.bytes() {
            hash = (hash * 13 + b as u32) & 0x7FF;
        }
        (hash % HASH_SIZE as u32) as usize
    }

    fn read_name(buf: &[u8], offset: usize) -> String {
        let len = buf[offset] as usize;
        let end = (offset + 1 + len).min(buf.len());
        String::from_utf8_lossy(&buf[offset + 1..end]).to_string()
    }

    fn read_amiga_date(buf: &[u8], offset: usize) -> Option<SystemTime> {
        let days = BigEndian::read_u32(&buf[offset..offset + 4]) as u64;
        let mins = BigEndian::read_u32(&buf[offset + 4..offset + 8]) as u64;
        let ticks = BigEndian::read_u32(&buf[offset + 8..offset + 12]) as u64;
        // Amiga epoch: 1978-01-01; UNIX epoch: 1970-01-01 → offset 2922 days
        let total_secs = (days + 2922) * 86400 + mins * 60 + ticks / 50;
        UNIX_EPOCH.checked_add(Duration::from_secs(total_secs))
    }

    fn list_dir_block(&mut self, blk: u32) -> Result<Vec<DirEntry>> {
        let buf = self.read_block(blk)?;
        let st = BigEndian::read_i32(&buf[508..512]);
        if st != ST_ROOT && st != ST_USERDIR {
            bail!("block {blk} is not a directory (st={st})");
        }

        let mut entries = Vec::new();
        // Hash table at bytes 24..24+72*4
        for slot in 0..HASH_SIZE {
            let offset = 24 + slot * 4;
            let mut chain = BigEndian::read_u32(&buf[offset..offset + 4]);
            let mut seen = std::collections::HashSet::new();
            while chain != 0 {
                if !seen.insert(chain) {
                    break;
                }
                let entry_buf = self.read_block(chain)?;
                let entry_st = BigEndian::read_i32(&entry_buf[508..512]);
                let name = Self::read_name(&entry_buf, 432);
                let size = BigEndian::read_u32(&entry_buf[324..328]) as u64;
                let modified = Self::read_amiga_date(&entry_buf, 420);
                let is_dir = entry_st == ST_USERDIR || entry_st == ST_ROOT || entry_st == ST_LINKDIR;
                entries.push(DirEntry {
                    name,
                    is_dir,
                    size: if is_dir { 0 } else { size },
                    modified,
                    key: chain as u64,
                });
                // Next in hash chain
                chain = BigEndian::read_u32(&entry_buf[496..500]);
            }
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    fn read_file_data(&mut self, file_blk: u32) -> Result<Vec<u8>> {
        let buf = self.read_block(file_blk)?;
        let st = BigEndian::read_i32(&buf[508..512]);
        if st != ST_FILE {
            bail!("block {file_blk} is not a file header (st={st})");
        }
        let file_size = BigEndian::read_u32(&buf[324..328]) as usize;
        let mut data = Vec::with_capacity(file_size);

        if self.is_ffs {
            self.collect_ffs_data(&buf, &mut data)?;
        } else {
            self.collect_ofs_data(&buf, &mut data)?;
        }

        data.truncate(file_size);
        Ok(data)
    }

    fn collect_ffs_data(&mut self, header: &[u8; 512], data: &mut Vec<u8>) -> Result<()> {
        // Block table: bytes 24..24+72*4 (high_seq entries from top)
        let high_seq = BigEndian::read_u32(&header[16..20]) as usize;
        for i in (0..high_seq).rev() {
            let offset = 24 + i * 4;
            let blk = BigEndian::read_u32(&header[offset..offset + 4]);
            if blk == 0 {
                continue;
            }
            let block_buf = self.read_block(blk)?;
            data.extend_from_slice(&block_buf);
        }
        // Extension blocks
        let mut ext = BigEndian::read_u32(&header[496..500]);
        let mut seen = std::collections::HashSet::new();
        while ext != 0 {
            if !seen.insert(ext) {
                break;
            }
            let ext_buf = self.read_block(ext)?;
            let ext_high_seq = BigEndian::read_u32(&ext_buf[16..20]) as usize;
            for i in (0..ext_high_seq).rev() {
                let offset = 24 + i * 4;
                let blk = BigEndian::read_u32(&ext_buf[offset..offset + 4]);
                if blk == 0 {
                    continue;
                }
                let block_buf = self.read_block(blk)?;
                data.extend_from_slice(&block_buf);
            }
            ext = BigEndian::read_u32(&ext_buf[496..500]);
        }
        Ok(())
    }

    fn collect_ofs_data(&mut self, header: &[u8; 512], data: &mut Vec<u8>) -> Result<()> {
        // First data block pointer at offset 16
        let mut next = BigEndian::read_u32(&header[16..20]);
        let mut seen = std::collections::HashSet::new();
        while next != 0 {
            if !seen.insert(next) {
                break;
            }
            let blk_buf = self.read_block(next)?;
            let data_size = BigEndian::read_u32(&blk_buf[12..16]) as usize;
            data.extend_from_slice(&blk_buf[24..24 + data_size.min(488)]);
            next = BigEndian::read_u32(&blk_buf[16..20]);
        }
        Ok(())
    }

    fn alloc_block(&mut self) -> Result<u32> {
        // Read bitmap from root block
        let root_buf = self.read_block(self.root_block)?;
        // Bitmap block list starts at offset 316
        for bitmap_slot in 0..25 {
            let bm_blk = BigEndian::read_u32(&root_buf[316 + bitmap_slot * 4..320 + bitmap_slot * 4]);
            if bm_blk == 0 || bm_blk == 0xFFFFFFFF {
                continue;
            }
            let mut bm_buf = self.read_block(bm_blk)?;
            // Bitmap data starts at byte 4 (after checksum)
            for word_idx in 0..127usize {
                let offset = 4 + word_idx * 4;
                let word = BigEndian::read_u32(&bm_buf[offset..offset + 4]);
                if word == 0 {
                    continue;
                }
                for bit in 0..32u32 {
                    if word & (1 << bit) != 0 {
                        // Found a free block
                        let blk_num = bm_blk * 127 * 32 + word_idx as u32 * 32 + bit + 2;
                        if blk_num >= self.block_count {
                            continue;
                        }
                        // Mark as used
                        let new_word = word & !(1 << bit);
                        BigEndian::write_u32(&mut bm_buf[offset..offset + 4], new_word);
                        // Recompute bitmap checksum
                        BigEndian::write_u32(&mut bm_buf[0..4], 0);
                        let mut sum: u32 = 0;
                        for i in 0..128 {
                            sum = sum.wrapping_add(BigEndian::read_u32(&bm_buf[i * 4..i * 4 + 4]));
                        }
                        BigEndian::write_u32(&mut bm_buf[0..4], sum.wrapping_neg());
                        self.write_block(bm_blk, &bm_buf)?;
                        return Ok(blk_num);
                    }
                }
            }
        }
        bail!("filesystem is full — no free blocks");
    }

    fn free_block(&mut self, blk: u32) -> Result<()> {
        let root_buf = self.read_block(self.root_block)?;
        let word_idx = (blk - 2) / 32;
        let bit = (blk - 2) % 32;
        let bm_slot = word_idx / (127 * 32);
        let bm_blk = BigEndian::read_u32(&root_buf[316 + bm_slot as usize * 4..320 + bm_slot as usize * 4]);
        if bm_blk == 0 || bm_blk == 0xFFFFFFFF {
            return Ok(());
        }
        let mut bm_buf = self.read_block(bm_blk)?;
        let offset = 4 + (word_idx % (127 * 32)) as usize / 32 * 4;
        let word = BigEndian::read_u32(&bm_buf[offset..offset + 4]);
        BigEndian::write_u32(&mut bm_buf[offset..offset + 4], word | (1 << bit));
        BigEndian::write_u32(&mut bm_buf[0..4], 0);
        let mut sum: u32 = 0;
        for i in 0..128 {
            sum = sum.wrapping_add(BigEndian::read_u32(&bm_buf[i * 4..i * 4 + 4]));
        }
        BigEndian::write_u32(&mut bm_buf[0..4], sum.wrapping_neg());
        self.write_block(bm_blk, &bm_buf)
    }

    fn write_ffs_file(
        &mut self,
        dir_blk: u32,
        name: &str,
        data: &[u8],
    ) -> Result<u32> {
        let sectors_needed = data.len().div_ceil(512);
        // Allocate header + data blocks
        let header_blk = self.alloc_block()?;
        let mut data_blks = Vec::with_capacity(sectors_needed);
        for _ in 0..sectors_needed {
            data_blks.push(self.alloc_block()?);
        }

        // Write data blocks
        for (i, &db) in data_blks.iter().enumerate() {
            let mut blk_buf = [0u8; 512];
            let start = i * 512;
            let end = (start + 512).min(data.len());
            blk_buf[..end - start].copy_from_slice(&data[start..end]);
            self.write_block(db, &blk_buf)?;
        }

        // Build file header — max 72 block pointers per header
        let mut hdr = [0u8; 512];
        BigEndian::write_u32(&mut hdr[0..4], T_SHORT);
        BigEndian::write_u32(&mut hdr[4..8], header_blk);
        BigEndian::write_u32(&mut hdr[8..12], 0); // sequence number
        let entries = data_blks.len().min(72);
        BigEndian::write_u32(&mut hdr[16..20], entries as u32);
        for (i, &db) in data_blks[..entries].iter().enumerate().rev() {
            let off = 24 + (71 - i) * 4;
            BigEndian::write_u32(&mut hdr[off..off + 4], db);
        }
        BigEndian::write_u32(&mut hdr[324..328], data.len() as u32);
        // Parent dir
        BigEndian::write_u32(&mut hdr[312..316], dir_blk);
        // Name (BSTR-style: length byte + chars, at offset 432)
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len().min(30);
        hdr[432] = name_len as u8;
        hdr[433..433 + name_len].copy_from_slice(&name_bytes[..name_len]);
        // Secondary type = ST_FILE
        BigEndian::write_i32(&mut hdr[508..512], ST_FILE);
        Self::set_checksum(&mut hdr);
        self.write_block(header_blk, &hdr)?;

        // Insert into parent directory hash table
        self.dir_insert(dir_blk, name, header_blk)?;

        Ok(header_blk)
    }

    fn dir_insert(&mut self, dir_blk: u32, name: &str, entry_blk: u32) -> Result<()> {
        let slot = self.hash_name(name);
        let mut dir_buf = self.read_block(dir_blk)?;
        let offset = 24 + slot * 4;
        let existing = BigEndian::read_u32(&dir_buf[offset..offset + 4]);

        // Walk to end of hash chain, insert new block
        if existing == 0 {
            BigEndian::write_u32(&mut dir_buf[offset..offset + 4], entry_blk);
        } else {
            // Find chain end
            let mut cur = existing;
            loop {
                let cur_buf = self.read_block(cur)?;
                let next = BigEndian::read_u32(&cur_buf[496..500]);
                if next == 0 {
                    let mut updated = cur_buf;
                    BigEndian::write_u32(&mut updated[496..500], entry_blk);
                    Self::set_checksum(&mut updated);
                    self.write_block(cur, &updated)?;
                    break;
                }
                cur = next;
            }
        }
        Self::set_checksum(&mut dir_buf);
        self.write_block(dir_blk, &dir_buf)?;
        Ok(())
    }

    fn dir_remove(&mut self, dir_blk: u32, entry_blk: u32) -> Result<()> {
        let entry_buf = self.read_block(entry_blk)?;
        let name = Self::read_name(&entry_buf, 432);
        let slot = self.hash_name(&name);

        let mut dir_buf = self.read_block(dir_blk)?;
        let offset = 24 + slot * 4;
        let first = BigEndian::read_u32(&dir_buf[offset..offset + 4]);

        if first == entry_blk {
            let entry_next = BigEndian::read_u32(&entry_buf[496..500]);
            BigEndian::write_u32(&mut dir_buf[offset..offset + 4], entry_next);
            Self::set_checksum(&mut dir_buf);
            self.write_block(dir_blk, &dir_buf)?;
        } else {
            let mut cur = first;
            loop {
                if cur == 0 {
                    bail!("entry {entry_blk} not found in dir {dir_blk} hash chain");
                }
                let mut cur_buf = self.read_block(cur)?;
                let next = BigEndian::read_u32(&cur_buf[496..500]);
                if next == entry_blk {
                    let entry_next = BigEndian::read_u32(&entry_buf[496..500]);
                    BigEndian::write_u32(&mut cur_buf[496..500], entry_next);
                    Self::set_checksum(&mut cur_buf);
                    self.write_block(cur, &cur_buf)?;
                    break;
                }
                cur = next;
            }
        }
        Ok(())
    }

    fn delete_file_blocks(&mut self, file_blk: u32) -> Result<()> {
        let hdr = self.read_block(file_blk)?;
        let high_seq = BigEndian::read_u32(&hdr[16..20]) as usize;
        for i in 0..high_seq {
            let blk = BigEndian::read_u32(&hdr[24 + i * 4..28 + i * 4]);
            if blk != 0 {
                self.free_block(blk)?;
            }
        }
        let mut ext = BigEndian::read_u32(&hdr[496..500]);
        while ext != 0 {
            let ext_buf = self.read_block(ext)?;
            let ext_high_seq = BigEndian::read_u32(&ext_buf[16..20]) as usize;
            for i in 0..ext_high_seq {
                let blk = BigEndian::read_u32(&ext_buf[24 + i * 4..28 + i * 4]);
                if blk != 0 {
                    self.free_block(blk)?;
                }
            }
            let next_ext = BigEndian::read_u32(&ext_buf[496..500]);
            self.free_block(ext)?;
            ext = next_ext;
        }
        self.free_block(file_blk)
    }
}

impl FileSystem for OfsFs {
    fn name(&self) -> &str {
        if self.is_ffs { "FFS" } else { "OFS" }
    }

    fn root_key(&self) -> u64 {
        self.root_block as u64
    }

    fn list_dir(&mut self, dir_key: u64) -> Result<Vec<DirEntry>> {
        self.list_dir_block(dir_key as u32)
    }

    fn read_file(&mut self, key: u64) -> Result<Vec<u8>> {
        self.read_file_data(key as u32)
    }

    fn write_file(&mut self, dir_key: u64, name: &str, data: &[u8]) -> Result<u64> {
        if !self.is_ffs {
            bail!("OFS write not yet implemented — convert partition to FFS first");
        }
        let blk = self.write_ffs_file(dir_key as u32, name, data)?;
        Ok(blk as u64)
    }

    fn delete_entry(&mut self, parent_key: u64, key: u64) -> Result<()> {
        let entry_buf = self.read_block(key as u32)?;
        let st = BigEndian::read_i32(&entry_buf[508..512]);
        self.dir_remove(parent_key as u32, key as u32)?;
        if st == ST_USERDIR {
            self.free_block(key as u32)?;
        } else {
            self.delete_file_blocks(key as u32)?;
        }
        Ok(())
    }

    fn create_dir(&mut self, parent_key: u64, name: &str) -> Result<u64> {
        let blk = self.alloc_block()?;
        let mut buf = [0u8; 512];
        BigEndian::write_u32(&mut buf[0..4], T_SHORT);
        BigEndian::write_u32(&mut buf[4..8], blk);
        BigEndian::write_u32(&mut buf[312..316], parent_key as u32);
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len().min(30);
        buf[432] = name_len as u8;
        buf[433..433 + name_len].copy_from_slice(&name_bytes[..name_len]);
        BigEndian::write_i32(&mut buf[508..512], ST_USERDIR);
        Self::set_checksum(&mut buf);
        self.write_block(blk, &buf)?;
        self.dir_insert(parent_key as u32, name, blk)?;
        Ok(blk as u64)
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
