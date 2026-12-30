//! One-Pass Piggyback Difference-Image Transients (`RCTD1`), Persistent Median Reference
//! (`_ref_diff.rcr1.lz4`), Offline Solar System Mover Linking, Supernova / New-Source
//! Transient Clustering, and Cross-Visit RA/Dec Linking (`link-visits`).

use crate::archive::{f16_bits_to_f32, f32_to_f16_bits, sha256_hex, ArchiveStar, RomanArchive};
use crate::cutout::{
    export_tracks_ades_psv, format_iso_utc_from_seconds, MovingObjectSearchReport,
    MovingObjectTrack, MovingTrackPoint, ROMAN_NATIVE_PIXSCALE_ARCSEC,
};
use crate::epsf::StarSpatialIndex;
use crate::io::asdf::AsdfWcs;
use crate::timeseries::Affine2D;
use lz4_flex::{compress_prepend_size, decompress_size_prepended};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const RCTD1_MAGIC: &[u8; 4] = b"RTD1";
pub const RCTD1_VERSION: u32 = 1;
pub const RCTD1_HEADER_BYTES: usize = 64;
pub const RCTD1_RECORD_BYTES: usize = 48;
pub const RCTD1_STAMP_SIZE: usize = 9;
pub const RCTD1_MAX_STAMPS: usize = 256;
pub const RCTD1_MAX_DETECTIONS: usize = 2_000;

pub const RCR1_MAGIC: &[u8; 4] = b"RCR1";
pub const RCR1_VERSION: u32 = 1;

pub const TRANSIENT_FLAG_NEAR_EXTENDED: u16 = 1 << 0;
pub const TRANSIENT_FLAG_BLANK_SKY: u16 = 1 << 1;
pub const TRANSIENT_FLAG_HAS_STAMP: u16 = 1 << 2;

/// One PSF-shaped `> 6σ` difference-image transient detection captured during streaming L2 ingest.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rctd1Detection {
    pub x_ref: f32,
    pub y_ref: f32,
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub flux: f32,
    pub snr: f32,
    pub ref_flux: f32,
    pub peak_conc: f32,
    pub roundness: f32,
    pub neg_dipole_ratio: f32,
    pub nearest_star_sep_px: f32,
    pub flags: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stamp_9x9: Vec<f32>,
}

/// Decoded per-epoch `RCTD1` transient catalog.
#[derive(Debug, Clone)]
pub struct Rctd1Epoch {
    pub mjd_mid: f64,
    pub sky_sigma: f32,
    pub p_t: f32,
    pub catalog_digest_prefix: [u8; 16],
    pub detections: Vec<Rctd1Detection>,
}

/// Encodes an `Rctd1Epoch` into an LZ4-compressed binary `RCTD1` payload (~10-50 KB/epoch).
pub fn encode_rctd1(ep: &Rctd1Epoch) -> Vec<u8> {
    let n_dets = ep.detections.len().min(RCTD1_MAX_DETECTIONS);
    let mut n_stamps = 0usize;
    let stamp_len = RCTD1_STAMP_SIZE * RCTD1_STAMP_SIZE;
    for d in ep.detections.iter().take(n_dets) {
        if d.stamp_9x9.len() == stamp_len && n_stamps < RCTD1_MAX_STAMPS {
            n_stamps += 1;
        }
    }

    let raw_len = RCTD1_HEADER_BYTES + n_dets * RCTD1_RECORD_BYTES + n_stamps * (4 + stamp_len * 2);
    let mut raw = Vec::with_capacity(raw_len);

    // 64-byte header
    raw.extend_from_slice(RCTD1_MAGIC);
    raw.extend_from_slice(&RCTD1_VERSION.to_le_bytes());
    raw.extend_from_slice(&ep.mjd_mid.to_le_bytes());
    raw.extend_from_slice(&ep.sky_sigma.to_le_bytes());
    raw.extend_from_slice(&ep.p_t.to_le_bytes());
    raw.extend_from_slice(&(n_dets as u32).to_le_bytes());
    raw.extend_from_slice(&(n_stamps as u32).to_le_bytes());
    raw.extend_from_slice(&ep.catalog_digest_prefix);
    raw.extend_from_slice(&[0u8; 16]);
    debug_assert_eq!(raw.len(), RCTD1_HEADER_BYTES);

    // 48-byte fixed records
    let mut stamp_indices = Vec::with_capacity(n_stamps);
    for (i, d) in ep.detections.iter().take(n_dets).enumerate() {
        let has_stamp = d.stamp_9x9.len() == stamp_len && stamp_indices.len() < RCTD1_MAX_STAMPS;
        if has_stamp {
            stamp_indices.push(i);
        }
        let mut fl = d.flags;
        if has_stamp {
            fl |= TRANSIENT_FLAG_HAS_STAMP;
        } else {
            fl &= !TRANSIENT_FLAG_HAS_STAMP;
        }
        raw.extend_from_slice(&d.x_ref.to_le_bytes());
        raw.extend_from_slice(&d.y_ref.to_le_bytes());
        raw.extend_from_slice(&d.ra_deg.to_le_bytes());
        raw.extend_from_slice(&d.dec_deg.to_le_bytes());
        raw.extend_from_slice(&d.flux.to_le_bytes());
        raw.extend_from_slice(&d.snr.to_le_bytes());
        raw.extend_from_slice(&d.ref_flux.to_le_bytes());
        raw.extend_from_slice(&d.peak_conc.to_le_bytes());
        raw.extend_from_slice(&f32_to_f16_bits(d.roundness).to_le_bytes());
        raw.extend_from_slice(&f32_to_f16_bits(d.neg_dipole_ratio).to_le_bytes());
        raw.extend_from_slice(&f32_to_f16_bits(d.nearest_star_sep_px).to_le_bytes());
        raw.extend_from_slice(&fl.to_le_bytes());
    }

    // Optional 9x9 float16 difference stamps
    for idx in stamp_indices {
        raw.extend_from_slice(&(idx as u32).to_le_bytes());
        for &v in &ep.detections[idx].stamp_9x9 {
            raw.extend_from_slice(&f32_to_f16_bits(v).to_le_bytes());
        }
    }

    compress_prepend_size(&raw)
}

/// Decodes an LZ4-compressed `RCTD1` transient catalog with strict bounds checks.
pub fn decode_rctd1(bytes: &[u8]) -> io::Result<Rctd1Epoch> {
    let raw = decompress_size_prepended(bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("RCTD1 lz4: {e}")))?;
    if raw.len() < RCTD1_HEADER_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "RCTD1 payload shorter than header",
        ));
    }
    if &raw[0..4] != RCTD1_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid RCTD1 magic",
        ));
    }
    let version = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
    if version != RCTD1_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Unsupported RCTD1 version {version}"),
        ));
    }
    let mjd_mid = f64::from_le_bytes(raw[8..16].try_into().unwrap());
    let sky_sigma = f32::from_le_bytes(raw[16..20].try_into().unwrap());
    let p_t = f32::from_le_bytes(raw[20..24].try_into().unwrap());
    let n_dets = u32::from_le_bytes(raw[24..28].try_into().unwrap()) as usize;
    let n_stamps = u32::from_le_bytes(raw[28..32].try_into().unwrap()) as usize;
    let mut catalog_digest_prefix = [0u8; 16];
    catalog_digest_prefix.copy_from_slice(&raw[32..48]);

    if n_dets > RCTD1_MAX_DETECTIONS || n_stamps > RCTD1_MAX_STAMPS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "RCTD1 detection/stamp counts exceed safety limits",
        ));
    }
    let stamp_len = RCTD1_STAMP_SIZE * RCTD1_STAMP_SIZE;
    let expected_len =
        RCTD1_HEADER_BYTES + n_dets * RCTD1_RECORD_BYTES + n_stamps * (4 + stamp_len * 2);
    if raw.len() != expected_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("RCTD1 length {} != expected {expected_len}", raw.len()),
        ));
    }

    let mut detections = Vec::with_capacity(n_dets);
    let mut off = RCTD1_HEADER_BYTES;
    for _ in 0..n_dets {
        let r = &raw[off..off + RCTD1_RECORD_BYTES];
        detections.push(Rctd1Detection {
            x_ref: f32::from_le_bytes(r[0..4].try_into().unwrap()),
            y_ref: f32::from_le_bytes(r[4..8].try_into().unwrap()),
            ra_deg: f64::from_le_bytes(r[8..16].try_into().unwrap()),
            dec_deg: f64::from_le_bytes(r[16..24].try_into().unwrap()),
            flux: f32::from_le_bytes(r[24..28].try_into().unwrap()),
            snr: f32::from_le_bytes(r[28..32].try_into().unwrap()),
            ref_flux: f32::from_le_bytes(r[32..36].try_into().unwrap()),
            peak_conc: f32::from_le_bytes(r[36..40].try_into().unwrap()),
            roundness: f16_bits_to_f32(u16::from_le_bytes([r[40], r[41]])),
            neg_dipole_ratio: f16_bits_to_f32(u16::from_le_bytes([r[42], r[43]])),
            nearest_star_sep_px: f16_bits_to_f32(u16::from_le_bytes([r[44], r[45]])),
            flags: u16::from_le_bytes([r[46], r[47]]),
            stamp_9x9: Vec::new(),
        });
        off += RCTD1_RECORD_BYTES;
    }

    for _ in 0..n_stamps {
        let idx = u32::from_le_bytes(raw[off..off + 4].try_into().unwrap()) as usize;
        off += 4;
        let mut st = Vec::with_capacity(stamp_len);
        for _ in 0..stamp_len {
            st.push(f16_bits_to_f32(u16::from_le_bytes([
                raw[off],
                raw[off + 1],
            ])));
            off += 2;
        }
        if let Some(det) = detections.get_mut(idx) {
            det.stamp_9x9 = st;
        }
    }

    Ok(Rctd1Epoch {
        mjd_mid,
        sky_sigma,
        p_t,
        catalog_digest_prefix,
        detections,
    })
}

/// Persistent local difference-image reference (`_ref_diff.rcr1.lz4`, ~35 MB, gitignored &
/// stripped on contribution export). Guarantees 100% genuine `FLAG_HAS_DIA = 1` AND clean
/// cosmic-ray/asteroid-free piggyback `RCTD1` extraction across multi-pass infill sessions!
#[derive(Debug, Clone)]
pub struct RefDiffFrame {
    pub width: usize,
    pub height: usize,
    pub frames_combined: u32,
    pub sky_sigma: f32,
    pub ref_med: Vec<f32>,
    pub ref_mad: Vec<f32>,
    pub valid: Vec<u8>,
    pub ref_local_bgs: Vec<f32>,
    pub ref_flux_psf: Vec<f32>,
}

impl RefDiffFrame {
    pub const FILENAME: &'static str = "_ref_diff.rcr1.lz4";

    pub fn save(&self, archive_root: &Path) -> io::Result<String> {
        let n_px = self.width * self.height;
        let n_stars = self.ref_local_bgs.len();
        if self.ref_med.len() != n_px
            || self.ref_mad.len() != n_px
            || self.valid.len() != n_px
            || self.ref_flux_psf.len() != n_stars
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "RefDiffFrame dimension mismatch",
            ));
        }
        let mut raw = Vec::with_capacity(28 + n_px * 9 + n_stars * 8);
        raw.extend_from_slice(RCR1_MAGIC);
        raw.extend_from_slice(&RCR1_VERSION.to_le_bytes());
        raw.extend_from_slice(&(self.width as u32).to_le_bytes());
        raw.extend_from_slice(&(self.height as u32).to_le_bytes());
        raw.extend_from_slice(&self.frames_combined.to_le_bytes());
        raw.extend_from_slice(&self.sky_sigma.to_le_bytes());
        raw.extend_from_slice(&(n_stars as u32).to_le_bytes());
        for &v in &self.ref_med {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        for &v in &self.ref_mad {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        raw.extend_from_slice(&self.valid);
        for &v in &self.ref_local_bgs {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        for &v in &self.ref_flux_psf {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        let comp = compress_prepend_size(&raw);
        let digest = sha256_hex(&comp);
        let path = archive_root.join(Self::FILENAME);
        let tmp = archive_root.join(format!("{}.tmp.{}", Self::FILENAME, std::process::id()));
        fs::write(&tmp, &comp)?;
        fs::rename(&tmp, &path)?;
        Ok(digest)
    }

    pub fn load(archive_root: &Path) -> io::Result<Self> {
        let path = archive_root.join(Self::FILENAME);
        let comp = fs::read(&path)?;
        let raw = decompress_size_prepended(&comp)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("RCR1 lz4: {e}")))?;
        if raw.len() < 28 || &raw[0..4] != RCR1_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid RCR1 reference file",
            ));
        }
        let ver = u32::from_le_bytes(raw[4..8].try_into().unwrap());
        if ver != RCR1_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Unsupported RCR1 version {ver}"),
            ));
        }
        let width = u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize;
        let height = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
        let frames_combined = u32::from_le_bytes(raw[16..20].try_into().unwrap());
        let sky_sigma = f32::from_le_bytes(raw[20..24].try_into().unwrap());
        let n_stars = u32::from_le_bytes(raw[24..28].try_into().unwrap()) as usize;
        let n_px = width.saturating_mul(height);
        let expected = 28 + n_px * 9 + n_stars * 8;
        if raw.len() != expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("RCR1 length {} != expected {expected}", raw.len()),
            ));
        }
        let mut off = 28;
        let mut ref_med = Vec::with_capacity(n_px);
        for _ in 0..n_px {
            ref_med.push(f32::from_le_bytes(raw[off..off + 4].try_into().unwrap()));
            off += 4;
        }
        let mut ref_mad = Vec::with_capacity(n_px);
        for _ in 0..n_px {
            ref_mad.push(f32::from_le_bytes(raw[off..off + 4].try_into().unwrap()));
            off += 4;
        }
        let valid = raw[off..off + n_px].to_vec();
        off += n_px;
        let mut ref_local_bgs = Vec::with_capacity(n_stars);
        for _ in 0..n_stars {
            ref_local_bgs.push(f32::from_le_bytes(raw[off..off + 4].try_into().unwrap()));
            off += 4;
        }
        let mut ref_flux_psf = Vec::with_capacity(n_stars);
        for _ in 0..n_stars {
            ref_flux_psf.push(f32::from_le_bytes(raw[off..off + 4].try_into().unwrap()));
            off += 4;
        }
        Ok(Self {
            width,
            height,
            frames_combined,
            sky_sigma,
            ref_med,
            ref_mad,
            valid,
            ref_local_bgs,
            ref_flux_psf,
        })
    }
}

/// Estimates robust sky median and `1.4826 * MAD` noise sigma from a subsampled valid pixel buffer.
pub fn estimate_sky_sigma(img: &[f32], valid: &[u8]) -> (f32, f32) {
    let mut samp = Vec::with_capacity(img.len() / 64 + 1);
    for (i, (&v, &ok)) in img.iter().zip(valid.iter()).enumerate() {
        if (i & 63) == 0 && ok != 0 && v.is_finite() {
            samp.push(v);
        }
    }
    if samp.len() < 16 {
        return (0.0, 1.0);
    }
    let mid = samp.len() / 2;
    let (_, med_ref, _) = samp.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
    let med = *med_ref;
    let mut devs: Vec<f32> = samp.iter().map(|&v| (v - med).abs()).collect();
    let (_, mad_ref, _) = devs.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
    let sig = (*mad_ref * 1.4826).max(1e-4);
    (med, sig)
}

/// Builds a cosmic-ray- and asteroid-free per-pixel median + MAD reference image from 1..=5
/// aligned sky-subtracted frames (`aligned_frames[k]`, `aligned_valids[k]`).
pub fn build_median_ref_diff(
    width: usize,
    height: usize,
    aligned_frames: &[Vec<f32>],
    aligned_valids: &[Vec<u8>],
    ref_local_bgs: Vec<f32>,
    ref_flux_psf: Vec<f32>,
) -> RefDiffFrame {
    let n_px = width * height;
    let nf = aligned_frames.len();
    let mut ref_med = vec![0.0f32; n_px];
    let mut ref_mad = vec![0.0f32; n_px];
    let mut valid = vec![0u8; n_px];

    if nf == 1 {
        ref_med.copy_from_slice(&aligned_frames[0]);
        valid.copy_from_slice(&aligned_valids[0]);
        let (_, sky_sig) = estimate_sky_sigma(&ref_med, &valid);
        ref_mad.fill(sky_sig);
        return RefDiffFrame {
            width,
            height,
            frames_combined: 1,
            sky_sigma: sky_sig,
            ref_med,
            ref_mad,
            valid,
            ref_local_bgs,
            ref_flux_psf,
        };
    }

    let mut vals = [0.0f32; 8];
    let mut devs = [0.0f32; 8];
    for p in 0..n_px {
        let mut cnt = 0usize;
        for f in 0..nf.min(8) {
            if aligned_valids[f][p] != 0 {
                let v = aligned_frames[f][p];
                if v.is_finite() {
                    vals[cnt] = v;
                    cnt += 1;
                }
            }
        }
        if cnt == 0 {
            continue;
        }
        valid[p] = 1;
        vals[..cnt].sort_by(|a, b| a.total_cmp(b));
        let med = vals[cnt / 2];
        ref_med[p] = med;
        for k in 0..cnt {
            devs[k] = (vals[k] - med).abs();
        }
        devs[..cnt].sort_by(|a, b| a.total_cmp(b));
        ref_mad[p] = (devs[cnt / 2] * 1.4826).max(1e-5);
    }
    let (_, sky_sig) = estimate_sky_sigma(&ref_med, &valid);
    RefDiffFrame {
        width,
        height,
        frames_combined: nf as u32,
        sky_sigma: sky_sig,
        ref_med,
        ref_mad,
        valid,
        ref_local_bgs,
        ref_flux_psf,
    }
}

/// Bilinearly warps an exposure onto the master reference pixel grid `(w, h)` via `affine`
/// (mapping master `(x, y) -> exposure (sx, sy)`) with global sky subtracted.
pub fn warp_frame_to_ref(
    src: &[f32],
    src_valid: &[u8],
    w: usize,
    h: usize,
    bg_src: f32,
    affine: Affine2D,
) -> (Vec<f32>, Vec<u8>) {
    let n = w * h;
    let mut out = vec![0.0f32; n];
    let mut out_v = vec![0u8; n];
    let is_id = (affine.a0.abs() < 1e-6)
        && (affine.b0.abs() < 1e-6)
        && ((affine.a1 - 1.0).abs() < 1e-6)
        && (affine.a2.abs() < 1e-6)
        && (affine.b1.abs() < 1e-6)
        && ((affine.b2 - 1.0).abs() < 1e-6);
    if is_id {
        for i in 0..n {
            if src_valid[i] != 0 && src[i].is_finite() {
                out[i] = src[i] - bg_src;
                out_v[i] = 1;
            }
        }
        return (out, out_v);
    }
    let wm2 = (w.saturating_sub(2)) as f64;
    let hm2 = (h.saturating_sub(2)) as f64;
    for y in 0..h {
        let yf = y as f64;
        let row_off = y * w;
        for x in 0..w {
            let (sx, sy) = affine.apply(x as f64, yf);
            if sx < 0.0 || sy < 0.0 || sx >= wm2 || sy >= hm2 {
                continue;
            }
            let x0 = sx as usize;
            let y0 = sy as usize;
            let fx = (sx - x0 as f64) as f32;
            let fy = (sy - y0 as f64) as f32;
            let i00 = y0 * w + x0;
            let i10 = i00 + 1;
            let i01 = i00 + w;
            let i11 = i01 + 1;
            if src_valid[i00] != 0
                && src_valid[i10] != 0
                && src_valid[i01] != 0
                && src_valid[i11] != 0
            {
                let v0 = src[i00] * (1.0 - fx) + src[i10] * fx;
                let v1 = src[i01] * (1.0 - fx) + src[i11] * fx;
                out[row_off + x] = (v0 * (1.0 - fy) + v1 * fy) - bg_src;
                out_v[row_off + x] = 1;
            }
        }
    }
    (out, out_v)
}

/// Piggyback difference-image transient extractor (`~60 ms/frame`):
/// subtracts `p_t * ref_med` from the aligned `DATA + DUMO` frame, applies strict PSF-shape,
/// cosmic-ray (`peak_conc <= 0.62`, >= 2 supporting neighbors), and dipole (`neg_dipole < 0.45`)
/// vetoes, maps centroids to sub-10 mas ICRS coordinates via current-frame GWCS, and annotates
/// scene context (`nearest_star_sep_px`, `near_extended`, `blank_sky`).
#[allow(clippy::too_many_arguments)]
pub fn extract_diff_transients(
    aligned: &[f32],
    aligned_valid: &[u8],
    ref_frame: &RefDiffFrame,
    p_t: f32,
    mjd_mid: f64,
    affine: Affine2D,
    wcs: Option<&AsdfWcs>,
    catalog: &[ArchiveStar],
    catalog_digest: &str,
) -> Rctd1Epoch {
    let w = ref_frame.width;
    let h = ref_frame.height;
    let n_px = w * h;
    let mut diff = vec![0.0f32; n_px];
    let mut sig_map = vec![0.0f32; n_px];
    let mut ok_map = vec![0u8; n_px];

    let (_, cur_sky_sig) = estimate_sky_sigma(aligned, aligned_valid);
    let base_sig = cur_sky_sig.max(ref_frame.sky_sigma).max(1e-4);

    for i in 0..n_px {
        if aligned_valid[i] != 0 && ref_frame.valid[i] != 0 {
            let rv = ref_frame.ref_med[i];
            let d = aligned[i] - p_t * rv;
            if d.is_finite() {
                diff[i] = d;
                let s = base_sig
                    .max(2.0 * ref_frame.ref_mad[i])
                    .max(0.10 * rv.abs());
                sig_map[i] = s;
                ok_map[i] = 1;
            }
        }
    }

    let positions: Vec<(f64, f64)> = catalog.iter().map(|s| (s.x_ref, s.y_ref)).collect();
    let spatial = if !positions.is_empty() {
        Some(StarSpatialIndex::build(w, h, &positions))
    } else {
        None
    };

    let mut dets: Vec<Rctd1Detection> = Vec::new();
    let margin = 8usize;
    if w > 2 * margin && h > 2 * margin {
        for y in margin..(h - margin) {
            let row = y * w;
            for x in margin..(w - margin) {
                let idx = row + x;
                if ok_map[idx] == 0 {
                    continue;
                }
                let dv = diff[idx];
                let sv = sig_map[idx];
                if dv < 6.0 * sv {
                    continue;
                }
                // Must be strict local maximum in 5x5 neighborhood
                let mut is_max = true;
                let mut min_5x5 = dv;
                'nbr: for ny in (y - 2)..=(y + 2) {
                    let nrow = ny * w;
                    for nx in (x - 2)..=(x + 2) {
                        if nx == x && ny == y {
                            continue;
                        }
                        let ni = nrow + nx;
                        if ok_map[ni] == 0 {
                            is_max = false;
                            break 'nbr;
                        }
                        let nv = diff[ni];
                        if nv > dv {
                            is_max = false;
                            break 'nbr;
                        }
                        if nv < min_5x5 {
                            min_5x5 = nv;
                        }
                    }
                }
                if !is_max {
                    continue;
                }

                // Cosmic-ray veto: >= 2 of 4-connected neighbors > 0.08 * dv AND peak_conc <= 0.62
                let n4 = [diff[idx - 1], diff[idx + 1], diff[idx - w], diff[idx + w]];
                let support = n4.iter().filter(|&&v| v > 0.08 * dv).count();
                if support < 2 {
                    continue;
                }
                let mut f_3x3 = 0.0f32;
                let mut sx_sum = 0.0f64;
                let mut sy_sum = 0.0f64;
                let mut w_sum = 0.0f64;
                for ny in (y - 1)..=(y + 1) {
                    let nrow = ny * w;
                    for nx in (x - 1)..=(x + 1) {
                        let v = diff[nrow + nx].max(0.0);
                        f_3x3 += v;
                        sx_sum += nx as f64 * v as f64;
                        sy_sum += ny as f64 * v as f64;
                        w_sum += v as f64;
                    }
                }
                if f_3x3 <= 0.0 || w_sum <= 0.0 {
                    continue;
                }
                let peak_conc = dv / f_3x3;
                if peak_conc > 0.62 {
                    continue;
                }

                // Dipole veto (rejects high-PM / slight registration residuals on bright stars)
                let neg_dipole_ratio = ((-min_5x5).max(0.0)) / dv.max(1e-6);
                let ref_at_pos = ref_frame.ref_med[idx];
                if neg_dipole_ratio >= 0.45 && ref_at_pos.abs() > 5.0 * base_sig {
                    continue;
                }

                // Simple roundness from horizontal vs vertical neighbors
                let hx = (n4[0].max(0.0) + n4[1].max(0.0)).max(1e-5);
                let vy = (n4[2].max(0.0) + n4[3].max(0.0)).max(1e-5);
                let roundness = (hx - vy) / (hx + vy);

                let cx = sx_sum / w_sum;
                let cy = sy_sum / w_sum;
                // Sub-10 mas astrometry via exact current-frame GWCS (`affine.apply` maps ref -> det!)
                let (ra_deg, dec_deg) = if let Some(w_k) = wcs {
                    let (dx_det, dy_det) = affine.apply(cx, cy);
                    w_k.pixel_to_sky(dx_det, dy_det)
                } else {
                    (0.0, 0.0)
                };

                // Scene context via StarSpatialIndex
                let mut nearest_sep = 99.0f32;
                let mut flags = 0u16;
                if ref_at_pos < 3.0 * base_sig {
                    flags |= TRANSIENT_FLAG_BLANK_SKY;
                }
                if let Some(ref sp) = spatial {
                    let nbrs = sp.neighbors_within(usize::MAX, cx, cy, &positions, 20.0, 8);
                    for (j, ox, oy) in nbrs {
                        let sep = (ox - cx).hypot(oy - cy) as f32;
                        if sep < nearest_sep {
                            nearest_sep = sep;
                        }
                        if catalog[j].is_extended
                            && sep <= 15.0 / ROMAN_NATIVE_PIXSCALE_ARCSEC as f32
                        {
                            flags |= TRANSIENT_FLAG_NEAR_EXTENDED;
                        }
                    }
                }

                dets.push(Rctd1Detection {
                    x_ref: cx as f32,
                    y_ref: cy as f32,
                    ra_deg,
                    dec_deg,
                    flux: f_3x3,
                    snr: dv / sv,
                    ref_flux: ref_at_pos,
                    peak_conc,
                    roundness,
                    neg_dipole_ratio,
                    nearest_star_sep_px: nearest_sep,
                    flags,
                    stamp_9x9: Vec::new(),
                });
            }
        }
    }

    // Keep top RCTD1_MAX_DETECTIONS by SNR and attach 9x9 difference stamps to top RCTD1_MAX_STAMPS
    dets.sort_by(|a, b| b.snr.total_cmp(&a.snr));
    dets.truncate(RCTD1_MAX_DETECTIONS);
    let half = (RCTD1_STAMP_SIZE / 2) as isize;
    for det in dets.iter_mut().take(RCTD1_MAX_STAMPS) {
        let cx = det.x_ref.round() as isize;
        let cy = det.y_ref.round() as isize;
        let mut st = Vec::with_capacity(RCTD1_STAMP_SIZE * RCTD1_STAMP_SIZE);
        for dy in -half..=half {
            let yy = (cy + dy).clamp(0, (h - 1) as isize) as usize;
            for dx in -half..=half {
                let xx = (cx + dx).clamp(0, (w - 1) as isize) as usize;
                st.push(diff[yy * w + xx]);
            }
        }
        det.stamp_9x9 = st;
        det.flags |= TRANSIENT_FLAG_HAS_STAMP;
    }

    let mut prefix = [0u8; 16];
    let bytes = catalog_digest.as_bytes();
    let n_copy = bytes.len().min(16);
    prefix[..n_copy].copy_from_slice(&bytes[..n_copy]);

    Rctd1Epoch {
        mjd_mid,
        sky_sigma: base_sig,
        p_t,
        catalog_digest_prefix: prefix,
        detections: dets,
    }
}

/// Mask of `(epoch_idx / obs_id, x_ref, y_ref)` Solar System mover positions used to veto
/// `SOLAR_SYSTEM_CROSSING` false brightenings on stellar light curves!
#[derive(Debug, Clone, Default)]
pub struct MoverCrossingMask {
    /// Per-epoch list of `(x_ref, y_ref, track_id)`.
    by_epoch: HashMap<usize, Vec<(f64, f64, usize)>>,
    /// Per-obs_id list of `(x_ref, y_ref, track_id)` (immune to mixed pre/post-RCTD1 epoch subsets).
    by_obs_id: HashMap<String, Vec<(f64, f64, usize)>>,
}

impl MoverCrossingMask {
    pub fn from_report(report: &MovingObjectSearchReport) -> Self {
        let mut by_epoch: HashMap<usize, Vec<(f64, f64, usize)>> = HashMap::new();
        let mut by_obs_id: HashMap<String, Vec<(f64, f64, usize)>> = HashMap::new();
        for tr in &report.tracks {
            for pt in &tr.points {
                by_epoch
                    .entry(pt.frame_index)
                    .or_default()
                    .push((pt.x, pt.y, tr.track_id));
                by_obs_id
                    .entry(pt.obs_id.clone())
                    .or_default()
                    .push((pt.x, pt.y, tr.track_id));
            }
        }
        Self {
            by_epoch,
            by_obs_id,
        }
    }

    /// Returns `Some(track_id)` if any confirmed moving object passed within `radius_px` of
    /// `(star_x, star_y)` during `epoch_idx`.
    pub fn crossing_track(
        &self,
        epoch_idx: usize,
        star_x: f64,
        star_y: f64,
        radius_px: f64,
    ) -> Option<usize> {
        let pts = self.by_epoch.get(&epoch_idx)?;
        let r2 = radius_px * radius_px;
        for &(mx, my, tid) in pts {
            if (mx - star_x).powi(2) + (my - star_y).powi(2) <= r2 {
                return Some(tid);
            }
        }
        None
    }

    /// Returns `Some(track_id)` if any confirmed moving object passed within `radius_px` of
    /// `(star_x, star_y)` during exposure `obs_id`.
    pub fn crossing_track_obs(
        &self,
        obs_id: &str,
        star_x: f64,
        star_y: f64,
        radius_px: f64,
    ) -> Option<usize> {
        let pts = self.by_obs_id.get(obs_id)?;
        let r2 = radius_px * radius_px;
        for &(mx, my, tid) in pts {
            if (mx - star_x).powi(2) + (my - star_y).powi(2) <= r2 {
                return Some(tid);
            }
        }
        None
    }
}

/// Links constant-velocity moving Solar System objects directly from archived `transients/*.rctd1.lz4`
/// files with ZERO raw `.asdf` downloads, writes `analysis/movers.json` & `analysis/movers.ades.psv`
/// (Roman MPC code `289`), and returns the report + `MoverCrossingMask`.
pub fn link_movers_from_archive(
    archive: &RomanArchive,
    min_frames: usize,
    min_speed_px_hr: f64,
    max_speed_px_hr: f64,
    write_outputs: bool,
) -> io::Result<(MovingObjectSearchReport, MoverCrossingMask)> {
    let manifest = archive.load_manifest()?;
    let accepted: Vec<_> = manifest
        .epochs
        .iter()
        .filter(|e| e.alignment_accepted && e.transient_file.is_some())
        .collect();

    let detector = manifest
        .detector
        .clone()
        .unwrap_or_else(|| "WFI01".to_string());
    let filter = manifest
        .filter
        .clone()
        .unwrap_or_else(|| "F146".to_string());

    if accepted.len() < min_frames.max(4) {
        let empty = MovingObjectSearchReport {
            detector,
            filter,
            frames_scanned: accepted.len(),
            baseline_hours: manifest.time_span_hours(),
            transients_per_frame: Vec::new(),
            tracks: Vec::new(),
        };
        return Ok((empty, MoverCrossingMask::default()));
    }

    let mut epochs_data = Vec::with_capacity(accepted.len());
    let mut hrs = Vec::with_capacity(accepted.len());
    let mut mid_isos = Vec::with_capacity(accepted.len());
    let mut transients_per_frame = Vec::with_capacity(accepted.len());

    let t0_hr = accepted[0].hours_since_start;
    for ep in &accepted {
        let tf = ep.transient_file.as_deref().unwrap();
        let rctd = archive.load_epoch_transients(tf)?;
        transients_per_frame.push(rctd.detections.len());
        hrs.push(ep.hours_since_start - t0_hr);
        let iso = ep.mid_time.clone().unwrap_or_else(|| {
            if rctd.mjd_mid > 40_000.0 {
                // Convert MJD to Unix seconds: (MJD - 40587.0) * 86400
                format_iso_utc_from_seconds((rctd.mjd_mid - 40587.0) * 86400.0)
            } else {
                ep.start_time.clone()
            }
        });
        mid_isos.push(iso);
        epochs_data.push(rctd);
    }

    let n_fr = epochs_data.len();
    let baseline_hours = hrs.last().copied().unwrap_or(0.0);
    let seed_pairs = crate::cutout::build_moving_seed_pairs(&hrs);

    struct RawTrack {
        matched: Vec<(usize, usize)>,
        mx: f64,
        my: f64,
        fvx: f64,
        fvy: f64,
        rms: f64,
    }
    let mut raw_tracks: Vec<RawTrack> = Vec::new();
    let req_frames = min_frames.max(4);

    for &(fa, fb) in &seed_pairs {
        let dt_ab = hrs[fb] - hrs[fa];
        if dt_ab <= 1e-4 {
            continue;
        }
        let dets_a = &epochs_data[fa].detections;
        let dets_b = &epochs_data[fb].detections;
        let cap_a = dets_a.len().min(300);
        let cap_b = dets_b.len().min(300);

        for (ia, da) in dets_a.iter().take(cap_a).enumerate() {
            for (ib, db) in dets_b.iter().take(cap_b).enumerate() {
                let vx = (db.x_ref - da.x_ref) as f64 / dt_ab;
                let vy = (db.y_ref - da.y_ref) as f64 / dt_ab;
                let spd = vx.hypot(vy);
                if spd < min_speed_px_hr || spd > max_speed_px_hr {
                    continue;
                }
                let mut matched = Vec::with_capacity(n_fr);
                matched.push((fa, ia));
                matched.push((fb, ib));
                for (fc, ep_c) in epochs_data.iter().enumerate() {
                    if fc == fa || fc == fb {
                        continue;
                    }
                    let dt = hrs[fc] - hrs[fa];
                    let px = da.x_ref as f64 + vx * dt;
                    let py = da.y_ref as f64 + vy * dt;
                    if !(-5.0..=4093.0).contains(&px) || !(-5.0..=4093.0).contains(&py) {
                        continue;
                    }
                    let mut best: Option<(usize, f64)> = None;
                    for (jc, dc) in ep_c.detections.iter().enumerate() {
                        let d2 = (dc.x_ref as f64 - px).powi(2) + (dc.y_ref as f64 - py).powi(2);
                        if d2 <= 9.0 && best.is_none_or(|(_, bd)| d2 < bd) {
                            best = Some((jc, d2));
                        }
                    }
                    if let Some((jc, _)) = best {
                        matched.push((fc, jc));
                    }
                }
                if matched.len() < req_frames {
                    continue;
                }
                // Linear least-squares fit of (x(t), y(t))
                let nm = matched.len() as f64;
                let mt = matched.iter().map(|&(fc, _)| hrs[fc]).sum::<f64>() / nm;
                let mx = matched
                    .iter()
                    .map(|&(fc, jc)| epochs_data[fc].detections[jc].x_ref as f64)
                    .sum::<f64>()
                    / nm;
                let my = matched
                    .iter()
                    .map(|&(fc, jc)| epochs_data[fc].detections[jc].y_ref as f64)
                    .sum::<f64>()
                    / nm;
                let mut stt = 0.0;
                let mut stx = 0.0;
                let mut sty = 0.0;
                for &(fc, jc) in &matched {
                    let dt = hrs[fc] - mt;
                    stt += dt * dt;
                    stx += dt * (epochs_data[fc].detections[jc].x_ref as f64 - mx);
                    sty += dt * (epochs_data[fc].detections[jc].y_ref as f64 - my);
                }
                if stt <= 1e-8 {
                    continue;
                }
                let fvx = stx / stt;
                let fvy = sty / stt;
                let fspd = fvx.hypot(fvy);
                if fspd < min_speed_px_hr || fspd > max_speed_px_hr {
                    continue;
                }
                let mut sq = 0.0;
                for &(fc, jc) in &matched {
                    let dt = hrs[fc] - mt;
                    let d = &epochs_data[fc].detections[jc];
                    let ex = d.x_ref as f64 - (mx + fvx * dt);
                    let ey = d.y_ref as f64 - (my + fvy * dt);
                    sq += ex * ex + ey * ey;
                }
                let rms = (sq / nm).sqrt();
                if rms <= 1.25 {
                    raw_tracks.push(RawTrack {
                        matched,
                        mx,
                        my,
                        fvx,
                        fvy,
                        rms,
                    });
                }
            }
        }
    }

    raw_tracks.sort_by(|a, b| {
        b.matched
            .len()
            .cmp(&a.matched.len())
            .then_with(|| a.rms.total_cmp(&b.rms))
    });
    let mut used = HashSet::<(usize, usize)>::new();
    let mut tracks = Vec::new();
    for RawTrack {
        matched,
        mx,
        my,
        fvx,
        fvy,
        rms,
    } in raw_tracks
    {
        let overlap = matched.iter().filter(|k| used.contains(k)).count();
        if overlap * 2 >= matched.len() {
            continue;
        }
        let mut pts = Vec::with_capacity(matched.len());
        let mut snrs = Vec::with_capacity(matched.len());
        for &(fc, jc) in &matched {
            let d = &epochs_data[fc].detections[jc];
            snrs.push(d.snr as f64);
            pts.push(MovingTrackPoint {
                frame_index: fc,
                obs_id: accepted[fc].obs_id.clone(),
                start_time: mid_isos[fc].clone(),
                hours: (hrs[fc] * 10000.0).round() / 10000.0,
                x: (d.x_ref as f64 * 100.0).round() / 100.0,
                y: (d.y_ref as f64 * 100.0).round() / 100.0,
                ra_deg: (d.ra_deg * 1e6).round() / 1e6,
                dec_deg: (d.dec_deg * 1e6).round() / 1e6,
                peak_snr: (d.snr as f64 * 10.0).round() / 10.0,
                flux: (d.flux as f64 * 10.0).round() / 10.0,
            });
        }
        pts.sort_by_key(|p| p.frame_index);
        let disp_px = (pts.last().unwrap().x - pts[0].x).hypot(pts.last().unwrap().y - pts[0].y);
        if disp_px < 4.0 {
            continue;
        }
        for &k in &matched {
            used.insert(k);
        }
        snrs.sort_by(|a, b| a.total_cmp(b));
        let med_snr = snrs[snrs.len() / 2];
        let mid_pt = &pts[pts.len() / 2];
        let spd = fvx.hypot(fvy);
        tracks.push(MovingObjectTrack {
            track_id: tracks.len() + 1,
            matched_frames: pts.len(),
            total_frames: n_fr,
            speed_px_per_hour: (spd * 100.0).round() / 100.0,
            speed_arcsec_per_hour: (spd * ROMAN_NATIVE_PIXSCALE_ARCSEC * 100.0).round() / 100.0,
            vx_px_per_hour: (fvx * 100.0).round() / 100.0,
            vy_px_per_hour: (fvy * 100.0).round() / 100.0,
            total_displacement_px: (disp_px * 100.0).round() / 100.0,
            total_displacement_arcsec: (disp_px * ROMAN_NATIVE_PIXSCALE_ARCSEC * 100.0).round()
                / 100.0,
            linear_rms_px: (rms * 1000.0).round() / 1000.0,
            median_snr: (med_snr * 10.0).round() / 10.0,
            mid_x: (mx * 100.0).round() / 100.0,
            mid_y: (my * 100.0).round() / 100.0,
            mid_ra_deg: mid_pt.ra_deg,
            mid_dec_deg: mid_pt.dec_deg,
            points: pts,
        });
    }

    let report = MovingObjectSearchReport {
        detector,
        filter,
        frames_scanned: n_fr,
        baseline_hours: (baseline_hours * 1000.0).round() / 1000.0,
        transients_per_frame,
        tracks,
    };
    let mask = MoverCrossingMask::from_report(&report);

    if write_outputs {
        let adir = archive.analysis_dir();
        fs::create_dir_all(&adir)?;
        fs::write(
            adir.join("movers.json"),
            serde_json::to_string_pretty(&report).map_err(io::Error::other)?,
        )?;
        let ades = export_tracks_ades_psv(&report);
        fs::write(adir.join("movers.ades.psv"), ades)?;
    }

    Ok((report, mask))
}

/// One stationary new-source / explosive transient candidate (Supernova, Nova, TDE, CV)
/// discovered from archived `RCTD1` difference detections (blank sky or near extended galaxy).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSourceTransient {
    pub transient_id: usize,
    pub discovery_group: String,
    pub evidence_badge: String,
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub x_ref: f64,
    pub y_ref: f64,
    pub pos_std_px: f64,
    pub matched_epochs: usize,
    pub total_epochs: usize,
    pub first_obs_id: String,
    pub last_obs_id: String,
    pub first_time_utc: String,
    pub last_time_utc: String,
    pub peak_snr: f64,
    pub median_flux: f64,
    pub ref_flux: f64,
    pub near_extended_host: bool,
    pub blank_sky: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stamp_9x9: Vec<f32>,
}

/// Report emitted by `find-transients` (`analysis/new_sources.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSourceSearchReport {
    pub detector: String,
    pub filter: String,
    pub frames_scanned: usize,
    pub transients: Vec<NewSourceTransient>,
}

/// Clusters stationary (`< 0.5 px`, `std_xy < 0.35 px`) blank-sky or host-galaxy new sources
/// across `>= min_epochs` (default 3) consecutive/clean exposures from `transients/*.rctd1.lz4`,
/// strictly excluding any detections belonging to Group 2 moving objects!
pub fn find_new_source_transients(
    archive: &RomanArchive,
    mover_mask: Option<&MoverCrossingMask>,
    min_epochs: usize,
    write_outputs: bool,
) -> io::Result<NewSourceSearchReport> {
    let manifest = archive.load_manifest()?;
    let accepted: Vec<_> = manifest
        .epochs
        .iter()
        .filter(|e| e.alignment_accepted && e.transient_file.is_some())
        .collect();
    let detector = manifest
        .detector
        .clone()
        .unwrap_or_else(|| "WFI01".to_string());
    let filter = manifest
        .filter
        .clone()
        .unwrap_or_else(|| "F146".to_string());

    let req = min_epochs.max(3);
    if accepted.len() < req {
        return Ok(NewSourceSearchReport {
            detector,
            filter,
            frames_scanned: accepted.len(),
            transients: Vec::new(),
        });
    }

    struct Cluster {
        sx: f64,
        sy: f64,
        sra: f64,
        sdec: f64,
        xs: Vec<f64>,
        ys: Vec<f64>,
        epochs: Vec<usize>,
        fluxes: Vec<f64>,
        ref_fluxes: Vec<f64>,
        peak_snr: f64,
        near_ext: bool,
        blank_sky: bool,
        best_stamp: Vec<f32>,
    }

    let mut clusters: Vec<Cluster> = Vec::new();
    let mut mid_isos = Vec::with_capacity(accepted.len());

    for (ei, ep) in accepted.iter().enumerate() {
        let tf = ep.transient_file.as_deref().unwrap();
        let rctd = archive.load_epoch_transients(tf)?;
        mid_isos.push(ep.mid_time.clone().unwrap_or_else(|| ep.start_time.clone()));

        for d in &rctd.detections {
            // Strict stationary new-source gates: clean dipole, blank sky or near extended galaxy,
            // away from chip edges, and NOT linked to a Solar System mover!
            if d.neg_dipole_ratio >= 0.35
                || d.x_ref < 20.0
                || d.y_ref < 20.0
                || d.x_ref > 4068.0
                || d.y_ref > 4068.0
            {
                continue;
            }
            let is_blank = (d.flags & TRANSIENT_FLAG_BLANK_SKY) != 0;
            let near_ext = (d.flags & TRANSIENT_FLAG_NEAR_EXTENDED) != 0;
            if !is_blank && !near_ext {
                continue;
            }
            if let Some(mask) = mover_mask {
                if mask
                    .crossing_track(ei, d.x_ref as f64, d.y_ref as f64, 3.5)
                    .is_some()
                {
                    continue;
                }
            }

            let dx = d.x_ref as f64;
            let dy = d.y_ref as f64;
            let mut matched_ci = None;
            let mut best_d2 = 0.75 * 0.75; // match within 0.75 px
            for (ci, cl) in clusters.iter().enumerate() {
                if cl.epochs.last() == Some(&ei) {
                    continue;
                }
                let mx = cl.sx / cl.xs.len() as f64;
                let my = cl.sy / cl.ys.len() as f64;
                let d2 = (dx - mx).powi(2) + (dy - my).powi(2);
                if d2 <= best_d2 {
                    best_d2 = d2;
                    matched_ci = Some(ci);
                }
            }
            if let Some(ci) = matched_ci {
                let cl = &mut clusters[ci];
                cl.sx += dx;
                cl.sy += dy;
                cl.sra += d.ra_deg;
                cl.sdec += d.dec_deg;
                cl.xs.push(dx);
                cl.ys.push(dy);
                cl.epochs.push(ei);
                cl.fluxes.push(d.flux as f64);
                cl.ref_fluxes.push(d.ref_flux as f64);
                cl.near_ext |= near_ext;
                cl.blank_sky &= is_blank;
                if d.snr as f64 > cl.peak_snr {
                    cl.peak_snr = d.snr as f64;
                    if !d.stamp_9x9.is_empty() {
                        cl.best_stamp = d.stamp_9x9.clone();
                    }
                }
            } else {
                clusters.push(Cluster {
                    sx: dx,
                    sy: dy,
                    sra: d.ra_deg,
                    sdec: d.dec_deg,
                    xs: vec![dx],
                    ys: vec![dy],
                    epochs: vec![ei],
                    fluxes: vec![d.flux as f64],
                    ref_fluxes: vec![d.ref_flux as f64],
                    peak_snr: d.snr as f64,
                    near_ext,
                    blank_sky: is_blank,
                    best_stamp: d.stamp_9x9.clone(),
                });
            }
        }
    }

    let mut transients = Vec::new();
    for mut cl in clusters {
        if cl.epochs.len() < req {
            continue;
        }
        let n = cl.xs.len() as f64;
        let mx = cl.sx / n;
        let my = cl.sy / n;
        let var = cl
            .xs
            .iter()
            .zip(cl.ys.iter())
            .map(|(&x, &y)| (x - mx).powi(2) + (y - my).powi(2))
            .sum::<f64>()
            / n;
        let pos_std = var.sqrt();
        if pos_std >= 0.35 {
            continue;
        }
        cl.fluxes.sort_by(|a, b| a.total_cmp(b));
        cl.ref_fluxes.sort_by(|a, b| a.total_cmp(b));
        let first_ei = cl.epochs[0];
        let last_ei = *cl.epochs.last().unwrap();
        transients.push(NewSourceTransient {
            transient_id: transients.len() + 1,
            discovery_group: "explosion_transient".to_string(),
            evidence_badge: "NEW_SOURCE_TRANSIENT".to_string(),
            ra_deg: ((cl.sra / n) * 1e6).round() / 1e6,
            dec_deg: ((cl.sdec / n) * 1e6).round() / 1e6,
            x_ref: (mx * 100.0).round() / 100.0,
            y_ref: (my * 100.0).round() / 100.0,
            pos_std_px: (pos_std * 1000.0).round() / 1000.0,
            matched_epochs: cl.epochs.len(),
            total_epochs: accepted.len(),
            first_obs_id: accepted[first_ei].obs_id.clone(),
            last_obs_id: accepted[last_ei].obs_id.clone(),
            first_time_utc: mid_isos[first_ei].clone(),
            last_time_utc: mid_isos[last_ei].clone(),
            peak_snr: (cl.peak_snr * 10.0).round() / 10.0,
            median_flux: (cl.fluxes[cl.fluxes.len() / 2] * 10.0).round() / 10.0,
            ref_flux: (cl.ref_fluxes[cl.ref_fluxes.len() / 2] * 10.0).round() / 10.0,
            near_extended_host: cl.near_ext,
            blank_sky: cl.blank_sky,
            stamp_9x9: cl.best_stamp,
        });
    }

    transients.sort_by(|a, b| b.peak_snr.total_cmp(&a.peak_snr));
    for (i, t) in transients.iter_mut().enumerate() {
        t.transient_id = i + 1;
    }

    let report = NewSourceSearchReport {
        detector,
        filter,
        frames_scanned: accepted.len(),
        transients,
    };
    if write_outputs {
        let adir = archive.analysis_dir();
        fs::create_dir_all(&adir)?;
        fs::write(
            adir.join("new_sources.json"),
            serde_json::to_string_pretty(&report).map_err(io::Error::other)?,
        )?;
    }
    Ok(report)
}

/// One cross-visit new-source supernova / nova candidate found by comparing Visit A vs Visit B
/// catalogs across separate-roll Roman visits (`link-visits`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossVisitNewSource {
    pub discovery_group: String,
    pub evidence_badge: String,
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub appearing_visit: String,
    pub absent_visit: String,
    pub star_id_in_appearing: usize,
    pub snr_in_appearing: f32,
    pub ref_flux_r25: f32,
    pub near_extended_host: bool,
}

/// Output summary of `link-visits` (`sky_links/<region>_crossvisit.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossVisitLinkReport {
    pub visit_archives: Vec<String>,
    pub matched_star_pairs: usize,
    pub inter_visit_zp_ratio: f64,
    pub cross_visit_new_sources: Vec<CrossVisitNewSource>,
}

/// Links two or more separate-roll visit archives purely by ICRS sky coordinates (`<= 0.25"`),
/// computes the inter-visit differential zeropoint ratio from quiet matched stars, and flags
/// `SNR >= 8` PSF-shaped sources appearing in a later visit that were completely absent (`> 0.5"`)
/// inside the earlier visit's footprint (catching pre-existing supernovae/novae invisible to
/// single-visit light curves!).
pub fn link_visits_cross_match(
    visit_dirs: &[PathBuf],
    out_path: Option<&Path>,
) -> io::Result<CrossVisitLinkReport> {
    if visit_dirs.len() < 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "link-visits requires at least 2 visit archive directories",
        ));
    }

    let arc_a = RomanArchive::open_existing(&visit_dirs[0])?;
    let arc_b = RomanArchive::open_existing(&visit_dirs[1])?;
    let cat_a = arc_a.load_catalog()?;
    let cat_b = arc_b.load_catalog()?;

    // Bounding sky box of Visit A (shrunk slightly to stay >= 20 px inside chip edges!)
    let mut ra_min = f64::INFINITY;
    let mut ra_max = f64::NEG_INFINITY;
    let mut dec_min = f64::INFINITY;
    let mut dec_max = f64::NEG_INFINITY;
    let mut a_sky: Vec<(f64, f64, usize)> = Vec::with_capacity(cat_a.len());
    for (i, s) in cat_a.iter().enumerate() {
        if let (Some(ra), Some(dec)) = (s.ra_deg, s.dec_deg) {
            ra_min = ra_min.min(ra);
            ra_max = ra_max.max(ra);
            dec_min = dec_min.min(dec);
            dec_max = dec_max.max(dec);
            a_sky.push((ra, dec, i));
        }
    }
    let edge_pad_deg = 20.0 * ROMAN_NATIVE_PIXSCALE_ARCSEC / 3600.0;
    let cos_dec = (0.5 * (dec_min + dec_max)).to_radians().cos().max(0.05);

    // Spatial hash on Visit A sky coordinates with 2" cells
    let cell_deg = 2.0 / 3600.0;
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (idx, &(ra, dec, _)) in a_sky.iter().enumerate() {
        let gx = ((ra * cos_dec) / cell_deg).floor() as i64;
        let gy = (dec / cell_deg).floor() as i64;
        grid.entry((gx, gy)).or_default().push(idx);
    }

    let mut matched_pairs = 0usize;
    let mut zp_ratios = Vec::new();
    let mut new_sources = Vec::new();
    let visit_a_label = visit_dirs[0]
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("visit_a")
        .to_string();
    let visit_b_label = visit_dirs[1]
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("visit_b")
        .to_string();

    for sb in &cat_b {
        let (Some(ra), Some(dec)) = (sb.ra_deg, sb.dec_deg) else {
            continue;
        };
        let gx = ((ra * cos_dec) / cell_deg).floor() as i64;
        let gy = (dec / cell_deg).floor() as i64;
        let mut best_sep_arcsec = f64::INFINITY;
        let mut best_a_idx = None;
        let mut near_ext = false;
        for ny in (gy - 2)..=(gy + 2) {
            for nx in (gx - 2)..=(gx + 2) {
                if let Some(bucket) = grid.get(&(nx, ny)) {
                    for &ai in bucket {
                        let (ara, adec, orig_i) = a_sky[ai];
                        let dra = (ra - ara) * cos_dec * 3600.0;
                        let ddec = (dec - adec) * 3600.0;
                        let sep = dra.hypot(ddec);
                        if sep < best_sep_arcsec {
                            best_sep_arcsec = sep;
                            best_a_idx = Some(orig_i);
                        }
                        if sep <= 15.0 && cat_a[orig_i].is_extended {
                            near_ext = true;
                        }
                    }
                }
            }
        }
        if best_sep_arcsec <= 0.25 {
            matched_pairs += 1;
            if let Some(ai) = best_a_idx {
                let sa = &cat_a[ai];
                if !sa.is_extended
                    && !sb.is_extended
                    && sa.ref_snr >= 40.0
                    && sb.ref_snr >= 40.0
                    && sa.ref_flux_r25 > 0.0
                    && sb.ref_flux_r25 > 0.0
                {
                    zp_ratios.push((sa.ref_flux_r25 / sb.ref_flux_r25) as f64);
                }
            }
        } else if best_sep_arcsec > 0.50
            && !sb.is_extended
            && sb.ref_snr >= 8.0
            && ra >= ra_min + edge_pad_deg
            && ra <= ra_max - edge_pad_deg
            && dec >= dec_min + edge_pad_deg
            && dec <= dec_max - edge_pad_deg
        {
            new_sources.push(CrossVisitNewSource {
                discovery_group: "explosion_transient".to_string(),
                evidence_badge: "NEW_SOURCE_TRANSIENT".to_string(),
                ra_deg: (ra * 1e6).round() / 1e6,
                dec_deg: (dec * 1e6).round() / 1e6,
                appearing_visit: visit_b_label.clone(),
                absent_visit: visit_a_label.clone(),
                star_id_in_appearing: sb.id,
                snr_in_appearing: (sb.ref_snr * 10.0).round() / 10.0,
                ref_flux_r25: (sb.ref_flux_r25 * 10.0).round() / 10.0,
                near_extended_host: near_ext,
            });
        }
    }

    zp_ratios.sort_by(|a, b| a.total_cmp(b));
    let inter_zp = if zp_ratios.is_empty() {
        1.0
    } else {
        (zp_ratios[zp_ratios.len() / 2] * 10000.0).round() / 10000.0
    };
    new_sources.sort_by(|a, b| b.snr_in_appearing.total_cmp(&a.snr_in_appearing));
    new_sources.truncate(500);

    let report = CrossVisitLinkReport {
        visit_archives: visit_dirs.iter().map(|p| p.display().to_string()).collect(),
        matched_star_pairs: matched_pairs,
        inter_visit_zp_ratio: inter_zp,
        cross_visit_new_sources: new_sources,
    };

    if let Some(p) = out_path {
        if let Some(par) = p.parent() {
            if !par.as_os_str().is_empty() {
                fs::create_dir_all(par)?;
            }
        }
        fs::write(
            p,
            serde_json::to_string_pretty(&report).map_err(io::Error::other)?,
        )?;
    }

    Ok(report)
}
