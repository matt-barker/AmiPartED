/// All multi-byte fields are big-endian (Amiga convention).
use byteorder::{BigEndian, ByteOrder};
use thiserror::Error;

pub const IDNAME_RDSK: u32 = 0x5244534B; // "RDSK"
pub const IDNAME_PART: u32 = 0x50415254; // "PART"
pub const IDNAME_FSHD: u32 = 0x46534844; // "FSHD"
pub const IDNAME_LSEG: u32 = 0x4C534547; // "LSEG"
pub const IDNAME_BADB: u32 = 0x42414442; // "BADB"
pub const RDB_LOCATION_LIMIT: u64 = 16;
pub const BLOCK_END: u32 = 0xFFFFFFFF;

#[derive(Error, Debug)]
pub enum RdbError {
    #[error("no RDB found in the first {RDB_LOCATION_LIMIT} sectors")]
    NotFound,
    #[error("block checksum mismatch at sector {0}")]
    BadChecksum(u64),
    #[error("unexpected block ID {0:#010x} at sector {1}")]
    BadId(u32, u64),
}

/// Verify and return the 32-bit block identifier.
pub fn block_id(buf: &[u8; 512]) -> u32 {
    BigEndian::read_u32(&buf[0..4])
}

/// AmigaOS checksum: sum of all longs must be 0 (mod 2^32).
pub fn checksum_ok(buf: &[u8; 512]) -> bool {
    let mut sum: u32 = 0;
    for i in 0..128 {
        sum = sum.wrapping_add(BigEndian::read_u32(&buf[i * 4..i * 4 + 4]));
    }
    sum == 0
}

pub fn compute_checksum(buf: &mut [u8; 512], chk_offset: usize) {
    // zero the checksum field, sum, negate
    BigEndian::write_u32(&mut buf[chk_offset..chk_offset + 4], 0);
    let mut sum: u32 = 0;
    for i in 0..128 {
        sum = sum.wrapping_add(BigEndian::read_u32(&buf[i * 4..i * 4 + 4]));
    }
    BigEndian::write_u32(&mut buf[chk_offset..chk_offset + 4], sum.wrapping_neg());
}

// ── RDSK block ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct RigidDiskBlock {
    pub rdb_lba: u64,
    pub flags: u32,
    pub bad_block_list: u32,
    pub partition_list: u32,
    pub fs_header_list: u32,
    pub drive_init: u32,
    // drive identity
    pub cylinders: u32,
    pub sectors: u32,
    pub heads: u32,
    pub interleave: u32,
    pub park: u32,
    pub write_pre_comp: u32,
    pub reduced_write: u32,
    pub step_rate: u32,
    // logical drive info
    pub rdb_block_lo: u32,
    pub rdb_block_hi: u32,
    pub lo_cylinder: u32,
    pub hi_cylinder: u32,
    pub cyl_blocks: u32,
    pub auto_park_seconds: u32,
    pub high_rdb_blk: u32,
    pub disk_vendor: String,
    pub disk_product: String,
    pub disk_revision: String,
    pub controller_vendor: String,
    pub controller_product: String,
    pub controller_revision: String,
}

impl RigidDiskBlock {
    pub fn parse(buf: &[u8; 512], lba: u64) -> Result<Self, RdbError> {
        if block_id(buf) != IDNAME_RDSK {
            return Err(RdbError::BadId(block_id(buf), lba));
        }
        if !checksum_ok(buf) {
            return Err(RdbError::BadChecksum(lba));
        }
        let r = |o: usize| BigEndian::read_u32(&buf[o..o + 4]);
        Ok(Self {
            rdb_lba: lba,
            flags: r(20),
            bad_block_list: r(24),
            partition_list: r(28),
            fs_header_list: r(32),
            drive_init: r(36),
            cylinders: r(64),
            sectors: r(68),
            heads: r(72),
            interleave: r(76),
            park: r(80),
            write_pre_comp: r(84),
            reduced_write: r(88),
            step_rate: r(92),
            rdb_block_lo: r(96),
            rdb_block_hi: r(100),
            lo_cylinder: r(104),
            hi_cylinder: r(108),
            cyl_blocks: r(112),
            auto_park_seconds: r(116),
            high_rdb_blk: r(120),
            disk_vendor: read_string(&buf[176..192]),
            disk_product: read_string(&buf[192..208]),
            disk_revision: read_string(&buf[208..216]),
            controller_vendor: read_string(&buf[216..232]),
            controller_product: read_string(&buf[232..248]),
            controller_revision: read_string(&buf[248..256]),
        })
    }

    pub fn serialize(&self) -> [u8; 512] {
        let mut buf = [0u8; 512];
        let w = |b: &mut [u8; 512], o: usize, v: u32| BigEndian::write_u32(&mut b[o..o + 4], v);
        BigEndian::write_u32(&mut buf[0..4], IDNAME_RDSK);
        w(&mut buf, 4, 64); // size in longs
        w(&mut buf, 16, 1); // host_id
        w(&mut buf, 20, self.flags);
        w(&mut buf, 24, self.bad_block_list);
        w(&mut buf, 28, self.partition_list);
        w(&mut buf, 32, self.fs_header_list);
        w(&mut buf, 36, self.drive_init);
        w(&mut buf, 64, self.cylinders);
        w(&mut buf, 68, self.sectors);
        w(&mut buf, 72, self.heads);
        w(&mut buf, 76, self.interleave);
        w(&mut buf, 80, self.park);
        w(&mut buf, 84, self.write_pre_comp);
        w(&mut buf, 88, self.reduced_write);
        w(&mut buf, 92, self.step_rate);
        w(&mut buf, 96, self.rdb_block_lo);
        w(&mut buf, 100, self.rdb_block_hi);
        w(&mut buf, 104, self.lo_cylinder);
        w(&mut buf, 108, self.hi_cylinder);
        w(&mut buf, 112, self.cyl_blocks);
        w(&mut buf, 116, self.auto_park_seconds);
        w(&mut buf, 120, self.high_rdb_blk);
        write_string(&mut buf[176..192], &self.disk_vendor);
        write_string(&mut buf[192..208], &self.disk_product);
        write_string(&mut buf[208..216], &self.disk_revision);
        compute_checksum(&mut buf, 8);
        buf
    }

    pub fn total_sectors(&self) -> u64 {
        self.cylinders as u64 * self.heads as u64 * self.sectors as u64
    }
}

// ── PART block ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct PartitionBlock {
    pub lba: u64,
    pub next: u32,
    pub flags: u32,
    pub dev_flags: u32,
    pub drive_name: String,
    // partition environment (de_)
    pub table_size: u32,
    pub size_block: u32,
    pub sec_org: u32,
    pub surfaces: u32,
    pub sectors: u32,
    pub blo_cks_per_track: u32,
    pub reserved: u32,
    pub pre_alloc: u32,
    pub interleave: u32,
    pub low_cyl: u32,
    pub high_cyl: u32,
    pub num_buffer: u32,
    pub buf_mem_type: u32,
    pub max_transfer: u32,
    pub mask: u32,
    pub boot_pri: i32,
    pub dos_type: u32,
    pub baud: u32,
    pub control: u32,
    pub boot_blocks: u32,
}

impl PartitionBlock {
    pub fn parse(buf: &[u8; 512], lba: u64) -> Result<Self, RdbError> {
        if block_id(buf) != IDNAME_PART {
            return Err(RdbError::BadId(block_id(buf), lba));
        }
        if !checksum_ok(buf) {
            return Err(RdbError::BadChecksum(lba));
        }
        let r = |o: usize| BigEndian::read_u32(&buf[o..o + 4]);
        Ok(Self {
            lba,
            next: r(16),
            flags: r(20),
            dev_flags: r(28),
            drive_name: read_bstr(&buf[36..68]),
            table_size: r(128),
            size_block: r(132),
            sec_org: r(136),
            surfaces: r(140),
            sectors: r(144),
            blo_cks_per_track: r(148),
            reserved: r(152),
            pre_alloc: r(156),
            interleave: r(160),
            low_cyl: r(164),
            high_cyl: r(168),
            num_buffer: r(172),
            buf_mem_type: r(176),
            max_transfer: r(180),
            mask: r(184),
            boot_pri: BigEndian::read_i32(&buf[188..192]),
            dos_type: r(192),
            baud: r(196),
            control: r(200),
            boot_blocks: r(204),
        })
    }

    pub fn serialize(&self) -> [u8; 512] {
        let mut buf = [0u8; 512];
        let w = |b: &mut [u8; 512], o: usize, v: u32| BigEndian::write_u32(&mut b[o..o + 4], v);
        BigEndian::write_u32(&mut buf[0..4], IDNAME_PART);
        w(&mut buf, 4, 64);
        w(&mut buf, 16, self.next);
        w(&mut buf, 20, self.flags);
        w(&mut buf, 28, self.dev_flags);
        write_bstr(&mut buf[36..68], &self.drive_name);
        w(&mut buf, 128, self.table_size);
        w(&mut buf, 132, self.size_block);
        w(&mut buf, 136, self.sec_org);
        w(&mut buf, 140, self.surfaces);
        w(&mut buf, 144, self.sectors);
        w(&mut buf, 148, self.blo_cks_per_track);
        w(&mut buf, 152, self.reserved);
        w(&mut buf, 156, self.pre_alloc);
        w(&mut buf, 160, self.interleave);
        w(&mut buf, 164, self.low_cyl);
        w(&mut buf, 168, self.high_cyl);
        w(&mut buf, 172, self.num_buffer);
        w(&mut buf, 176, self.buf_mem_type);
        w(&mut buf, 180, self.max_transfer);
        w(&mut buf, 184, self.mask);
        BigEndian::write_i32(&mut buf[188..192], self.boot_pri);
        w(&mut buf, 192, self.dos_type);
        w(&mut buf, 196, self.baud);
        w(&mut buf, 200, self.control);
        w(&mut buf, 204, self.boot_blocks);
        compute_checksum(&mut buf, 8);
        buf
    }

    /// Human-readable DOS type string e.g. "DOS\x03" → "FFS"
    pub fn dos_type_str(&self) -> String {
        dos_type_name(self.dos_type)
    }

    /// First LBA of this partition (cylinder-based).
    pub fn start_lba(&self, cyl_blocks: u32) -> u64 {
        self.low_cyl as u64 * cyl_blocks as u64
    }

    /// Last LBA (inclusive).
    pub fn end_lba(&self, cyl_blocks: u32) -> u64 {
        (self.high_cyl as u64 + 1) * cyl_blocks as u64 - 1
    }

    pub fn size_bytes(&self, cyl_blocks: u32) -> u64 {
        (self.high_cyl - self.low_cyl + 1) as u64 * cyl_blocks as u64 * 512
    }
}

// ── FSHD block ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct FileSysHeaderBlock {
    pub lba: u64,
    pub next: u32,
    pub flags: u32,
    pub dos_type: u32,
    pub version: u32,
    pub patch_flags: u32,
    pub dev_node_type: u32,
    pub task: u32,
    pub lock: u32,
    pub handler: u32,
    pub stack_size: u32,
    pub priority: i32,
    pub startup: u32,
    pub seg_list_blk: u32,
    pub global_vec: u32,
}

impl FileSysHeaderBlock {
    pub fn parse(buf: &[u8; 512], lba: u64) -> Result<Self, RdbError> {
        if block_id(buf) != IDNAME_FSHD {
            return Err(RdbError::BadId(block_id(buf), lba));
        }
        if !checksum_ok(buf) {
            return Err(RdbError::BadChecksum(lba));
        }
        let r = |o: usize| BigEndian::read_u32(&buf[o..o + 4]);
        Ok(Self {
            lba,
            next: r(16),
            flags: r(20),
            dos_type: r(32),
            version: r(36),
            patch_flags: r(40),
            dev_node_type: r(44),
            task: r(48),
            lock: r(52),
            handler: r(56),
            stack_size: r(60),
            priority: BigEndian::read_i32(&buf[64..68]),
            startup: r(68),
            seg_list_blk: r(72),
            global_vec: r(76),
        })
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn read_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

fn write_string(dest: &mut [u8], s: &str) {
    for (d, b) in dest.iter_mut().zip(s.bytes()) {
        *d = b;
    }
}

/// Amiga BSTR: first byte is length, rest is ASCII.
fn read_bstr(bytes: &[u8]) -> String {
    let len = bytes[0] as usize;
    let end = (len + 1).min(bytes.len());
    String::from_utf8_lossy(&bytes[1..end]).to_string()
}

fn write_bstr(dest: &mut [u8], s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(dest.len() - 1);
    dest[0] = len as u8;
    dest[1..=len].copy_from_slice(&bytes[..len]);
}

pub fn dos_type_name(dos_type: u32) -> String {
    let tag = (dos_type >> 8) as u32;
    let ver = (dos_type & 0xFF) as u8;
    let tag_bytes = [
        ((tag >> 16) & 0xFF) as u8,
        ((tag >> 8) & 0xFF) as u8,
        (tag & 0xFF) as u8,
    ];
    let prefix = String::from_utf8_lossy(&tag_bytes);
    match (dos_type >> 8, ver) {
        (0x444F53, 0) => "OFS".to_string(),
        (0x444F53, 1) => "FFS".to_string(),
        (0x444F53, 2) => "OFS-INTL".to_string(),
        (0x444F53, 3) => "FFS-INTL".to_string(),
        (0x444F53, 4) => "OFS-DC".to_string(),
        (0x444F53, 5) => "FFS-DC".to_string(),
        (0x444F53, 6) => "OFS-LNFS".to_string(),
        (0x444F53, 7) => "FFS-LNFS".to_string(),
        (0x504653, 3) => "PFS3".to_string(),
        (0x504453, 3) => "PDS\\3 (PFS3)".to_string(),
        (0x534F4653, _) => format!("SFS v{ver}"),
        _ => format!("{prefix}\\x{ver:02x}"),
    }
}
