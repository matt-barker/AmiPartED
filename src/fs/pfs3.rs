/// PFS3 (Professional File System 3) read-only support.
///
/// PFS3 is a proprietary Amiga filesystem; its on-disk layout is more complex
/// than OFS/FFS. This module implements read-only access sufficient for file
/// export; write support (import) is stubbed with an error message.
///
/// Key structures (all big-endian):
///   - rootblock at LBA 0 of partition (sector 0)
///   - anodeblock, dirblock, indexblock, datablock
use byteorder::{BigEndian, ByteOrder};
use anyhow::{bail, Context, Result};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::collections::HashMap;

use crate::disk::DiskAccess;
use super::{DirEntry, FileSystem};

const _PFS3_ID: u32 = 0x50465303;
const PFSB_ROOTBLOCK: u32 = 0x50420002;
const PFSB_DIRBLOCK: u32 = 0x50420004;
const PFSB_ANODEBLOCK: u32 = 0x50420006;
const _PFSB_INDEXBLOCK: u32 = 0x50420008;
const PFSB_DATABLOCK: u32 = 0x5042000A;

pub struct Pfs3Fs {
    disk: Box<dyn DiskAccess>,
    part_start: u64,
    part_sectors: u64,
    cache: HashMap<u32, Vec<u8>>,
    reserved_blksize: usize,
}

impl Pfs3Fs {
    pub fn open(disk: Box<dyn DiskAccess>, part_start: u64, part_sectors: u64) -> Result<Self> {
        let mut fs = Pfs3Fs {
            disk,
            part_start,
            part_sectors,
            cache: HashMap::new(),
            reserved_blksize: 512,
        };

        // Read reserved area header (always at LBA 0 of partition)
        let buf = fs.read_blk(0)?;
        // PFS3 rootblock identifier is at offset 0
        let id = BigEndian::read_u32(&buf[0..4]);
        if id != PFSB_ROOTBLOCK {
            bail!("PFS3 root block not found (got {id:#010x})");
        }
        // Block size is stored in root block at offset 84 (in longs → *4)
        let blksize_longs = BigEndian::read_u32(&buf[84..88]) as usize;
        if blksize_longs > 0 {
            fs.reserved_blksize = blksize_longs * 4;
        }
        Ok(fs)
    }

    fn read_blk(&mut self, blk: u32) -> Result<Vec<u8>> {
        if let Some(cached) = self.cache.get(&blk) {
            return Ok(cached.clone());
        }
        let lba = self.part_start + blk as u64;
        let mut buf = vec![0u8; self.reserved_blksize];
        // Read possibly multiple 512-byte sectors
        let sectors = (self.reserved_blksize / 512) as u32;
        self.disk.read_sectors(lba, sectors, &mut buf)
            .with_context(|| format!("PFS3: reading block {blk} at lba {lba}"))?;
        self.cache.insert(blk, buf.clone());
        Ok(buf)
    }

    /// List entries in a directory block.
    fn list_dirblock(&mut self, blk: u32) -> Result<Vec<DirEntry>> {
        let buf = self.read_blk(blk)?;
        let id = BigEndian::read_u32(&buf[0..4]);
        if id != PFSB_DIRBLOCK {
            bail!("expected PFSB_DIRBLOCK at {blk}, got {id:#010x}");
        }
        let mut entries = Vec::new();
        // Directory entries start at offset 24, variable-length records
        let mut offset = 24usize;
        while offset + 4 < buf.len() {
            let entry_size = BigEndian::read_u16(&buf[offset..offset + 2]) as usize;
            if entry_size == 0 {
                break;
            }
            if offset + entry_size > buf.len() {
                break;
            }
            let entry_type = buf[offset + 2];
            let name_len = buf[offset + 3] as usize;
            if name_len == 0 || offset + 4 + name_len > buf.len() {
                offset += entry_size;
                continue;
            }
            let name = String::from_utf8_lossy(&buf[offset + 4..offset + 4 + name_len]).to_string();
            let is_dir = entry_type & 0x80 != 0;
            // Anode number at offset+4+name_len (4 bytes)
            let anode_offset = offset + 4 + name_len;
            let anode = if anode_offset + 4 <= buf.len() {
                BigEndian::read_u32(&buf[anode_offset..anode_offset + 4])
            } else {
                0
            };
            // File size at anode_offset+4
            let size = if !is_dir && anode_offset + 8 <= buf.len() {
                BigEndian::read_u32(&buf[anode_offset + 4..anode_offset + 8]) as u64
            } else {
                0
            };
            // Date at anode_offset+8 (days since 1978-01-01)
            let modified = if anode_offset + 12 <= buf.len() {
                let days = BigEndian::read_u32(&buf[anode_offset + 8..anode_offset + 12]) as u64;
                let secs = (days + 2922) * 86400;
                UNIX_EPOCH.checked_add(Duration::from_secs(secs))
            } else {
                None
            };
            entries.push(DirEntry {
                name,
                is_dir,
                size,
                modified,
                key: anode as u64,
            });
            offset += entry_size;
        }
        Ok(entries)
    }

    fn read_file_via_anode(&mut self, anode_num: u32) -> Result<Vec<u8>> {
        // Locate anode block containing this anode number.
        // PFS3 uses an index of anode blocks; the rootblock has an anode index at offset 128+.
        let root = self.read_blk(0)?;
        // Anode index entries start at offset 128 in root block
        let anode_index_start = 128usize;
        let anode_index_entries = (self.reserved_blksize - anode_index_start) / 4;

        let anodes_per_block = (self.reserved_blksize - 24) / 12; // each anode = 12 bytes
        let anode_block_idx = anode_num as usize / anodes_per_block;
        let anode_in_block = anode_num as usize % anodes_per_block;

        if anode_block_idx >= anode_index_entries {
            bail!("anode {anode_num} out of range");
        }
        let anode_blk_num = BigEndian::read_u32(
            &root[anode_index_start + anode_block_idx * 4
                ..anode_index_start + anode_block_idx * 4 + 4],
        );
        if anode_blk_num == 0 {
            bail!("anode block {anode_block_idx} not allocated");
        }
        let ab = self.read_blk(anode_blk_num)?;
        let id = BigEndian::read_u32(&ab[0..4]);
        if id != PFSB_ANODEBLOCK {
            bail!("expected PFSB_ANODEBLOCK, got {id:#010x}");
        }
        // Each anode: [blocknr: u32][clustersize: u32][next: u32]
        let base = 24 + anode_in_block * 12;
        if base + 12 > ab.len() {
            bail!("anode {anode_num} offset out of range");
        }
        let mut data = Vec::new();
        let mut cur_anode_blk = BigEndian::read_u32(&ab[base..base + 4]);
        let cluster_size = BigEndian::read_u32(&ab[base + 4..base + 8]) as usize;
        let mut next_anode = BigEndian::read_u32(&ab[base + 8..base + 12]);

        let mut seen = std::collections::HashSet::new();
        loop {
            if cur_anode_blk == 0 {
                break;
            }
            for i in 0..cluster_size {
                let db = cur_anode_blk + i as u32;
                let block_buf = self.read_blk(db)?;
                let block_id = BigEndian::read_u32(&block_buf[0..4]);
                if block_id == PFSB_DATABLOCK {
                    let data_size = BigEndian::read_u32(&block_buf[12..16]) as usize;
                    let end = (24 + data_size).min(block_buf.len());
                    data.extend_from_slice(&block_buf[24..end]);
                } else {
                    // Raw data block
                    data.extend_from_slice(&block_buf);
                }
            }
            if next_anode == 0 || !seen.insert(next_anode) {
                break;
            }
            // Follow to next anode
            let next_blk_idx = next_anode as usize / anodes_per_block;
            let next_in_blk = next_anode as usize % anodes_per_block;
            let next_anode_blk_num = BigEndian::read_u32(
                &root[anode_index_start + next_blk_idx * 4
                    ..anode_index_start + next_blk_idx * 4 + 4],
            );
            if next_anode_blk_num == 0 {
                break;
            }
            let nab = self.read_blk(next_anode_blk_num)?;
            let nbase = 24 + next_in_blk * 12;
            if nbase + 12 > nab.len() {
                break;
            }
            cur_anode_blk = BigEndian::read_u32(&nab[nbase..nbase + 4]);
            let new_cluster = BigEndian::read_u32(&nab[nbase + 4..nbase + 8]) as usize;
            next_anode = BigEndian::read_u32(&nab[nbase + 8..nbase + 12]);
            // update cluster_size for this iteration
            for i in 0..new_cluster {
                let db = cur_anode_blk + i as u32;
                let block_buf = self.read_blk(db)?;
                let block_id_inner = BigEndian::read_u32(&block_buf[0..4]);
                if block_id_inner == PFSB_DATABLOCK {
                    let data_size = BigEndian::read_u32(&block_buf[12..16]) as usize;
                    let end = (24 + data_size).min(block_buf.len());
                    data.extend_from_slice(&block_buf[24..end]);
                } else {
                    data.extend_from_slice(&block_buf);
                }
            }
            if next_anode == 0 {
                break;
            }
        }
        Ok(data)
    }

    fn find_root_dirblock(&mut self) -> Result<u32> {
        let root = self.read_blk(0)?;
        // Root directory anode is stored at offset 64 in root block
        let root_dir_anode = BigEndian::read_u32(&root[64..68]);
        // The root dir anode points to a dirblock, not a data block
        // The root dir block number is in the anode
        let anode_blk = self.get_anode_first_block(root_dir_anode)?;
        Ok(anode_blk)
    }

    fn get_anode_first_block(&mut self, anode_num: u32) -> Result<u32> {
        let root = self.read_blk(0)?;
        let anode_index_start = 128usize;
        let anodes_per_block = (self.reserved_blksize - 24) / 12;
        let anode_block_idx = anode_num as usize / anodes_per_block;
        let anode_in_block = anode_num as usize % anodes_per_block;

        let anode_blk_num = BigEndian::read_u32(
            &root[anode_index_start + anode_block_idx * 4
                ..anode_index_start + anode_block_idx * 4 + 4],
        );
        if anode_blk_num == 0 {
            bail!("anode block not allocated");
        }
        let ab = self.read_blk(anode_blk_num)?;
        let base = 24 + anode_in_block * 12;
        Ok(BigEndian::read_u32(&ab[base..base + 4]))
    }
}

impl FileSystem for Pfs3Fs {
    fn name(&self) -> &str {
        "PFS3"
    }

    fn root_key(&self) -> u64 {
        // We store the root dirblock number as the root key.
        // Compute lazily at first list call; store 0 as sentinel to trigger.
        0
    }

    fn list_dir(&mut self, dir_key: u64) -> Result<Vec<DirEntry>> {
        let blk = if dir_key == 0 {
            self.find_root_dirblock()?
        } else {
            dir_key as u32
        };
        self.list_dirblock(blk)
    }

    fn read_file(&mut self, key: u64) -> Result<Vec<u8>> {
        self.read_file_via_anode(key as u32)
    }

    fn write_file(&mut self, _dir_key: u64, _name: &str, _data: &[u8]) -> Result<u64> {
        bail!("PFS3 write is not yet supported — export to host first, then re-import after filesystem migration")
    }

    fn delete_entry(&mut self, _parent_key: u64, _key: u64) -> Result<()> {
        bail!("PFS3 write is not yet supported")
    }

    fn create_dir(&mut self, _parent_key: u64, _name: &str) -> Result<u64> {
        bail!("PFS3 write is not yet supported")
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
