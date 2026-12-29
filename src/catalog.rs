use crate::archive::{f16_bits_to_f32, f32_to_f16_bits, ArchiveStar};
use crate::registry::angular_sep_arcsec;
use lz4_flex::{compress_prepend_size, decompress_size_prepended};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub const RCC1_MAGIC: &[u8; 4] = b"RCC1";
pub const RCC1_VERSION: u32 = 1;
pub const RCC1_HEADER_BYTES: usize = 88;
pub const RCC1_DIR_ENTRY_BYTES: usize = 60;
pub const RCC1_RECORD_BYTES: usize = 52;
pub const RCC1_DEFAULT_BLOCK_STARS: usize = 4_096;

const MAX_CATALOG_STARS: usize = 200_000_000;
const MAX_BLOCK_COUNT: usize = 250_000;
const MAX_BLOCK_STARS: usize = 65_536;
const MAX_BLOCK_COMP_BYTES: usize = 16 * 1024 * 1024;

const FLAG_HAS_WCS: u16 = 1 << 0;
const FLAG_IS_EXTENDED: u16 = 1 << 1;

/// Header metadata parsed from the first 88 bytes of an `RCC1` binary catalog.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RccHeader {
    pub version: u32,
    pub star_count: u32,
    pub block_count: u32,
    pub record_bytes: u32,
    pub flags: u32,
    pub ra_min: f64,
    pub ra_max: f64,
    pub dec_min: f64,
    pub dec_max: f64,
    pub payload_sha256: String,
}

/// Spatial + ID bounding box directory entry (`60 bytes`) for one LZ4-compressed star block.
#[derive(Debug, Clone, Copy)]
pub struct RccBlockEntry {
    pub star_offset: u32,
    pub star_count: u32,
    pub min_star_id: u32,
    pub max_star_id: u32,
    pub ra_min: f64,
    pub ra_max: f64,
    pub dec_min: f64,
    pub dec_max: f64,
    pub file_offset: u64,
    pub compressed_len: u32,
}

/// Summary report returned when packing a `catalog.json` into `catalog.rcc1`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogPackReport {
    pub input_path: String,
    pub output_path: String,
    pub star_count: usize,
    pub block_count: usize,
    pub json_bytes: u64,
    pub rcc1_bytes: u64,
    pub bytes_per_star: f64,
    pub compression_ratio: f64,
    pub catalog_digest: String,
    pub payload_sha256: String,
}

/// Computes a 32-bit Morton Z-order spatial key for `(ra_deg, dec_deg)` so nearby sky objects
/// cluster tightly into the same 4,096-star LZ4 block.
#[inline]
pub fn morton_sky_key(ra_deg: f64, dec_deg: f64) -> u32 {
    let ra_n = (ra_deg.rem_euclid(360.0) / 360.0).clamp(0.0, 0.999_999);
    let dec_n = ((dec_deg + 90.0) / 180.0).clamp(0.0, 0.999_999);
    let x = (ra_n * 65536.0) as u32;
    let y = (dec_n * 65536.0) as u32;
    spread_bits_16(x) | (spread_bits_16(y) << 1)
}

#[inline]
fn spread_bits_16(mut v: u32) -> u32 {
    v &= 0xFFFF;
    v = (v | (v << 8)) & 0x00FF_00FF;
    v = (v | (v << 4)) & 0x0F0F_0F0F;
    v = (v | (v << 2)) & 0x3333_3333;
    v = (v | (v << 1)) & 0x5555_5555;
    v
}

/// Encodes `stars` into a spatially sorted, byte-transposed SoA LZ4 `RCC1` byte buffer
/// and returns `(rcc1_bytes, payload_sha256_hex)`.
pub fn encode_rcc1(stars: &[ArchiveStar], block_stars: usize) -> io::Result<(Vec<u8>, String)> {
    if stars.len() > MAX_CATALOG_STARS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Catalog star count {} exceeds RCC1 limit", stars.len()),
        ));
    }
    let blk_sz = block_stars.clamp(64, MAX_BLOCK_STARS);

    // 1. Sort references spatially by Morton Z-order on (RA, Dec) so each block is a compact sky patch.
    let mut order: Vec<(bool, u32, usize)> = stars
        .iter()
        .enumerate()
        .map(|(i, s)| match (s.ra_deg, s.dec_deg) {
            (Some(ra), Some(dec)) if ra.is_finite() && dec.is_finite() => {
                (true, morton_sky_key(ra, dec), i)
            }
            _ => (false, u32::MAX, i),
        })
        .collect();
    order.sort_unstable_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| stars[a.2].id.cmp(&stars[b.2].id))
    });

    let block_count = if order.is_empty() {
        0
    } else {
        order.len().div_ceil(blk_sz)
    };
    let dir_bytes = block_count * RCC1_DIR_ENTRY_BYTES;
    let mut file_offset = (RCC1_HEADER_BYTES + dir_bytes) as u64;

    let mut global_ra_min = f64::INFINITY;
    let mut global_ra_max = f64::NEG_INFINITY;
    let mut global_dec_min = f64::INFINITY;
    let mut global_dec_max = f64::NEG_INFINITY;
    let mut any_wcs = false;

    let mut dir_entries = Vec::with_capacity(block_count);
    let mut compressed_blocks: Vec<Vec<u8>> = Vec::with_capacity(block_count);
    let mut payload_hasher = Sha256::new();

    for (bi, chunk) in order.chunks(blk_sz).enumerate() {
        let mut min_id = u32::MAX;
        let mut max_id = 0u32;
        let mut b_ra_min = f64::INFINITY;
        let mut b_ra_max = f64::NEG_INFINITY;
        let mut b_dec_min = f64::INFINITY;
        let mut b_dec_max = f64::NEG_INFINITY;

        let mut block_stars_slice: Vec<&ArchiveStar> = Vec::with_capacity(chunk.len());
        for &(_, _, idx) in chunk {
            let s = &stars[idx];
            block_stars_slice.push(s);
            let sid = s.id as u32;
            min_id = min_id.min(sid);
            max_id = max_id.max(sid);
            if let (Some(ra), Some(dec)) = (s.ra_deg, s.dec_deg) {
                if ra.is_finite() && dec.is_finite() {
                    let ra_n = ra.rem_euclid(360.0);
                    any_wcs = true;
                    b_ra_min = b_ra_min.min(ra_n);
                    b_ra_max = b_ra_max.max(ra_n);
                    b_dec_min = b_dec_min.min(dec);
                    b_dec_max = b_dec_max.max(dec);
                    global_ra_min = global_ra_min.min(ra_n);
                    global_ra_max = global_ra_max.max(ra_n);
                    global_dec_min = global_dec_min.min(dec);
                    global_dec_max = global_dec_max.max(dec);
                }
            }
        }
        if !b_ra_min.is_finite() {
            b_ra_min = f64::NAN;
            b_ra_max = f64::NAN;
            b_dec_min = f64::NAN;
            b_dec_max = f64::NAN;
        }

        let raw = encode_block_soa(&block_stars_slice);
        payload_hasher.update(&raw);
        let comp = compress_prepend_size(&raw);
        let comp_len = comp.len() as u32;

        dir_entries.push(RccBlockEntry {
            star_offset: (bi * blk_sz) as u32,
            star_count: chunk.len() as u32,
            min_star_id: min_id,
            max_star_id: max_id,
            ra_min: b_ra_min,
            ra_max: b_ra_max,
            dec_min: b_dec_min,
            dec_max: b_dec_max,
            file_offset,
            compressed_len: comp_len,
        });
        file_offset += comp_len as u64;
        compressed_blocks.push(comp);
    }

    if !any_wcs {
        global_ra_min = f64::NAN;
        global_ra_max = f64::NAN;
        global_dec_min = f64::NAN;
        global_dec_max = f64::NAN;
    }

    let payload_digest = payload_hasher.finalize();
    let payload_hex = hex_32(&payload_digest);

    let total_bytes = file_offset as usize;
    let mut out = Vec::with_capacity(total_bytes);

    // Header (88 bytes)
    let hdr_flags = (if any_wcs { 1u32 } else { 0 }) | (1u32 << 1); // bit 0 = HAS_WCS, bit 1 = SPATIALLY_SORTED
    out.extend_from_slice(RCC1_MAGIC);
    out.extend_from_slice(&RCC1_VERSION.to_le_bytes());
    out.extend_from_slice(&(stars.len() as u32).to_le_bytes());
    out.extend_from_slice(&(block_count as u32).to_le_bytes());
    out.extend_from_slice(&(RCC1_RECORD_BYTES as u32).to_le_bytes());
    out.extend_from_slice(&hdr_flags.to_le_bytes());
    out.extend_from_slice(&global_ra_min.to_le_bytes());
    out.extend_from_slice(&global_ra_max.to_le_bytes());
    out.extend_from_slice(&global_dec_min.to_le_bytes());
    out.extend_from_slice(&global_dec_max.to_le_bytes());
    out.extend_from_slice(&payload_digest);
    debug_assert_eq!(out.len(), RCC1_HEADER_BYTES);

    // Block directory (block_count * 60 bytes)
    for d in &dir_entries {
        out.extend_from_slice(&d.star_offset.to_le_bytes());
        out.extend_from_slice(&d.star_count.to_le_bytes());
        out.extend_from_slice(&d.min_star_id.to_le_bytes());
        out.extend_from_slice(&d.max_star_id.to_le_bytes());
        out.extend_from_slice(&d.ra_min.to_le_bytes());
        out.extend_from_slice(&d.ra_max.to_le_bytes());
        out.extend_from_slice(&d.dec_min.to_le_bytes());
        out.extend_from_slice(&d.dec_max.to_le_bytes());
        out.extend_from_slice(&d.file_offset.to_le_bytes());
        out.extend_from_slice(&d.compressed_len.to_le_bytes());
    }
    debug_assert_eq!(out.len(), RCC1_HEADER_BYTES + dir_bytes);

    // Compressed blocks
    for c in compressed_blocks {
        out.extend_from_slice(&c);
    }

    Ok((out, payload_hex))
}

/// Encodes one block of `ArchiveStar`s as 52 byte-transposed SoA planes (`52 * n` bytes).
/// High bytes of IEEE-754 `f64` `(RA, Dec)` and `f32`/`f16` exponents become contiguous runs
/// that LZ4 crushes at >1 GB/s while preserving bit-exact `f64` coordinates and `f32` fluxes.
fn encode_block_soa(stars: &[&ArchiveStar]) -> Vec<u8> {
    let n = stars.len();
    let mut raw = vec![0u8; n * RCC1_RECORD_BYTES];
    let mut rec = [0u8; RCC1_RECORD_BYTES];

    for (i, s) in stars.iter().enumerate() {
        let has_wcs = s.ra_deg.is_some_and(f64::is_finite) && s.dec_deg.is_some_and(f64::is_finite);
        let ra = if has_wcs { s.ra_deg.unwrap() } else { f64::NAN };
        let dec = if has_wcs {
            s.dec_deg.unwrap()
        } else {
            f64::NAN
        };
        let mut flags = 0u16;
        if has_wcs {
            flags |= FLAG_HAS_WCS;
        }
        if s.is_extended {
            flags |= FLAG_IS_EXTENDED;
        }

        rec[0..4].copy_from_slice(&(s.id as u32).to_le_bytes());
        rec[4..12].copy_from_slice(&ra.to_le_bytes());
        rec[12..20].copy_from_slice(&dec.to_le_bytes());
        rec[20..24].copy_from_slice(&(s.x_ref as f32).to_le_bytes());
        rec[24..28].copy_from_slice(&(s.y_ref as f32).to_le_bytes());
        rec[28..32].copy_from_slice(&s.ref_flux_r15.to_le_bytes());
        rec[32..36].copy_from_slice(&s.ref_flux_r25.to_le_bytes());
        rec[36..40].copy_from_slice(&s.ref_flux_r35.to_le_bytes());
        rec[40..42].copy_from_slice(&f32_to_f16_bits(s.ref_snr).to_le_bytes());
        rec[42..44].copy_from_slice(&f32_to_f16_bits(s.fwhm_px).to_le_bytes());
        rec[44..46].copy_from_slice(&f32_to_f16_bits(s.sharpness).to_le_bytes());
        rec[46..48].copy_from_slice(&f32_to_f16_bits(s.roundness).to_le_bytes());
        rec[48..50].copy_from_slice(&f32_to_f16_bits(s.psf_chi2).to_le_bytes());
        rec[50..52].copy_from_slice(&flags.to_le_bytes());

        for (b, &byte) in rec.iter().enumerate() {
            raw[b * n + i] = byte;
        }
    }
    raw
}

fn decode_block_soa(raw: &[u8], n: usize) -> io::Result<Vec<ArchiveStar>> {
    if raw.len() != n * RCC1_RECORD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "RCC1 block payload size {} != expected {}",
                raw.len(),
                n * RCC1_RECORD_BYTES
            ),
        ));
    }
    let mut stars = Vec::with_capacity(n);
    let mut rec = [0u8; RCC1_RECORD_BYTES];
    for i in 0..n {
        for (b, slot) in rec.iter_mut().enumerate() {
            *slot = raw[b * n + i];
        }
        let id = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]) as usize;
        let ra = f64::from_le_bytes([
            rec[4], rec[5], rec[6], rec[7], rec[8], rec[9], rec[10], rec[11],
        ]);
        let dec = f64::from_le_bytes([
            rec[12], rec[13], rec[14], rec[15], rec[16], rec[17], rec[18], rec[19],
        ]);
        let x_ref = f32::from_le_bytes([rec[20], rec[21], rec[22], rec[23]]) as f64;
        let y_ref = f32::from_le_bytes([rec[24], rec[25], rec[26], rec[27]]) as f64;
        let ref_flux_r15 = f32::from_le_bytes([rec[28], rec[29], rec[30], rec[31]]);
        let ref_flux_r25 = f32::from_le_bytes([rec[32], rec[33], rec[34], rec[35]]);
        let ref_flux_r35 = f32::from_le_bytes([rec[36], rec[37], rec[38], rec[39]]);
        let ref_snr = f16_bits_to_f32(u16::from_le_bytes([rec[40], rec[41]]));
        let fwhm_px = f16_bits_to_f32(u16::from_le_bytes([rec[42], rec[43]]));
        let sharpness = f16_bits_to_f32(u16::from_le_bytes([rec[44], rec[45]]));
        let roundness = f16_bits_to_f32(u16::from_le_bytes([rec[46], rec[47]]));
        let psf_chi2 = f16_bits_to_f32(u16::from_le_bytes([rec[48], rec[49]]));
        let flags = u16::from_le_bytes([rec[50], rec[51]]);

        let has_wcs = (flags & FLAG_HAS_WCS) != 0 && ra.is_finite() && dec.is_finite();
        stars.push(ArchiveStar {
            id,
            x_ref,
            y_ref,
            ra_deg: has_wcs.then_some(ra),
            dec_deg: has_wcs.then_some(dec),
            ref_flux_r15,
            ref_flux_r25,
            ref_flux_r35,
            ref_snr,
            fwhm_px,
            sharpness,
            roundness,
            psf_chi2,
            is_extended: (flags & FLAG_IS_EXTENDED) != 0,
        });
    }
    Ok(stars)
}

/// Random-access `RCC1` reader that keeps only the compact block directory in RAM and
/// `seek()`s directly to overlapping spatial/ID LZ4 blocks on demand.
pub struct RccReader {
    file: File,
    file_len: u64,
    pub header: RccHeader,
    pub blocks: Vec<RccBlockEntry>,
}

impl RccReader {
    /// Opens an `RCC1` file and reads only the 88-byte header + 60 B/block spatial directory.
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < RCC1_HEADER_BYTES as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "File too small for RCC1 header",
            ));
        }

        let mut hdr = [0u8; RCC1_HEADER_BYTES];
        file.read_exact(&mut hdr)?;
        let header = parse_header(&hdr)?;

        let dir_bytes = (header.block_count as usize)
            .checked_mul(RCC1_DIR_ENTRY_BYTES)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "RCC1 directory overflow"))?;
        if (RCC1_HEADER_BYTES + dir_bytes) as u64 > file_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RCC1 directory extends past EOF",
            ));
        }

        let mut dir_buf = vec![0u8; dir_bytes];
        file.read_exact(&mut dir_buf)?;
        let mut blocks = Vec::with_capacity(header.block_count as usize);
        let mut total_stars = 0usize;
        for chunk in dir_buf.as_chunks::<RCC1_DIR_ENTRY_BYTES>().0 {
            let e = parse_dir_entry(chunk);
            if e.star_count as usize > MAX_BLOCK_STARS
                || e.compressed_len as usize > MAX_BLOCK_COMP_BYTES
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "RCC1 block directory entry exceeds safety bounds",
                ));
            }
            let end = e
                .file_offset
                .checked_add(e.compressed_len as u64)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "RCC1 offset overflow")
                })?;
            if e.file_offset < (RCC1_HEADER_BYTES + dir_bytes) as u64 || end > file_len {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "RCC1 block offset out of file bounds",
                ));
            }
            total_stars += e.star_count as usize;
            blocks.push(e);
        }
        if total_stars != header.star_count as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "RCC1 block star sum {total_stars} != header star_count {}",
                    header.star_count
                ),
            ));
        }

        Ok(Self {
            file,
            file_len,
            header,
            blocks,
        })
    }

    pub fn file_len(&self) -> u64 {
        self.file_len
    }

    fn read_block_raw(&mut self, block_idx: usize) -> io::Result<Vec<u8>> {
        let b = self.blocks[block_idx];
        let expected_raw = (b.star_count as usize) * RCC1_RECORD_BYTES;
        if (b.compressed_len as usize) < 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RCC1 block shorter than 4-byte LZ4 size prefix",
            ));
        }
        self.file.seek(SeekFrom::Start(b.file_offset))?;
        let mut comp = vec![0u8; b.compressed_len as usize];
        self.file.read_exact(&mut comp)?;

        let declared = u32::from_le_bytes([comp[0], comp[1], comp[2], comp[3]]) as usize;
        if declared != expected_raw {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "RCC1 block {block_idx} declared size {declared} != expected {expected_raw}"
                ),
            ));
        }
        decompress_size_prepended(&comp)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("RCC1 lz4: {e}")))
    }

    /// Reads and decodes a single compressed block by index.
    pub fn read_block(&mut self, block_idx: usize) -> io::Result<Vec<ArchiveStar>> {
        let n = self.blocks[block_idx].star_count as usize;
        let raw = self.read_block_raw(block_idx)?;
        decode_block_soa(&raw, n)
    }

    /// Sub-millisecond spatial cone search: decompresses ONLY blocks whose sky bounding box
    /// overlaps `(ra_deg, dec_deg, radius_arcsec)`, returning `(star, sep_arcsec)` sorted by separation.
    pub fn cone_search(
        &mut self,
        ra_deg: f64,
        dec_deg: f64,
        radius_arcsec: f64,
    ) -> io::Result<(Vec<(ArchiveStar, f64)>, usize)> {
        let r_deg = radius_arcsec / 3600.0;
        let cos_dec = dec_deg.to_radians().cos().abs().max(1e-4);
        let dra_pad = (r_deg / cos_dec).min(180.0);
        let ra_q = ra_deg.rem_euclid(360.0);

        let mut candidate_blocks = Vec::new();
        for (bi, b) in self.blocks.iter().enumerate() {
            if !b.ra_min.is_finite() || !b.dec_min.is_finite() {
                continue;
            }
            if dec_deg + r_deg < b.dec_min || dec_deg - r_deg > b.dec_max {
                continue;
            }
            if !ra_interval_overlaps(ra_q, dra_pad, b.ra_min, b.ra_max) {
                continue;
            }
            candidate_blocks.push(bi);
        }

        let blocks_read = candidate_blocks.len();
        let mut hits = Vec::new();
        for bi in candidate_blocks {
            let stars = self.read_block(bi)?;
            for s in stars {
                let (Some(ra), Some(dec)) = (s.ra_deg, s.dec_deg) else {
                    continue;
                };
                if (dec - dec_deg).abs() > r_deg + 1e-4 {
                    continue;
                }
                let sep = angular_sep_arcsec(ra_deg, dec_deg, ra, dec);
                if sep <= radius_arcsec {
                    hits.push((s, sep));
                }
            }
        }
        hits.sort_by(|a, b| a.1.total_cmp(&b.1));
        Ok((hits, blocks_read))
    }

    /// Finds one star by `star_id`, pruning any block whose `[min_star_id, max_star_id]` excludes it.
    pub fn find_by_id(&mut self, star_id: usize) -> io::Result<Option<ArchiveStar>> {
        let Ok(sid) = u32::try_from(star_id) else {
            return Ok(None);
        };
        let matching_blocks: Vec<usize> = self
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| sid >= b.min_star_id && sid <= b.max_star_id)
            .map(|(bi, _)| bi)
            .collect();
        for bi in matching_blocks {
            let stars = self.read_block(bi)?;
            if let Some(found) = stars.into_iter().find(|s| s.id == star_id) {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// Loads every star from the catalog and restores canonical ascending `star.id` order
    /// (matching the `0..N` star indexing used by `RCE2` epoch files).
    pub fn load_all(&mut self) -> io::Result<Vec<ArchiveStar>> {
        let mut all = Vec::with_capacity(self.header.star_count as usize);
        for bi in 0..self.blocks.len() {
            all.extend(self.read_block(bi)?);
        }
        all.sort_unstable_by_key(|s| s.id);
        Ok(all)
    }

    /// Cryptographically verifies every block's LZ4 stream & the header's SHA-256 payload digest.
    pub fn verify_integrity(&mut self) -> io::Result<usize> {
        let mut hasher = Sha256::new();
        let mut total = 0usize;
        for bi in 0..self.blocks.len() {
            let raw = self.read_block_raw(bi)?;
            hasher.update(&raw);
            total += self.blocks[bi].star_count as usize;
        }
        let actual = hex_32(&hasher.finalize());
        if actual != self.header.payload_sha256 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "RCC1 payload_sha256 mismatch: header={}, actual={actual}",
                    self.header.payload_sha256
                ),
            ));
        }
        Ok(total)
    }
}

/// Decodes a complete `RCC1` buffer in memory and restores canonical ascending `star.id` order.
pub fn decode_rcc1_bytes(bytes: &[u8]) -> io::Result<Vec<ArchiveStar>> {
    if bytes.len() < RCC1_HEADER_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Buffer too small for RCC1 header",
        ));
    }
    let header = parse_header(&bytes[..RCC1_HEADER_BYTES])?;
    let dir_bytes = (header.block_count as usize) * RCC1_DIR_ENTRY_BYTES;
    if RCC1_HEADER_BYTES + dir_bytes > bytes.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "RCC1 directory extends past buffer end",
        ));
    }

    let mut all = Vec::with_capacity(header.star_count as usize);
    let mut hasher = Sha256::new();
    for bi in 0..(header.block_count as usize) {
        let off = RCC1_HEADER_BYTES + bi * RCC1_DIR_ENTRY_BYTES;
        let b = parse_dir_entry(&bytes[off..off + RCC1_DIR_ENTRY_BYTES]);
        if b.star_count as usize > MAX_BLOCK_STARS
            || b.compressed_len as usize > MAX_BLOCK_COMP_BYTES
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RCC1 block exceeds safety bounds",
            ));
        }
        let start = b.file_offset as usize;
        let end = start
            .checked_add(b.compressed_len as usize)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "RCC1 offset overflow"))?;
        if end > bytes.len() || b.compressed_len < 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RCC1 block slice out of bounds",
            ));
        }
        let comp = &bytes[start..end];
        let expected_raw = (b.star_count as usize) * RCC1_RECORD_BYTES;
        let declared = u32::from_le_bytes([comp[0], comp[1], comp[2], comp[3]]) as usize;
        if declared != expected_raw {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RCC1 block declared LZ4 size mismatch",
            ));
        }
        let raw = decompress_size_prepended(comp)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("RCC1 lz4: {e}")))?;
        hasher.update(&raw);
        all.extend(decode_block_soa(&raw, b.star_count as usize)?);
    }

    let actual = hex_32(&hasher.finalize());
    if actual != header.payload_sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "RCC1 payload_sha256 mismatch",
        ));
    }
    all.sort_unstable_by_key(|s| s.id);
    Ok(all)
}

/// Packs a standalone `catalog.json` file into a spatially indexed `catalog.rcc1` file.
pub fn pack_json_catalog_file(json_path: &Path, out_path: &Path) -> io::Result<CatalogPackReport> {
    let json_bytes = fs::read(json_path)?;
    let stars: Vec<ArchiveStar> = serde_json::from_slice(&json_bytes).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid catalog JSON {}: {e}", json_path.display()),
        )
    })?;
    let (rcc_bytes, payload_sha256) = encode_rcc1(&stars, RCC1_DEFAULT_BLOCK_STARS)?;
    let catalog_digest = crate::archive::sha256_hex(&rcc_bytes);
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(out_path, &rcc_bytes)?;

    let block_count = if stars.is_empty() {
        0
    } else {
        stars.len().div_ceil(RCC1_DEFAULT_BLOCK_STARS)
    };
    let rcc_len = rcc_bytes.len() as u64;
    let json_len = json_bytes.len() as u64;
    let bytes_per_star = if stars.is_empty() {
        0.0
    } else {
        ((rcc_len as f64 / stars.len() as f64) * 100.0).round() / 100.0
    };
    let ratio = if rcc_len > 0 {
        ((json_len as f64 / rcc_len as f64) * 100.0).round() / 100.0
    } else {
        0.0
    };

    Ok(CatalogPackReport {
        input_path: json_path.display().to_string(),
        output_path: out_path.display().to_string(),
        star_count: stars.len(),
        block_count,
        json_bytes: json_len,
        rcc1_bytes: rcc_len,
        bytes_per_star,
        compression_ratio: ratio,
        catalog_digest,
        payload_sha256,
    })
}

fn ra_interval_overlaps(ra_q: f64, pad: f64, b_min: f64, b_max: f64) -> bool {
    if pad >= 180.0 {
        return true;
    }
    // Check direct interval and ±360 deg wrapped intervals so 0°/360° crossings never miss.
    for shift in [-360.0, 0.0, 360.0] {
        let q = ra_q + shift;
        if q + pad >= b_min && q - pad <= b_max {
            return true;
        }
    }
    false
}

fn parse_header(hdr: &[u8]) -> io::Result<RccHeader> {
    if hdr.len() < RCC1_HEADER_BYTES || &hdr[0..4] != RCC1_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid RCC1 magic header",
        ));
    }
    let version = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
    if version != RCC1_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Unsupported RCC1 version {version}"),
        ));
    }
    let star_count = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
    let block_count = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
    let record_bytes = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]);
    let flags = u32::from_le_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]);
    if star_count as usize > MAX_CATALOG_STARS
        || block_count as usize > MAX_BLOCK_COUNT
        || record_bytes as usize != RCC1_RECORD_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "RCC1 header bounds invalid: stars={star_count}, blocks={block_count}, rec={record_bytes}"
            ),
        ));
    }
    let f64_at = |o: usize| {
        f64::from_le_bytes([
            hdr[o],
            hdr[o + 1],
            hdr[o + 2],
            hdr[o + 3],
            hdr[o + 4],
            hdr[o + 5],
            hdr[o + 6],
            hdr[o + 7],
        ])
    };
    let mut sha = [0u8; 32];
    sha.copy_from_slice(&hdr[56..88]);

    Ok(RccHeader {
        version,
        star_count,
        block_count,
        record_bytes,
        flags,
        ra_min: f64_at(24),
        ra_max: f64_at(32),
        dec_min: f64_at(40),
        dec_max: f64_at(48),
        payload_sha256: hex_32(&sha),
    })
}

fn parse_dir_entry(b: &[u8]) -> RccBlockEntry {
    let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    let f64_at = |o: usize| {
        f64::from_le_bytes([
            b[o],
            b[o + 1],
            b[o + 2],
            b[o + 3],
            b[o + 4],
            b[o + 5],
            b[o + 6],
            b[o + 7],
        ])
    };
    let u64_at = |o: usize| {
        u64::from_le_bytes([
            b[o],
            b[o + 1],
            b[o + 2],
            b[o + 3],
            b[o + 4],
            b[o + 5],
            b[o + 6],
            b[o + 7],
        ])
    };
    RccBlockEntry {
        star_offset: u32_at(0),
        star_count: u32_at(4),
        min_star_id: u32_at(8),
        max_star_id: u32_at(12),
        ra_min: f64_at(16),
        ra_max: f64_at(24),
        dec_min: f64_at(32),
        dec_max: f64_at(40),
        file_offset: u64_at(48),
        compressed_len: u32_at(56),
    }
}

fn hex_32(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}
