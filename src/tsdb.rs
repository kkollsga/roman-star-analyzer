use crate::archive::{
    f16_bits_to_f32, f32_to_f16_bits, ApertureChoice, ArchiveEpochEntry, ArchiveManifest,
    ArchiveStar, RawStarEpoch, RomanArchive,
};
use lz4_flex::{compress_prepend_size, decompress_size_prepended};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub const RCTS1_MAGIC: &[u8; 4] = b"RCTS";
pub const RCTS1_VERSION: u32 = 1;
pub const RCTS1_HEADER_BYTES: usize = 80;
pub const RCTS1_EPOCH_ENTRY_BYTES: usize = 24;
pub const RCTS1_BLOCK_DIR_BYTES: usize = 20;
pub const RCTS1_ESCAPE_BYTES: usize = 20;
pub const RCTS1_DELTA_RECORD_BYTES: usize = 11;
pub const RCTS1_DEFAULT_BLOCK_STARS: usize = 512;

const MAX_STARS: usize = 200_000_000;
const MAX_EPOCHS: usize = 1_000_000;
const MAX_BLOCKS: usize = 1_000_000;
const MAX_BLOCK_COMP_BYTES: usize = 64 * 1024 * 1024;
const MAX_ESCAPES: usize = 10_000_000;

const DELTA_SCALE: f64 = 10_000.0; // 0.01% = 0.1 mmag steps
const DELTA_ESCAPE_SENTINEL: i16 = i16::MIN;

pub const FLAG_IN_BOUNDS: u8 = 1 << 0;
pub const FLAG_CLEAN_R15: u8 = 1 << 1;
pub const FLAG_CLEAN_R25: u8 = 1 << 2;
pub const FLAG_CLEAN_R35: u8 = 1 << 3;
pub const FLAG_HAS_ESCAPE: u8 = 1 << 4;

/// Metadata stored per epoch in the `RCTS1` epoch table.
#[derive(Debug, Clone, Copy)]
pub struct RctsEpochMeta {
    pub hours_since_start: f64,
    pub zeropoint_r25: f64,
    pub align_rms_px: f32,
    pub flags: u32,
}

#[derive(Debug, Clone, Copy)]
struct RctsBlockDirEntry {
    start_star_id: u32,
    star_count: u32,
    file_offset: u64,
    compressed_len: u32,
}

/// Exact `f32` fallback record for rare epochs where relative flux deviates by `> ±327%`
/// (e.g., high-magnification gravitational microlensing spikes).
#[derive(Debug, Clone, Copy)]
struct RctsEscapeEntry {
    star_id: u32,
    epoch_idx: u32,
    rel_r15: f32,
    rel_r25: f32,
    rel_r35: f32,
}

/// Decoded single-star multi-epoch light curve retrieved in O(1) disk seek from `timeseries.rcts1`.
#[derive(Debug, Clone)]
pub struct StarTimeSeries {
    pub star_id: usize,
    pub base_flux_r15: f32,
    pub base_flux_r25: f32,
    pub base_flux_r35: f32,
    pub points: Vec<StarEpochPoint>,
}

#[derive(Debug, Clone, Copy)]
pub struct StarEpochPoint {
    pub epoch_idx: usize,
    pub hours: f64,
    pub align_rms_px: f32,
    pub rel_r15: f32,
    pub rel_r25: f32,
    pub rel_r35: f32,
    pub rel_err_r25: f32,
    pub dx_px: f32,
    pub dy_px: f32,
    pub dq_clean_r15: bool,
    pub dq_clean_r25: bool,
    pub dq_clean_r35: bool,
}

/// Snapshot-bound sidecar metadata stored alongside `timeseries.rcts1` so lookups automatically
/// detect stale `RCTS1` files after incremental epoch ingestion or catalog regeneration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RctsSidecarMeta {
    pub catalog_digest: String,
    pub snapshot_digest: String,
    pub star_count: usize,
    pub epoch_count: usize,
    pub payload_sha256: String,
    #[serde(default)]
    pub file_bytes: u64,
}

/// Returns true ONLY if `timeseries.rcts1` and its snapshot-bound sidecar match the archive's
/// current `manifest.json` catalog digest, snapshot digest, star count, accepted epoch count,
/// AND the opened `RCTS1` file header's `payload_sha256`, dimensions, and byte size.
pub fn rcts1_matches_manifest(archive: &RomanArchive, manifest: &ArchiveManifest) -> bool {
    let rcts_path = archive.root().join("timeseries.rcts1");
    let meta_path = archive.root().join("timeseries.rcts1.meta.json");
    if !rcts_path.exists() || !meta_path.exists() {
        return false;
    }
    let Ok(bytes) = fs::read(&meta_path) else {
        return false;
    };
    let Ok(meta) = serde_json::from_slice::<RctsSidecarMeta>(&bytes) else {
        return false;
    };
    let accepted_count = manifest
        .epochs
        .iter()
        .filter(|e| e.alignment_accepted)
        .count();
    let cat_ok = !meta.catalog_digest.is_empty() && meta.catalog_digest == manifest.catalog_digest;
    let snap_ok =
        !meta.snapshot_digest.is_empty() && meta.snapshot_digest == manifest.snapshot_digest;
    if !(cat_ok
        && snap_ok
        && !meta.payload_sha256.is_empty()
        && meta.epoch_count == accepted_count
        && meta.star_count == manifest.master_stars_count)
    {
        return false;
    }
    if meta.file_bytes > 0 {
        let actual_len = fs::metadata(&rcts_path).map(|m| m.len()).unwrap_or(0);
        if actual_len != meta.file_bytes {
            return false;
        }
    }
    // Verify the actual RCTS1 header payload digest & dimensions so a swapped file is rejected!
    let Ok(rdr) = RctsReader::open(&rcts_path) else {
        return false;
    };
    rdr.payload_sha256 == meta.payload_sha256
        && rdr.star_count == manifest.master_stars_count
        && rdr.epoch_count == accepted_count
}

/// Removes any packed `timeseries.rcts1` and its sidecar metadata (called on incremental ingest
/// so lookups never read stale pre-append time series).
pub fn invalidate_rcts1(archive: &RomanArchive) {
    let _ = fs::remove_file(archive.root().join("timeseries.rcts1"));
    let _ = fs::remove_file(archive.root().join("timeseries.rcts1.meta.json"));
}

/// Summary returned when compacting epoch-major `RCE3` shards into star-major `RCTS1`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TsdbPackReport {
    pub output_path: String,
    pub star_count: usize,
    pub epoch_count: usize,
    pub block_count: usize,
    pub escape_count: usize,
    pub rce2_bytes_total: u64,
    pub rcts1_bytes: u64,
    pub bytes_per_star_epoch: f64,
    pub compression_vs_rce2: f64,
    pub payload_sha256: String,
}

/// Compacts all alignment-accepted `RCE2` epoch files in `archive` into a star-major,
/// delta-vs-base LZ4 `timeseries.rcts1` lookup database.
pub fn pack_archive_to_rcts1(archive: &RomanArchive) -> io::Result<TsdbPackReport> {
    let manifest = archive.load_manifest()?;
    let catalog = archive.load_catalog()?;
    let accepted: Vec<&ArchiveEpochEntry> = manifest
        .epochs
        .iter()
        .filter(|e| e.alignment_accepted)
        .collect();
    if accepted.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "No alignment-accepted epochs available to compact into RCTS1",
        ));
    }

    let mut rce2_bytes_total = 0u64;
    let mut epoch_records: Vec<Vec<RawStarEpoch>> = Vec::with_capacity(accepted.len());
    for ep in &accepted {
        let full = archive.resolve_safe_rel(&ep.epoch_file)?;
        rce2_bytes_total += fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
        epoch_records.push(archive.load_epoch_records(&ep.epoch_file)?);
    }

    let epoch_metas: Vec<RctsEpochMeta> = accepted
        .iter()
        .map(|ep| RctsEpochMeta {
            hours_since_start: ep.hours_since_start,
            zeropoint_r25: if ep.zeropoint_r25_est.is_finite() && ep.zeropoint_r25_est > 0.1 {
                ep.zeropoint_r25_est
            } else {
                1.0
            },
            align_rms_px: ep.align_rms_px as f32,
            flags: 1,
        })
        .collect();

    let (bytes, payload_sha256, escape_count, block_count) = encode_rcts1(
        &catalog,
        &epoch_metas,
        &epoch_records,
        RCTS1_DEFAULT_BLOCK_STARS,
    )?;

    let out_path = archive.root().join("timeseries.rcts1");
    let pid = std::process::id();
    let tmp = out_path.with_extension(format!("tmp.{pid}"));
    fs::write(&tmp, &bytes)?;
    fs::rename(&tmp, &out_path)?;

    let sidecar = RctsSidecarMeta {
        catalog_digest: manifest.catalog_digest.clone(),
        snapshot_digest: manifest.snapshot_digest.clone(),
        star_count: catalog.len(),
        epoch_count: accepted.len(),
        payload_sha256: payload_sha256.clone(),
        file_bytes: bytes.len() as u64,
    };
    let meta_path = archive.root().join("timeseries.rcts1.meta.json");
    let meta_tmp = archive
        .root()
        .join(format!("timeseries.rcts1.meta.tmp.{pid}"));
    fs::write(
        &meta_tmp,
        serde_json::to_vec_pretty(&sidecar).map_err(io::Error::other)?,
    )?;
    fs::rename(&meta_tmp, &meta_path)?;

    let rcts1_bytes = bytes.len() as u64;
    let total_pts = (catalog.len() * accepted.len()).max(1);
    let bytes_per_star_epoch = ((rcts1_bytes as f64 / total_pts as f64) * 100.0).round() / 100.0;
    let compression_vs_rce2 = if rcts1_bytes > 0 {
        ((rce2_bytes_total as f64 / rcts1_bytes as f64) * 100.0).round() / 100.0
    } else {
        0.0
    };

    Ok(TsdbPackReport {
        output_path: out_path.display().to_string(),
        star_count: catalog.len(),
        epoch_count: accepted.len(),
        block_count,
        escape_count,
        rce2_bytes_total,
        rcts1_bytes,
        bytes_per_star_epoch,
        compression_vs_rce2,
        payload_sha256,
    })
}

/// Encodes star-major delta-vs-base light curves into an `RCTS1` byte buffer.
pub fn encode_rcts1(
    catalog: &[ArchiveStar],
    epochs: &[RctsEpochMeta],
    epoch_records: &[Vec<RawStarEpoch>],
    stars_per_block: usize,
) -> io::Result<(Vec<u8>, String, usize, usize)> {
    let n_stars = catalog.len();
    let n_epochs = epochs.len();
    if n_stars > MAX_STARS || n_epochs > MAX_EPOCHS || n_epochs == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("RCTS1 dimensions {n_stars}x{n_epochs} out of bounds"),
        ));
    }
    let blk_stars = stars_per_block.clamp(16, 4096);
    let block_count = if n_stars == 0 {
        0
    } else {
        n_stars.div_ceil(blk_stars)
    };

    let epoch_table_offset = RCTS1_HEADER_BYTES as u64;
    let epoch_table_bytes = n_epochs * RCTS1_EPOCH_ENTRY_BYTES;
    let block_dir_offset = epoch_table_offset + epoch_table_bytes as u64;
    let block_dir_bytes = block_count * RCTS1_BLOCK_DIR_BYTES;
    let mut cur_offset = block_dir_offset + block_dir_bytes as u64;

    let mut dir_entries = Vec::with_capacity(block_count);
    let mut comp_blocks: Vec<Vec<u8>> = Vec::with_capacity(block_count);
    let mut escapes: Vec<RctsEscapeEntry> = Vec::new();
    let mut payload_hasher = Sha256::new();

    for bi in 0..block_count {
        let s0 = bi * blk_stars;
        let s1 = (s0 + blk_stars).min(n_stars);
        let ns = s1 - s0;

        // 1. Compute per-star calibrated baseline medians strictly across DQ-clean epochs,
        //    falling back to catalog `ref_flux_*` when zero DQ-clean epochs exist (exact parity
        //    with `lookup_object` & `reanalyze_archive`).
        let mut bases = vec![[1.0f32; 3]; ns];
        for (local_i, sid) in (s0..s1).enumerate() {
            let star = &catalog[sid];
            let mut f15_clean = Vec::with_capacity(n_epochs);
            let mut f25_clean = Vec::with_capacity(n_epochs);
            let mut f35_clean = Vec::with_capacity(n_epochs);
            for ei in 0..n_epochs {
                let zp = epochs[ei].zeropoint_r25 as f32;
                if let Some(r) = epoch_records[ei].get(sid) {
                    if r.dq_clean(ApertureChoice::R15) && r.flux_r15.is_finite() && r.flux_r15 > 0.0
                    {
                        f15_clean.push(r.flux_r15 * zp);
                    }
                    if r.dq_clean(ApertureChoice::R25) && r.flux_r25.is_finite() && r.flux_r25 > 0.0
                    {
                        f25_clean.push(r.flux_r25 * zp);
                    }
                    if r.dq_clean(ApertureChoice::R35) && r.flux_r35.is_finite() && r.flux_r35 > 0.0
                    {
                        f35_clean.push(r.flux_r35 * zp);
                    }
                }
            }
            bases[local_i] = [
                median_or(&mut f15_clean, star.ref_flux_r15.max(1e-6)),
                median_or(&mut f25_clean, star.ref_flux_r25.max(1e-6)),
                median_or(&mut f35_clean, star.ref_flux_r35.max(1e-6)),
            ];
        }

        // 2. Pack star-major block: [ns * 12 B bases] + [11 byte-transposed SoA planes of ns * n_epochs].
        let n_cells = ns * n_epochs;
        let base_bytes = ns * 12;
        let mut raw = vec![0u8; base_bytes + n_cells * RCTS1_DELTA_RECORD_BYTES];
        for (local_i, b) in bases.iter().enumerate() {
            let o = local_i * 12;
            raw[o..o + 4].copy_from_slice(&b[0].to_le_bytes());
            raw[o + 4..o + 8].copy_from_slice(&b[1].to_le_bytes());
            raw[o + 8..o + 12].copy_from_slice(&b[2].to_le_bytes());
        }

        let mut rec = [0u8; RCTS1_DELTA_RECORD_BYTES];
        for (local_i, sid) in (s0..s1).enumerate() {
            let [b15, b25, b35] = bases[local_i];
            for ei in 0..n_epochs {
                let zp = epochs[ei].zeropoint_r25 as f32;
                let r = epoch_records[ei].get(sid).copied().unwrap_or_default();
                let rel15 = (r.flux_r15 * zp / b15).clamp(0.0, 1000.0);
                let rel25 = (r.flux_r25 * zp / b25).clamp(0.0, 1000.0);
                let rel35 = (r.flux_r35 * zp / b35).clamp(0.0, 1000.0);
                let rel_err = ((r.err_r25 * zp / b25).hypot(0.006)).max(0.002);

                let mut fl = 0u8;
                if r.in_bounds() {
                    fl |= FLAG_IN_BOUNDS;
                }
                if r.dq_clean(ApertureChoice::R15) && r.flux_r15 > 0.0 {
                    fl |= FLAG_CLEAN_R15;
                }
                if r.dq_clean(ApertureChoice::R25) && r.flux_r25 > 0.0 {
                    fl |= FLAG_CLEAN_R25;
                }
                if r.dq_clean(ApertureChoice::R35) && r.flux_r35 > 0.0 {
                    fl |= FLAG_CLEAN_R35;
                }

                let (d15, esc1) = quantize_delta(rel15);
                let (d25, esc2) = quantize_delta(rel25);
                let (d35, esc3) = quantize_delta(rel35);
                if esc1 || esc2 || esc3 {
                    fl |= FLAG_HAS_ESCAPE;
                    escapes.push(RctsEscapeEntry {
                        star_id: sid as u32,
                        epoch_idx: ei as u32,
                        rel_r15: rel15,
                        rel_r25: rel25,
                        rel_r35: rel35,
                    });
                }

                let dx_q = (r.dx_px * 100.0).round().clamp(-127.0, 127.0) as i8;
                let dy_q = (r.dy_px * 100.0).round().clamp(-127.0, 127.0) as i8;

                rec[0..2].copy_from_slice(&d15.to_le_bytes());
                rec[2..4].copy_from_slice(&d25.to_le_bytes());
                rec[4..6].copy_from_slice(&d35.to_le_bytes());
                rec[6..8].copy_from_slice(&f32_to_f16_bits(rel_err).to_le_bytes());
                rec[8] = dx_q as u8;
                rec[9] = dy_q as u8;
                rec[10] = fl;

                let cell = local_i * n_epochs + ei;
                for (plane, &byte) in rec.iter().enumerate() {
                    raw[base_bytes + plane * n_cells + cell] = byte;
                }
            }
        }

        payload_hasher.update(&raw);
        let comp = compress_prepend_size(&raw);
        let comp_len = comp.len() as u32;
        dir_entries.push(RctsBlockDirEntry {
            start_star_id: s0 as u32,
            star_count: ns as u32,
            file_offset: cur_offset,
            compressed_len: comp_len,
        });
        cur_offset += comp_len as u64;
        comp_blocks.push(comp);
    }

    let escape_table_offset = cur_offset;
    let payload_digest = payload_hasher.finalize();
    let payload_hex = hex_32(&payload_digest);

    let total_len = escape_table_offset as usize + 4 + escapes.len() * RCTS1_ESCAPE_BYTES;
    let mut out = Vec::with_capacity(total_len);

    // Header (80 bytes)
    out.extend_from_slice(RCTS1_MAGIC);
    out.extend_from_slice(&RCTS1_VERSION.to_le_bytes());
    out.extend_from_slice(&(n_stars as u32).to_le_bytes());
    out.extend_from_slice(&(n_epochs as u32).to_le_bytes());
    out.extend_from_slice(&(block_count as u32).to_le_bytes());
    out.extend_from_slice(&(blk_stars as u32).to_le_bytes());
    out.extend_from_slice(&epoch_table_offset.to_le_bytes());
    out.extend_from_slice(&block_dir_offset.to_le_bytes());
    out.extend_from_slice(&escape_table_offset.to_le_bytes());
    out.extend_from_slice(&payload_digest);
    debug_assert_eq!(out.len(), RCTS1_HEADER_BYTES);

    // Epoch table
    for e in epochs {
        out.extend_from_slice(&e.hours_since_start.to_le_bytes());
        out.extend_from_slice(&e.zeropoint_r25.to_le_bytes());
        out.extend_from_slice(&e.align_rms_px.to_le_bytes());
        out.extend_from_slice(&e.flags.to_le_bytes());
    }

    // Block directory
    for d in &dir_entries {
        out.extend_from_slice(&d.start_star_id.to_le_bytes());
        out.extend_from_slice(&d.star_count.to_le_bytes());
        out.extend_from_slice(&d.file_offset.to_le_bytes());
        out.extend_from_slice(&d.compressed_len.to_le_bytes());
    }

    // Compressed blocks
    for c in comp_blocks {
        out.extend_from_slice(&c);
    }

    // Escape table
    out.extend_from_slice(&(escapes.len() as u32).to_le_bytes());
    for esc in &escapes {
        out.extend_from_slice(&esc.star_id.to_le_bytes());
        out.extend_from_slice(&esc.epoch_idx.to_le_bytes());
        out.extend_from_slice(&esc.rel_r15.to_le_bytes());
        out.extend_from_slice(&esc.rel_r25.to_le_bytes());
        out.extend_from_slice(&esc.rel_r35.to_le_bytes());
    }

    Ok((out, payload_hex, escapes.len(), block_count))
}

/// O(1) random-access reader for `timeseries.rcts1`: extracts any single star's complete
/// multi-epoch light curve across hundreds or thousands of epochs in a single disk seek.
pub struct RctsReader {
    file: File,
    pub star_count: usize,
    pub epoch_count: usize,
    pub stars_per_block: usize,
    pub payload_sha256: String,
    pub epochs: Vec<RctsEpochMeta>,
    blocks: Vec<RctsBlockDirEntry>,
    escapes: HashMap<(u32, u32), [f32; 3]>,
}

impl RctsReader {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < RCTS1_HEADER_BYTES as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "File too small for RCTS1 header",
            ));
        }
        let mut hdr = [0u8; RCTS1_HEADER_BYTES];
        file.read_exact(&mut hdr)?;
        if &hdr[0..4] != RCTS1_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid RCTS1 magic",
            ));
        }
        let version = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        if version != RCTS1_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Unsupported RCTS1 version {version}"),
            ));
        }
        let star_count = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
        let epoch_count = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
        let block_count = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]) as usize;
        let stars_per_block = u32::from_le_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]) as usize;
        let epoch_table_offset = u64::from_le_bytes([
            hdr[24], hdr[25], hdr[26], hdr[27], hdr[28], hdr[29], hdr[30], hdr[31],
        ]);
        let block_dir_offset = u64::from_le_bytes([
            hdr[32], hdr[33], hdr[34], hdr[35], hdr[36], hdr[37], hdr[38], hdr[39],
        ]);
        let escape_table_offset = u64::from_le_bytes([
            hdr[40], hdr[41], hdr[42], hdr[43], hdr[44], hdr[45], hdr[46], hdr[47],
        ]);
        let payload_sha256 = hex_32(&hdr[48..80]);

        if star_count > MAX_STARS
            || epoch_count > MAX_EPOCHS
            || block_count > MAX_BLOCKS
            || stars_per_block == 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RCTS1 header dimensions out of bounds",
            ));
        }

        // Read epoch table
        file.seek(SeekFrom::Start(epoch_table_offset))?;
        let mut ep_buf = vec![0u8; epoch_count * RCTS1_EPOCH_ENTRY_BYTES];
        file.read_exact(&mut ep_buf)?;
        let mut epochs = Vec::with_capacity(epoch_count);
        for c in ep_buf.as_chunks::<RCTS1_EPOCH_ENTRY_BYTES>().0 {
            epochs.push(RctsEpochMeta {
                hours_since_start: f64::from_le_bytes([
                    c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7],
                ]),
                zeropoint_r25: f64::from_le_bytes([
                    c[8], c[9], c[10], c[11], c[12], c[13], c[14], c[15],
                ]),
                align_rms_px: f32::from_le_bytes([c[16], c[17], c[18], c[19]]),
                flags: u32::from_le_bytes([c[20], c[21], c[22], c[23]]),
            });
        }

        // Read block directory
        file.seek(SeekFrom::Start(block_dir_offset))?;
        let mut dir_buf = vec![0u8; block_count * RCTS1_BLOCK_DIR_BYTES];
        file.read_exact(&mut dir_buf)?;
        let mut blocks = Vec::with_capacity(block_count);
        for c in dir_buf.as_chunks::<RCTS1_BLOCK_DIR_BYTES>().0 {
            let e = RctsBlockDirEntry {
                start_star_id: u32::from_le_bytes([c[0], c[1], c[2], c[3]]),
                star_count: u32::from_le_bytes([c[4], c[5], c[6], c[7]]),
                file_offset: u64::from_le_bytes([
                    c[8], c[9], c[10], c[11], c[12], c[13], c[14], c[15],
                ]),
                compressed_len: u32::from_le_bytes([c[16], c[17], c[18], c[19]]),
            };
            if e.compressed_len as usize > MAX_BLOCK_COMP_BYTES
                || e.file_offset.saturating_add(e.compressed_len as u64) > file_len
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "RCTS1 block entry out of bounds",
                ));
            }
            blocks.push(e);
        }

        // Read escape table
        let mut escapes = HashMap::new();
        if escape_table_offset + 4 <= file_len {
            file.seek(SeekFrom::Start(escape_table_offset))?;
            let mut cnt_buf = [0u8; 4];
            file.read_exact(&mut cnt_buf)?;
            let n_esc = u32::from_le_bytes(cnt_buf) as usize;
            if n_esc > MAX_ESCAPES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "RCTS1 escape table count exceeds limit",
                ));
            }
            let mut esc_buf = vec![0u8; n_esc * RCTS1_ESCAPE_BYTES];
            file.read_exact(&mut esc_buf)?;
            for c in esc_buf.as_chunks::<RCTS1_ESCAPE_BYTES>().0 {
                let sid = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                let ei = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
                let r15 = f32::from_le_bytes([c[8], c[9], c[10], c[11]]);
                let r25 = f32::from_le_bytes([c[12], c[13], c[14], c[15]]);
                let r35 = f32::from_le_bytes([c[16], c[17], c[18], c[19]]);
                escapes.insert((sid, ei), [r15, r25, r35]);
            }
        }

        Ok(Self {
            file,
            star_count,
            epoch_count,
            stars_per_block,
            payload_sha256,
            epochs,
            blocks,
            escapes,
        })
    }

    /// O(1) disk seek: reads and decodes ONLY the single block containing `star_id`.
    pub fn load_star(&mut self, star_id: usize) -> io::Result<StarTimeSeries> {
        if star_id >= self.star_count {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("Star #{star_id} out of range (count={})", self.star_count),
            ));
        }
        let bi = star_id / self.stars_per_block;
        let b = self.blocks[bi];
        let local_i = star_id - b.start_star_id as usize;
        let ns = b.star_count as usize;
        let n_epochs = self.epoch_count;
        let n_cells = ns * n_epochs;
        let base_bytes = ns * 12;
        let expected_raw = base_bytes + n_cells * RCTS1_DELTA_RECORD_BYTES;

        self.file.seek(SeekFrom::Start(b.file_offset))?;
        let mut comp = vec![0u8; b.compressed_len as usize];
        self.file.read_exact(&mut comp)?;
        if comp.len() < 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RCTS1 block truncated",
            ));
        }
        let declared = u32::from_le_bytes([comp[0], comp[1], comp[2], comp[3]]) as usize;
        if declared != expected_raw {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("RCTS1 block size mismatch: {declared} != {expected_raw}"),
            ));
        }
        let raw = decompress_size_prepended(&comp)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("RCTS1 lz4: {e}")))?;

        let bo = local_i * 12;
        let base_flux_r15 = f32::from_le_bytes([raw[bo], raw[bo + 1], raw[bo + 2], raw[bo + 3]]);
        let base_flux_r25 =
            f32::from_le_bytes([raw[bo + 4], raw[bo + 5], raw[bo + 6], raw[bo + 7]]);
        let base_flux_r35 =
            f32::from_le_bytes([raw[bo + 8], raw[bo + 9], raw[bo + 10], raw[bo + 11]]);

        let mut points = Vec::with_capacity(n_epochs);
        let mut rec = [0u8; RCTS1_DELTA_RECORD_BYTES];
        for ei in 0..n_epochs {
            let cell = local_i * n_epochs + ei;
            for (plane, slot) in rec.iter_mut().enumerate() {
                *slot = raw[base_bytes + plane * n_cells + cell];
            }
            let d15 = i16::from_le_bytes([rec[0], rec[1]]);
            let d25 = i16::from_le_bytes([rec[2], rec[3]]);
            let d35 = i16::from_le_bytes([rec[4], rec[5]]);
            let rel_err_r25 = f16_bits_to_f32(u16::from_le_bytes([rec[6], rec[7]]));
            let dx_px = (rec[8] as i8) as f32 / 100.0;
            let dy_px = (rec[9] as i8) as f32 / 100.0;
            let fl = rec[10];

            let (mut rel_r15, mut rel_r25, mut rel_r35) = (
                1.0 + d15 as f32 / DELTA_SCALE as f32,
                1.0 + d25 as f32 / DELTA_SCALE as f32,
                1.0 + d35 as f32 / DELTA_SCALE as f32,
            );
            if (fl & FLAG_HAS_ESCAPE) != 0 {
                if let Some(&[e15, e25, e35]) = self.escapes.get(&(star_id as u32, ei as u32)) {
                    rel_r15 = e15;
                    rel_r25 = e25;
                    rel_r35 = e35;
                }
            }

            let em = self.epochs[ei];
            points.push(StarEpochPoint {
                epoch_idx: ei,
                hours: em.hours_since_start,
                align_rms_px: em.align_rms_px,
                rel_r15,
                rel_r25,
                rel_r35,
                rel_err_r25,
                dx_px,
                dy_px,
                dq_clean_r15: (fl & FLAG_CLEAN_R15) != 0,
                dq_clean_r25: (fl & FLAG_CLEAN_R25) != 0,
                dq_clean_r35: (fl & FLAG_CLEAN_R35) != 0,
            });
        }

        Ok(StarTimeSeries {
            star_id,
            base_flux_r15,
            base_flux_r25,
            base_flux_r35,
            points,
        })
    }
}

#[inline]
fn quantize_delta(rel: f32) -> (i16, bool) {
    let q = ((rel as f64 - 1.0) * DELTA_SCALE).round();
    if !q.is_finite() || q <= (i16::MIN as f64) + 1.0 || q >= (i16::MAX as f64) {
        (DELTA_ESCAPE_SENTINEL, true)
    } else {
        (q as i16, false)
    }
}

fn median_or(vals: &mut [f32], fallback: f32) -> f32 {
    if vals.is_empty() {
        return fallback;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    vals[vals.len() / 2]
}

fn hex_32(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

// =============================================================================
// Phase 3: Streaming Star-Major `RCTS2` Archive (PSF + DIA + Exact Precision)
// =============================================================================
//
// Solves all three Phase 3 limitations of `RCTS1`:
// 1. Streams epochs in bounded star blocks (`<= 300 MB` RAM even for 100k stars x 8,390 GBTDS epochs).
// 2. Stores calibrated `r15`, `r25`, `r35`, `psf`, and `dia` fluxes + exact propagated uncertainties
//    (NO hardcoded 0.6% error floor!).
// 3. Supports `Rcts2Reader::read_block(bi)` so `reanalyze_archive` scans star-major blocks in
//    1 sequential read per block instead of re-decoding every epoch file per block.

pub const RCTS2_MAGIC: &[u8; 4] = b"RCT2";
pub const RCTS2_VERSION: u32 = 3;
pub const RCTS2_HEADER_BYTES: usize = 80;
pub const RCTS2_RECORD_BYTES: usize = 40; // 5 fluxes (f32) + 3 errs (f32) + dx/dy (f16*2) + flags (u8) + pad (3)
pub const RCTS2_DEFAULT_BLOCK_STARS: usize = 1024;

pub const RCTS2_FLAG_IN_BOUNDS: u8 = 1 << 0;
pub const RCTS2_FLAG_CLEAN_R15: u8 = 1 << 1;
pub const RCTS2_FLAG_CLEAN_R25: u8 = 1 << 2;
pub const RCTS2_FLAG_CLEAN_R35: u8 = 1 << 3;
pub const RCTS2_FLAG_CLEAN_PSF: u8 = 1 << 4;
pub const RCTS2_FLAG_HAS_DIA: u8 = 1 << 5;

/// One raw un-zeropointed star-epoch measurement stored in star-major `RCTS2` (full f32 flux &
/// error precision across all 5 apertures including `err_dia`, preserving sub-mmag / 100 ppm
/// sensitivity with zero artificial error floor and exact Pass 2 / Pass 3 zeropoint parity).
#[derive(Debug, Clone, Copy, Default)]
pub struct Rcts2Point {
    pub flux_r15: f32,
    pub flux_r25: f32,
    pub flux_r35: f32,
    pub flux_psf: f32,
    pub flux_dia: f32,
    pub err_r25: f32,
    pub err_psf: f32,
    pub err_dia: f32,
    pub dx_px: f32,
    pub dy_px: f32,
    pub flags: u8,
}

impl Rcts2Point {
    #[inline]
    pub fn flux(&self, ap: ApertureChoice) -> f32 {
        match ap {
            ApertureChoice::R15 => self.flux_r15,
            ApertureChoice::R25 => self.flux_r25,
            ApertureChoice::R35 => self.flux_r35,
            ApertureChoice::Psf => {
                if self.flux_psf.is_finite() && self.flux_psf > 0.0 {
                    self.flux_psf
                } else {
                    self.flux_r25
                }
            }
            ApertureChoice::Dia => {
                if (self.flags & RCTS2_FLAG_HAS_DIA) != 0
                    && self.flux_dia.is_finite()
                    && self.flux_dia > 0.0
                {
                    self.flux_dia
                } else {
                    self.flux_psf
                }
            }
        }
    }

    #[inline]
    pub fn err(&self, ap: ApertureChoice) -> f32 {
        match ap {
            ApertureChoice::Psf => {
                if self.err_psf.is_finite() && self.err_psf > 0.0 {
                    self.err_psf
                } else {
                    self.err_r25
                }
            }
            ApertureChoice::Dia => {
                if (self.flags & RCTS2_FLAG_HAS_DIA) != 0
                    && self.err_dia.is_finite()
                    && self.err_dia > 0.0
                {
                    self.err_dia
                } else if self.err_psf.is_finite() && self.err_psf > 0.0 {
                    self.err_psf
                } else {
                    self.err_r25
                }
            }
            _ => self.err_r25,
        }
    }

    #[inline]
    pub fn dq_clean(&self, ap: ApertureChoice) -> bool {
        if (self.flags & RCTS2_FLAG_IN_BOUNDS) == 0 {
            return false;
        }
        match ap {
            ApertureChoice::R15 => (self.flags & RCTS2_FLAG_CLEAN_R15) != 0,
            ApertureChoice::R25 => (self.flags & RCTS2_FLAG_CLEAN_R25) != 0,
            ApertureChoice::R35 => (self.flags & RCTS2_FLAG_CLEAN_R35) != 0,
            ApertureChoice::Psf => (self.flags & RCTS2_FLAG_CLEAN_PSF) != 0,
            ApertureChoice::Dia => {
                (self.flags & RCTS2_FLAG_CLEAN_PSF) != 0 && (self.flags & RCTS2_FLAG_HAS_DIA) != 0
            }
        }
    }
}

/// Returns true ONLY if `timeseries.rcts2` and its sidecar match the archive's current manifest.
pub fn rcts2_matches_manifest(archive: &RomanArchive, manifest: &ArchiveManifest) -> bool {
    let rcts_path = archive.root().join("timeseries.rcts2");
    let meta_path = archive.root().join("timeseries.rcts2.meta.json");
    if !rcts_path.exists() || !meta_path.exists() {
        return false;
    }
    let Ok(bytes) = fs::read(&meta_path) else {
        return false;
    };
    let Ok(meta) = serde_json::from_slice::<RctsSidecarMeta>(&bytes) else {
        return false;
    };
    let accepted_count = manifest
        .epochs
        .iter()
        .filter(|e| e.alignment_accepted)
        .count();
    if manifest.catalog_digest.is_empty()
        || manifest.snapshot_digest.is_empty()
        || meta.catalog_digest != manifest.catalog_digest
        || meta.snapshot_digest != manifest.snapshot_digest
        || meta.star_count != manifest.master_stars_count
        || meta.epoch_count != accepted_count
        || meta.payload_sha256.is_empty()
        || meta.file_bytes == 0
    {
        return false;
    }
    let Ok(md) = fs::metadata(&rcts_path) else {
        return false;
    };
    if md.len() != meta.file_bytes {
        return false;
    }
    let Ok(rdr) = Rcts2Reader::open(&rcts_path) else {
        return false;
    };
    rdr.payload_sha256 == meta.payload_sha256
        && rdr.star_count == manifest.master_stars_count
        && rdr.epoch_count == accepted_count
}

/// Removes any packed `timeseries.rcts2` and its sidecar metadata on incremental ingest.
pub fn invalidate_rcts2(archive: &RomanArchive) {
    let _ = fs::remove_file(archive.root().join("timeseries.rcts2"));
    let _ = fs::remove_file(archive.root().join("timeseries.rcts2.meta.json"));
}

/// Streaming packer: compacts all alignment-accepted `RCE3` epoch files into star-major
/// `timeseries.rcts2` using bounded star blocks (`stars_per_block` stars at a time, never
/// loading all `n_stars x n_epochs` into RAM at once!).
pub fn pack_archive_to_rcts2_streaming(
    archive: &RomanArchive,
    stars_per_block: usize,
) -> io::Result<TsdbPackReport> {
    let manifest = archive.load_manifest()?;
    let catalog = archive.load_catalog()?;
    let accepted: Vec<&ArchiveEpochEntry> = manifest
        .epochs
        .iter()
        .filter(|e| e.alignment_accepted)
        .collect();
    if accepted.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "No alignment-accepted epochs available to compact into RCTS2",
        ));
    }

    let n_stars = catalog.len();
    let n_epochs = accepted.len();
    let blk_stars = stars_per_block.clamp(64, 4096);
    let block_count = if n_stars == 0 {
        0
    } else {
        n_stars.div_ceil(blk_stars)
    };

    let mut rce_bytes_total = 0u64;
    for ep in &accepted {
        let full = archive.resolve_safe_rel(&ep.epoch_file)?;
        rce_bytes_total += fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
    }

    // Fit 2D spatial zeropoint planes per epoch once (streaming 1 epoch at a time!)
    let master_idx = accepted
        .iter()
        .position(|e| e.obs_id == manifest.master_obs_id)
        .unwrap_or(0);
    let master_recs = archive.load_epoch_records(&accepted[master_idx].epoch_file)?;
    let keep_ram = n_stars.saturating_mul(n_epochs) <= 4_000_000;
    let mut ram_epochs: Vec<Vec<RawStarEpoch>> = Vec::new();
    let mut epoch_metas = Vec::with_capacity(n_epochs);

    for (ei, ep) in accepted.iter().enumerate() {
        let recs = if ei == master_idx {
            master_recs.clone()
        } else {
            archive.load_epoch_records(&ep.epoch_file)?
        };
        let zp_r25 = if ei == master_idx {
            1.0
        } else {
            crate::timeseries::compute_differential_zeropoint(
                &catalog,
                Some(&master_recs),
                &recs,
                ApertureChoice::R25,
            ) as f64
        };
        epoch_metas.push(RctsEpochMeta {
            hours_since_start: ep.hours_since_start,
            zeropoint_r25: zp_r25,
            align_rms_px: ep.align_rms_px as f32,
            flags: 3,
        });
        if keep_ram {
            ram_epochs.push(recs);
        }
    }
    drop(master_recs);

    let epoch_table_offset = RCTS2_HEADER_BYTES as u64;
    let block_dir_offset = epoch_table_offset + (n_epochs * RCTS1_EPOCH_ENTRY_BYTES) as u64;
    let mut cur_offset = block_dir_offset + (block_count * RCTS1_BLOCK_DIR_BYTES) as u64;

    let out_path = archive.root().join("timeseries.rcts2");
    let pid = std::process::id();
    let tmp_path = out_path.with_extension(format!("tmp.{pid}"));

    // Reserve header + epoch table + block dir, then stream compressed star-major blocks directly to disk!
    use std::io::Write;
    let mut out_file = File::create(&tmp_path)?;
    out_file.write_all(&vec![0u8; cur_offset as usize])?;

    let mut dir_entries = Vec::with_capacity(block_count);
    let mut payload_hasher = Sha256::new();

    for bi in 0..block_count {
        let s0 = bi * blk_stars;
        let s1 = (s0 + blk_stars).min(n_stars);
        let ns = s1 - s0;
        let n_cells = ns * n_epochs;
        let mut raw = vec![0u8; n_cells * RCTS2_RECORD_BYTES];

        for (ei, ep) in accepted.iter().enumerate() {
            let recs_guard;
            let recs: &[RawStarEpoch] = if keep_ram {
                &ram_epochs[ei]
            } else {
                recs_guard = archive.load_epoch_records(&ep.epoch_file)?;
                &recs_guard
            };
            for (local_i, sid) in (s0..s1).enumerate() {
                let r = recs.get(sid).copied().unwrap_or_default();
                let mut fl = 0u8;
                if r.in_bounds() {
                    fl |= RCTS2_FLAG_IN_BOUNDS;
                }
                if r.dq_clean(ApertureChoice::R15) {
                    fl |= RCTS2_FLAG_CLEAN_R15;
                }
                if r.dq_clean(ApertureChoice::R25) {
                    fl |= RCTS2_FLAG_CLEAN_R25;
                }
                if r.dq_clean(ApertureChoice::R35) {
                    fl |= RCTS2_FLAG_CLEAN_R35;
                }
                if r.dq_clean(ApertureChoice::Psf) {
                    fl |= RCTS2_FLAG_CLEAN_PSF;
                }
                if r.has_dia() {
                    fl |= RCTS2_FLAG_HAS_DIA;
                }

                // Store raw un-zeropointed fluxes & errors (including exact `err_dia`) so Pass 2
                // can apply either scalar `zp_scales[ei]` (`--detrend=false`) or 2D `zp_planes[ei]`
                // (`--detrend=true`) with 100% bit-for-bit parity against Pass 3 and RCE3 files!
                let mut rec = [0u8; RCTS2_RECORD_BYTES];
                rec[0..4].copy_from_slice(&r.flux_r15.to_le_bytes());
                rec[4..8].copy_from_slice(&r.flux_r25.to_le_bytes());
                rec[8..12].copy_from_slice(&r.flux_r35.to_le_bytes());
                rec[12..16].copy_from_slice(&r.flux_psf.to_le_bytes());
                rec[16..20].copy_from_slice(&r.flux_dia.to_le_bytes());
                rec[20..24].copy_from_slice(&r.err_r25.to_le_bytes());
                rec[24..28].copy_from_slice(&r.err_psf.to_le_bytes());
                rec[28..32].copy_from_slice(&r.err_dia.to_le_bytes());
                rec[32..34].copy_from_slice(&f32_to_f16_bits(r.dx_px).to_le_bytes());
                rec[34..36].copy_from_slice(&f32_to_f16_bits(r.dy_px).to_le_bytes());
                rec[36] = fl;

                let cell = local_i * n_epochs + ei;
                // Byte-transposed SoA planes inside each star-major block for high LZ4 compression!
                for (plane_i, &b) in rec.iter().enumerate() {
                    raw[plane_i * n_cells + cell] = b;
                }
            }
        }

        payload_hasher.update(&raw);
        let comp = compress_prepend_size(&raw);
        let comp_len = comp.len() as u32;
        out_file.write_all(&comp)?;
        dir_entries.push(RctsBlockDirEntry {
            start_star_id: s0 as u32,
            star_count: ns as u32,
            file_offset: cur_offset,
            compressed_len: comp_len,
        });
        cur_offset += comp_len as u64;
    }

    let payload_digest = payload_hasher.finalize();
    let payload_hex = hex_32(&payload_digest);

    // Patch final header, epoch table, and block directory at byte 0.
    let mut prefix = Vec::with_capacity(
        RCTS2_HEADER_BYTES
            + n_epochs * RCTS1_EPOCH_ENTRY_BYTES
            + block_count * RCTS1_BLOCK_DIR_BYTES,
    );
    prefix.extend_from_slice(RCTS2_MAGIC);
    prefix.extend_from_slice(&RCTS2_VERSION.to_le_bytes());
    prefix.extend_from_slice(&(n_stars as u32).to_le_bytes());
    prefix.extend_from_slice(&(n_epochs as u32).to_le_bytes());
    prefix.extend_from_slice(&(block_count as u32).to_le_bytes());
    prefix.extend_from_slice(&(blk_stars as u32).to_le_bytes());
    prefix.extend_from_slice(&epoch_table_offset.to_le_bytes());
    prefix.extend_from_slice(&block_dir_offset.to_le_bytes());
    prefix.extend_from_slice(&0u64.to_le_bytes());
    prefix.extend_from_slice(&payload_digest);
    debug_assert_eq!(prefix.len(), RCTS2_HEADER_BYTES);

    for e in &epoch_metas {
        prefix.extend_from_slice(&e.hours_since_start.to_le_bytes());
        prefix.extend_from_slice(&e.zeropoint_r25.to_le_bytes());
        prefix.extend_from_slice(&e.align_rms_px.to_le_bytes());
        prefix.extend_from_slice(&e.flags.to_le_bytes());
    }
    for d in &dir_entries {
        prefix.extend_from_slice(&d.start_star_id.to_le_bytes());
        prefix.extend_from_slice(&d.star_count.to_le_bytes());
        prefix.extend_from_slice(&d.file_offset.to_le_bytes());
        prefix.extend_from_slice(&d.compressed_len.to_le_bytes());
    }

    out_file.seek(SeekFrom::Start(0))?;
    out_file.write_all(&prefix)?;
    out_file.sync_all()?;
    drop(out_file);
    fs::rename(&tmp_path, &out_path)?;

    let rcts2_bytes = fs::metadata(&out_path)?.len();
    let sidecar = RctsSidecarMeta {
        catalog_digest: manifest.catalog_digest.clone(),
        snapshot_digest: manifest.snapshot_digest.clone(),
        star_count: n_stars,
        epoch_count: n_epochs,
        payload_sha256: payload_hex.clone(),
        file_bytes: rcts2_bytes,
    };
    let meta_path = archive.root().join("timeseries.rcts2.meta.json");
    let meta_tmp = archive
        .root()
        .join(format!("timeseries.rcts2.meta.tmp.{pid}"));
    fs::write(
        &meta_tmp,
        serde_json::to_vec_pretty(&sidecar).map_err(io::Error::other)?,
    )?;
    fs::rename(&meta_tmp, &meta_path)?;

    let total_pts = (n_stars * n_epochs).max(1);
    let bytes_per_star_epoch = ((rcts2_bytes as f64 / total_pts as f64) * 100.0).round() / 100.0;
    let compression_vs_rce2 = if rcts2_bytes > 0 {
        ((rce_bytes_total as f64 / rcts2_bytes as f64) * 100.0).round() / 100.0
    } else {
        0.0
    };

    Ok(TsdbPackReport {
        output_path: out_path.display().to_string(),
        star_count: n_stars,
        epoch_count: n_epochs,
        block_count,
        escape_count: 0,
        rce2_bytes_total: rce_bytes_total,
        rcts1_bytes: rcts2_bytes,
        bytes_per_star_epoch,
        compression_vs_rce2,
        payload_sha256: payload_hex,
    })
}

/// High-speed star-major reader for `timeseries.rcts2` (full f32 flux + PSF + DIA + exact errors).
pub struct Rcts2Reader {
    file: File,
    pub star_count: usize,
    pub epoch_count: usize,
    pub stars_per_block: usize,
    pub block_count: usize,
    pub payload_sha256: String,
    pub epochs: Vec<RctsEpochMeta>,
    blocks: Vec<RctsBlockDirEntry>,
}

impl Rcts2Reader {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < RCTS2_HEADER_BYTES as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "File too small for RCTS2 header",
            ));
        }
        let mut hdr = [0u8; RCTS2_HEADER_BYTES];
        file.read_exact(&mut hdr)?;
        if &hdr[0..4] != RCTS2_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid RCTS2 magic",
            ));
        }
        let version = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        if version != RCTS2_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Unsupported RCTS2 version {version}"),
            ));
        }
        let star_count = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
        let epoch_count = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
        let block_count = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]) as usize;
        let stars_per_block = u32::from_le_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]) as usize;
        let epoch_table_offset = u64::from_le_bytes([
            hdr[24], hdr[25], hdr[26], hdr[27], hdr[28], hdr[29], hdr[30], hdr[31],
        ]);
        let block_dir_offset = u64::from_le_bytes([
            hdr[32], hdr[33], hdr[34], hdr[35], hdr[36], hdr[37], hdr[38], hdr[39],
        ]);
        let payload_sha256 = hex_32(&hdr[48..80]);

        if star_count > MAX_STARS
            || epoch_count > MAX_EPOCHS
            || block_count > MAX_BLOCKS
            || stars_per_block == 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RCTS2 header dimensions out of bounds",
            ));
        }

        file.seek(SeekFrom::Start(epoch_table_offset))?;
        let mut ep_buf = vec![0u8; epoch_count * RCTS1_EPOCH_ENTRY_BYTES];
        file.read_exact(&mut ep_buf)?;
        let mut epochs = Vec::with_capacity(epoch_count);
        for c in ep_buf.as_chunks::<RCTS1_EPOCH_ENTRY_BYTES>().0 {
            epochs.push(RctsEpochMeta {
                hours_since_start: f64::from_le_bytes([
                    c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7],
                ]),
                zeropoint_r25: f64::from_le_bytes([
                    c[8], c[9], c[10], c[11], c[12], c[13], c[14], c[15],
                ]),
                align_rms_px: f32::from_le_bytes([c[16], c[17], c[18], c[19]]),
                flags: u32::from_le_bytes([c[20], c[21], c[22], c[23]]),
            });
        }

        file.seek(SeekFrom::Start(block_dir_offset))?;
        let mut dir_buf = vec![0u8; block_count * RCTS1_BLOCK_DIR_BYTES];
        file.read_exact(&mut dir_buf)?;
        let mut blocks = Vec::with_capacity(block_count);
        for c in dir_buf.as_chunks::<RCTS1_BLOCK_DIR_BYTES>().0 {
            let e = RctsBlockDirEntry {
                start_star_id: u32::from_le_bytes([c[0], c[1], c[2], c[3]]),
                star_count: u32::from_le_bytes([c[4], c[5], c[6], c[7]]),
                file_offset: u64::from_le_bytes([
                    c[8], c[9], c[10], c[11], c[12], c[13], c[14], c[15],
                ]),
                compressed_len: u32::from_le_bytes([c[16], c[17], c[18], c[19]]),
            };
            if e.compressed_len as usize > MAX_BLOCK_COMP_BYTES
                || e.file_offset.saturating_add(e.compressed_len as u64) > file_len
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "RCTS2 block entry out of bounds",
                ));
            }
            blocks.push(e);
        }

        Ok(Self {
            file,
            star_count,
            epoch_count,
            stars_per_block,
            block_count,
            payload_sha256,
            epochs,
            blocks,
        })
    }

    /// Reads an entire star-major block (`start_star_id`, `points[local_star][epoch]`) in ONE
    /// sequential disk read + ONE LZ4 decode — eliminating O(blocks * epochs) epoch re-reads!
    pub fn read_block(&mut self, block_idx: usize) -> io::Result<(usize, Vec<Vec<Rcts2Point>>)> {
        let b = self.blocks[block_idx];
        let ns = b.star_count as usize;
        let n_epochs = self.epoch_count;
        let n_cells = ns * n_epochs;
        let expected_raw = n_cells * RCTS2_RECORD_BYTES;

        self.file.seek(SeekFrom::Start(b.file_offset))?;
        let mut comp = vec![0u8; b.compressed_len as usize];
        self.file.read_exact(&mut comp)?;
        let raw = decompress_size_prepended(&comp)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("RCTS2 lz4: {e}")))?;
        if raw.len() != expected_raw {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "RCTS2 block raw size mismatch: {} != {expected_raw}",
                    raw.len()
                ),
            ));
        }

        let mut stars = vec![vec![Rcts2Point::default(); n_epochs]; ns];
        let mut rec = [0u8; RCTS2_RECORD_BYTES];
        for (local_i, star_pts) in stars.iter_mut().enumerate().take(ns) {
            for (ei, pt) in star_pts.iter_mut().enumerate().take(n_epochs) {
                let cell = local_i * n_epochs + ei;
                for (plane_i, slot) in rec.iter_mut().enumerate() {
                    *slot = raw[plane_i * n_cells + cell];
                }
                *pt = Rcts2Point {
                    flux_r15: f32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]),
                    flux_r25: f32::from_le_bytes([rec[4], rec[5], rec[6], rec[7]]),
                    flux_r35: f32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]),
                    flux_psf: f32::from_le_bytes([rec[12], rec[13], rec[14], rec[15]]),
                    flux_dia: f32::from_le_bytes([rec[16], rec[17], rec[18], rec[19]]),
                    err_r25: f32::from_le_bytes([rec[20], rec[21], rec[22], rec[23]]),
                    err_psf: f32::from_le_bytes([rec[24], rec[25], rec[26], rec[27]]),
                    err_dia: f32::from_le_bytes([rec[28], rec[29], rec[30], rec[31]]),
                    dx_px: f16_bits_to_f32(u16::from_le_bytes([rec[32], rec[33]])),
                    dy_px: f16_bits_to_f32(u16::from_le_bytes([rec[34], rec[35]])),
                    flags: rec[36],
                };
            }
        }
        Ok((b.start_star_id as usize, stars))
    }
}
