use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const BLOCK_MAGIC: &[u8; 4] = b"\xD3BLK";
const MAX_ASDF_BLOCK_BYTES: usize = 512 * 1024 * 1024;
const MAX_ASDF_DIM: usize = 32_768;

#[derive(Debug, Clone, Serialize)]
pub struct AsdfBlockInfo {
    pub index: usize,
    pub offset: u64,
    pub compression: String,
    pub allocated_size: u64,
    pub used_size: u64,
    pub data_size: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AsdfNdarrayMeta {
    pub name: String,
    pub source_block: usize,
    pub datatype: String,
    pub byteorder: String,
    pub shape: Vec<usize>,
}

/// Optional Gaia DR3 Tweakreg tangent-plane linear correction inside Roman L2 GWCS.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TpAffineCorrection {
    pub det_to_optic_angles: [f64; 3],
    pub det_to_optic_order: String,
    pub optic_to_det_angles: [f64; 3],
    pub optic_to_det_order: String,
    pub matrix: [[f64; 2]; 2],
    pub translation: [f64; 2],
}

/// Full Roman WFI Level-2 GWCS pipeline (`detector -> v2v3 -> v2v3vacorr -> v2v3corr -> ICRS`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RomanGwcs {
    pub shift_x: f64,
    pub shift_y: f64,
    pub poly_x: Vec<Vec<f64>>,
    pub poly_y: Vec<Vec<f64>>,
    pub rot_x: Vec<Vec<f64>>,
    pub rot_y: Vec<Vec<f64>>,
    pub v2_ref: f64,
    pub v3_ref: f64,
    pub dva_scale_v2: f64,
    pub dva_scale_v3: f64,
    pub dva_shift_v2: f64,
    pub dva_shift_v3: f64,
    pub tp_affine: Option<TpAffineCorrection>,
    pub v23_to_sky_angles: Vec<f64>,
    pub v23_to_sky_order: String,
}

impl RomanGwcs {
    pub fn pixel_to_sky(&self, x: f64, y: f64) -> (f64, f64) {
        let u = x + self.shift_x;
        let v = y + self.shift_y;
        let ix = eval_poly2d(&self.poly_x, u, v);
        let iy = eval_poly2d(&self.poly_y, u, v);
        let dv2 = eval_poly2d(&self.rot_x, ix, iy);
        let dv3 = eval_poly2d(&self.rot_y, ix, iy);

        let mut v2 = (dv2 + self.v2_ref) * self.dva_scale_v2 + self.dva_shift_v2;
        let mut v3 = (dv3 + self.v3_ref) * self.dva_scale_v3 + self.dva_shift_v3;

        if let Some(ref tp) = self.tp_affine {
            let c0 = s2c_deg(v2 / 3600.0, v3 / 3600.0);
            let c1 = rotate_sequence_3d(c0, &tp.det_to_optic_angles, &tp.det_to_optic_order);
            let xt = c1[1] / c1[0];
            let yt = c1[2] / c1[0];
            let xt2 = tp.matrix[0][0] * xt + tp.matrix[0][1] * yt + tp.translation[0];
            let yt2 = tp.matrix[1][0] * xt + tp.matrix[1][1] * yt + tp.translation[1];
            let c2 = rotate_sequence_3d(
                [1.0, xt2, yt2],
                &tp.optic_to_det_angles,
                &tp.optic_to_det_order,
            );
            let (lon_deg, lat_deg) = c2s_deg(c2, false);
            v2 = lon_deg * 3600.0;
            v3 = lat_deg * 3600.0;
        }

        let c_sky = rotate_sequence_3d(
            s2c_deg(v2 / 3600.0, v3 / 3600.0),
            &self.v23_to_sky_angles,
            &self.v23_to_sky_order,
        );
        c2s_deg(c_sky, true)
    }

    pub fn pixel_area_sr(&self) -> f64 {
        let (ra0, dec0) = self.pixel_to_sky(2044.0, 2044.0);
        let (ra_x, dec_x) = self.pixel_to_sky(2045.0, 2044.0);
        let (ra_y, dec_y) = self.pixel_to_sky(2044.0, 2045.0);
        let cos_d = dec0.to_radians().cos();
        let dx_ra = wrap_dra(ra_x - ra0).to_radians() * cos_d;
        let dx_dec = (dec_x - dec0).to_radians();
        let dy_ra = wrap_dra(ra_y - ra0).to_radians() * cos_d;
        let dy_dec = (dec_y - dec0).to_radians();
        (dx_ra * dy_dec - dx_dec * dy_ra).abs()
    }
}

/// Imaging WCS parsed from either Roman L3 `fitswcs_imaging` (TAN) or Roman L2 `gwcs/wcs` (full distortion + Gaia DR3 tweakreg).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AsdfWcs {
    FitsTan {
        crpix: [f64; 2],
        crval: [f64; 2],
        cdelt: [f64; 2],
        pc: [[f64; 2]; 2],
    },
    RomanGwcs(Box<RomanGwcs>),
}

impl AsdfWcs {
    /// Converts 0-indexed pixel coordinates `(x, y)` into ICRS `(ra_deg, dec_deg)`.
    pub fn pixel_to_sky(&self, x: f64, y: f64) -> (f64, f64) {
        match self {
            AsdfWcs::FitsTan {
                crpix,
                crval,
                cdelt,
                pc,
            } => {
                let dx = x - crpix[0];
                let dy = y - crpix[1];
                let xi_deg = (pc[0][0] * dx + pc[0][1] * dy) * cdelt[0];
                let eta_deg = (pc[1][0] * dx + pc[1][1] * dy) * cdelt[1];

                let xi = xi_deg.to_radians();
                let eta = eta_deg.to_radians();
                let ra0 = crval[0].to_radians();
                let dec0 = crval[1].to_radians();

                let denom = dec0.cos() - eta * dec0.sin();
                let ra = ra0 + xi.atan2(denom);
                let dec = ((dec0.sin() + eta * dec0.cos()) * (ra - ra0).cos()).atan2(denom);

                let mut ra_deg = ra.to_degrees() % 360.0;
                if ra_deg < 0.0 {
                    ra_deg += 360.0;
                }
                (ra_deg, dec.to_degrees())
            }
            AsdfWcs::RomanGwcs(g) => g.pixel_to_sky(x, y),
        }
    }

    /// Inverse WCS mapping: projects ICRS `(ra_deg, dec_deg)` to detector `(x, y)` pixels
    /// via damped 2D Newton-Raphson (converges to `< 1e-4 px` = `0.01 mas` in ~5 iterations).
    pub fn sky_to_pixel(
        &self,
        ra_deg: f64,
        dec_deg: f64,
        width: usize,
        height: usize,
    ) -> Option<(f64, f64)> {
        let cos_d = dec_deg.to_radians().cos().max(1e-6);
        let wrap_dra = |r1: f64, r2: f64| -> f64 {
            let mut d = r1 - r2;
            if d > 180.0 {
                d -= 360.0;
            } else if d < -180.0 {
                d += 360.0;
            }
            d * cos_d
        };

        let mut x = width as f64 * 0.5;
        let mut y = height as f64 * 0.5;

        for _ in 0..14 {
            let (ra, dec) = self.pixel_to_sky(x, y);
            let ex = wrap_dra(ra, ra_deg);
            let ey = dec - dec_deg;
            if ex.hypot(ey) < 1e-8 {
                return Some((x, y));
            }
            let (ra_x, dec_x) = self.pixel_to_sky(x + 1.0, y);
            let (ra_y, dec_y) = self.pixel_to_sky(x, y + 1.0);
            let j00 = wrap_dra(ra_x, ra);
            let j10 = dec_x - dec;
            let j01 = wrap_dra(ra_y, ra);
            let j11 = dec_y - dec;
            let det = j00 * j11 - j01 * j10;
            if !det.is_finite() || det.abs() < 1e-18 {
                return None;
            }
            let dx = -(j11 * ex - j01 * ey) / det;
            let dy = -(-j10 * ex + j00 * ey) / det;
            let step = dx.hypot(dy);
            let scale = if step > 2500.0 { 2500.0 / step } else { 1.0 };
            x += dx * scale;
            y += dy * scale;
        }
        let (ra, dec) = self.pixel_to_sky(x, y);
        if wrap_dra(ra, ra_deg).hypot(dec - dec_deg) < 1e-4 {
            Some((x, y))
        } else {
            None
        }
    }

    /// Solid angle of one pixel in steradians (used to convert `MJy/sr` pixel sums into Janskys).
    pub fn pixel_area_sr(&self) -> f64 {
        match self {
            AsdfWcs::FitsTan { cdelt, pc, .. } => {
                let det = (pc[0][0] * pc[1][1] - pc[0][1] * pc[1][0]).abs();
                let det = if det > 0.0 { det } else { 1.0 };
                (cdelt[0].abs().to_radians()) * (cdelt[1].abs().to_radians()) * det
            }
            AsdfWcs::RomanGwcs(g) => g.pixel_area_sr(),
        }
    }
}

fn eval_poly2d(coeffs: &[Vec<f64>], x: f64, y: f64) -> f64 {
    let mut sum = 0.0;
    let mut xp = 1.0;
    for row in coeffs {
        let mut yp = 1.0;
        for &c in row {
            if c != 0.0 {
                sum += c * xp * yp;
            }
            yp *= y;
        }
        xp *= x;
    }
    sum
}

#[inline]
fn s2c_deg(lon_deg: f64, lat_deg: f64) -> [f64; 3] {
    let lo = lon_deg.to_radians();
    let la = lat_deg.to_radians();
    let cl = la.cos();
    [cl * lo.cos(), cl * lo.sin(), la.sin()]
}

#[inline]
fn c2s_deg(v: [f64; 3], wrap_360: bool) -> (f64, f64) {
    let r = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-15);
    let mut lon = v[1].atan2(v[0]).to_degrees();
    if wrap_360 && lon < 0.0 {
        lon += 360.0;
    }
    let lat = (v[2] / r).clamp(-1.0, 1.0).asin().to_degrees();
    (lon, lat)
}

fn rotate_sequence_3d(mut v: [f64; 3], angles_deg: &[f64], order: &str) -> [f64; 3] {
    for (&deg, ax) in angles_deg.iter().zip(order.bytes()) {
        let th = deg.to_radians();
        let (s, c) = th.sin_cos();
        let [x, y, z] = v;
        v = match ax {
            b'x' | b'X' => [x, c * y + s * z, -s * y + c * z],
            b'y' | b'Y' => [c * x - s * z, y, s * x + c * z],
            _ => [c * x + s * y, -s * x + c * y, z],
        };
    }
    v
}

#[inline]
fn wrap_dra(d: f64) -> f64 {
    if d > 180.0 {
        d - 360.0
    } else if d < -180.0 {
        d + 360.0
    } else {
        d
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AsdfMetadata {
    pub asdf_version: String,
    pub filter: Option<String>,
    pub detector: Option<String>,
    pub model_tag: Option<String>,
    pub is_level2: bool,
    pub original_unit: String,
    pub conversion_megajanskys: Option<f64>,
    pub pixel_area_sr: Option<f64>,
    pub start_time: Option<String>,
    pub mid_time: Option<String>,
    pub end_time: Option<String>,
    pub ra_v1: Option<f64>,
    pub dec_v1: Option<f64>,
    /// Exact NASA Roman `DEFINITIVE` ICRS/BCRS spacecraft position `[x, y, z]` in km from `meta.ephemeris`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spacecraft_xyz_km: Option<[f64; 3]>,
    /// Exact NASA Roman `DEFINITIVE` ICRS/BCRS spacecraft velocity `[vx, vy, vz]` in km/s from `meta.ephemeris`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spacecraft_vxyz_kms: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeris_reference_frame: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeris_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeris_type: Option<String>,
    pub wcs: Option<AsdfWcs>,
    pub arrays: Vec<AsdfNdarrayMeta>,
    pub blocks: Vec<AsdfBlockInfo>,
}

/// Decoded 2D linear-flux science array (converted to physical `MJy/sr` when L2
/// `conversion_megajanskys` is present) + optional `err`, `weight`, `dq` planes + WCS.
pub struct AsdfScienceImage {
    pub width: usize,
    pub height: usize,
    pub filter: Option<String>,
    pub detector: Option<String>,
    pub is_level2: bool,
    pub original_unit: String,
    pub conversion_megajanskys: Option<f64>,
    pub pixel_area_sr: Option<f64>,
    pub start_time: Option<String>,
    pub mid_time: Option<String>,
    pub end_time: Option<String>,
    pub ra_v1: Option<f64>,
    pub dec_v1: Option<f64>,
    /// Exact NASA Roman `DEFINITIVE` ICRS/BCRS spacecraft position `[x, y, z]` in km from `meta.ephemeris`.
    pub spacecraft_xyz_km: Option<[f64; 3]>,
    /// Exact NASA Roman `DEFINITIVE` ICRS/BCRS spacecraft velocity `[vx, vy, vz]` in km/s from `meta.ephemeris`.
    pub spacecraft_vxyz_kms: Option<[f64; 3]>,
    pub ephemeris_reference_frame: Option<String>,
    pub ephemeris_time: Option<String>,
    pub ephemeris_type: Option<String>,
    pub wcs: Option<AsdfWcs>,
    pub data: Vec<f32>,
    /// Optional Roman L2 `dumo` plane (uniform-weight minus optimal-weight jump-corrected ramp,
    /// scaled to `MJy/sr` when `is_level2`). Adding `data + dumo` recovers flux clipped by
    /// jump detection on moving asteroids (Xu & Liu 2026, arXiv:2612.44369).
    pub dumo: Option<Vec<f32>>,
    pub err: Option<Vec<f32>>,
    pub weight: Option<Vec<f32>>,
    pub dq: Option<Vec<u32>>,
}

impl AsdfScienceImage {
    /// Returns uniform-weight (`data + dumo`) pixel flux when `dumo` is present, or `data` otherwise.
    pub fn data_plus_dumo(&self) -> Vec<f32> {
        match self.dumo {
            Some(ref dumo) if dumo.len() == self.data.len() => self
                .data
                .iter()
                .zip(dumo.iter())
                .map(|(&d, &u)| if u.is_finite() { d + u } else { d })
                .collect(),
            _ => self.data.clone(),
        }
    }

    /// Returns the best available pixel solid angle in steradians:
    /// official `photometry.pixel_area` -> WCS Jacobian -> nominal 0.11"/px fallback.
    pub fn effective_pixel_area_sr(&self) -> f64 {
        if let Some(pa) = self.pixel_area_sr {
            if pa.is_finite() && pa > 0.0 {
                return pa;
            }
        }
        if let Some(ref wcs) = self.wcs {
            let pa = wcs.pixel_area_sr();
            if pa.is_finite() && pa > 0.0 {
                return pa;
            }
        }
        (0.11f64 / 3600.0).to_radians().powi(2)
    }
}

/// Quickly validates structural completeness of a cached `.asdf` file without decoding pixel
/// arrays: verifies exact `#ASDF ` signature, YAML tree, every binary block fitting strictly
/// within `file_len`, every declared ndarray's `source_block` existing in `blocks`, and the
/// exact primary 2D `float32` science array selected by `load_science_image` having full payload.
pub fn is_valid_complete_asdf(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let Ok(file_len) = file.metadata().map(|m| m.len()) else {
        return false;
    };
    let mut sig = [0u8; 6];
    if file.read_exact(&mut sig).is_err() || &sig != b"#ASDF " {
        return false;
    }
    if file.seek(SeekFrom::Start(0)).is_err() {
        return false;
    }
    let Ok((yaml_text, first_block_offset)) = read_asdf_header(&mut file) else {
        return false;
    };
    if first_block_offset >= file_len {
        return false;
    }
    let Ok(blocks) = scan_binary_blocks(&mut file, first_block_offset) else {
        return false;
    };
    if blocks.is_empty() {
        return false;
    }
    for blk in &blocks {
        let used_end = blk.offset.saturating_add(blk.used_size);
        let alloc_end = blk.offset.saturating_add(blk.allocated_size);
        if blk.used_size > blk.allocated_size || used_end > file_len || alloc_end > file_len {
            return false;
        }
    }
    let parsed = parse_yaml_summary(&yaml_text);
    if parsed.arrays.is_empty() {
        return false;
    }
    // Every declared array block reference MUST exist in the scanned binary blocks!
    if parsed.arrays.iter().any(|a| a.source_block >= blocks.len()) {
        return false;
    }
    // Validate the exact primary 2D float32 science array that `load_science_image` will decode!
    let Some(target) = parsed
        .arrays
        .iter()
        .find(|a| a.name == "data" && a.shape.len() == 2 && a.datatype == "float32")
        .or_else(|| {
            parsed
                .arrays
                .iter()
                .find(|a| a.shape.len() == 2 && a.datatype == "float32")
        })
    else {
        return false;
    };
    let height = target.shape[0];
    let width = target.shape[1];
    if width == 0 || height == 0 || width > MAX_ASDF_DIM || height > MAX_ASDF_DIM {
        return false;
    }
    let Some(expected_bytes) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        return false;
    };
    let blk = &blocks[target.source_block];
    blk.data_size >= expected_bytes as u64
}

/// Inspects an ASDF file's YAML tree and binary block table without loading
/// the full pixel buffers into memory.
pub fn inspect_asdf(path: &Path) -> io::Result<AsdfMetadata> {
    let mut file = File::open(path)?;
    let (yaml_text, first_block_offset) = read_asdf_header(&mut file)?;
    let blocks = scan_binary_blocks(&mut file, first_block_offset)?;
    let parsed = parse_yaml_summary(&yaml_text);
    let wcs = parsed
        .wcs
        .or_else(|| resolve_binary_fits_wcs(&mut file, &blocks, &parsed.arrays));

    Ok(AsdfMetadata {
        asdf_version: parsed.asdf_version,
        filter: parsed.filter,
        detector: parsed.detector,
        model_tag: parsed.model_tag,
        is_level2: parsed.is_level2,
        original_unit: if parsed.is_level2 {
            "DN/s".to_string()
        } else {
            "MJy/sr".to_string()
        },
        conversion_megajanskys: parsed.conversion_megajanskys,
        pixel_area_sr: parsed.pixel_area_sr,
        start_time: parsed.start_time,
        mid_time: parsed.mid_time,
        end_time: parsed.end_time,
        ra_v1: parsed.ra_v1,
        dec_v1: parsed.dec_v1,
        spacecraft_xyz_km: parsed.spacecraft_xyz_km,
        spacecraft_vxyz_kms: parsed.spacecraft_vxyz_kms,
        ephemeris_reference_frame: parsed.ephemeris_reference_frame,
        ephemeris_time: parsed.ephemeris_time,
        ephemeris_type: parsed.ephemeris_type,
        wcs,
        arrays: parsed.arrays,
        blocks,
    })
}

/// Loads the primary 2D `float32` science `data` plane (plus `err`, `weight`, `dq`,
/// `start_time`, calibration metadata, and `wcs` when present) from a Roman L2/L3 ASDF file.
///
/// For Level-2 calibrated detector frames (`DN/s`) that provide `conversion_megajanskys`,
/// `data` and `err` are scaled once into calibrated `MJy/sr` so downstream photometry and
/// AB magnitude conversions are physically accurate across both L2 and L3 products.
pub fn load_science_image(path: &Path) -> io::Result<AsdfScienceImage> {
    let mut file = File::open(path)?;
    let (yaml_text, first_block_offset) = read_asdf_header(&mut file)?;
    let blocks = scan_binary_blocks(&mut file, first_block_offset)?;
    let parsed = parse_yaml_summary(&yaml_text);

    let target = parsed
        .arrays
        .iter()
        .find(|a| a.name == "data" && a.shape.len() == 2 && a.datatype == "float32")
        .or_else(|| {
            parsed
                .arrays
                .iter()
                .find(|a| a.shape.len() == 2 && a.datatype == "float32")
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "No 2D float32 science ndarray found in ASDF header",
            )
        })?;

    let height = target.shape[0];
    let width = target.shape[1];
    if width == 0 || height == 0 || width > MAX_ASDF_DIM || height > MAX_ASDF_DIM {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid ASDF image dimensions {width}x{height}"),
        ));
    }
    let _ = width
        .checked_mul(height)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ASDF dimension overflow"))?;

    let scale_c: Option<f32> = if parsed.is_level2 {
        parsed
            .conversion_megajanskys
            .filter(|c| c.is_finite() && *c > 0.0)
            .map(|c| c as f32)
    } else {
        None
    };

    let err_meta = parsed.arrays.iter().find(|a| {
        a.name == "err"
            && a.shape == [height, width]
            && (a.datatype == "float32" || a.datatype == "float16")
    });
    let weight_meta = parsed.arrays.iter().find(|a| {
        a.name == "weight"
            && a.shape == [height, width]
            && (a.datatype == "float32" || a.datatype == "float16")
    });
    let dumo_meta = parsed.arrays.iter().find(|a| {
        a.name == "dumo"
            && a.shape == [height, width]
            && (a.datatype == "float32" || a.datatype == "float16")
    });
    let dq_meta = parsed
        .arrays
        .iter()
        .find(|a| a.name == "dq" && a.shape == [height, width] && a.datatype == "uint32");

    // Pre-read raw compressed block slices sequentially from disk, then decompress, byte-swap,
    // and apply L2 MJy/sr calibration across all present planes in parallel (bit-exact).
    let data_raw = read_block_raw(&mut file, &blocks, target.source_block)?;
    let err_raw = match err_meta {
        Some(m) => Some((m, read_block_raw(&mut file, &blocks, m.source_block)?)),
        None => None,
    };
    let weight_raw = match weight_meta {
        Some(m) => Some((m, read_block_raw(&mut file, &blocks, m.source_block)?)),
        None => None,
    };
    let dumo_raw = match dumo_meta {
        Some(m) => Some((m, read_block_raw(&mut file, &blocks, m.source_block)?)),
        None => None,
    };
    let dq_raw = match dq_meta {
        Some(m) => Some((m, read_block_raw(&mut file, &blocks, m.source_block)?)),
        None => None,
    };

    let (data_res, err_res, weight_res, dumo_res, dq_res) = std::thread::scope(|s| {
        let h_data =
            s.spawn(|| decode_float_plane_from_raw(data_raw, target, width, height, scale_c));
        let h_err = err_raw.map(|(m, raw)| {
            s.spawn(move || decode_float_plane_from_raw(raw, m, width, height, scale_c))
        });
        let h_weight = weight_raw.map(|(m, raw)| {
            s.spawn(move || decode_float_plane_from_raw(raw, m, width, height, None))
        });
        let h_dumo = dumo_raw.map(|(m, raw)| {
            s.spawn(move || decode_float_plane_from_raw(raw, m, width, height, scale_c))
        });
        let h_dq = dq_raw
            .map(|(m, raw)| s.spawn(move || decode_u32_plane_from_raw(raw, m, width, height)));

        let data_r = h_data.join().unwrap();
        let err_r = h_err.map(|h| h.join().unwrap()).transpose();
        let weight_r = h_weight.map(|h| h.join().unwrap()).transpose();
        let dumo_r = h_dumo.map(|h| h.join().unwrap()).transpose();
        let dq_r = h_dq.map(|h| h.join().unwrap()).transpose();
        (data_r, err_r, weight_r, dumo_r, dq_r)
    });

    let data = data_res?;
    let err = err_res?;
    let weight = weight_res?;
    let dumo = dumo_res?;
    let dq = dq_res?;

    let wcs = parsed
        .wcs
        .or_else(|| resolve_binary_fits_wcs(&mut file, &blocks, &parsed.arrays));

    Ok(AsdfScienceImage {
        width,
        height,
        filter: parsed.filter,
        detector: parsed.detector,
        is_level2: parsed.is_level2,
        original_unit: if parsed.is_level2 {
            "DN/s".to_string()
        } else {
            "MJy/sr".to_string()
        },
        conversion_megajanskys: parsed.conversion_megajanskys,
        pixel_area_sr: parsed.pixel_area_sr,
        start_time: parsed.start_time,
        mid_time: parsed.mid_time,
        end_time: parsed.end_time,
        ra_v1: parsed.ra_v1,
        dec_v1: parsed.dec_v1,
        spacecraft_xyz_km: parsed.spacecraft_xyz_km,
        spacecraft_vxyz_kms: parsed.spacecraft_vxyz_kms,
        ephemeris_reference_frame: parsed.ephemeris_reference_frame,
        ephemeris_time: parsed.ephemeris_time,
        ephemeris_type: parsed.ephemeris_type,
        wcs,
        data,
        dumo,
        err,
        weight,
        dq,
    })
}

/// Zero-disk in-memory equivalent of `load_science_image`: parses an entire ASDF byte buffer
/// directly from RAM, zero-copy slicing compressed blocks and decoding all planes in parallel
/// (100% bit-exact with `load_science_image`).
pub fn load_science_image_from_bytes(bytes: &[u8]) -> io::Result<AsdfScienceImage> {
    let (yaml_text, first_block_offset) = match find_subslice(bytes, BLOCK_MAGIC) {
        Some(pos) => {
            if pos > 64 * 1024 * 1024 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ASDF YAML header exceeded 64 MiB without encountering binary block magic",
                ));
            }
            (
                String::from_utf8_lossy(&bytes[..pos]).into_owned(),
                pos as u64,
            )
        }
        None => {
            if bytes.len() > 64 * 1024 * 1024 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ASDF YAML header exceeded 64 MiB without encountering binary block magic",
                ));
            }
            (
                String::from_utf8_lossy(bytes).into_owned(),
                bytes.len() as u64,
            )
        }
    };

    let blocks = scan_binary_blocks_slice(bytes, first_block_offset);
    let parsed = parse_yaml_summary(&yaml_text);

    let target = parsed
        .arrays
        .iter()
        .find(|a| a.name == "data" && a.shape.len() == 2 && a.datatype == "float32")
        .or_else(|| {
            parsed
                .arrays
                .iter()
                .find(|a| a.shape.len() == 2 && a.datatype == "float32")
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "No 2D float32 science ndarray found in ASDF header",
            )
        })?;

    let height = target.shape[0];
    let width = target.shape[1];
    if width == 0 || height == 0 || width > MAX_ASDF_DIM || height > MAX_ASDF_DIM {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid ASDF image dimensions {width}x{height}"),
        ));
    }
    let _ = width
        .checked_mul(height)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ASDF dimension overflow"))?;

    let scale_c: Option<f32> = if parsed.is_level2 {
        parsed
            .conversion_megajanskys
            .filter(|c| c.is_finite() && *c > 0.0)
            .map(|c| c as f32)
    } else {
        None
    };

    let err_meta = parsed.arrays.iter().find(|a| {
        a.name == "err"
            && a.shape == [height, width]
            && (a.datatype == "float32" || a.datatype == "float16")
    });
    let weight_meta = parsed.arrays.iter().find(|a| {
        a.name == "weight"
            && a.shape == [height, width]
            && (a.datatype == "float32" || a.datatype == "float16")
    });
    let dumo_meta = parsed.arrays.iter().find(|a| {
        a.name == "dumo"
            && a.shape == [height, width]
            && (a.datatype == "float32" || a.datatype == "float16")
    });
    let dq_meta = parsed
        .arrays
        .iter()
        .find(|a| a.name == "dq" && a.shape == [height, width] && a.datatype == "uint32");

    let data_slice = slice_block_raw(bytes, &blocks, target.source_block)?;
    let err_slice = match err_meta {
        Some(m) => Some((m, slice_block_raw(bytes, &blocks, m.source_block)?)),
        None => None,
    };
    let weight_slice = match weight_meta {
        Some(m) => Some((m, slice_block_raw(bytes, &blocks, m.source_block)?)),
        None => None,
    };
    let dumo_slice = match dumo_meta {
        Some(m) => Some((m, slice_block_raw(bytes, &blocks, m.source_block)?)),
        None => None,
    };
    let dq_slice = match dq_meta {
        Some(m) => Some((m, slice_block_raw(bytes, &blocks, m.source_block)?)),
        None => None,
    };

    let (data_res, err_res, weight_res, dumo_res, dq_res) = std::thread::scope(|s| {
        let h_data = s.spawn(|| {
            decode_float_plane_from_slice(
                data_slice.0,
                data_slice.1,
                target,
                width,
                height,
                scale_c,
            )
        });
        let h_err = err_slice.map(|(m, (blk, sl))| {
            s.spawn(move || decode_float_plane_from_slice(blk, sl, m, width, height, scale_c))
        });
        let h_weight = weight_slice.map(|(m, (blk, sl))| {
            s.spawn(move || decode_float_plane_from_slice(blk, sl, m, width, height, None))
        });
        let h_dumo = dumo_slice.map(|(m, (blk, sl))| {
            s.spawn(move || decode_float_plane_from_slice(blk, sl, m, width, height, scale_c))
        });
        let h_dq = dq_slice.map(|(m, (blk, sl))| {
            s.spawn(move || decode_u32_plane_from_slice(blk, sl, m, width, height))
        });

        let data_r = h_data.join().unwrap();
        let err_r = h_err.map(|h| h.join().unwrap()).transpose();
        let weight_r = h_weight.map(|h| h.join().unwrap()).transpose();
        let dumo_r = h_dumo.map(|h| h.join().unwrap()).transpose();
        let dq_r = h_dq.map(|h| h.join().unwrap()).transpose();
        (data_r, err_r, weight_r, dumo_r, dq_r)
    });

    let data = data_res?;
    let err = err_res?;
    let weight = weight_res?;
    let dumo = dumo_res?;
    let dq = dq_res?;

    let wcs = parsed
        .wcs
        .or_else(|| resolve_binary_fits_wcs_slice(bytes, &blocks, &parsed.arrays));

    Ok(AsdfScienceImage {
        width,
        height,
        filter: parsed.filter,
        detector: parsed.detector,
        is_level2: parsed.is_level2,
        original_unit: if parsed.is_level2 {
            "DN/s".to_string()
        } else {
            "MJy/sr".to_string()
        },
        conversion_megajanskys: parsed.conversion_megajanskys,
        pixel_area_sr: parsed.pixel_area_sr,
        start_time: parsed.start_time,
        mid_time: parsed.mid_time,
        end_time: parsed.end_time,
        ra_v1: parsed.ra_v1,
        dec_v1: parsed.dec_v1,
        spacecraft_xyz_km: parsed.spacecraft_xyz_km,
        spacecraft_vxyz_kms: parsed.spacecraft_vxyz_kms,
        ephemeris_reference_frame: parsed.ephemeris_reference_frame,
        ephemeris_time: parsed.ephemeris_time,
        ephemeris_type: parsed.ephemeris_type,
        wcs,
        data,
        dumo,
        err,
        weight,
        dq,
    })
}

fn scan_binary_blocks_slice(bytes: &[u8], start_offset: u64) -> Vec<AsdfBlockInfo> {
    let file_len = bytes.len() as u64;
    let mut blocks = Vec::new();
    let mut pos = start_offset;
    let mut index = 0usize;

    while pos + 54 <= file_len {
        let p = pos as usize;
        if &bytes[p..p + 4] != BLOCK_MAGIC {
            break;
        }
        let header_size = u16::from_be_bytes([bytes[p + 4], bytes[p + 5]]) as u64;
        if header_size < 48 || pos + 6 + header_size > file_len {
            break;
        }
        let hdr = &bytes[p + 6..p + 6 + header_size as usize];
        let comp_raw = &hdr[4..8];
        let compression = comp_raw
            .iter()
            .copied()
            .take_while(|&b| b != 0)
            .map(|b| b as char)
            .collect::<String>();
        let compression = if compression.is_empty() {
            "none".to_string()
        } else {
            compression
        };
        let allocated_size = u64::from_be_bytes(hdr[8..16].try_into().unwrap());
        let used_size = u64::from_be_bytes(hdr[16..24].try_into().unwrap());
        let data_size = u64::from_be_bytes(hdr[24..32].try_into().unwrap());

        let payload_offset = pos + 6 + header_size;
        blocks.push(AsdfBlockInfo {
            index,
            offset: payload_offset,
            compression,
            allocated_size,
            used_size,
            data_size,
        });
        pos = payload_offset.saturating_add(allocated_size);
        index += 1;
    }
    blocks
}

fn slice_block_raw<'a>(
    bytes: &'a [u8],
    blocks: &'a [AsdfBlockInfo],
    source_block: usize,
) -> io::Result<(&'a AsdfBlockInfo, &'a [u8])> {
    let blk = blocks.get(source_block).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Referenced ASDF block {source_block} out of range"),
        )
    })?;
    if blk.used_size as usize > MAX_ASDF_BLOCK_BYTES
        || blk.data_size as usize > MAX_ASDF_BLOCK_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "ASDF block {} exceeds safety limit ({} / {} bytes > {})",
                blk.index, blk.used_size, blk.data_size, MAX_ASDF_BLOCK_BYTES
            ),
        ));
    }
    let start = blk.offset as usize;
    let end = start.checked_add(blk.used_size as usize).ok_or_else(|| {
        io::Error::new(io::ErrorKind::UnexpectedEof, "ASDF block offset overflow")
    })?;
    if end > bytes.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "ASDF block {} truncated ({end} > {})",
                blk.index,
                bytes.len()
            ),
        ));
    }
    Ok((blk, &bytes[start..end]))
}

fn resolve_binary_fits_wcs_slice(
    bytes: &[u8],
    blocks: &[AsdfBlockInfo],
    arrays: &[AsdfNdarrayMeta],
) -> Option<AsdfWcs> {
    let decode_vec = |meta: &AsdfNdarrayMeta, expected_len: usize| -> Option<Vec<f64>> {
        if meta.datatype != "float64" {
            return None;
        }
        let (blk, sl) = slice_block_raw(bytes, blocks, meta.source_block).ok()?;
        let raw = decompress_block_payload_slice(blk, sl).ok()?;
        let need = expected_len * 8;
        if raw.len() < need {
            return None;
        }
        let big = meta.byteorder == "big";
        let mut out = Vec::with_capacity(expected_len);
        for &arr in raw[..need].as_chunks::<8>().0 {
            let v = if big {
                f64::from_be_bytes(arr)
            } else {
                f64::from_le_bytes(arr)
            };
            if !v.is_finite() {
                return None;
            }
            out.push(v);
        }
        Some(out)
    };
    let find_1d2 = |name: &str| {
        arrays
            .iter()
            .find(|a| a.name == name && a.shape == [2] && a.datatype == "float64")
    };
    let crpix_v = decode_vec(find_1d2("crpix")?, 2)?;
    let crval_v = decode_vec(find_1d2("crval")?, 2)?;
    let cdelt_v = decode_vec(find_1d2("cdelt")?, 2)?;
    let pc = arrays
        .iter()
        .find(|a| a.name == "pc" && a.shape == [2, 2] && a.datatype == "float64")
        .and_then(|m| decode_vec(m, 4))
        .map(|v| [[v[0], v[1]], [v[2], v[3]]])
        .unwrap_or([[1.0, 0.0], [0.0, 1.0]]);
    Some(AsdfWcs::FitsTan {
        crpix: [crpix_v[0], crpix_v[1]],
        crval: [crval_v[0], crval_v[1]],
        cdelt: [cdelt_v[0], cdelt_v[1]],
        pc,
    })
}

fn decode_f64_vec(
    file: &mut File,
    blocks: &[AsdfBlockInfo],
    meta: &AsdfNdarrayMeta,
    expected_len: usize,
) -> Option<Vec<f64>> {
    if meta.datatype != "float64" {
        return None;
    }
    let blk = blocks.get(meta.source_block)?;
    let raw = read_block_payload(file, blk).ok()?;
    let need = expected_len * 8;
    if raw.len() < need {
        return None;
    }
    let big = meta.byteorder == "big";
    let mut out = Vec::with_capacity(expected_len);
    for &arr in raw[..need].as_chunks::<8>().0 {
        let v = if big {
            f64::from_be_bytes(arr)
        } else {
            f64::from_le_bytes(arr)
        };
        if !v.is_finite() {
            return None;
        }
        out.push(v);
    }
    Some(out)
}

/// Resolves L3 `fitswcs_imaging` TAN WCS when `crpix`, `crval`, `cdelt`, and `pc` are stored
/// as ASDF binary ndarray blocks (`source: <idx>`) instead of inline YAML lists.
fn resolve_binary_fits_wcs(
    file: &mut File,
    blocks: &[AsdfBlockInfo],
    arrays: &[AsdfNdarrayMeta],
) -> Option<AsdfWcs> {
    let find_1d2 = |name: &str| {
        arrays
            .iter()
            .find(|a| a.name == name && a.shape == [2] && a.datatype == "float64")
    };
    let crpix_v = decode_f64_vec(file, blocks, find_1d2("crpix")?, 2)?;
    let crval_v = decode_f64_vec(file, blocks, find_1d2("crval")?, 2)?;
    let cdelt_v = decode_f64_vec(file, blocks, find_1d2("cdelt")?, 2)?;
    let pc = arrays
        .iter()
        .find(|a| a.name == "pc" && a.shape == [2, 2] && a.datatype == "float64")
        .and_then(|m| decode_f64_vec(file, blocks, m, 4))
        .map(|v| [[v[0], v[1]], [v[2], v[3]]])
        .unwrap_or([[1.0, 0.0], [0.0, 1.0]]);

    Some(AsdfWcs::FitsTan {
        crpix: [crpix_v[0], crpix_v[1]],
        crval: [crval_v[0], crval_v[1]],
        cdelt: [cdelt_v[0], cdelt_v[1]],
        pc,
    })
}

fn read_block_raw<'a>(
    file: &mut File,
    blocks: &'a [AsdfBlockInfo],
    source_block: usize,
) -> io::Result<(&'a AsdfBlockInfo, Vec<u8>)> {
    let blk = blocks.get(source_block).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Referenced ASDF block {source_block} out of range"),
        )
    })?;
    if blk.used_size as usize > MAX_ASDF_BLOCK_BYTES
        || blk.data_size as usize > MAX_ASDF_BLOCK_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "ASDF block {} exceeds safety limit ({} / {} bytes > {})",
                blk.index, blk.used_size, blk.data_size, MAX_ASDF_BLOCK_BYTES
            ),
        ));
    }
    file.seek(SeekFrom::Start(blk.offset))?;
    let mut compressed = vec![0u8; blk.used_size as usize];
    file.read_exact(&mut compressed)?;
    Ok((blk, compressed))
}

fn decompress_block_payload_slice(blk: &AsdfBlockInfo, compressed: &[u8]) -> io::Result<Vec<u8>> {
    match blk.compression.as_str() {
        "none" => Ok(compressed.to_vec()),
        "zlib" => {
            let max_out = (blk.data_size as usize).min(MAX_ASDF_BLOCK_BYTES);
            let mut dec = ZlibDecoder::new(compressed).take((max_out + 1) as u64);
            let mut out = Vec::with_capacity(max_out);
            dec.read_to_end(&mut out)?;
            if out.len() > max_out {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ASDF zlib block decompressed past declared data_size",
                ));
            }
            Ok(out)
        }
        "lz4" => decompress_asdf_lz4(compressed, blk.data_size as usize),
        other => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("Unsupported ASDF block compression '{other}'"),
        )),
    }
}

fn decompress_block_payload(blk: &AsdfBlockInfo, compressed: Vec<u8>) -> io::Result<Vec<u8>> {
    if blk.compression == "none" {
        return Ok(compressed);
    }
    decompress_block_payload_slice(blk, &compressed)
}

fn decode_float_plane_from_slice(
    blk: &AsdfBlockInfo,
    compressed: &[u8],
    meta: &AsdfNdarrayMeta,
    width: usize,
    height: usize,
    scale: Option<f32>,
) -> io::Result<Vec<f32>> {
    let elem_bytes = if meta.datatype == "float16" { 2 } else { 4 };
    let expected_bytes = width * height * elem_bytes;
    let raw_bytes = decompress_block_payload_slice(blk, compressed)?;
    decode_float_plane_bytes(
        blk.index,
        &raw_bytes,
        meta,
        width,
        height,
        scale,
        expected_bytes,
    )
}

fn decode_float_plane_from_raw(
    raw_blk: (&AsdfBlockInfo, Vec<u8>),
    meta: &AsdfNdarrayMeta,
    width: usize,
    height: usize,
    scale: Option<f32>,
) -> io::Result<Vec<f32>> {
    let (blk, compressed) = raw_blk;
    let elem_bytes = if meta.datatype == "float16" { 2 } else { 4 };
    let expected_bytes = width * height * elem_bytes;
    let raw_bytes = decompress_block_payload(blk, compressed)?;
    decode_float_plane_bytes(
        blk.index,
        &raw_bytes,
        meta,
        width,
        height,
        scale,
        expected_bytes,
    )
}

fn decode_float_plane_bytes(
    blk_index: usize,
    raw_bytes: &[u8],
    meta: &AsdfNdarrayMeta,
    width: usize,
    height: usize,
    scale: Option<f32>,
    expected_bytes: usize,
) -> io::Result<Vec<f32>> {
    let elem_bytes = if meta.datatype == "float16" { 2 } else { 4 };
    if raw_bytes.len() < expected_bytes {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "ASDF block {} has {} bytes, expected at least {}",
                blk_index,
                raw_bytes.len(),
                expected_bytes
            ),
        ));
    }

    let big_endian = meta.byteorder == "big";
    let mut out = Vec::with_capacity(width * height);
    if elem_bytes == 2 {
        if let Some(c) = scale {
            for &arr in raw_bytes[..expected_bytes].as_chunks::<2>().0 {
                let bits = if big_endian {
                    u16::from_be_bytes(arr)
                } else {
                    u16::from_le_bytes(arr)
                };
                let mut val = f16_bits_to_f32(bits);
                if val.is_finite() {
                    val *= c;
                }
                out.push(val);
            }
        } else {
            for &arr in raw_bytes[..expected_bytes].as_chunks::<2>().0 {
                let bits = if big_endian {
                    u16::from_be_bytes(arr)
                } else {
                    u16::from_le_bytes(arr)
                };
                out.push(f16_bits_to_f32(bits));
            }
        }
    } else if let Some(c) = scale {
        for &arr in raw_bytes[..expected_bytes].as_chunks::<4>().0 {
            let mut val = if big_endian {
                f32::from_be_bytes(arr)
            } else {
                f32::from_le_bytes(arr)
            };
            if val.is_finite() {
                val *= c;
            }
            out.push(val);
        }
    } else {
        for &arr in raw_bytes[..expected_bytes].as_chunks::<4>().0 {
            let val = if big_endian {
                f32::from_be_bytes(arr)
            } else {
                f32::from_le_bytes(arr)
            };
            out.push(val);
        }
    }
    Ok(out)
}

fn decode_u32_plane_from_slice(
    blk: &AsdfBlockInfo,
    compressed: &[u8],
    meta: &AsdfNdarrayMeta,
    width: usize,
    height: usize,
) -> io::Result<Vec<u32>> {
    let expected_bytes = width * height * 4;
    let raw_bytes = decompress_block_payload_slice(blk, compressed)?;
    if raw_bytes.len() < expected_bytes {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Truncated uint32 ASDF block",
        ));
    }
    let big_endian = meta.byteorder == "big";
    let mut out = Vec::with_capacity(width * height);
    for &arr in raw_bytes[..expected_bytes].as_chunks::<4>().0 {
        out.push(if big_endian {
            u32::from_be_bytes(arr)
        } else {
            u32::from_le_bytes(arr)
        });
    }
    Ok(out)
}

fn decode_u32_plane_from_raw(
    raw_blk: (&AsdfBlockInfo, Vec<u8>),
    meta: &AsdfNdarrayMeta,
    width: usize,
    height: usize,
) -> io::Result<Vec<u32>> {
    let (blk, compressed) = raw_blk;
    let expected_bytes = width * height * 4;
    let raw_bytes = decompress_block_payload(blk, compressed)?;
    if raw_bytes.len() < expected_bytes {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Truncated uint32 ASDF block",
        ));
    }
    let big_endian = meta.byteorder == "big";
    let mut out = Vec::with_capacity(width * height);
    for &arr in raw_bytes[..expected_bytes].as_chunks::<4>().0 {
        out.push(if big_endian {
            u32::from_be_bytes(arr)
        } else {
            u32::from_le_bytes(arr)
        });
    }
    Ok(out)
}

/// Converts IEEE-754 binary16 bits to `f32`.
#[inline]
fn f16_bits_to_f32(h: u16) -> f32 {
    let sign = ((h >> 15) as u32) << 31;
    let exp = ((h >> 10) & 0x1F) as u32;
    let mant = (h & 0x03FF) as u32;

    if exp == 0 {
        if mant == 0 {
            return f32::from_bits(sign);
        }
        // Subnormal half -> normal f32.
        let mut m = mant;
        let mut e = -14i32;
        while (m & 0x0400) == 0 {
            m <<= 1;
            e -= 1;
        }
        m &= 0x03FF;
        let f_exp = ((e + 127) as u32) << 23;
        return f32::from_bits(sign | f_exp | (m << 13));
    }
    if exp == 31 {
        let f_exp = 0xFFu32 << 23;
        return f32::from_bits(sign | f_exp | (mant << 13));
    }
    let f_exp = (exp + 112) << 23;
    f32::from_bits(sign | f_exp | (mant << 13))
}

fn read_asdf_header(file: &mut File) -> io::Result<(String, u64)> {
    file.seek(SeekFrom::Start(0))?;
    let mut buf = Vec::with_capacity(256 * 1024);
    let mut chunk = [0u8; 65_536];

    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        let search_start = buf.len().saturating_sub(4);
        buf.extend_from_slice(&chunk[..n]);

        if let Some(pos) = find_subslice(&buf[search_start..], BLOCK_MAGIC) {
            let block_offset = (search_start + pos) as u64;
            let yaml_text = String::from_utf8_lossy(&buf[..search_start + pos]).into_owned();
            return Ok((yaml_text, block_offset));
        }

        if buf.len() > 64 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ASDF YAML header exceeded 64 MiB without encountering binary block magic",
            ));
        }
    }

    let yaml_text = String::from_utf8_lossy(&buf).into_owned();
    let eof = buf.len() as u64;
    Ok((yaml_text, eof))
}

fn scan_binary_blocks(file: &mut File, start_offset: u64) -> io::Result<Vec<AsdfBlockInfo>> {
    let file_len = file.metadata()?.len();
    let mut blocks = Vec::new();
    let mut pos = start_offset;
    let mut index = 0usize;

    while pos + 54 <= file_len {
        file.seek(SeekFrom::Start(pos))?;
        let mut magic = [0u8; 4];
        file.read_exact(&mut magic)?;
        if &magic != BLOCK_MAGIC {
            break;
        }

        let mut hlen_bytes = [0u8; 2];
        file.read_exact(&mut hlen_bytes)?;
        let header_size = u16::from_be_bytes(hlen_bytes) as u64;
        if header_size < 48 {
            break;
        }

        let mut hdr = vec![0u8; header_size as usize];
        file.read_exact(&mut hdr)?;

        let comp_raw = &hdr[4..8];
        let compression = comp_raw
            .iter()
            .copied()
            .take_while(|&b| b != 0)
            .map(|b| b as char)
            .collect::<String>();
        let compression = if compression.is_empty() {
            "none".to_string()
        } else {
            compression
        };

        let allocated_size = u64::from_be_bytes(hdr[8..16].try_into().unwrap());
        let used_size = u64::from_be_bytes(hdr[16..24].try_into().unwrap());
        let data_size = u64::from_be_bytes(hdr[24..32].try_into().unwrap());

        let payload_offset = pos + 6 + header_size;
        blocks.push(AsdfBlockInfo {
            index,
            offset: payload_offset,
            compression,
            allocated_size,
            used_size,
            data_size,
        });

        pos = payload_offset.saturating_add(allocated_size);
        index += 1;
    }

    Ok(blocks)
}

fn read_block_payload(file: &mut File, blk: &AsdfBlockInfo) -> io::Result<Vec<u8>> {
    if blk.used_size as usize > MAX_ASDF_BLOCK_BYTES
        || blk.data_size as usize > MAX_ASDF_BLOCK_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "ASDF block {} exceeds safety limit ({} / {} bytes > {})",
                blk.index, blk.used_size, blk.data_size, MAX_ASDF_BLOCK_BYTES
            ),
        ));
    }
    file.seek(SeekFrom::Start(blk.offset))?;
    let mut compressed = vec![0u8; blk.used_size as usize];
    file.read_exact(&mut compressed)?;

    match blk.compression.as_str() {
        "none" => Ok(compressed),
        "zlib" => {
            let max_out = (blk.data_size as usize).min(MAX_ASDF_BLOCK_BYTES);
            let mut dec = ZlibDecoder::new(compressed.as_slice()).take((max_out + 1) as u64);
            let mut out = Vec::with_capacity(max_out.min(16 * 1024 * 1024));
            dec.read_to_end(&mut out)?;
            if out.len() > max_out {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ASDF zlib block decompressed past declared data_size",
                ));
            }
            Ok(out)
        }
        "lz4" => decompress_asdf_lz4(&compressed, blk.data_size as usize),
        other => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("Unsupported ASDF block compression '{other}'"),
        )),
    }
}

/// Decompresses ASDF `lz4` blocks (sequence of `[4-byte BE chunk_len][4-byte LE orig_len][lz4 block]`)
/// with strict aggregate output bounds to prevent decompression bombs.
fn decompress_asdf_lz4(input: &[u8], expected_size: usize) -> io::Result<Vec<u8>> {
    let max_out = expected_size.min(MAX_ASDF_BLOCK_BYTES);
    let mut out = vec![0u8; max_out];
    let mut out_len = 0usize;
    let mut pos = 0usize;

    while pos < input.len() {
        if pos + 4 > input.len() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Truncated ASDF lz4 chunk header",
            ));
        }
        let chunk_len = u32::from_be_bytes(input[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4;
        if chunk_len < 4 || pos + chunk_len > input.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid ASDF lz4 chunk length {chunk_len} at offset {pos}"),
            ));
        }
        let orig_len = u32::from_le_bytes(input[pos..pos + 4].try_into().unwrap()) as usize;
        if out_len.saturating_add(orig_len) > max_out {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("ASDF lz4 aggregate output exceeds declared bound ({max_out} bytes)"),
            ));
        }
        let payload = &input[pos + 4..pos + chunk_len];
        let written =
            lz4_flex::block::decompress_into(payload, &mut out[out_len..out_len + orig_len])
                .map_err(|e| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("LZ4 block decompression failed: {e}"),
                    )
                })?;
        if written != orig_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("ASDF lz4 chunk decoded {written} bytes, expected {orig_len}"),
            ));
        }
        out_len += written;
        pos += chunk_len;
    }

    out.truncate(out_len);
    Ok(out)
}

struct ParsedYaml {
    asdf_version: String,
    filter: Option<String>,
    detector: Option<String>,
    model_tag: Option<String>,
    is_level2: bool,
    conversion_megajanskys: Option<f64>,
    pixel_area_sr: Option<f64>,
    start_time: Option<String>,
    mid_time: Option<String>,
    end_time: Option<String>,
    ra_v1: Option<f64>,
    dec_v1: Option<f64>,
    spacecraft_xyz_km: Option<[f64; 3]>,
    spacecraft_vxyz_kms: Option<[f64; 3]>,
    ephemeris_reference_frame: Option<String>,
    ephemeris_time: Option<String>,
    ephemeris_type: Option<String>,
    wcs: Option<AsdfWcs>,
    arrays: Vec<AsdfNdarrayMeta>,
}

fn parse_yaml_summary(yaml: &str) -> ParsedYaml {
    let mut asdf_version = String::new();
    let mut filter = None;
    let mut detector = None;
    let mut model_tag = None;
    let mut is_level2 = false;
    let mut conversion_megajanskys = None;
    let mut pixel_area_sr = None;
    let mut start_time = None;
    let mut exposure_start_time = None;
    let mut mid_time = None;
    let mut exposure_mid_time = None;
    let mut end_time = None;
    let mut exposure_end_time = None;
    let mut ra_v1 = None;
    let mut dec_v1 = None;
    let mut sp_x = None;
    let mut sp_y = None;
    let mut sp_z = None;
    let mut vel_x = None;
    let mut vel_y = None;
    let mut vel_z = None;
    let mut eph_ref_frame = None;
    let mut eph_time = None;
    let mut eph_type = None;
    let mut wcs = None;
    let mut arrays = Vec::new();
    let mut in_exposure_block: Option<usize> = None;
    let mut in_roman_block: Option<usize> = None;
    let mut roman_child_indent: Option<usize> = None;
    let mut in_meta_block: Option<usize> = None;
    let mut meta_child_indent: Option<usize> = None;
    let mut in_ephemeris_block: Option<usize> = None;
    let mut ephemeris_child_indent: Option<usize> = None;
    let mut ephemeris_block_quote: Option<u8> = None;
    let mut skip_until_line: usize = 0;

    let lines: Vec<&str> = yaml.lines().collect();
    for (i, &line) in lines.iter().enumerate() {
        if i < skip_until_line {
            continue;
        }
        let trimmed = line.trim();
        let indent = line.len() - line.trim_start().len();
        if let Some(q) = ephemeris_block_quote {
            // Continue consuming lines of a multiline quoted scalar inside `ephemeris:`
            // without matching any keys or closing blocks prematurely.
            ephemeris_block_quote = advance_yaml_quote_state(line, Some(q));
            continue;
        }
        if let Some(exp_ind) = in_exposure_block {
            if !trimmed.is_empty() && indent <= exp_ind {
                in_exposure_block = None;
            }
        }
        if let Some(rom_ind) = in_roman_block {
            if !trimmed.is_empty() && !trimmed.starts_with('#') && indent <= rom_ind {
                in_roman_block = None;
                roman_child_indent = None;
                in_meta_block = None;
                meta_child_indent = None;
                in_ephemeris_block = None;
                ephemeris_child_indent = None;
            } else if !trimmed.is_empty()
                && !trimmed.starts_with('#')
                && roman_child_indent.is_none()
            {
                roman_child_indent = Some(indent);
            }
        }
        if let Some(meta_ind) = in_meta_block {
            if !trimmed.is_empty() && !trimmed.starts_with('#') && indent <= meta_ind {
                in_meta_block = None;
                meta_child_indent = None;
                in_ephemeris_block = None;
                ephemeris_child_indent = None;
            } else if !trimmed.is_empty()
                && !trimmed.starts_with('#')
                && meta_child_indent.is_none()
            {
                meta_child_indent = Some(indent);
            }
        }
        if let Some(eph_ind) = in_ephemeris_block {
            if !trimmed.is_empty() && !trimmed.starts_with('#') && indent <= eph_ind {
                in_ephemeris_block = None;
                ephemeris_child_indent = None;
            } else if !trimmed.is_empty()
                && !trimmed.starts_with('#')
                && ephemeris_child_indent.is_none()
            {
                ephemeris_child_indent = Some(indent);
            }
        }
        if let Some(rest) = trimmed.strip_prefix("#ASDF ") {
            if asdf_version.is_empty() {
                asdf_version = rest.trim().to_string();
            }
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let uncommented = strip_yaml_inline_comment(trimmed);
        let trimmed = uncommented.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("roman:") {
            in_roman_block = Some(indent);
            roman_child_indent = None;
        }
        // Only enter top-level `meta:` (either direct child of `roman:` or root `meta:` when
        // no `roman:` wrapper exists), NEVER nested `meta.unrelated.meta:`!
        if trimmed == "meta:"
            && in_meta_block.is_none()
            && ((in_roman_block.is_some() && roman_child_indent == Some(indent))
                || (in_roman_block.is_none() && indent == 0))
        {
            in_meta_block = Some(indent);
            meta_child_indent = None;
        }
        if trimmed == "exposure:" {
            in_exposure_block = Some(indent);
        }
        let starts_eph_flow = trimmed
            .strip_prefix("ephemeris:")
            .is_some_and(|rest| rest.trim_start().starts_with('{'));
        if in_meta_block.is_some()
            && meta_child_indent == Some(indent)
            && (trimmed == "ephemeris:" || starts_eph_flow)
        {
            if starts_eph_flow {
                let (pairs, consumed_lines) = parse_yaml_flow_top_level_pairs(&lines[i..]);
                for (k, v) in pairs {
                    apply_ephemeris_kv(
                        &k,
                        &v,
                        &mut sp_x,
                        &mut sp_y,
                        &mut sp_z,
                        &mut vel_x,
                        &mut vel_y,
                        &mut vel_z,
                        &mut eph_ref_frame,
                        &mut eph_time,
                        &mut eph_type,
                    );
                }
                skip_until_line = i + consumed_lines.max(1);
                in_ephemeris_block = None;
                ephemeris_child_indent = None;
                continue;
            } else {
                in_ephemeris_block = Some(indent);
                ephemeris_child_indent = None;
            }
        }
        if model_tag.is_none() && trimmed.starts_with("roman: !<") {
            if let Some(start) = trimmed.find("!<") {
                if let Some(end) = trimmed[start + 2..].find('>') {
                    let tag = trimmed[start + 2..start + 2 + end].to_string();
                    is_level2 = tag.contains("wfi_image");
                    model_tag = Some(tag);
                }
            }
        }
        if let Some(rest) = trimmed.strip_prefix("start_time:") {
            let val = rest.trim();
            let iso = val
                .split_whitespace()
                .last()
                .unwrap_or("")
                .trim_matches('\'')
                .trim_matches('"');
            if iso.contains('T') && iso.len() >= 19 {
                if in_exposure_block.is_some() && exposure_start_time.is_none() {
                    exposure_start_time = Some(iso.to_string());
                } else if start_time.is_none() {
                    start_time = Some(iso.to_string());
                }
            }
        }
        if let Some(rest) = trimmed.strip_prefix("mid_time:") {
            let val = rest.trim();
            let iso = val
                .split_whitespace()
                .last()
                .unwrap_or("")
                .trim_matches('\'')
                .trim_matches('"');
            if iso.contains('T') && iso.len() >= 19 {
                if in_exposure_block.is_some() && exposure_mid_time.is_none() {
                    exposure_mid_time = Some(iso.to_string());
                } else if mid_time.is_none() {
                    mid_time = Some(iso.to_string());
                }
            }
        }
        if let Some(rest) = trimmed.strip_prefix("end_time:") {
            let val = rest.trim();
            let iso = val
                .split_whitespace()
                .last()
                .unwrap_or("")
                .trim_matches('\'')
                .trim_matches('"');
            if iso.contains('T') && iso.len() >= 19 {
                if in_exposure_block.is_some() && exposure_end_time.is_none() {
                    exposure_end_time = Some(iso.to_string());
                } else if end_time.is_none() {
                    end_time = Some(iso.to_string());
                }
            }
        }
        if conversion_megajanskys.is_none() {
            conversion_megajanskys = extract_yaml_f64(trimmed, "conversion_megajanskys:");
        }
        if pixel_area_sr.is_none() {
            pixel_area_sr = extract_yaml_f64(trimmed, "pixel_area:");
        }
        if detector.is_none() {
            if let Some(idx) = trimmed.find("detector:") {
                let after = trimmed[idx + "detector:".len()..].trim();
                let val = after
                    .split([',', '}'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches('\'')
                    .trim_matches('"');
                if val.starts_with("WFI") {
                    detector = Some(val.to_string());
                }
            }
        }
        if ra_v1.is_none() && trimmed.starts_with("ra_v1:") {
            ra_v1 = trimmed["ra_v1:".len()..].trim().parse::<f64>().ok();
        }
        if dec_v1.is_none() && trimmed.starts_with("dec_v1:") {
            dec_v1 = trimmed["dec_v1:".len()..].trim().parse::<f64>().ok();
        }
        if in_ephemeris_block.is_some() && ephemeris_child_indent == Some(indent) {
            if let Some((k, raw_val)) = split_yaml_block_kv(line.trim()) {
                // If the scalar opens a quote that does not close on this line, track quote state
                // across subsequent lines so quoted lines can never masquerade as direct keys!
                let after_q = advance_yaml_quote_state(&raw_val, None);
                if after_q.is_some() {
                    ephemeris_block_quote = after_q;
                } else {
                    let clean_val = strip_yaml_inline_comment(&raw_val).trim();
                    if let Some(v) = unquote_yaml_scalar(clean_val) {
                        apply_ephemeris_kv(
                            &k,
                            &v,
                            &mut sp_x,
                            &mut sp_y,
                            &mut sp_z,
                            &mut vel_x,
                            &mut vel_y,
                            &mut vel_z,
                            &mut eph_ref_frame,
                            &mut eph_time,
                            &mut eph_type,
                        );
                    }
                }
            }
        }
        if filter.is_none() {
            if let Some(idx) = trimmed.find("optical_element:") {
                let after = trimmed[idx + "optical_element:".len()..].trim();
                let val = after
                    .split([',', '}'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches('\'')
                    .trim_matches('"');
                if !val.is_empty() && !val.starts_with('[') {
                    filter = Some(val.to_string());
                }
            }
        }

        if wcs.is_none() && trimmed.contains("fitswcs_imaging-") {
            wcs = parse_fitswcs_block(&lines[i + 1..]);
        } else if wcs.is_none() && trimmed.starts_with("wcs:") && trimmed.contains("gwcs/wcs-") {
            let wcs_indent = line.len() - line.trim_start().len();
            wcs = parse_roman_gwcs_block(&lines[i + 1..], wcs_indent);
        }

        if trimmed.contains("!core/ndarray-") {
            let indent = line.len() - line.trim_start().len();
            let name = trimmed
                .split(':')
                .next()
                .unwrap_or("array")
                .trim()
                .trim_start_matches("- ")
                .to_string();

            let mut source_block = None;
            let mut datatype = String::new();
            let mut byteorder = "little".to_string();
            let mut shape = Vec::new();

            for &sub in lines.iter().skip(i + 1).take(12) {
                let sub_trim = sub.trim();
                if sub_trim.is_empty() || sub_trim.starts_with('#') {
                    continue;
                }
                let sub_indent = sub.len() - sub.trim_start().len();
                if sub_indent <= indent {
                    break;
                }
                if let Some(v) = sub_trim.strip_prefix("source:") {
                    source_block = v.trim().parse::<usize>().ok();
                } else if let Some(v) = sub_trim.strip_prefix("datatype:") {
                    datatype = v.trim().to_string();
                } else if let Some(v) = sub_trim.strip_prefix("byteorder:") {
                    byteorder = v.trim().to_string();
                } else if let Some(v) = sub_trim.strip_prefix("shape:") {
                    let inner = v.trim().trim_start_matches('[').trim_end_matches(']');
                    shape = inner
                        .split(',')
                        .filter_map(|s| s.trim().parse::<usize>().ok())
                        .collect();
                }
            }

            if let Some(sb) = source_block {
                arrays.push(AsdfNdarrayMeta {
                    name,
                    source_block: sb,
                    datatype,
                    byteorder,
                    shape,
                });
            }
        }
    }

    ParsedYaml {
        asdf_version,
        filter,
        detector,
        model_tag,
        is_level2,
        conversion_megajanskys,
        pixel_area_sr,
        start_time: exposure_start_time.or(start_time),
        mid_time: exposure_mid_time.or(mid_time),
        end_time: exposure_end_time.or(end_time),
        ra_v1,
        dec_v1,
        spacecraft_xyz_km: match (sp_x, sp_y, sp_z) {
            (Some(x), Some(y), Some(z)) => Some([x, y, z]),
            _ => None,
        },
        spacecraft_vxyz_kms: match (vel_x, vel_y, vel_z) {
            (Some(vx), Some(vy), Some(vz)) => Some([vx, vy, vz]),
            _ => None,
        },
        ephemeris_reference_frame: eph_ref_frame,
        ephemeris_time: eph_time,
        ephemeris_type: eph_type,
        wcs,
        arrays,
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_ephemeris_kv(
    key: &str,
    val: &str,
    sp_x: &mut Option<f64>,
    sp_y: &mut Option<f64>,
    sp_z: &mut Option<f64>,
    vel_x: &mut Option<f64>,
    vel_y: &mut Option<f64>,
    vel_z: &mut Option<f64>,
    eph_ref_frame: &mut Option<String>,
    eph_time: &mut Option<String>,
    eph_type: &mut Option<String>,
) {
    match key {
        "spatial_x" if sp_x.is_none() => *sp_x = val.parse::<f64>().ok(),
        "spatial_y" if sp_y.is_none() => *sp_y = val.parse::<f64>().ok(),
        "spatial_z" if sp_z.is_none() => *sp_z = val.parse::<f64>().ok(),
        "velocity_x" if vel_x.is_none() => *vel_x = val.parse::<f64>().ok(),
        "velocity_y" if vel_y.is_none() => *vel_y = val.parse::<f64>().ok(),
        "velocity_z" if vel_z.is_none() => *vel_z = val.parse::<f64>().ok(),
        "ephemeris_reference_frame" | "frame" if eph_ref_frame.is_none() && !val.is_empty() => {
            *eph_ref_frame = Some(val.to_string());
        }
        "ephemeris_time" | "time" if eph_time.is_none() && !val.is_empty() => {
            *eph_time = Some(val.to_string());
        }
        "type" | "ephemeris_type" if eph_type.is_none() && !val.is_empty() => {
            *eph_type = Some(val.to_string());
        }
        _ => {}
    }
}

/// Unquotes a YAML scalar value, returning `None` for nested mappings/sequences/tags or empty values.
fn unquote_yaml_scalar(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with('{') || s.starts_with('[') || s.starts_with('!') {
        return None;
    }
    if let Some(inner) = s.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')) {
        let out = inner.replace("''", "'");
        return if out.is_empty() { None } else { Some(out) };
    }
    if let Some(inner) = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else {
                out.push(c);
            }
        }
        return if out.is_empty() { None } else { Some(out) };
    }
    Some(s.to_string())
}

/// Tracks whether a line leaves an unclosed single- or double-quoted YAML string open across lines.
fn advance_yaml_quote_state(s: &str, initial: Option<u8>) -> Option<u8> {
    let bytes = s.as_bytes();
    let mut state = initial;
    let mut i = 0usize;
    // When starting fresh on a value token, only enter multiline quote tracking if the scalar
    // itself begins with `'` or `"`.
    if state.is_none() {
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b'\'' && bytes[i] != b'"') {
            return None;
        }
        state = Some(bytes[i]);
        i += 1;
    }
    while i < bytes.len() {
        match state {
            Some(b'\'') => {
                if bytes[i] == b'\'' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    state = None;
                    break;
                }
            }
            Some(b'"') => {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    state = None;
                    break;
                }
            }
            _ => break,
        }
        i += 1;
    }
    state
}

/// Splits a single YAML block-mapping line into `(unquoted_key, raw_value)` at the first unquoted
/// `:` followed by whitespace or end-of-line. Never matches `:` inside quoted strings and never
/// enters quote mode on apostrophes embedded inside plain scalars!
fn split_yaml_block_kv(trimmed: &str) -> Option<(String, String)> {
    let bytes = trimmed.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut at_token_start = true;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else {
            match b {
                b'\'' if at_token_start => {
                    in_single = true;
                    at_token_start = false;
                }
                b'"' if at_token_start => {
                    in_double = true;
                    at_token_start = false;
                }
                b'#' if i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t' => return None,
                b':' if i + 1 == bytes.len() || bytes[i + 1] == b' ' || bytes[i + 1] == b'\t' => {
                    let raw_k = trimmed[..i].trim();
                    let k = unquote_yaml_scalar(raw_k)?;
                    let v = trimmed[i + 1..].trim().to_string();
                    return Some((k, v));
                }
                b' ' | b'\t' => {}
                _ => {
                    at_token_start = false;
                }
            }
        }
        i += 1;
    }
    None
}

/// Stateful, multiline, quote-aware YAML flow-mapping parser for `ephemeris: { ... }`.
/// Returns `(top_level_scalar_pairs, lines_consumed)` while preserving quote state, escaped quotes,
/// `#` comments, plain-scalar apostrophes, and arbitrary nested `{...}` / `[...]` across lines.
fn parse_yaml_flow_top_level_pairs(lines: &[&str]) -> (Vec<(String, String)>, usize) {
    let mut pairs = Vec::new();
    let first = match lines.first() {
        Some(l) => *l,
        None => return (pairs, 0),
    };
    let Some(open_pos) = first.find('{') else {
        return (pairs, 1);
    };

    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut at_token_start = true;
    let mut cur_entry = String::new();
    let mut consumed_lines = 0usize;

    let mut flush_entry = |entry: &mut String| {
        if let Some((k, v)) = split_flow_entry_kv(entry) {
            pairs.push((k, v));
        }
        entry.clear();
    };

    for (li, &line) in lines.iter().enumerate() {
        consumed_lines = li + 1;
        let slice = if li == 0 { &line[open_pos..] } else { line };
        let bytes = slice.as_bytes();
        let mut i = 0usize;
        let mut finished = false;
        while i < bytes.len() {
            let b = bytes[i];
            let ch = slice[i..].chars().next().unwrap();
            let ch_len = ch.len_utf8();
            if in_single {
                if brace_depth == 1 && bracket_depth == 0 {
                    cur_entry.push(ch);
                }
                if b == b'\'' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                        if brace_depth == 1 && bracket_depth == 0 {
                            cur_entry.push('\'');
                        }
                        i += 2;
                        continue;
                    }
                    in_single = false;
                }
                i += ch_len;
                continue;
            }
            if in_double {
                if brace_depth == 1 && bracket_depth == 0 {
                    cur_entry.push(ch);
                }
                if b == b'\\' && i + 1 < bytes.len() {
                    let next_ch = slice[i + 1..].chars().next().unwrap();
                    if brace_depth == 1 && bracket_depth == 0 {
                        cur_entry.push(next_ch);
                    }
                    i += 1 + next_ch.len_utf8();
                    continue;
                }
                if b == b'"' {
                    in_double = false;
                }
                i += ch_len;
                continue;
            }
            // Outside quotes: `#` starts a comment to end-of-line (at start or after whitespace)
            if b == b'#'
                && (i == 0
                    || bytes[i - 1] == b' '
                    || bytes[i - 1] == b'\t'
                    || bytes[i - 1] == b','
                    || bytes[i - 1] == b'{')
            {
                break;
            }
            match b {
                b'\'' if at_token_start => {
                    in_single = true;
                    at_token_start = false;
                    if brace_depth == 1 && bracket_depth == 0 {
                        cur_entry.push('\'');
                    }
                }
                b'"' if at_token_start => {
                    in_double = true;
                    at_token_start = false;
                    if brace_depth == 1 && bracket_depth == 0 {
                        cur_entry.push('"');
                    }
                }
                b'{' => {
                    brace_depth += 1;
                    at_token_start = true;
                    if brace_depth == 2 && bracket_depth == 0 {
                        cur_entry.push('{');
                    }
                }
                b'}' => {
                    at_token_start = false;
                    if brace_depth == 1 && bracket_depth == 0 {
                        flush_entry(&mut cur_entry);
                        brace_depth = 0;
                        finished = true;
                        break;
                    }
                    if brace_depth == 2 && bracket_depth == 0 {
                        cur_entry.push('}');
                    }
                    brace_depth = brace_depth.saturating_sub(1);
                }
                b'[' => {
                    bracket_depth += 1;
                    at_token_start = true;
                    if brace_depth == 1 && bracket_depth == 1 {
                        cur_entry.push('[');
                    }
                }
                b']' => {
                    at_token_start = false;
                    if brace_depth == 1 && bracket_depth == 1 {
                        cur_entry.push(']');
                    }
                    bracket_depth = bracket_depth.saturating_sub(1);
                }
                b',' => {
                    at_token_start = true;
                    if brace_depth == 1 && bracket_depth == 0 {
                        flush_entry(&mut cur_entry);
                    }
                }
                b':' if i + 1 == bytes.len()
                    || matches!(
                        bytes[i + 1],
                        b' ' | b'\t' | b'\r' | b',' | b'{' | b'}' | b'[' | b']' | b'\'' | b'"'
                    ) =>
                {
                    at_token_start = true;
                    if brace_depth == 1 && bracket_depth == 0 {
                        cur_entry.push(':');
                    }
                }
                b' ' | b'\t' | b'\r' => {
                    if brace_depth == 1 && bracket_depth == 0 {
                        cur_entry.push(ch);
                    }
                }
                _ => {
                    at_token_start = false;
                    if brace_depth == 1 && bracket_depth == 0 {
                        cur_entry.push(ch);
                    }
                }
            }
            i += ch_len;
        }
        if brace_depth == 1 && bracket_depth == 0 && !cur_entry.is_empty() {
            cur_entry.push(' ');
        }
        if finished {
            break;
        }
    }
    (pairs, consumed_lines)
}

fn split_flow_entry_kv(entry: &str) -> Option<(String, String)> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut at_token_start = true;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else {
            match b {
                b'\'' if at_token_start => {
                    in_single = true;
                    at_token_start = false;
                }
                b'"' if at_token_start => {
                    in_double = true;
                    at_token_start = false;
                }
                b':' if i + 1 == bytes.len()
                    || matches!(
                        bytes[i + 1],
                        b' ' | b'\t' | b',' | b'{' | b'[' | b'\'' | b'"'
                    ) =>
                {
                    let raw_k = trimmed[..i].trim();
                    let raw_v = trimmed[i + 1..].trim();
                    let k = unquote_yaml_scalar(raw_k)?;
                    let v = unquote_yaml_scalar(raw_v)?;
                    return Some((k, v));
                }
                b' ' | b'\t' => {}
                _ => {
                    at_token_start = false;
                }
            }
        }
        i += 1;
    }
    None
}

fn strip_yaml_inline_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut at_token_start = true;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
            } else if b == b'"' {
                in_double = false;
            }
        } else {
            match b {
                b'\'' if at_token_start => {
                    in_single = true;
                    at_token_start = false;
                }
                b'"' if at_token_start => {
                    in_double = true;
                    at_token_start = false;
                }
                b'{' | b'[' | b',' => {
                    at_token_start = true;
                }
                b':' if i + 1 == bytes.len()
                    || matches!(
                        bytes[i + 1],
                        b' ' | b'\t' | b',' | b'{' | b'[' | b'\'' | b'"'
                    ) =>
                {
                    at_token_start = true;
                }
                b'#' if i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t' => {
                    return &line[..i];
                }
                b' ' | b'\t' => {}
                _ => {
                    at_token_start = false;
                }
            }
        }
        i += 1;
    }
    line
}

fn extract_yaml_f64(trimmed: &str, key_with_colon: &str) -> Option<f64> {
    let clean = strip_yaml_inline_comment(trimmed);
    let idx = clean.find(key_with_colon)?;
    // Ensure key boundary (start of line, whitespace, '{', or ',') so partial suffixes don't match.
    if idx > 0 {
        let prev = clean.as_bytes()[idx - 1];
        if !matches!(prev, b' ' | b'\t' | b'{' | b',') {
            return None;
        }
    }
    let after = clean[idx + key_with_colon.len()..].trim();
    let val = after.split([',', '}']).next()?.trim();
    val.parse::<f64>().ok()
}

fn parse_f64_pair(s: &str) -> Option<[f64; 2]> {
    let inner = s.trim().trim_start_matches('[').trim_end_matches(']');
    let mut vals = inner
        .split(',')
        .filter_map(|v| v.trim().parse::<f64>().ok());
    Some([vals.next()?, vals.next()?])
}

fn parse_fitswcs_block(lines: &[&str]) -> Option<AsdfWcs> {
    let mut cdelt: Option<[f64; 2]> = None;
    let mut crpix: Option<[f64; 2]> = None;
    let mut crval: Option<[f64; 2]> = None;
    let mut pc = [[1.0f64, 0.0], [0.0, 1.0]];

    let mut i = 0usize;
    let max_scan = lines.len().min(45);
    while i < max_scan {
        let t = lines[i].trim();
        if t.starts_with("cdelt:") && i + 1 < max_scan {
            if let Some(rest) = lines[i + 1].trim().strip_prefix("data:") {
                cdelt = parse_f64_pair(rest);
            }
        } else if t.starts_with("crpix:") && i + 1 < max_scan {
            if let Some(rest) = lines[i + 1].trim().strip_prefix("data:") {
                crpix = parse_f64_pair(rest);
            }
        } else if t.starts_with("crval:") && i + 1 < max_scan {
            if let Some(rest) = lines[i + 1].trim().strip_prefix("data:") {
                crval = parse_f64_pair(rest);
            }
        } else if t.starts_with("pc:") && i + 3 < max_scan {
            if let Some(r0) = lines[i + 2].trim().strip_prefix("- ") {
                if let Some(r1) = lines[i + 3].trim().strip_prefix("- ") {
                    if let (Some(p0), Some(p1)) = (parse_f64_pair(r0), parse_f64_pair(r1)) {
                        pc = [p0, p1];
                    }
                }
            }
        }
        i += 1;
    }

    Some(AsdfWcs::FitsTan {
        crpix: crpix?,
        crval: crval?,
        cdelt: cdelt?,
        pc,
    })
}

fn parse_bracketed_f64_list(lines: &[&str], start_idx: usize) -> Option<(Vec<f64>, usize)> {
    let mut buf = String::new();
    let mut i = start_idx;
    let mut started = false;
    while i < lines.len() {
        let t = lines[i].trim();
        if !started {
            if let Some(pos) = t.find('[') {
                started = true;
                buf.push_str(&t[pos + 1..]);
            }
        } else {
            buf.push(' ');
            buf.push_str(t);
        }
        if started {
            if let Some(end) = buf.find(']') {
                let inner = &buf[..end];
                let vals: Vec<f64> = inner
                    .split(',')
                    .filter_map(|s| s.trim().parse::<f64>().ok())
                    .collect();
                return Some((vals, i));
            }
        }
        i += 1;
    }
    None
}

fn parse_2d_f64_matrix(
    lines: &[&str],
    start_idx: usize,
    base_indent: usize,
) -> (Vec<Vec<f64>>, usize) {
    let mut rows = Vec::new();
    let mut i = start_idx;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t.is_empty() {
            i += 1;
            continue;
        }
        let ind = line.len() - line.trim_start().len();
        if ind < base_indent || (!t.starts_with("- [") && !t.starts_with('[')) {
            break;
        }
        if let Some((vals, end_i)) = parse_bracketed_f64_list(lines, i) {
            rows.push(vals);
            i = end_i + 1;
        } else {
            break;
        }
    }
    (rows, i)
}

/// Parses Roman WFI L2 `gwcs/wcs` YAML tree (`detector -> v2v3 -> v2v3vacorr -> v2v3corr -> world`).
fn parse_roman_gwcs_block(lines: &[&str], wcs_indent: usize) -> Option<AsdfWcs> {
    let mut pre_poly_offsets: Vec<f64> = Vec::new();
    let mut post_poly_offsets: Vec<f64> = Vec::new();
    let mut polys: Vec<Vec<Vec<f64>>> = Vec::new();

    let mut dva_scale_v2 = 1.0f64;
    let mut dva_scale_v3 = 1.0f64;
    let mut dva_shift_v2 = 0.0f64;
    let mut dva_shift_v3 = 0.0f64;

    let mut det_to_optic: Option<([f64; 3], String)> = None;
    let mut optic_to_det: Option<([f64; 3], String)> = None;
    let mut tp_matrix: Option<[[f64; 2]; 2]> = None;
    let mut tp_translation: Option<[f64; 2]> = None;
    let mut v23_to_sky: Option<(Vec<f64>, String)> = None;

    // Track active GWCS step frame name (`detector`, `v2v3`, `v2v3vacorr`, `v2v3corr`, `world`).
    let mut step_frame = String::new();
    let mut skip_inverse_indent: Option<usize> = None;

    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t.is_empty() {
            i += 1;
            continue;
        }
        let ind = line.len() - line.trim_start().len();
        if ind <= wcs_indent {
            break;
        }

        // Skip any `inverse:` transform subtrees cleanly by indentation.
        if let Some(inv_ind) = skip_inverse_indent {
            if ind > inv_ind {
                i += 1;
                continue;
            }
            skip_inverse_indent = None;
        }
        if t.starts_with("inverse:") {
            skip_inverse_indent = Some(ind);
            i += 1;
            continue;
        }

        // Track step frame changes.
        if t == "name: detector"
            || t == "name: v2v3"
            || t == "name: v2v3vacorr"
            || t == "name: v2v3corr"
            || t == "name: world"
        {
            step_frame = t["name: ".len()..].to_string();
            i += 1;
            continue;
        }

        if step_frame == "detector" {
            if let Some(v) = t.strip_prefix("offset:") {
                if let Ok(val) = v.trim().parse::<f64>() {
                    if polys.is_empty() {
                        pre_poly_offsets.push(val);
                    } else {
                        post_poly_offsets.push(val);
                    }
                }
            } else if t.contains("!transform/polynomial-") {
                // Find `data:` inside this polynomial's `coefficients:`.
                let mut j = i + 1;
                while j < lines.len() && j < i + 8 {
                    if lines[j].trim() == "data:" {
                        let d_ind = lines[j].len() - lines[j].trim_start().len();
                        let (mat, next_i) = parse_2d_f64_matrix(lines, j + 1, d_ind);
                        if !mat.is_empty() {
                            polys.push(mat);
                        }
                        i = next_i.saturating_sub(1);
                        break;
                    }
                    j += 1;
                }
            }
        } else if step_frame == "v2v3" {
            // DVA_Correction: scale/shift nodes have `factor:` or `offset:` immediately followed or preceded by `name: dva_*`.
            if t.starts_with("factor:") || t.starts_with("offset:") {
                let is_factor = t.starts_with("factor:");
                let val_opt = t
                    .split_once(':')
                    .and_then(|(_, v)| v.trim().parse::<f64>().ok());
                if let Some(val) = val_opt {
                    for &look in lines.iter().skip(i.saturating_sub(2)).take(6) {
                        let lt = look.trim();
                        if is_factor && lt == "name: dva_scale_v2" {
                            dva_scale_v2 = val;
                        } else if is_factor && lt == "name: dva_scale_v3" {
                            dva_scale_v3 = val;
                        } else if !is_factor && lt == "name: dva_v2_shift" {
                            dva_shift_v2 = val;
                        } else if !is_factor && lt == "name: dva_v3_shift" {
                            dva_shift_v3 = val;
                        }
                    }
                }
            }
        } else if step_frame == "v2v3vacorr" {
            if t.contains("!transform/rotate_sequence_3d-") {
                let block_ind = ind;
                let mut angs = None;
                let mut order = String::new();
                let mut rname = String::new();
                let mut j = i + 1;
                while j < lines.len() {
                    let lt = lines[j].trim();
                    let lind = lines[j].len() - lines[j].trim_start().len();
                    if !lt.is_empty() && lind <= block_ind {
                        break;
                    }
                    if lt.starts_with("angles:") {
                        if let Some((vals, end_j)) = parse_bracketed_f64_list(lines, j) {
                            angs = Some(vals);
                            j = end_j;
                        }
                    } else if let Some(v) = lt.strip_prefix("axes_order:") {
                        order = v.trim().to_string();
                    } else if let Some(v) = lt.strip_prefix("name:") {
                        rname = v.trim().to_string();
                    }
                    j += 1;
                }
                if let Some(a) = angs {
                    if a.len() == 3 {
                        let arr = [a[0], a[1], a[2]];
                        if rname == "det_to_optic_axis" {
                            det_to_optic = Some((arr, order));
                        } else if rname == "optic_axis_to_det" {
                            optic_to_det = Some((arr, order));
                        }
                    }
                }
            } else if t.contains("!transform/affine-") {
                let block_ind = ind;
                let mut mat_2x2 = None;
                let mut trans_2 = None;
                let mut aname = String::new();
                let mut j = i + 1;
                while j < lines.len() {
                    let lt = lines[j].trim();
                    let lind = lines[j].len() - lines[j].trim_start().len();
                    if !lt.is_empty() && lind <= block_ind {
                        break;
                    }
                    if lt.starts_with("matrix:") {
                        let mut k = j + 1;
                        while k < lines.len() && k < j + 6 {
                            if lines[k].trim() == "data:" {
                                let d_ind = lines[k].len() - lines[k].trim_start().len();
                                let (mat, next_k) = parse_2d_f64_matrix(lines, k + 1, d_ind);
                                if mat.len() == 2 && mat[0].len() == 2 && mat[1].len() == 2 {
                                    mat_2x2 =
                                        Some([[mat[0][0], mat[0][1]], [mat[1][0], mat[1][1]]]);
                                }
                                j = next_k.saturating_sub(1);
                                break;
                            }
                            k += 1;
                        }
                    } else if lt.starts_with("translation:") {
                        let mut k = j + 1;
                        while k < lines.len() && k < j + 6 {
                            if lines[k].trim().starts_with("data:") {
                                if let Some((vals, end_k)) = parse_bracketed_f64_list(lines, k) {
                                    if vals.len() == 2 {
                                        trans_2 = Some([vals[0], vals[1]]);
                                    }
                                    j = end_k;
                                }
                                break;
                            }
                            k += 1;
                        }
                    } else if let Some(v) = lt.strip_prefix("name:") {
                        aname = v.trim().to_string();
                    }
                    j += 1;
                }
                if aname == "tp_affine" {
                    tp_matrix = mat_2x2;
                    tp_translation = trans_2;
                }
            }
        } else if step_frame == "v2v3corr" && t.contains("!transform/rotate_sequence_3d-") {
            let block_ind = ind;
            let mut angs = None;
            let mut order = String::new();
            let mut j = i + 1;
            while j < lines.len() {
                let lt = lines[j].trim();
                let lind = lines[j].len() - lines[j].trim_start().len();
                if !lt.is_empty() && lind <= block_ind {
                    break;
                }
                if lt.starts_with("angles:") {
                    if let Some((vals, end_j)) = parse_bracketed_f64_list(lines, j) {
                        angs = Some(vals);
                        j = end_j;
                    }
                } else if let Some(v) = lt.strip_prefix("axes_order:") {
                    order = v.trim().to_string();
                }
                j += 1;
            }
            if let Some(a) = angs {
                if !order.is_empty() && a.len() == order.len() {
                    v23_to_sky = Some((a, order));
                }
            }
        }

        i += 1;
    }

    if polys.len() < 4 || post_poly_offsets.len() < 2 {
        return None;
    }
    let (v23_to_sky_angles, v23_to_sky_order) = v23_to_sky?;

    let (shift_x, shift_y) = match pre_poly_offsets.as_slice() {
        [a, b, c] => (a + b, a + c),
        [a, b, c, d] => (a + c, b + d),
        [a, b] => (*a, *b),
        [a] => (*a, *a),
        _ => (0.0, 0.0),
    };

    let tp_affine = match (det_to_optic, optic_to_det, tp_matrix, tp_translation) {
        (Some((d2o_a, d2o_o)), Some((o2d_a, o2d_o)), Some(matrix), Some(translation)) => {
            Some(TpAffineCorrection {
                det_to_optic_angles: d2o_a,
                det_to_optic_order: d2o_o,
                optic_to_det_angles: o2d_a,
                optic_to_det_order: o2d_o,
                matrix,
                translation,
            })
        }
        _ => None,
    };

    Some(AsdfWcs::RomanGwcs(Box::new(RomanGwcs {
        shift_x,
        shift_y,
        poly_x: polys[0].clone(),
        poly_y: polys[1].clone(),
        rot_x: polys[2].clone(),
        rot_y: polys[3].clone(),
        v2_ref: post_poly_offsets[0],
        v3_ref: post_poly_offsets[1],
        dva_scale_v2,
        dva_scale_v3,
        dva_shift_v2,
        dva_shift_v3,
        tp_affine,
        v23_to_sky_angles,
        v23_to_sky_order,
    })))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_asdf_block() {
        let dir = std::env::temp_dir();
        let path = dir.join("roman_star_analyzer_test_synthetic.asdf");

        let mut payload = Vec::new();
        for i in 0..(8 * 8) {
            payload.extend_from_slice(&(i as f32).to_le_bytes());
        }

        let yaml = "\
#ASDF 1.0.0
%YAML 1.1
--- !core/asdf-1.1.0
other_section: {spatial_x: 99.0, velocity_z: 42.0}
roman: !<asdf://stsci.edu/datamodels/roman/tags/wfi_mosaic-2.1.0>
  meta:
    unrelated:
      ephemeris: {spatial_x: 99.0, spatial_y: 88.0, velocity_z: 42.0}
    ephemeris: {ephemeris_reference_frame: ICRS/BCRS, spatial_x: 150022952.5,
      spatial_y: 14434266.25, spatial_z: 6057072.5, velocity_x: -3.5,
      velocity_y: 27.25, velocity_z: 11.75}
    instrument:
      optical_element: F146
  data: !core/ndarray-1.1.0
    source: 0
    datatype: float32
    byteorder: little
    shape: [8, 8]
...
";
        let mut bytes = yaml.as_bytes().to_vec();
        bytes.extend_from_slice(BLOCK_MAGIC);
        bytes.extend_from_slice(&48u16.to_be_bytes());
        bytes.extend_from_slice(&0u32.to_be_bytes()); // flags
        bytes.extend_from_slice(&[0u8; 4]); // raw compression
        bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes()); // allocated
        bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes()); // used
        bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes()); // data_size
        bytes.extend_from_slice(&[0u8; 16]); // md5
        bytes.extend_from_slice(&payload);

        std::fs::write(&path, &bytes).unwrap();
        let img = load_science_image(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(img.width, 8);
        assert_eq!(img.height, 8);
        assert_eq!(img.filter.as_deref(), Some("F146"));
        assert_eq!(
            img.spacecraft_xyz_km,
            Some([150022952.5, 14434266.25, 6057072.5]),
            "Must extract ephemeris strictly from meta.ephemeris, ignoring preceding blocks"
        );
        assert_eq!(img.spacecraft_vxyz_kms, Some([-3.5, 27.25, 11.75]));
        assert_eq!(img.data.len(), 64);
        assert_eq!(img.data[17], 17.0);
    }
}
