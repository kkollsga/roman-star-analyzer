use crate::timeseries::Affine2D;
use lz4_flex::{compress_prepend_size, decompress_size_prepended};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const ARCHIVE_SCHEMA_VERSION: u32 = 1;
const RCE_MAGIC: &[u8; 4] = b"RCE1";
const RCS_MAGIC: &[u8; 4] = b"RCS1";
pub const RCE_RECORD_BYTES: usize = 36;

/// Aperture choice when loading / re-analyzing condensed light curves from an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApertureChoice {
    /// Tight `r = 1.5 px` core aperture (highest SNR in crowded fields).
    R15,
    /// Nominal `r = 2.5 px` sub-pixel aperture (best immunity to undersampled PSF phase wobble).
    R25,
    /// Wide `r = 3.5 px` aperture (useful for blend / neighbor contamination checks).
    R35,
}

impl ApertureChoice {
    pub fn from_name(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "r15" | "1.5" | "core" => Some(Self::R15),
            "r25" | "2.5" | "nominal" => Some(Self::R25),
            "r35" | "3.5" | "wide" => Some(Self::R35),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::R15 => "r15",
            Self::R25 => "r25",
            Self::R35 => "r35",
        }
    }
}

/// Master star metadata recorded once from the reference epoch in `catalog.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveStar {
    pub id: usize,
    pub x_ref: f64,
    pub y_ref: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ra_deg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dec_deg: Option<f64>,
    pub ref_flux_r15: f32,
    pub ref_flux_r25: f32,
    pub ref_flux_r35: f32,
    pub ref_snr: f32,
    pub fwhm_px: f32,
    pub sharpness: f32,
    pub roundness: f32,
    pub psf_chi2: f32,
    pub is_extended: bool,
}

impl ArchiveStar {
    #[inline]
    pub fn ref_flux(&self, ap: ApertureChoice) -> f32 {
        match ap {
            ApertureChoice::R15 => self.ref_flux_r15,
            ApertureChoice::R25 => self.ref_flux_r25,
            ApertureChoice::R35 => self.ref_flux_r35,
        }
    }
}

/// Raw un-zeropointed per-star observables stored in `epochs/<obs_id>.rce.lz4`.
///
/// Storing three concentric sub-pixel apertures (`r = 1.5, 2.5, 3.5 px`), sky background,
/// sub-pixel centroid shifts, and the raw Roman DQ bitmask ensures future detection,
/// detrending, and blend-vetting algorithms can re-run completely offline without
/// re-downloading raw `.asdf` exposures.
#[derive(Debug, Clone, Copy, Default)]
pub struct RawStarEpoch {
    pub flux_r15: f32,
    pub flux_r25: f32,
    pub flux_r35: f32,
    pub flux_err: f32,
    pub sky_bg: f32,
    pub dx_px: f32,
    pub dy_px: f32,
    pub dq_flags: u32,
    /// Bit 0 = `dq_clean`, bit 1 = `in_bounds`.
    pub flags: u32,
}

impl RawStarEpoch {
    pub const FLAG_DQ_CLEAN: u32 = 1 << 0;
    pub const FLAG_IN_BOUNDS: u32 = 1 << 1;

    #[inline]
    pub fn dq_clean(&self) -> bool {
        (self.flags & Self::FLAG_DQ_CLEAN) != 0
    }

    #[inline]
    pub fn in_bounds(&self) -> bool {
        (self.flags & Self::FLAG_IN_BOUNDS) != 0
    }

    #[inline]
    pub fn flux(&self, ap: ApertureChoice) -> f32 {
        match ap {
            ApertureChoice::R15 => self.flux_r15,
            ApertureChoice::R25 => self.flux_r25,
            ApertureChoice::R35 => self.flux_r35,
        }
    }
}

/// Transparent ledger entry for one processed L2 exposure in `manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEpochEntry {
    pub obs_id: String,
    pub source_uri: String,
    pub start_time: String,
    pub hours_since_start: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    pub raw_bytes: u64,
    pub epoch_file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stamp_file: Option<String>,
    pub affine: Affine2D,
    pub shift_x: f64,
    pub shift_y: f64,
    pub rotation_arcsec: f64,
    pub align_rms_px: f64,
    pub matched_align_stars: usize,
    pub global_sky_bg: f32,
    pub zeropoint_r25_est: f64,
}

/// Top-level human-readable ledger (`manifest.json`) tracking every processed exposure.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveManifest {
    pub schema_version: u32,
    pub extractor_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ra_v1: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dec_v1: Option<f64>,
    pub pixel_scale_arcsec: f64,
    pub pixel_area_sr: f64,
    pub stamp_size: usize,
    pub master_obs_id: String,
    pub master_stars_count: usize,
    pub stamps_archived: bool,
    pub raw_bytes_ingested_total: u64,
    pub archive_bytes_total: u64,
    pub compression_ratio: f64,
    pub epochs: Vec<ArchiveEpochEntry>,
}

impl ArchiveManifest {
    pub fn obs_id_set(&self) -> HashSet<String> {
        self.epochs.iter().map(|e| e.obs_id.clone()).collect()
    }

    pub fn time_span_hours(&self) -> f64 {
        match (self.epochs.first(), self.epochs.last()) {
            (Some(a), Some(b)) => {
                ((b.hours_since_start - a.hours_since_start) * 10000.0).round() / 10000.0
            }
            _ => 0.0,
        }
    }
}

/// Summary printed by `roman-star-analyzer status --archive <dir>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveStatusReport {
    pub archive_dir: String,
    pub schema_version: u32,
    pub extractor_version: String,
    pub filter: Option<String>,
    pub ra_v1: Option<f64>,
    pub dec_v1: Option<f64>,
    pub master_obs_id: String,
    pub master_stars_count: usize,
    pub epochs_ingested: usize,
    pub time_span_hours: f64,
    pub time_span_days: f64,
    pub stamps_archived: bool,
    pub raw_bytes_ingested_total: u64,
    pub archive_bytes_total: u64,
    pub compression_ratio: f64,
    pub first_start_time: Option<String>,
    pub last_start_time: Option<String>,
    pub epochs: Vec<ArchiveEpochEntry>,
}

/// Handle to an on-disk condensed Roman L2 time-series archive.
pub struct RomanArchive {
    root: PathBuf,
}

impl RomanArchive {
    pub fn open_or_create(root: impl AsRef<Path>) -> io::Result<Self> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(root.join("epochs"))?;
        fs::create_dir_all(root.join("stamps"))?;
        fs::create_dir_all(root.join("analysis"))?;
        Ok(Self { root })
    }

    pub fn open_existing(root: impl AsRef<Path>) -> io::Result<Self> {
        let root = root.as_ref().to_path_buf();
        if !root.join("manifest.json").exists() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("No Roman archive manifest found at {}", root.display()),
            ));
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn analysis_dir(&self) -> PathBuf {
        self.root.join("analysis")
    }

    pub fn has_manifest(&self) -> bool {
        self.root.join("manifest.json").exists()
    }

    pub fn load_manifest(&self) -> io::Result<ArchiveManifest> {
        let bytes = fs::read(self.root.join("manifest.json"))?;
        serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("manifest.json: {e}")))
    }

    pub fn save_manifest(&self, manifest: &mut ArchiveManifest) -> io::Result<()> {
        manifest.archive_bytes_total = self.compute_archive_bytes();
        manifest.compression_ratio = if manifest.archive_bytes_total > 0 {
            ((manifest.raw_bytes_ingested_total as f64 / manifest.archive_bytes_total as f64)
                * 10.0)
                .round()
                / 10.0
        } else {
            0.0
        };
        let json = serde_json::to_vec_pretty(manifest).map_err(io::Error::other)?;
        write_atomic(&self.root.join("manifest.json"), &json)
    }

    pub fn load_catalog(&self) -> io::Result<Vec<ArchiveStar>> {
        let bytes = fs::read(self.root.join("catalog.json"))?;
        serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("catalog.json: {e}")))
    }

    pub fn save_catalog(&self, stars: &[ArchiveStar]) -> io::Result<()> {
        let json = serde_json::to_vec(stars).map_err(io::Error::other)?;
        write_atomic(&self.root.join("catalog.json"), &json)
    }

    /// Saves one epoch's packed multi-aperture observables to `epochs/<obs_id>.rce.lz4` atomically.
    pub fn save_epoch_records(&self, obs_id: &str, records: &[RawStarEpoch]) -> io::Result<String> {
        let rel = format!("epochs/{obs_id}.rce.lz4");
        let encoded = encode_epoch_records(records);
        write_atomic(&self.root.join(&rel), &encoded)?;
        Ok(rel)
    }

    /// Loads one epoch's packed multi-aperture observables from `epochs/<obs_id>.rce.lz4`.
    pub fn load_epoch_records(&self, rel_path: &str) -> io::Result<Vec<RawStarEpoch>> {
        let bytes = fs::read(self.root.join(rel_path))?;
        decode_epoch_records(&bytes)
    }

    /// Saves one epoch's `15 x 15` bilinearly aligned float16 postage-stamp cube to `stamps/<obs_id>.stamps.lz4`.
    pub fn save_epoch_stamps(
        &self,
        obs_id: &str,
        stamp_size: usize,
        stamps: &[Vec<f32>],
    ) -> io::Result<String> {
        let rel = format!("stamps/{obs_id}.stamps.lz4");
        let encoded = encode_stamp_cube(stamp_size, stamps);
        write_atomic(&self.root.join(&rel), &encoded)?;
        Ok(rel)
    }

    /// Loads one epoch's float16 postage-stamp cube back into `Vec<Vec<f32>>`.
    pub fn load_epoch_stamps(&self, rel_path: &str) -> io::Result<(usize, Vec<Vec<f32>>)> {
        let bytes = fs::read(self.root.join(rel_path))?;
        decode_stamp_cube(&bytes)
    }

    /// Returns a transparent status ledger of all exposures processed into this archive.
    pub fn status_report(&self) -> io::Result<ArchiveStatusReport> {
        let mut m = self.load_manifest()?;
        m.archive_bytes_total = self.compute_archive_bytes();
        let compression_ratio = if m.archive_bytes_total > 0 {
            ((m.raw_bytes_ingested_total as f64 / m.archive_bytes_total as f64) * 10.0).round()
                / 10.0
        } else {
            0.0
        };
        let span_hr = m.time_span_hours();
        Ok(ArchiveStatusReport {
            archive_dir: self.root.display().to_string(),
            schema_version: m.schema_version,
            extractor_version: m.extractor_version,
            filter: m.filter,
            ra_v1: m.ra_v1,
            dec_v1: m.dec_v1,
            master_obs_id: m.master_obs_id,
            master_stars_count: m.master_stars_count,
            epochs_ingested: m.epochs.len(),
            time_span_hours: span_hr,
            time_span_days: (span_hr / 24.0 * 1000.0).round() / 1000.0,
            stamps_archived: m.stamps_archived,
            raw_bytes_ingested_total: m.raw_bytes_ingested_total,
            archive_bytes_total: m.archive_bytes_total,
            compression_ratio,
            first_start_time: m.epochs.first().map(|e| e.start_time.clone()),
            last_start_time: m.epochs.last().map(|e| e.start_time.clone()),
            epochs: m.epochs,
        })
    }

    /// Sums bytes on disk for `manifest.json`, `catalog.json`, `epochs/`, and `stamps/`.
    pub fn compute_archive_bytes(&self) -> u64 {
        let mut total = 0u64;
        for name in ["manifest.json", "catalog.json"] {
            if let Ok(md) = fs::metadata(self.root.join(name)) {
                total += md.len();
            }
        }
        for sub in ["epochs", "stamps"] {
            if let Ok(rd) = fs::read_dir(self.root.join(sub)) {
                for entry in rd.flatten() {
                    if let Ok(md) = entry.metadata() {
                        if md.is_file() {
                            total += md.len();
                        }
                    }
                }
            }
        }
        total
    }
}

/// Encodes `RawStarEpoch` slice into `RCE1` + `u32 count` + LZ4 block.
pub fn encode_epoch_records(records: &[RawStarEpoch]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(records.len() * RCE_RECORD_BYTES);
    for r in records {
        raw.extend_from_slice(&r.flux_r15.to_le_bytes());
        raw.extend_from_slice(&r.flux_r25.to_le_bytes());
        raw.extend_from_slice(&r.flux_r35.to_le_bytes());
        raw.extend_from_slice(&r.flux_err.to_le_bytes());
        raw.extend_from_slice(&r.sky_bg.to_le_bytes());
        raw.extend_from_slice(&r.dx_px.to_le_bytes());
        raw.extend_from_slice(&r.dy_px.to_le_bytes());
        raw.extend_from_slice(&r.dq_flags.to_le_bytes());
        raw.extend_from_slice(&r.flags.to_le_bytes());
    }
    let comp = compress_prepend_size(&raw);
    let mut out = Vec::with_capacity(8 + comp.len());
    out.extend_from_slice(RCE_MAGIC);
    out.extend_from_slice(&(records.len() as u32).to_le_bytes());
    out.extend_from_slice(&comp);
    out
}

/// Decodes `RCE1` LZ4 epoch binary file back into `Vec<RawStarEpoch>`.
pub fn decode_epoch_records(bytes: &[u8]) -> io::Result<Vec<RawStarEpoch>> {
    if bytes.len() < 8 || &bytes[0..4] != RCE_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid RCE1 epoch archive header",
        ));
    }
    let n = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let raw = decompress_size_prepended(&bytes[8..])
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("RCE1 lz4: {e}")))?;
    if raw.len() != n * RCE_RECORD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "RCE1 payload size mismatch: expected {}, got {}",
                n * RCE_RECORD_BYTES,
                raw.len()
            ),
        ));
    }
    let mut out = Vec::with_capacity(n);
    for chunk in raw.as_chunks::<RCE_RECORD_BYTES>().0 {
        let f32_at =
            |o: usize| f32::from_le_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]]);
        let u32_at =
            |o: usize| u32::from_le_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]]);
        out.push(RawStarEpoch {
            flux_r15: f32_at(0),
            flux_r25: f32_at(4),
            flux_r35: f32_at(8),
            flux_err: f32_at(12),
            sky_bg: f32_at(16),
            dx_px: f32_at(20),
            dy_px: f32_at(24),
            dq_flags: u32_at(28),
            flags: u32_at(32),
        });
    }
    Ok(out)
}

/// Encodes all stars' `stamp_size x stamp_size` float32 cutouts as IEEE-754 float16 + LZ4.
pub fn encode_stamp_cube(stamp_size: usize, stamps: &[Vec<f32>]) -> Vec<u8> {
    let px_per_star = stamp_size * stamp_size;
    let mut raw = Vec::with_capacity(stamps.len() * px_per_star * 2);
    for st in stamps {
        for k in 0..px_per_star {
            let v = st.get(k).copied().unwrap_or(0.0);
            raw.extend_from_slice(&f32_to_f16_bits(v).to_le_bytes());
        }
    }
    let comp = compress_prepend_size(&raw);
    let mut out = Vec::with_capacity(10 + comp.len());
    out.extend_from_slice(RCS_MAGIC);
    out.extend_from_slice(&(stamps.len() as u32).to_le_bytes());
    out.extend_from_slice(&(stamp_size as u16).to_le_bytes());
    out.extend_from_slice(&comp);
    out
}

/// Decodes an `RCS1` float16 LZ4 stamp cube into `(stamp_size, Vec<Vec<f32>>)`.
pub fn decode_stamp_cube(bytes: &[u8]) -> io::Result<(usize, Vec<Vec<f32>>)> {
    if bytes.len() < 10 || &bytes[0..4] != RCS_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid RCS1 stamp cube header",
        ));
    }
    let n = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let stamp_size = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
    let px_per_star = stamp_size * stamp_size;
    let raw = decompress_size_prepended(&bytes[10..])
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("RCS1 lz4: {e}")))?;
    if raw.len() != n * px_per_star * 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "RCS1 payload size mismatch: expected {}, got {}",
                n * px_per_star * 2,
                raw.len()
            ),
        ));
    }
    let mut stamps = Vec::with_capacity(n);
    for i in 0..n {
        let base = i * px_per_star * 2;
        let mut st = Vec::with_capacity(px_per_star);
        for k in 0..px_per_star {
            let o = base + k * 2;
            let bits = u16::from_le_bytes([raw[o], raw[o + 1]]);
            st.push(f16_bits_to_f32(bits));
        }
        stamps.push(st);
    }
    Ok((stamp_size, stamps))
}

/// IEEE 754 binary32 -> binary16 encoder (round-to-nearest-even, finite clamped).
#[inline]
pub fn f32_to_f16_bits(val: f32) -> u16 {
    let bits = val.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x007f_ffff;

    if exp == 255 {
        if frac != 0 {
            return sign | 0x7e00; // NaN
        }
        return sign | 0x7c00; // Inf
    }

    let new_exp = exp - 127 + 15;
    if new_exp >= 31 {
        // Clamp large finite science fluxes to max finite f16 (65504.0) instead of Inf.
        return sign | 0x7bff;
    }
    if new_exp <= 0 {
        if new_exp < -10 {
            return sign;
        }
        let mant = (frac | 0x0080_0000) >> (14 - new_exp);
        return sign | (mant as u16);
    }
    let rounded = (frac + 0x0000_1000) >> 13;
    if rounded == 0x400 {
        if new_exp + 1 >= 31 {
            return sign | 0x7bff;
        }
        return sign | (((new_exp + 1) as u16) << 10);
    }
    sign | ((new_exp as u16) << 10) | (rounded as u16)
}

/// IEEE 754 binary16 -> binary32 decoder.
#[inline]
pub fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = ((bits & 0x8000) as u32) << 16;
    let exp = ((bits >> 10) & 0x1f) as u32;
    let frac = (bits & 0x03ff) as u32;
    let f32_bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            let mut f = frac;
            let mut e = 127i32 - 14;
            while (f & 0x0400) == 0 {
                f <<= 1;
                e -= 1;
            }
            f &= 0x03ff;
            sign | ((e as u32) << 23) | (f << 13)
        }
    } else if exp == 31 {
        sign | (0xff << 23) | (frac << 13)
    } else {
        sign | ((exp + 112) << 23) | (frac << 13)
    };
    f32::from_bits(f32_bits)
}

fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)
}
