use crate::io::asdf::{load_science_image, AsdfScienceImage};
use crate::lookup::SkyCutout;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Native Roman WFI plate scale (`0.11"/px`).
pub const ROMAN_NATIVE_PIXSCALE_ARCSEC: f64 = 0.11;

/// Resolves a local `.asdf` path or downloads + caches an STScI S3 `.asdf` URL into `cache_dir`.
pub fn materialize_asdf_cached(source: &str, cache_dir: &Path) -> io::Result<PathBuf> {
    materialize_asdf_cached_with_policy(source, cache_dir, true)
}

/// Resolves a local `.asdf` path or returns an already-complete cached copy; when `allow_network`
/// is `false`, strictly refuses to invoke `curl` for `http://`, `https://`, or `s3://` URIs
/// (even if a truncated/incomplete cache file exists).
pub fn materialize_asdf_cached_with_policy(
    source: &str,
    cache_dir: &Path,
    allow_network: bool,
) -> io::Result<PathBuf> {
    if !source.starts_with("http://")
        && !source.starts_with("https://")
        && !source.starts_with("s3://")
    {
        let p = PathBuf::from(source);
        if !p.exists() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("ASDF file not found: {source}"),
            ));
        }
        return Ok(p);
    }

    let url = if let Some(rest) = source.strip_prefix("s3://") {
        if let Some((bucket, key)) = rest.split_once('/') {
            format!("https://{bucket}.s3.amazonaws.com/{key}")
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Invalid S3 URI: {source}"),
            ));
        }
    } else {
        source.to_string()
    };

    let fname = url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("frame.asdf");
    let local = cache_dir.join(fname);
    if local.exists() && crate::io::asdf::is_valid_complete_asdf(&local) {
        return Ok(local);
    }

    if !allow_network {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("Offline mode: refusing to download remote ASDF source '{source}'"),
        ));
    }

    fs::create_dir_all(cache_dir)?;
    let tmp = cache_dir.join(format!(".{fname}.tmp.{}", std::process::id()));
    let status = Command::new("curl")
        .args(["-fsSL", "--max-time", "120", "-o"])
        .arg(&tmp)
        .arg(&url)
        .status()?;
    if !status.success() {
        let _ = fs::remove_file(&tmp);
        return Err(io::Error::other(format!("Failed to download {url}")));
    }
    fs::rename(&tmp, &local)?;
    Ok(local)
}

/// Resamples a calibrated Roman `AsdfScienceImage` onto a North-up, East-left tangent-plane grid
/// centered on `(ra_deg, dec_deg)` at `pixscale_arcsec` (`0.11"/px` native Roman WFI resolution).
///
/// Uses a fast local affine linearization of the exact GWCS around `(ra_deg, dec_deg)` (accurate to
/// `< 0.002 px` across a `20"` cutout while running in `< 0.5 ms` per cutout).
pub fn resample_roman_tangent_cutout(
    img: &AsdfScienceImage,
    ra_deg: f64,
    dec_deg: f64,
    size_px: usize,
    pixscale_arcsec: f64,
) -> io::Result<Vec<f32>> {
    let wcs = img.wcs.as_ref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Roman ASDF image has no WCS for sky-aligned cutout resampling",
        )
    })?;
    let (xc, yc) = wcs
        .sky_to_pixel(ra_deg, dec_deg, img.width, img.height)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Failed to invert WCS for ({ra_deg:.6}, {dec_deg:.6})"),
            )
        })?;

    let half_w = size_px as f64 * 0.5;
    if xc < -half_w
        || xc > img.width as f64 + half_w
        || yc < -half_w
        || yc > img.height as f64 + half_w
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Target ({ra_deg:.6}, {dec_deg:.6}) projects outside frame ({xc:.1}, {yc:.1})"),
        ));
    }

    // Compute exact local pixel Jacobian for North (+dDec) and East (+dRA/cos(Dec)) steps.
    let step_deg = 2.0 / 3600.0; // 2 arcsec finite-difference baseline
    let cos_d = dec_deg.to_radians().cos().max(1e-6);
    let (xe, ye) = wcs
        .sky_to_pixel(ra_deg + step_deg / cos_d, dec_deg, img.width, img.height)
        .ok_or_else(|| io::Error::other("WCS Jacobian East probe failed"))?;
    let (xn, yn) = wcs
        .sky_to_pixel(ra_deg, dec_deg + step_deg, img.width, img.height)
        .ok_or_else(|| io::Error::other("WCS Jacobian North probe failed"))?;

    // Output grid: +ox goes West (standard astronomical North-up, East-left), +oy goes South (row 0 = North).
    let scale = pixscale_arcsec / 2.0; // relative to our 2" probe
    let dx_per_ox = -(xe - xc) * scale;
    let dy_per_ox = -(ye - yc) * scale;
    let dx_per_oy = -(xn - xc) * scale;
    let dy_per_oy = -(yn - yc) * scale;

    let half = (size_px as f64 - 1.0) * 0.5;
    let mut out = vec![0.0f32; size_px * size_px];
    let w = img.width;
    let h = img.height;

    for oy in 0..size_px {
        let dy_out = oy as f64 - half;
        for ox in 0..size_px {
            let dx_out = ox as f64 - half;
            let sx = xc + dx_out * dx_per_ox + dy_out * dx_per_oy;
            let sy = yc + dx_out * dy_per_ox + dy_out * dy_per_oy;
            out[oy * size_px + ox] = sample_bilinear_clean(&img.data, w, h, sx, sy);
        }
    }
    Ok(out)
}

#[inline]
fn sample_bilinear_clean(data: &[f32], w: usize, h: usize, sx: f64, sy: f64) -> f32 {
    if sx < 0.0 || sy < 0.0 || sx >= (w - 1) as f64 || sy >= (h - 1) as f64 {
        return 0.0;
    }
    let x0 = sx.floor() as usize;
    let y0 = sy.floor() as usize;
    let fx = (sx - x0 as f64) as f32;
    let fy = (sy - y0 as f64) as f32;
    let v00 = data[y0 * w + x0];
    let v10 = data[y0 * w + x0 + 1];
    let v01 = data[(y0 + 1) * w + x0];
    let v11 = data[(y0 + 1) * w + x0 + 1];
    if !(v00.is_finite() && v10.is_finite() && v01.is_finite() && v11.is_finite()) {
        // Fallback to nearest finite pixel so cosmic-ray NaNs don't punch 2x2 black holes.
        for v in [v00, v10, v01, v11] {
            if v.is_finite() {
                return v;
            }
        }
        return 0.0;
    }
    let top = v00 + (v10 - v00) * fx;
    let bot = v01 + (v11 - v01) * fx;
    top + (bot - top) * fy
}

/// Estimates robust sky background (lower-tail clipped median) and noise sigma (MAD * 1.4826).
fn robust_sky_stats(pixels: &[f32]) -> (f32, f32) {
    let mut vals: Vec<f32> = pixels
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v != 0.0)
        .collect();
    if vals.len() < 16 {
        return (0.0, 1.0);
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    // Crowded Bulge fields have stars filling >30% of pixels; 20th percentile is a clean sky estimator.
    let bg = vals[(vals.len() * 20) / 100];
    let mut devs: Vec<f32> = vals
        .iter()
        .take((vals.len() * 65) / 100)
        .map(|&v| (v - bg).abs())
        .collect();
    devs.sort_by(|a, b| a.total_cmp(b));
    let mad = devs[devs.len() / 2];
    let sigma = (mad * 1.4826).max(1e-4);
    (bg, sigma)
}

/// Renders a single-band raw Roman float32 cutout into a crisp 24-bit RGB buffer using
/// Lupton `asinh` stretch with subtle cool-gold space-telescope color table (or pure luminance).
pub fn tone_map_mono_asinh(pixels: &[f32], q: f64, stretch_sigma: f64) -> Vec<u8> {
    let (bg, sigma) = robust_sky_stats(pixels);
    let mut pos: Vec<f32> = pixels
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .map(|v| (v - bg).max(0.0))
        .collect();
    pos.sort_by(|a, b| a.total_cmp(b));
    let p998 = pos
        .get((pos.len() * 998) / 1000)
        .copied()
        .unwrap_or(sigma * 20.0)
        .max(sigma * 5.0) as f64;
    let soft = (sigma as f64 * stretch_sigma).max(p998 * 0.015);
    let norm = (q * p998 / soft).asinh().max(1e-6);

    let mut rgb = Vec::with_capacity(pixels.len() * 3);
    for &v in pixels {
        let x = if v.is_finite() {
            ((v - bg).max(0.0)) as f64
        } else {
            0.0
        };
        let t = ((q * x / soft).asinh() / norm).clamp(0.0, 1.0);
        // Subtle JWST/Roman F146 infrared warm-ivory palette (crisp blacks, clean bright cores).
        let r = (t.powf(0.92) * 255.0).round().clamp(0.0, 255.0) as u8;
        let g = (t.powf(0.97) * 250.0).round().clamp(0.0, 255.0) as u8;
        let b = (t.powf(1.06) * 242.0).round().clamp(0.0, 255.0) as u8;
        rgb.push(r);
        rgb.push(g);
        rgb.push(b);
    }
    rgb
}

/// Lupton et al. (2004) color-preserving `asinh` RGB tone mapping for 3 raw Roman filters
/// (`blue = F062`, `green = F106/F146`, `red = F213`), producing crisp Hubble/JWST-style RGB stars.
pub fn tone_map_lupton_rgb(
    blue: &[f32],
    green: &[f32],
    red: &[f32],
    q: f64,
    stretch_sigma: f64,
) -> Vec<u8> {
    let n = blue.len().min(green.len()).min(red.len());
    let (bg_b, sig_b) = robust_sky_stats(&blue[..n]);
    let (bg_g, sig_g) = robust_sky_stats(&green[..n]);
    let (bg_r, sig_r) = robust_sky_stats(&red[..n]);

    // Normalize each filter by its robust 99.5th-percentile star flux so white balance is clean
    // even across F062 (optical-red) vs F213 (deep IR) throughput differences.
    let p_high = |arr: &[f32], bg: f32, sig: f32| -> f64 {
        let mut s: Vec<f32> = arr
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .map(|v| (v - bg).max(0.0))
            .collect();
        s.sort_by(|a, b| a.total_cmp(b));
        s.get((s.len() * 995) / 1000)
            .copied()
            .unwrap_or(sig * 20.0)
            .max(sig * 4.0) as f64
    };
    let sc_b = p_high(&blue[..n], bg_b, sig_b);
    let sc_g = p_high(&green[..n], bg_g, sig_g);
    let sc_r = p_high(&red[..n], bg_r, sig_r);

    let soft = (stretch_sigma * 0.015).max(0.012);
    let norm = (q / soft).asinh().max(1e-6);

    let mut out = Vec::with_capacity(n * 3);
    for i in 0..n {
        let vb = ((blue[i] - bg_b).max(0.0) as f64) / sc_b;
        let vg = ((green[i] - bg_g).max(0.0) as f64) / sc_g;
        let vr = ((red[i] - bg_r).max(0.0) as f64) / sc_r;
        let lum = (vr + vg + vb) / 3.0;
        if lum <= 1e-12 || !lum.is_finite() {
            out.extend_from_slice(&[0, 0, 0]);
            continue;
        }
        let mapped = (q * lum / soft).asinh() / norm;
        let ratio = mapped / lum;
        // Preserve hue if any channel exceeds 1.0 by scaling down uniformly by max channel.
        let mut cr = vr * ratio;
        let mut cg = vg * ratio;
        let mut cb = vb * ratio;
        let mx = cr.max(cg).max(cb);
        if mx > 1.0 {
            cr /= mx;
            cg /= mx;
            cb /= mx;
        }
        out.push((cr.clamp(0.0, 1.0) * 255.0).round() as u8);
        out.push((cg.clamp(0.0, 1.0) * 255.0).round() as u8);
        out.push((cb.clamp(0.0, 1.0) * 255.0).round() as u8);
    }
    out
}

/// Encodes a 24-bit RGB image (`width * height * 3` bytes) into a standard lossless PNG buffer.
pub fn encode_rgb_png(rgb: &[u8], width: usize, height: usize) -> io::Result<Vec<u8>> {
    if rgb.len() != width * height * 3 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "RGB buffer length mismatch",
        ));
    }
    let mut raw = Vec::with_capacity(height * (1 + width * 3));
    for y in 0..height {
        raw.push(0u8); // filter type 0 (None)
        let row = &rgb[y * width * 3..(y + 1) * width * 3];
        raw.extend_from_slice(row);
    }
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&raw)?;
    let idat = enc.finish()?;

    let mut png = Vec::with_capacity(64 + idat.len());
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]); // PNG signature

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(2); // color type 2 = truecolor RGB
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &idat);
    write_png_chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_png(chunk_type, data);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32_png(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in chunk_type.iter().chain(data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// Builds native `0.11"/px` Roman Space Telescope cutouts directly from a single raw `.asdf` frame
/// (wide `19.9" × 19.9"` + zoomed `6.7" × 6.7"` inset).
pub fn build_native_roman_mono_cutouts(
    asdf_source: &str,
    cache_dir: &Path,
    ra_deg: f64,
    dec_deg: f64,
) -> io::Result<Vec<SkyCutout>> {
    build_native_roman_mono_cutouts_with_policy(asdf_source, cache_dir, ra_deg, dec_deg, true)
}

pub fn build_native_roman_mono_cutouts_with_policy(
    asdf_source: &str,
    cache_dir: &Path,
    ra_deg: f64,
    dec_deg: f64,
    allow_network: bool,
) -> io::Result<Vec<SkyCutout>> {
    let local = materialize_asdf_cached_with_policy(asdf_source, cache_dir, allow_network)?;
    let img = load_science_image(&local)?;
    let filt = img.filter.as_deref().unwrap_or("F146");
    let mut out = Vec::new();

    for (label, size_px) in [
        ("Roman Native (Wide)", 181usize),
        ("Roman Native (Zoom)", 61usize),
    ] {
        let patch = resample_roman_tangent_cutout(
            &img,
            ra_deg,
            dec_deg,
            size_px,
            ROMAN_NATIVE_PIXSCALE_ARCSEC,
        )?;
        let rgb = tone_map_mono_asinh(&patch, 8.0, 2.5);
        let png = encode_rgb_png(&rgb, size_px, size_px)?;
        let fov = (size_px as f64 * ROMAN_NATIVE_PIXSCALE_ARCSEC * 10.0).round() / 10.0;
        out.push(SkyCutout {
            survey: format!("{label} {filt}"),
            band_info: format!("0.11\"/px raw ASDF ({fov:.1}\" FOV)"),
            fov_arcsec: fov,
            url: asdf_source.to_string(),
            data_uri: Some(format!(
                "data:image/png;base64,{}",
                crate::lookup::encode_base64(&png)
            )),
        });
    }
    Ok(out)
}

/// Builds true 3-filter native `0.11"/px` Roman Space Telescope RGB cutouts (`B`, `G`, `R` raw `.asdf` frames)
/// aligned via exact Roman GWCS onto a common North-up tangent plane with Lupton `asinh` tone mapping.
pub fn build_native_roman_rgb_cutouts(
    blue_source: &str,
    green_source: &str,
    red_source: &str,
    cache_dir: &Path,
    ra_deg: f64,
    dec_deg: f64,
) -> io::Result<Vec<SkyCutout>> {
    build_native_roman_rgb_cutouts_with_policy(
        blue_source,
        green_source,
        red_source,
        cache_dir,
        ra_deg,
        dec_deg,
        true,
    )
}

pub fn build_native_roman_rgb_cutouts_with_policy(
    blue_source: &str,
    green_source: &str,
    red_source: &str,
    cache_dir: &Path,
    ra_deg: f64,
    dec_deg: f64,
    allow_network: bool,
) -> io::Result<Vec<SkyCutout>> {
    let p_b = materialize_asdf_cached_with_policy(blue_source, cache_dir, allow_network)?;
    let p_g = materialize_asdf_cached_with_policy(green_source, cache_dir, allow_network)?;
    let p_r = materialize_asdf_cached_with_policy(red_source, cache_dir, allow_network)?;

    let img_b = load_science_image(&p_b)?;
    let img_g = load_science_image(&p_g)?;
    let img_r = load_science_image(&p_r)?;

    let fb = img_b.filter.as_deref().unwrap_or("B");
    let fg = img_g.filter.as_deref().unwrap_or("G");
    let fr = img_r.filter.as_deref().unwrap_or("R");

    let mut out = Vec::new();
    for (label, size_px) in [
        ("Roman Native RGB (Wide)", 181usize),
        ("Roman Native RGB (Zoom)", 71usize),
    ] {
        let pb = resample_roman_tangent_cutout(
            &img_b,
            ra_deg,
            dec_deg,
            size_px,
            ROMAN_NATIVE_PIXSCALE_ARCSEC,
        )?;
        let pg = resample_roman_tangent_cutout(
            &img_g,
            ra_deg,
            dec_deg,
            size_px,
            ROMAN_NATIVE_PIXSCALE_ARCSEC,
        )?;
        let pr = resample_roman_tangent_cutout(
            &img_r,
            ra_deg,
            dec_deg,
            size_px,
            ROMAN_NATIVE_PIXSCALE_ARCSEC,
        )?;
        let rgb = tone_map_lupton_rgb(&pb, &pg, &pr, 7.0, 2.2);
        let png = encode_rgb_png(&rgb, size_px, size_px)?;
        let fov = (size_px as f64 * ROMAN_NATIVE_PIXSCALE_ARCSEC * 10.0).round() / 10.0;
        out.push(SkyCutout {
            survey: label.to_string(),
            band_info: format!("{fb}/{fg}/{fr} @ 0.11\"/px ({fov:.1}\" FOV)"),
            fov_arcsec: fov,
            url: red_source.to_string(),
            data_uri: Some(format!(
                "data:image/png;base64,{}",
                crate::lookup::encode_base64(&png)
            )),
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetExposureMeta {
    pub index: usize,
    pub obs_id: String,
    pub filter: String,
    pub detector: String,
    pub start_time: String,
    pub hours_since_start: f64,
    pub visit_index: usize,
    pub det_x: f64,
    pub det_y: f64,
    pub reg_dx: f64,
    pub reg_dy: f64,
    pub sky_bg: f64,
    pub sky_sigma: f64,
    pub gain_scale: f64,
    pub target_flux_r20: f64,
    pub target_flux_r35: f64,
    pub target_rel_flux: f64,
    pub frame_file: String,
    pub diff_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetVisitMeta {
    pub visit_index: usize,
    pub start_time: String,
    pub mid_hours: f64,
    pub dither_count: usize,
    pub exposure_indices: Vec<usize>,
    pub target_rel_flux: f64,
    pub target_dither_spread: f64,
    pub frame_file: String,
    pub diff_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetVariableSpot {
    pub x: f64,
    pub y: f64,
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub offset_arcsec: f64,
    pub peak_delta_pct: f64,
    pub peak_visit: usize,
    pub base_flux: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetTimelapseManifest {
    pub name: String,
    pub subtitle: String,
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub size_px: usize,
    pub pixscale_arcsec: f64,
    pub fov_arcsec: f64,
    pub primary_filter: String,
    pub detector: String,
    pub total_exposures: usize,
    pub total_visits: usize,
    pub baseline_hours: f64,
    pub rgb_file: Option<String>,
    pub deep_primary_file: String,
    pub deep_red_file: Option<String>,
    pub deep_blue_file: Option<String>,
    pub red_count: usize,
    pub blue_count: usize,
    pub exposures: Vec<TargetExposureMeta>,
    pub visits: Vec<TargetVisitMeta>,
    pub variable_spots: Vec<TargetVariableSpot>,
}

#[inline]
fn lanczos3_weight(x: f64) -> f64 {
    let ax = x.abs();
    if ax < 1e-8 {
        return 1.0;
    }
    if ax >= 3.0 {
        return 0.0;
    }
    let px = std::f64::consts::PI * ax;
    (px.sin() / px) * ((px / 3.0).sin() / (px / 3.0))
}

fn sample_lanczos3_clean(
    data: &[f32],
    dq: Option<&[u32]>,
    w: usize,
    h: usize,
    sx: f64,
    sy: f64,
) -> f32 {
    if sx < 3.0 || sy < 3.0 || sx >= (w - 4) as f64 || sy >= (h - 4) as f64 {
        return sample_bilinear_clean(data, w, h, sx, sy);
    }
    let ix0 = sx.floor() as isize;
    let iy0 = sy.floor() as isize;
    let mut sum = 0.0f64;
    let mut wsum = 0.0f64;
    for dy in -2..=3 {
        let yy = (iy0 + dy) as usize;
        let wy = lanczos3_weight(sy - (iy0 + dy) as f64);
        let row = yy * w;
        for dx in -2..=3 {
            let xx = (ix0 + dx) as usize;
            let idx = row + xx;
            // Skip DO_NOT_USE (bit 0) pixels and non-finite values cleanly.
            if let Some(dq_arr) = dq {
                if (dq_arr[idx] & 0x0000_0001) != 0 {
                    continue;
                }
            }
            let v = data[idx];
            if !v.is_finite() {
                continue;
            }
            let wt = wy * lanczos3_weight(sx - (ix0 + dx) as f64);
            sum += v as f64 * wt;
            wsum += wt;
        }
    }
    if wsum.abs() < 1e-6 {
        sample_bilinear_clean(data, w, h, sx, sy)
    } else {
        (sum / wsum) as f32
    }
}

/// Resamples a calibrated Roman `AsdfScienceImage` onto a North-up, East-left tangent-plane grid
/// centered on `(ra_deg, dec_deg)` at `pixscale_arcsec` using sharp Lanczos-3 interpolation.
pub fn resample_roman_tangent_cutout_lanczos3(
    img: &AsdfScienceImage,
    ra_deg: f64,
    dec_deg: f64,
    size_px: usize,
    pixscale_arcsec: f64,
) -> io::Result<(Vec<f32>, f64, f64)> {
    let wcs = img.wcs.as_ref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Roman ASDF image has no WCS for sky-aligned cutout resampling",
        )
    })?;
    let (xc, yc) = wcs
        .sky_to_pixel(ra_deg, dec_deg, img.width, img.height)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Failed to invert WCS for ({ra_deg:.6}, {dec_deg:.6})"),
            )
        })?;
    let half_w = size_px as f64 * 0.5;
    if xc < -half_w
        || xc > img.width as f64 + half_w
        || yc < -half_w
        || yc > img.height as f64 + half_w
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Target ({ra_deg:.6}, {dec_deg:.6}) projects outside frame ({xc:.1}, {yc:.1})"),
        ));
    }

    let step_deg = 2.0 / 3600.0;
    let cos_d = dec_deg.to_radians().cos().max(1e-6);
    let (xe, ye) = wcs
        .sky_to_pixel(ra_deg + step_deg / cos_d, dec_deg, img.width, img.height)
        .ok_or_else(|| io::Error::other("WCS Jacobian East probe failed"))?;
    let (xn, yn) = wcs
        .sky_to_pixel(ra_deg, dec_deg + step_deg, img.width, img.height)
        .ok_or_else(|| io::Error::other("WCS Jacobian North probe failed"))?;

    let scale = pixscale_arcsec / 2.0;
    let dx_per_ox = -(xe - xc) * scale;
    let dy_per_ox = -(ye - yc) * scale;
    let dx_per_oy = -(xn - xc) * scale;
    let dy_per_oy = -(yn - yc) * scale;

    let half = (size_px as f64 - 1.0) * 0.5;
    let mut out = vec![0.0f32; size_px * size_px];
    let w = img.width;
    let h = img.height;
    let dq = img.dq.as_deref();

    for oy in 0..size_px {
        let dy_out = oy as f64 - half;
        for ox in 0..size_px {
            let dx_out = ox as f64 - half;
            let sx = xc + dx_out * dx_per_ox + dy_out * dx_per_oy;
            let sy = yc + dx_out * dy_per_ox + dy_out * dy_per_oy;
            let ix = sx.round();
            let iy = sy.round();
            // Detect saturated star cores (bit 1 = SATURATED or NaN surrounded by bright pixels)
            let mut is_sat = false;
            if ix >= 1.0 && iy >= 1.0 && ix < (w - 1) as f64 && iy < (h - 1) as f64 {
                let cidx = (iy as usize) * w + (ix as usize);
                if let Some(dq_arr) = dq {
                    if (dq_arr[cidx] & 0x0000_0002) != 0 {
                        is_sat = true;
                    }
                }
                if !img.data[cidx].is_finite() {
                    is_sat = true;
                }
            }
            let val = if is_sat {
                // Fill saturated bright star core with max finite neighbor in 5x5 window (no black pinholes!)
                let cx0 = (ix as isize - 2).max(0) as usize;
                let cx1 = (ix as isize + 2).min((w - 1) as isize) as usize;
                let cy0 = (iy as isize - 2).max(0) as usize;
                let cy1 = (iy as isize + 2).min((h - 1) as isize) as usize;
                let mut best = 0.0f32;
                let mut count = 0usize;
                for yy in cy0..=cy1 {
                    for xx in cx0..=cx1 {
                        let idx = yy * w + xx;
                        let bad = dq.is_some_and(|d| (d[idx] & 0x0000_0003) != 0);
                        let v = img.data[idx];
                        if !bad && v.is_finite() && v > best {
                            best = v;
                            count += 1;
                        }
                    }
                }
                if count > 0 {
                    best
                } else {
                    sample_lanczos3_clean(&img.data, dq, w, h, sx, sy)
                }
            } else {
                sample_lanczos3_clean(&img.data, dq, w, h, sx, sy)
            };
            out[oy * size_px + ox] = val;
        }
    }
    Ok((out, xc, yc))
}

/// Crowded Galactic Center background estimator (5th percentile + lower-half MAD)
/// so dense Nuclear Star Cluster light and dust filaments stay silky and unclipped.
fn robust_crowded_sky_stats(pixels: &[f32]) -> (f32, f32) {
    let mut vals: Vec<f32> = pixels
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v != 0.0)
        .collect();
    if vals.len() < 16 {
        return (0.0, 1.0);
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let bg = vals[(vals.len() * 5) / 100];
    let mut devs: Vec<f32> = vals
        .iter()
        .take((vals.len() * 40) / 100)
        .map(|&v| (v - bg).abs())
        .collect();
    devs.sort_by(|a, b| a.total_cmp(b));
    let mad = devs[devs.len() / 2];
    let sigma = (mad * 1.4826).max(1e-4);
    (bg, sigma)
}

/// JWST/Roman-style multi-band infrared RGB tone mapping (`B = F087`, `G = F146`, `R = F213`)
/// with noise-suppressed jet-black dust lanes, crisp blue-white foreground stars, and warm gold/ruby
/// Galactic Center Nuclear Star Cluster cores.
fn tone_map_jwst_ir_rgb(blue: &[f32], green: &[f32], red: &[f32]) -> Vec<u8> {
    let n = blue.len().min(green.len()).min(red.len());
    let (bg_b, sig_b) = robust_crowded_sky_stats(&blue[..n]);
    let (bg_g, sig_g) = robust_crowded_sky_stats(&green[..n]);
    let (bg_r, sig_r) = robust_crowded_sky_stats(&red[..n]);

    let p_pct = |arr: &[f32], bg: f32, sig: f32, num: usize, den: usize| -> f64 {
        let mut s: Vec<f32> = arr
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .map(|v| (v - bg).max(0.0))
            .collect();
        s.sort_by(|a, b| a.total_cmp(b));
        s.get((s.len() * num) / den)
            .copied()
            .unwrap_or(sig * 25.0)
            .max(sig * 6.0) as f64
    };
    // Use 99.6th percentile for F146/F213 and 99.85th for F087 (so heavily dust-extinguished F087 sky noise never turns blue!)
    let sc_b = p_pct(&blue[..n], bg_b, sig_b, 9985, 10000).max(sig_b as f64 * 28.0);
    let sc_g = p_pct(&green[..n], bg_g, sig_g, 997, 1000);
    let sc_r = p_pct(&red[..n], bg_r, sig_r, 997, 1000);

    let soft = 0.032f64;
    let q = 6.5f64;
    let norm = (q / soft).asinh().max(1e-6);

    let mut out = Vec::with_capacity(n * 3);
    for i in 0..n {
        // Soft sky-noise floor suppression so F087 dark dust lanes stay clean velvet black
        let raw_b = (blue[i] - bg_b - sig_b * 1.4).max(0.0) as f64;
        let raw_g = (green[i] - bg_g - sig_g * 0.4).max(0.0) as f64;
        let raw_r = (red[i] - bg_r - sig_r * 0.4).max(0.0) as f64;

        let nb = raw_b / sc_b;
        let ng = raw_g / sc_g;
        let nr = raw_r / sc_r;

        // Clean JWST Galactic Center palette mix:
        // R = deep 2.13µm K-band + warm F146
        // G = balanced F146 + touch of F213 (warm JWST gold/ivory, no lime-green cast)
        // B = F087 foreground sapphire + F146 lift so bright cores go pure white
        let cr0 = (1.02 * nr + 0.14 * ng).max(0.0);
        let cg0 = (0.52 * ng + 0.24 * nr + 0.10 * nb).max(0.0);
        let cb0 = (0.85 * nb + 0.26 * ng).max(0.0);

        let lum = (cr0 + cg0 + cb0) / 3.0;
        if lum <= 1e-12 || !lum.is_finite() {
            out.extend_from_slice(&[2, 3, 6]);
            continue;
        }
        let mapped = (q * lum / soft).asinh() / norm;
        let ratio = mapped / lum;
        // Gentle desaturation on bright saturated cores so star centers gleam pure white instead of neon
        let mut cr = cr0 * ratio;
        let mut cg = cg0 * ratio;
        let mut cb = cb0 * ratio;
        let mx = cr.max(cg).max(cb);
        if mx > 1.0 {
            let excess = (mx - 1.0) / (mx + 0.35);
            cr = (cr / mx) * (1.0 - excess) + excess;
            cg = (cg / mx) * (1.0 - excess) + excess;
            cb = (cb / mx) * (1.0 - excess) + excess;
        }
        let r_u8 = (cr.clamp(0.0, 1.0).powf(0.95) * 255.0).round() as u8;
        let g_u8 = (cg.clamp(0.0, 1.0).powf(0.97) * 255.0).round() as u8;
        let b_u8 = (cb.clamp(0.0, 1.0).powf(1.00) * 255.0).round() as u8;
        out.push(r_u8);
        out.push(g_u8);
        out.push(b_u8);
    }
    out
}

pub fn parse_iso_seconds(s: &str) -> Option<f64> {
    // Strictly parse ISO-8601 UTC `YYYY-MM-DDTHH:MM:SS(.fff...)?Z?` -> Unix seconds.
    // Rejects invalid calendar dates (e.g. Feb 30), extra colons/suffixes, and non-finite seconds.
    let trimmed = s.trim();
    let t = trimmed.strip_suffix('Z').unwrap_or(trimmed);
    let (date_part, time_part) = t.split_once('T')?;
    if time_part.contains('T') {
        return None;
    }

    let mut dp = date_part.split('-');
    let yr_s = dp.next()?;
    let mo_s = dp.next()?;
    let dy_s = dp.next()?;
    if dp.next().is_some()
        || yr_s.len() != 4
        || mo_s.len() != 2
        || dy_s.len() != 2
        || !yr_s.bytes().all(|b| b.is_ascii_digit())
        || !mo_s.bytes().all(|b| b.is_ascii_digit())
        || !dy_s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let yr: i64 = yr_s.parse().ok()?;
    let mo: i64 = mo_s.parse().ok()?;
    let dy: i64 = dy_s.parse().ok()?;
    if !(1900..=2200).contains(&yr) || !(1..=12).contains(&mo) {
        return None;
    }
    let is_leap = (yr % 4 == 0 && yr % 100 != 0) || (yr % 400 == 0);
    let max_dy = match mo {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap {
                29
            } else {
                28
            }
        }
        _ => return None,
    };
    if !(1..=max_dy).contains(&dy) {
        return None;
    }

    let mut tp = time_part.split(':');
    let hr_s = tp.next()?;
    let mn_s = tp.next()?;
    let sc_s = tp.next()?;
    if tp.next().is_some()
        || hr_s.len() != 2
        || mn_s.len() != 2
        || !hr_s.bytes().all(|b| b.is_ascii_digit())
        || !mn_s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let (sc_int_s, sc_frac_ok) = match sc_s.split_once('.') {
        Some((int_p, frac_p)) => (
            int_p,
            !frac_p.is_empty() && frac_p.bytes().all(|b| b.is_ascii_digit()),
        ),
        None => (sc_s, true),
    };
    if sc_int_s.len() != 2 || !sc_int_s.bytes().all(|b| b.is_ascii_digit()) || !sc_frac_ok {
        return None;
    }
    let hr: i64 = hr_s.parse().ok()?;
    let mn: i64 = mn_s.parse().ok()?;
    let sc: f64 = sc_s.parse().ok()?;
    if !(0..=23).contains(&hr)
        || !(0..=59).contains(&mn)
        || !sc.is_finite()
        || !(0.0..60.0).contains(&sc)
    {
        return None;
    }

    // Civil days since epoch (Howard Hinnant algorithm)
    let y = if mo <= 2 { yr - 1 } else { yr };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + dy - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days as f64 * 86400.0 + hr as f64 * 3600.0 + mn as f64 * 60.0 + sc)
}

/// Formats Unix-epoch seconds back into an ISO-8601 UTC string with millisecond precision
/// (`YYYY-MM-DDTHH:MM:SS.fffZ`), using Howard Hinnant's exact civil-from-days algorithm.
pub fn format_iso_utc_from_seconds(sec: f64) -> String {
    let total_ms = (sec * 1000.0).round() as i64;
    let total_s = total_ms.div_euclid(1000);
    let ms = total_ms.rem_euclid(1000);
    let days = total_s.div_euclid(86400);
    let sod = total_s.rem_euclid(86400);
    let hr = sod / 3600;
    let mn = (sod % 3600) / 60;
    let sc = sod % 60;

    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if m <= 2 { y + 1 } else { y };

    format!("{yr:04}-{m:02}-{d:02}T{hr:02}:{mn:02}:{sc:02}.{ms:03}Z")
}

fn estimate_subpixel_shift(reference: &[f32], target: &[f32], size: usize) -> (f64, f64) {
    // Normalized cross-correlation on central window over [-2..=2] integer lag + parabolic sub-pixel peak.
    let margin = (size / 6).max(16).min(size / 3);
    let (r_bg, r_sig) = robust_sky_stats(reference);
    let (t_bg, t_sig) = robust_sky_stats(target);
    let r_cap = r_sig * 40.0;
    let t_cap = t_sig * 40.0;

    let score_at = |dx: isize, dy: isize| -> f64 {
        let mut dot = 0.0f64;
        let mut nr = 0.0f64;
        let mut nt = 0.0f64;
        for y in margin..(size - margin) {
            let ty = (y as isize + dy) as usize;
            let rr = y * size;
            let tr = ty * size;
            for x in margin..(size - margin) {
                let tx = (x as isize + dx) as usize;
                let rv = ((reference[rr + x] - r_bg).clamp(0.0, r_cap)) as f64;
                let tv = ((target[tr + tx] - t_bg).clamp(0.0, t_cap)) as f64;
                dot += rv * tv;
                nr += rv * rv;
                nt += tv * tv;
            }
        }
        let denom = (nr * nt).sqrt();
        if denom > 1e-12 {
            dot / denom
        } else {
            0.0
        }
    };

    let mut grid = [[0.0f64; 5]; 5];
    let mut best_dx = 0isize;
    let mut best_dy = 0isize;
    let mut best_s = -1.0f64;
    for dy in -2..=2 {
        for dx in -2..=2 {
            let s = score_at(dx, dy);
            grid[(dy + 2) as usize][(dx + 2) as usize] = s;
            if s > best_s {
                best_s = s;
                best_dx = dx;
                best_dy = dy;
            }
        }
    }
    let mut fx = best_dx as f64;
    let mut fy = best_dy as f64;
    if best_dx.abs() <= 1 {
        let ix = (best_dx + 2) as usize;
        let iy = (best_dy + 2) as usize;
        let sl = grid[iy][ix - 1];
        let sc = grid[iy][ix];
        let sr = grid[iy][ix + 1];
        let d = sl - 2.0 * sc + sr;
        if d < -1e-9 {
            fx += (0.5 * (sl - sr) / d).clamp(-0.5, 0.5);
        }
    }
    if best_dy.abs() <= 1 {
        let ix = (best_dx + 2) as usize;
        let iy = (best_dy + 2) as usize;
        let su = grid[iy - 1][ix];
        let sc = grid[iy][ix];
        let sd = grid[iy + 1][ix];
        let d = su - 2.0 * sc + sd;
        if d < -1e-9 {
            fy += (0.5 * (su - sd) / d).clamp(-0.5, 0.5);
        }
    }
    (fx, fy)
}

fn shift_cutout_lanczos3(src: &[f32], size: usize, dx: f64, dy: f64) -> Vec<f32> {
    if dx.abs() < 1e-4 && dy.abs() < 1e-4 {
        return src.to_vec();
    }
    let mut out = vec![0.0f32; size * size];
    for y in 0..size {
        let sy = y as f64 + dy;
        for x in 0..size {
            let sx = x as f64 + dx;
            out[y * size + x] = sample_lanczos3_clean(src, None, size, size, sx, sy);
        }
    }
    out
}

fn pixelwise_median(frames: &[Vec<f32>]) -> Vec<f32> {
    if frames.is_empty() {
        return Vec::new();
    }
    let n = frames[0].len();
    let mut out = vec![0.0f32; n];
    let mut buf = Vec::with_capacity(frames.len());
    for i in 0..n {
        buf.clear();
        for f in frames {
            let v = f[i];
            if v.is_finite() {
                buf.push(v);
            }
        }
        if !buf.is_empty() {
            buf.sort_by(|a, b| a.total_cmp(b));
            let mid = buf.len() / 2;
            out[i] = if buf.len() % 2 == 1 {
                buf[mid]
            } else {
                0.5 * (buf[mid - 1] + buf[mid])
            };
        }
    }
    out
}

fn aperture_sum(img: &[f32], size: usize, cx: f64, cy: f64, radius: f64) -> f64 {
    let r2 = radius * radius;
    let x0 = (cx - radius - 1.0).floor().max(0.0) as usize;
    let x1 = (cx + radius + 1.0).ceil().min((size - 1) as f64) as usize;
    let y0 = (cy - radius - 1.0).floor().max(0.0) as usize;
    let y1 = (cy + radius + 1.0).ceil().min((size - 1) as f64) as usize;
    let mut sum = 0.0f64;
    for y in y0..=y1 {
        let dy = y as f64 - cy;
        let row = y * size;
        for x in x0..=x1 {
            let dx = x as f64 - cx;
            if dx * dx + dy * dy <= r2 {
                let v = img[row + x];
                if v.is_finite() {
                    sum += v as f64;
                }
            }
        }
    }
    sum
}

fn tone_map_mono_locked(pixels: &[f32], q: f64, soft: f64, norm: f64) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(pixels.len() * 3);
    for &v in pixels {
        let x = if v.is_finite() {
            v.max(0.0) as f64
        } else {
            0.0
        };
        let t = ((q * x / soft).asinh() / norm).clamp(0.0, 1.0);
        // Subtle warm-ivory Roman IR palette
        let r = (t.powf(0.92) * 255.0).round().clamp(0.0, 255.0) as u8;
        let g = (t.powf(0.97) * 250.0).round().clamp(0.0, 255.0) as u8;
        let b = (t.powf(1.06) * 242.0).round().clamp(0.0, 255.0) as u8;
        rgb.push(r);
        rgb.push(g);
        rgb.push(b);
    }
    rgb
}

fn tone_map_diff_bipolar(cur: &[f32], base: &[f32], scale_sigma: f64) -> Vec<u8> {
    let n = cur.len().min(base.len());
    let mut rgb = Vec::with_capacity(n * 3);
    let denom = (scale_sigma.max(1e-4) * 3.0).asinh().max(1e-6);
    for i in 0..n {
        let d = (cur[i] - base[i]) as f64;
        if !d.is_finite() {
            rgb.extend_from_slice(&[6, 10, 18]);
            continue;
        }
        let mag = ((d.abs() / scale_sigma.max(1e-4) * 1.4).asinh() / denom).clamp(0.0, 1.0);
        let boost = mag.powf(0.85);
        if d < 0.0 {
            // Dimming -> electric cyan-blue
            let r = (6.0 + boost * 32.0).round().clamp(0.0, 255.0) as u8;
            let g = (10.0 + boost * 195.0).round().clamp(0.0, 255.0) as u8;
            let b = (18.0 + boost * 237.0).round().clamp(0.0, 255.0) as u8;
            rgb.extend_from_slice(&[r, g, b]);
        } else {
            // Brightening / flare -> fiery amber-red
            let r = (6.0 + boost * 249.0).round().clamp(0.0, 255.0) as u8;
            let g = (10.0 + boost * 115.0).round().clamp(0.0, 255.0) as u8;
            let b = (18.0 + boost * 36.0).round().clamp(0.0, 255.0) as u8;
            rgb.extend_from_slice(&[r, g, b]);
        }
    }
    rgb
}

/// Extracts a sub-pixel-aligned, photometrically normalized, native-resolution (`0.11"/px`)
/// multi-timestamp cutout stack + optional multi-band Lupton IR RGB composite centered dead-on
/// `(ra_deg, dec_deg)` (e.g., Sagittarius A* at `266.416837, -29.007811`).
#[allow(clippy::too_many_arguments)]
pub fn extract_target_timelapse(
    name: &str,
    subtitle: &str,
    ra_deg: f64,
    dec_deg: f64,
    size_px: usize,
    primary_sources: &[String],
    red_sources: &[String],
    blue_sources: &[String],
    out_dir: &Path,
    cache_dir: &Path,
    cleanup_downloads: bool,
) -> io::Result<TargetTimelapseManifest> {
    if primary_sources.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "At least one primary ASDF source is required",
        ));
    }
    fs::create_dir_all(out_dir.join("frames"))?;
    fs::create_dir_all(out_dir.join("visits"))?;

    struct RawFrame {
        obs_id: String,
        filter: String,
        detector: String,
        start_time: String,
        time_sec: f64,
        det_x: f64,
        det_y: f64,
        pixels: Vec<f32>,
    }

    let load_band = |sources: &[String], label: &str| -> io::Result<Vec<RawFrame>> {
        let mut out = Vec::with_capacity(sources.len());
        for (i, src) in sources.iter().enumerate() {
            let is_remote = src.starts_with("http://")
                || src.starts_with("https://")
                || src.starts_with("s3://");
            eprintln!(
                "[{label} {}/{}] Materializing {} ...",
                i + 1,
                sources.len(),
                src.rsplit('/').next().unwrap_or(src)
            );
            let local = materialize_asdf_cached_with_policy(src, cache_dir, true)?;
            let res = (|| -> io::Result<RawFrame> {
                let img = load_science_image(&local)?;
                let (pixels, det_x, det_y) = resample_roman_tangent_cutout_lanczos3(
                    &img,
                    ra_deg,
                    dec_deg,
                    size_px,
                    ROMAN_NATIVE_PIXSCALE_ARCSEC,
                )?;
                let obs_id = local
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("unknown")
                    .to_string();
                let start_time = img.start_time.clone().unwrap_or_default();
                let time_sec = parse_iso_seconds(&start_time).unwrap_or(i as f64 * 60.0);
                Ok(RawFrame {
                    obs_id,
                    filter: img.filter.unwrap_or_else(|| label.to_string()),
                    detector: img.detector.unwrap_or_else(|| "WFI14".to_string()),
                    start_time,
                    time_sec,
                    det_x,
                    det_y,
                    pixels,
                })
            })();
            if cleanup_downloads && is_remote {
                let _ = fs::remove_file(&local);
            }
            out.push(res?);
        }
        Ok(out)
    };

    let mut primary = load_band(primary_sources, "PRIMARY")?;
    primary.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
    let t0 = primary[0].time_sec;
    let primary_filter = primary[0].filter.clone();
    let detector = primary[0].detector.clone();

    // 1. Sub-pixel registration onto Frame 0 + sky background subtraction
    let ref_raw = primary[0].pixels.clone();
    let mut aligned_sub: Vec<Vec<f32>> = Vec::with_capacity(primary.len());
    let mut reg_shifts: Vec<(f64, f64)> = Vec::with_capacity(primary.len());
    let mut sky_stats: Vec<(f32, f32)> = Vec::with_capacity(primary.len());

    for (i, fr) in primary.iter().enumerate() {
        let (dx, dy) = if i == 0 {
            (0.0, 0.0)
        } else {
            estimate_subpixel_shift(&ref_raw, &fr.pixels, size_px)
        };
        let shifted = shift_cutout_lanczos3(&fr.pixels, size_px, dx, dy);
        let (bg, sig) = robust_crowded_sky_stats(&shifted);
        let bg_sub: Vec<f32> = shifted
            .iter()
            .map(|&v| if v.is_finite() { v - bg } else { 0.0 })
            .collect();
        aligned_sub.push(bg_sub);
        reg_shifts.push((dx, dy));
        sky_stats.push((bg, sig));
    }

    // 2. Preliminary median stack -> relative photometric gain normalization across all timestamps
    let prelim_med = pixelwise_median(&aligned_sub);
    let (_, med_sig) = robust_crowded_sky_stats(&prelim_med);
    let mut med_pos: Vec<f32> = prelim_med
        .iter()
        .copied()
        .filter(|&v| v.is_finite() && v > 0.0)
        .collect();
    med_pos.sort_by(|a, b| a.total_cmp(b));
    let p995_ref = med_pos
        .get((med_pos.len() * 995) / 1000)
        .copied()
        .unwrap_or(med_sig * 50.0);
    let low_cut = (med_sig * 8.0).max(p995_ref * 0.08);
    let high_cut = p995_ref * 0.90;

    let mut gain_scales = Vec::with_capacity(aligned_sub.len());
    let mut norm_frames: Vec<Vec<f32>> = Vec::with_capacity(aligned_sub.len());
    for fr in &aligned_sub {
        let mut ratios: Vec<f32> = Vec::new();
        for (i, &mv) in prelim_med.iter().enumerate() {
            if mv >= low_cut && mv <= high_cut && fr[i] > 0.0 {
                ratios.push(fr[i] / mv);
            }
        }
        let gain = if ratios.len() >= 16 {
            ratios.sort_by(|a, b| a.total_cmp(b));
            ratios[ratios.len() / 2].clamp(0.5, 2.0)
        } else {
            1.0
        };
        gain_scales.push(gain as f64);
        let inv = 1.0 / gain;
        norm_frames.push(fr.iter().map(|&v| v * inv).collect());
    }

    // 3. Final deep median stack + locked global stretch parameters
    let deep_primary = pixelwise_median(&norm_frames);
    let (_, deep_sig) = robust_crowded_sky_stats(&deep_primary);
    let mut deep_pos: Vec<f32> = deep_primary
        .iter()
        .copied()
        .filter(|&v| v.is_finite() && v > 0.0)
        .collect();
    deep_pos.sort_by(|a, b| a.total_cmp(b));
    let p998 = deep_pos
        .get((deep_pos.len() * 998) / 1000)
        .copied()
        .unwrap_or(deep_sig * 30.0)
        .max(deep_sig * 8.0) as f64;
    let q = 7.5f64;
    let soft = (deep_sig as f64 * 3.0).max(p998 * 0.018);
    let norm = (q * p998 / soft).asinh().max(1e-6);

    let deep_primary_file = "composite_f146_deep.png".to_string();
    let deep_rgb = tone_map_mono_locked(&deep_primary, q, soft, norm);
    fs::write(
        out_dir.join(&deep_primary_file),
        encode_rgb_png(&deep_rgb, size_px, size_px)?,
    )?;

    // 4. Optional Red (F213 K-band) and Blue (F087) bands for true-color JWST-style IR RGB!
    let load_and_stack_aux = |sources: &[String], label: &str| -> io::Result<Option<Vec<f32>>> {
        if sources.is_empty() {
            return Ok(None);
        }
        let frames = load_band(sources, label)?;
        let mut stacked = Vec::with_capacity(frames.len());
        for fr in &frames {
            let (dx, dy) = estimate_subpixel_shift(&ref_raw, &fr.pixels, size_px);
            let shifted = shift_cutout_lanczos3(&fr.pixels, size_px, dx, dy);
            let (bg, _) = robust_crowded_sky_stats(&shifted);
            stacked.push(
                shifted
                    .iter()
                    .map(|&v| if v.is_finite() { v - bg } else { 0.0 })
                    .collect(),
            );
        }
        Ok(Some(pixelwise_median(&stacked)))
    };

    let deep_red = load_and_stack_aux(red_sources, "RED")?;
    let deep_blue = load_and_stack_aux(blue_sources, "BLUE")?;

    let deep_red_file = if let Some(ref r_img) = deep_red {
        let fname = "composite_f213_deep.png".to_string();
        let (_, r_sig) = robust_crowded_sky_stats(r_img);
        let mut r_pos: Vec<f32> = r_img
            .iter()
            .copied()
            .filter(|&v| v.is_finite() && v > 0.0)
            .collect();
        r_pos.sort_by(|a, b| a.total_cmp(b));
        let r_p998 = r_pos
            .get((r_pos.len() * 998) / 1000)
            .copied()
            .unwrap_or(r_sig * 30.0)
            .max(r_sig * 8.0) as f64;
        let r_soft = (r_sig as f64 * 3.0).max(r_p998 * 0.018);
        let r_norm = (7.5 * r_p998 / r_soft).asinh().max(1e-6);
        let rgb = tone_map_mono_locked(r_img, 7.5, r_soft, r_norm);
        fs::write(
            out_dir.join(&fname),
            encode_rgb_png(&rgb, size_px, size_px)?,
        )?;
        Some(fname)
    } else {
        None
    };

    let deep_blue_file = if let Some(ref b_img) = deep_blue {
        let fname = "composite_f087_deep.png".to_string();
        let rgb = tone_map_mono_asinh(b_img, 7.5, 2.5);
        fs::write(
            out_dir.join(&fname),
            encode_rgb_png(&rgb, size_px, size_px)?,
        )?;
        Some(fname)
    } else {
        None
    };

    let rgb_file = if let (Some(ref b_img), Some(ref r_img)) = (&deep_blue, &deep_red) {
        let fname = "composite_ir_rgb.png".to_string();
        let rgb = tone_map_jwst_ir_rgb(b_img, &deep_primary, r_img);
        fs::write(
            out_dir.join(&fname),
            encode_rgb_png(&rgb, size_px, size_px)?,
        )?;
        Some(fname)
    } else {
        None
    };

    // 5. Group exposures into Visits (consecutive frames within <= 0.12 h = 7.2 min)
    let mut visit_groups: Vec<Vec<usize>> = Vec::new();
    for (i, fr) in primary.iter().enumerate() {
        let hrs = (fr.time_sec - t0) / 3600.0;
        let same_visit = visit_groups.last().is_some_and(|g| {
            let last_hrs = (primary[*g.last().unwrap()].time_sec - t0) / 3600.0;
            (hrs - last_hrs).abs() <= 0.12
        });
        if same_visit {
            visit_groups.last_mut().unwrap().push(i);
        } else {
            visit_groups.push(vec![i]);
        }
    }
    let mut exp_to_visit = vec![0usize; primary.len()];
    for (vi, g) in visit_groups.iter().enumerate() {
        for &ei in g {
            exp_to_visit[ei] = vi;
        }
    }

    // 6. Measure Sgr A* center flux & emit all individual frames + difference PNGs
    let center = (size_px as f64 - 1.0) * 0.5;
    let raw_r20: Vec<f64> = norm_frames
        .iter()
        .map(|f| aperture_sum(f, size_px, center, center, 2.0))
        .collect();
    let raw_r35: Vec<f64> = norm_frames
        .iter()
        .map(|f| aperture_sum(f, size_px, center, center, 3.5))
        .collect();
    let mut r35_sorted = raw_r35.clone();
    r35_sorted.sort_by(|a, b| a.total_cmp(b));
    let med_r35 = r35_sorted[r35_sorted.len() / 2].max(1e-6);

    let diff_scale = (deep_sig as f64 * 6.5).max(p998 * 0.015);
    let mut exposures = Vec::with_capacity(primary.len());
    for (i, fr) in primary.iter().enumerate() {
        let frame_file = format!("frames/exp_{i:02}.png");
        let diff_file = format!("frames/diff_{i:02}.png");
        let rgb = tone_map_mono_locked(&norm_frames[i], q, soft, norm);
        fs::write(
            out_dir.join(&frame_file),
            encode_rgb_png(&rgb, size_px, size_px)?,
        )?;
        let drgb = tone_map_diff_bipolar(&norm_frames[i], &deep_primary, diff_scale);
        fs::write(
            out_dir.join(&diff_file),
            encode_rgb_png(&drgb, size_px, size_px)?,
        )?;
        exposures.push(TargetExposureMeta {
            index: i,
            obs_id: fr.obs_id.clone(),
            filter: fr.filter.clone(),
            detector: fr.detector.clone(),
            start_time: fr.start_time.clone(),
            hours_since_start: ((fr.time_sec - t0) / 3600.0 * 10000.0).round() / 10000.0,
            visit_index: exp_to_visit[i],
            det_x: (fr.det_x * 100.0).round() / 100.0,
            det_y: (fr.det_y * 100.0).round() / 100.0,
            reg_dx: (reg_shifts[i].0 * 1000.0).round() / 1000.0,
            reg_dy: (reg_shifts[i].1 * 1000.0).round() / 1000.0,
            sky_bg: (sky_stats[i].0 as f64 * 1000.0).round() / 1000.0,
            sky_sigma: (sky_stats[i].1 as f64 * 1000.0).round() / 1000.0,
            gain_scale: (gain_scales[i] * 10000.0).round() / 10000.0,
            target_flux_r20: (raw_r20[i] * 100.0).round() / 100.0,
            target_flux_r35: (raw_r35[i] * 100.0).round() / 100.0,
            target_rel_flux: ((raw_r35[i] / med_r35) * 10000.0).round() / 10000.0,
            frame_file,
            diff_file,
        });
    }

    // 7. Co-add each Visit (crystal-clear SNR, cosmic-ray immune!) + find top variable stars in Nuclear Star Cluster
    let mut visit_stacks: Vec<Vec<f32>> = Vec::with_capacity(visit_groups.len());
    let mut visits = Vec::with_capacity(visit_groups.len());
    for (vi, g) in visit_groups.iter().enumerate() {
        let sub: Vec<Vec<f32>> = g.iter().map(|&ei| norm_frames[ei].clone()).collect();
        let vstack = pixelwise_median(&sub);
        let frame_file = format!("visits/visit_{vi:02}.png");
        let diff_file = format!("visits/vdiff_{vi:02}.png");
        let rgb = tone_map_mono_locked(&vstack, q, soft, norm);
        fs::write(
            out_dir.join(&frame_file),
            encode_rgb_png(&rgb, size_px, size_px)?,
        )?;
        let drgb = tone_map_diff_bipolar(&vstack, &deep_primary, diff_scale * 0.75);
        fs::write(
            out_dir.join(&diff_file),
            encode_rgb_png(&drgb, size_px, size_px)?,
        )?;
        let mid_h = g
            .iter()
            .map(|&ei| exposures[ei].hours_since_start)
            .sum::<f64>()
            / g.len() as f64;
        let v_flux = aperture_sum(&vstack, size_px, center, center, 3.5) / med_r35;
        let rels: Vec<f64> = g.iter().map(|&ei| exposures[ei].target_rel_flux).collect();
        let spread = rels.iter().copied().fold(f64::NEG_INFINITY, f64::max)
            - rels.iter().copied().fold(f64::INFINITY, f64::min);
        visits.push(TargetVisitMeta {
            visit_index: vi,
            start_time: exposures[g[0]].start_time.clone(),
            mid_hours: (mid_h * 10000.0).round() / 10000.0,
            dither_count: g.len(),
            exposure_indices: g.clone(),
            target_rel_flux: (v_flux * 10000.0).round() / 10000.0,
            target_dither_spread: (spread * 10000.0).round() / 10000.0,
            frame_file,
            diff_file,
        });
        visit_stacks.push(vstack);
    }

    // Detect top coherent variable stars across visits in the Nuclear Star Cluster!
    let mut variable_spots: Vec<TargetVariableSpot> = Vec::new();
    if visit_stacks.len() >= 3 {
        let mut peaks: Vec<(usize, usize, f32)> = Vec::new();
        for y in 8..(size_px - 8) {
            for x in 8..(size_px - 8) {
                let v = deep_primary[y * size_px + x];
                if v < deep_sig * 25.0 || v > p998 as f32 * 0.95 {
                    continue;
                }
                let mut is_max = true;
                'nbr: for dy in -2isize..=2 {
                    for dx in -2isize..=2 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        if deep_primary
                            [(y as isize + dy) as usize * size_px + (x as isize + dx) as usize]
                            > v
                        {
                            is_max = false;
                            break 'nbr;
                        }
                    }
                }
                if is_max {
                    peaks.push((x, y, v));
                }
            }
        }
        let cos_d = dec_deg.to_radians().cos().max(1e-6);
        let mut cands: Vec<TargetVariableSpot> = Vec::new();
        for (px, py, _) in peaks {
            let base_f = aperture_sum(&deep_primary, size_px, px as f64, py as f64, 2.5);
            if base_f <= (deep_sig as f64) * 50.0 {
                continue;
            }
            let mut max_abs = 0.0f64;
            let mut peak_pct = 0.0f64;
            let mut peak_v = 0usize;
            for (vi, vs) in visit_stacks.iter().enumerate() {
                let vf = aperture_sum(vs, size_px, px as f64, py as f64, 2.5);
                let dp = (vf / base_f - 1.0) * 100.0;
                if dp.abs() > max_abs {
                    max_abs = dp.abs();
                    peak_pct = dp;
                    peak_v = vi;
                }
            }
            if (4.0..=95.0).contains(&max_abs) {
                let dx_arc = (px as f64 - center) * ROMAN_NATIVE_PIXSCALE_ARCSEC;
                let dy_arc = (py as f64 - center) * ROMAN_NATIVE_PIXSCALE_ARCSEC;
                let s_ra = ra_deg - (dx_arc / 3600.0) / cos_d;
                let s_dec = dec_deg - (dy_arc / 3600.0);
                cands.push(TargetVariableSpot {
                    x: px as f64,
                    y: py as f64,
                    ra_deg: (s_ra * 1e6).round() / 1e6,
                    dec_deg: (s_dec * 1e6).round() / 1e6,
                    offset_arcsec: (dx_arc.hypot(dy_arc) * 100.0).round() / 100.0,
                    peak_delta_pct: (peak_pct * 100.0).round() / 100.0,
                    peak_visit: peak_v,
                    base_flux: (base_f * 10.0).round() / 10.0,
                });
            }
        }
        cands.sort_by(|a, b| b.peak_delta_pct.abs().total_cmp(&a.peak_delta_pct.abs()));
        variable_spots = cands.into_iter().take(8).collect();
    }

    let baseline_hours = exposures.last().map(|e| e.hours_since_start).unwrap_or(0.0);
    let manifest = TargetTimelapseManifest {
        name: name.to_string(),
        subtitle: subtitle.to_string(),
        ra_deg,
        dec_deg,
        size_px,
        pixscale_arcsec: ROMAN_NATIVE_PIXSCALE_ARCSEC,
        fov_arcsec: (size_px as f64 * ROMAN_NATIVE_PIXSCALE_ARCSEC * 10.0).round() / 10.0,
        primary_filter,
        detector,
        total_exposures: exposures.len(),
        total_visits: visits.len(),
        baseline_hours: (baseline_hours * 1000.0).round() / 1000.0,
        rgb_file,
        deep_primary_file,
        deep_red_file,
        deep_blue_file,
        red_count: red_sources.len(),
        blue_count: blue_sources.len(),
        exposures,
        visits,
        variable_spots,
    };

    fs::write(
        out_dir.join("target_timelapse.json"),
        serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?,
    )?;
    Ok(manifest)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovingTrackPoint {
    pub frame_index: usize,
    pub obs_id: String,
    pub start_time: String,
    pub hours: f64,
    pub x: f64,
    pub y: f64,
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub peak_snr: f64,
    pub flux: f64,
}

/// Offline 2nd-moment morphology diagnostics computed directly from a retained `9x9` cutout
/// (`stamp_9x9`) with ZERO format change and ZERO raw-exposure rescanning.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StampMorphology {
    /// Major-to-minor axis ratio `a / b >= 1.0` (`~1.0` circular PSF, `>= 1.8` elongated/trailed).
    pub axis_ratio: f64,
    /// Principal-axis orientation angle in `[0, 180)` degrees CCW from the `+X` detector axis.
    pub trail_angle_deg: f64,
    /// Wing-corrected major-axis Gaussian FWHM in pixels.
    pub fwhm_major_px: f64,
    /// Wing-corrected minor-axis Gaussian FWHM in pixels.
    pub fwhm_minor_px: f64,
    /// `true` when the stamp shows coherent trailing/elongation (`axis_ratio >= 1.8 && fwhm_major_px >= 2.8`).
    pub trailed: bool,
}

/// Computes offline 2nd-moment trail orientation (`trail_angle_deg`), axis ratio (`a/b`), and
/// wing-corrected major/minor FWHM directly from a retained `9x9` postage stamp.
pub fn measure_stamp_morphology(stamp: &[f32]) -> Option<StampMorphology> {
    if stamp.len() != 81 {
        return None;
    }
    let at_raw = |r: usize, c: usize| -> Option<f64> {
        let v = stamp[r * 9 + c] as f64;
        if v.is_finite() {
            Some(v)
        } else {
            None
        }
    };
    // Subtract outer 1-pixel border median sky so a DC background pedestal never biases elongation.
    let mut border = Vec::with_capacity(32);
    for r in 0..9 {
        for c in 0..9 {
            if r == 0 || r == 8 || c == 0 || c == 8 {
                if let Some(v) = at_raw(r, c) {
                    border.push(v);
                }
            }
        }
    }
    let sky = if border.is_empty() {
        0.0
    } else {
        border.sort_by(|a, b| a.total_cmp(b));
        border[border.len() / 2]
    };

    let mut peak = 0.0f64;
    for r in 3..=5 {
        for c in 3..=5 {
            if let Some(v) = at_raw(r, c) {
                let s = v - sky;
                if s > peak {
                    peak = s;
                }
            }
        }
    }
    if !peak.is_finite() || peak <= 1e-6 {
        return None;
    }

    let thresh = 0.15 * peak;
    let (mut sw, mut sx, mut sy) = (0.0f64, 0.0f64, 0.0f64);
    for r in 1..=7 {
        for c in 1..=7 {
            if let Some(v) = at_raw(r, c) {
                let w = v - sky;
                if w > thresh {
                    sw += w;
                    sx += w * (c as f64 - 4.0);
                    sy += w * (r as f64 - 4.0);
                }
            }
        }
    }
    if !sw.is_finite() || sw <= 0.0 {
        return None;
    }
    let mx = sx / sw;
    let my = sy / sw;
    let (mut sxx, mut syy, mut sxy) = (0.0f64, 0.0f64, 0.0f64);
    for r in 1..=7 {
        for c in 1..=7 {
            if let Some(v) = at_raw(r, c) {
                let w = v - sky;
                if w > thresh {
                    let dx = (c as f64 - 4.0) - mx;
                    let dy = (r as f64 - 4.0) - my;
                    sxx += w * dx * dx;
                    syy += w * dy * dy;
                    sxy += w * dx * dy;
                }
            }
        }
    }
    // Analytical 2D Gaussian wing-truncation correction at threshold 0.15 * peak:
    // t = ln(1 / 0.15) = 1.89712, retained variance fraction = 1 - t / (e^t - 1) = 0.66522.
    const WING_CORR: f64 = 0.66522;
    let ixx = (sxx / sw) / WING_CORR + 0.08;
    let iyy = (syy / sw) / WING_CORR + 0.08;
    let ixy = (sxy / sw) / WING_CORR;
    let tr = ixx + iyy;
    let disc = ((ixx - iyy).powi(2) + 4.0 * ixy * ixy).sqrt();
    let lam_max = (0.5 * (tr + disc)).max(0.08);
    let lam_min = (0.5 * (tr - disc)).max(0.08);
    let axis_ratio = (lam_max / lam_min).sqrt();
    let fwhm_major_px = 2.35482 * lam_max.sqrt();
    let fwhm_minor_px = 2.35482 * lam_min.sqrt();
    let trail_angle_deg = if (ixx - iyy).abs() < 1e-9 && ixy.abs() < 1e-9 {
        0.0
    } else {
        (0.5 * (2.0 * ixy).atan2(ixx - iyy))
            .to_degrees()
            .rem_euclid(180.0)
    };
    let trailed = axis_ratio >= 1.8 && fwhm_major_px >= 2.8;
    Some(StampMorphology {
        axis_ratio: (axis_ratio * 1000.0).round() / 1000.0,
        trail_angle_deg: (trail_angle_deg * 100.0).round() / 100.0,
        fwhm_major_px: (fwhm_major_px * 1000.0).round() / 1000.0,
        fwhm_minor_px: (fwhm_minor_px * 1000.0).round() / 1000.0,
        trailed,
    })
}

/// Strict prerequisite audit for real spacecraft-centric (Roman L2) Solar System orbit fitting.
/// Orbit fitting is ONLY marked ready when midpoint UTC, observer state vectors, a consistent
/// ephemeris reference frame, valid astrometric uncertainty, and a multi-tracklet or >= 6 h arc
/// are ALL present — keeping threat status strictly neutral (`Unassessed · Needs Orbit`) otherwise.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbitReadinessAssessment {
    pub ready_for_orbit_fit: bool,
    pub has_mid_time: bool,
    pub has_observer_state: bool,
    pub has_reference_frame: bool,
    pub has_astrometric_rms: bool,
    pub has_multi_tracklet_arc: bool,
    pub arc_hours: f64,
    pub tracklet_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_frames: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_requirements: Vec<String>,
    pub threat_status_policy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovingObjectTrack {
    pub track_id: usize,
    pub matched_frames: usize,
    pub total_frames: usize,
    pub speed_px_per_hour: f64,
    pub speed_arcsec_per_hour: f64,
    pub vx_px_per_hour: f64,
    pub vy_px_per_hour: f64,
    pub total_displacement_px: f64,
    pub total_displacement_arcsec: f64,
    pub linear_rms_px: f64,
    pub median_snr: f64,
    pub mid_x: f64,
    pub mid_y: f64,
    pub mid_ra_deg: f64,
    pub mid_dec_deg: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_wcs: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean_stamp_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub confidence_reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence_policy_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub morphology: Option<StampMorphology>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orbit_readiness: Option<OrbitReadinessAssessment>,
    /// Inverse-variance (`SNR^2`) weighted gnomonic TAN tangent-plane RMS residual (arcsec)
    /// when all track points carry valid GWCS sky coordinates (`det-v10`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tangent_rms_arcsec: Option<f64>,
    /// Inverse-variance (`SNR^2`) weighted gnomonic TAN tangent-plane angular speed ("/hr).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tangent_speed_arcsec_hr: Option<f64>,
    pub points: Vec<MovingTrackPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovingObjectSearchReport {
    pub detector: String,
    pub filter: String,
    pub frames_scanned: usize,
    pub baseline_hours: f64,
    pub transients_per_frame: Vec<usize>,
    pub tracks: Vec<MovingObjectTrack>,
}

/// Builds time-distributed seed frame pairs across the full observation window so constant-velocity
/// linear track linking works cleanly at BOTH Bulge cadence (21–47 min) AND LMC cadence (2 min),
/// and recovers objects entering mid-sequence!
pub fn build_moving_seed_pairs(hrs: &[f64]) -> Vec<(usize, usize)> {
    let n = hrs.len();
    if n < 4 {
        return Vec::new();
    }
    let span = (hrs[n - 1] - hrs[0]).max(0.0);
    if span <= 1e-6 {
        return Vec::new();
    }
    let target_dt = (span * 0.15).clamp(0.15, 0.75);
    let max_seeds = 16usize;
    let step = (n / max_seeds).max(1);
    let mut pairs = Vec::new();
    let mut fa = 0usize;
    while fa + 1 < n && pairs.len() < max_seeds {
        // Find first frame fb with elapsed separation >= target_dt (fallback to at least 2 frames ahead)
        let mut fb = (fa + 2).min(n - 1);
        for cand in (fa + 1)..n {
            if hrs[cand] - hrs[fa] >= target_dt {
                fb = cand;
                break;
            }
        }
        if fb > fa && hrs[fb] - hrs[fa] >= 0.05 {
            pairs.push((fa, fb));
        }
        fa += step;
    }
    pairs
}

/// Formats validated moving-object tracks (`matched_frames >= 5`) in Minor Planet Center
/// ADES PSV format using Roman's official MPC observatory code `289` (Horizons `-211`).
///
/// NOTE: Per MPC's Dec 11, 2026 archival submission policy, real archival submissions require
/// verified submitter status and exact L2 spacecraft `pos1/pos2/pos3` offsets from JPL Horizons `-211`.
pub fn export_tracks_ades_psv(report: &MovingObjectSearchReport) -> String {
    let mut out = String::new();
    out.push_str("# version=2022\n");
    out.push_str("# observatory\n");
    out.push_str("! mpcCode 289\n");
    out.push_str("! name Nancy Grace Roman Space Telescope\n");
    out.push_str("# submitter\n");
    out.push_str("! name roman-star-analyzer\n");
    out.push_str("# remarks\n");
    out.push_str(&format!(
        "! line DRAFT ADES export (filter={}) - verify archival submitter status & attach JPL Horizons -211 L2 pos1/pos2/pos3 before MPC submission\n",
        report.filter
    ));
    out.push_str("trkSub|mode|stn|obsTime|ra|dec|rmsRA|rmsDec|astCat\n");
    for tr in &report.tracks {
        if tr.matched_frames < 5 {
            continue;
        }
        let trk_sub = format!("RSA{:04}", tr.track_id);
        let rms_arcsec = (tr.linear_rms_px * ROMAN_NATIVE_PIXSCALE_ARCSEC).max(0.01);
        for pt in &tr.points {
            let obs_time = if pt.start_time.ends_with('Z') {
                pt.start_time.clone()
            } else {
                format!("{}Z", pt.start_time)
            };
            out.push_str(&format!(
                "{}|CCD|289|{}|{:.6}|{:.6}|{:.3}|{:.3}|Gaia3\n",
                trk_sub, obs_time, pt.ra_deg, pt.dec_deg, rms_arcsec, rms_arcsec
            ));
        }
    }
    out
}

/// Scans a chronological stack of full `4088x4088` Roman L2 `.asdf` exposures for real moving
/// Solar System objects (Main-Belt Asteroids, Trojans, KBOs) via full-chip GWCS registration,
/// bounded-RAM pixel-wise median+MAD subtraction, `DATA + DUMO` jump recovery (Xu & Liu 2026),
/// PSF-shape cosmic-ray rejection, and time-distributed constant-velocity linear track linking.
pub fn find_moving_objects(
    sources: &[String],
    cache_dir: &Path,
    min_frames: usize,
    min_speed_px_hr: f64,
    max_speed_px_hr: f64,
) -> io::Result<MovingObjectSearchReport> {
    if sources.len() < 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "At least 4 exposures are required to link moving object tracks",
        ));
    }

    struct FrameMeta {
        obs_id: String,
        local_path: PathBuf,
        mid_time_iso: String,
        time_sec: f64,
    }

    // Load exposure metadata and strictly compute midpoint UTC (fixes ~0.4" start-time astrometric bias
    // and rejects missing timestamps instead of fabricating 30-minute spacing!).
    let mut loaded_meta: Vec<FrameMeta> = Vec::with_capacity(sources.len());
    for src in sources {
        let local = materialize_asdf_cached_with_policy(src, cache_dir, true)?;
        let meta = crate::io::asdf::inspect_asdf(&local)?;
        let (mid_iso, ts) = if let Some(ref mt) = meta.mid_time {
            let t = parse_iso_seconds(mt).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Unparseable mid_time '{mt}' in {}", local.display()),
                )
            })?;
            (mt.clone(), t)
        } else if let (Some(ref st), Some(ref et)) = (&meta.start_time, &meta.end_time) {
            let t_s = parse_iso_seconds(st).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Unparseable start_time '{st}' in {}", local.display()),
                )
            })?;
            let t_e = parse_iso_seconds(et).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Unparseable end_time '{et}' in {}", local.display()),
                )
            })?;
            let mid_sec = 0.5 * (t_s + t_e);
            (format_iso_utc_from_seconds(mid_sec), mid_sec)
        } else if let Some(ref st) = meta.start_time {
            let t = parse_iso_seconds(st).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Unparseable start_time '{st}' in {}", local.display()),
                )
            })?;
            (st.clone(), t)
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Exposure {} is missing valid UTC start_time/mid_time metadata",
                    local.display()
                ),
            ));
        };
        let obs_id = local
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("exp")
            .to_string();
        loaded_meta.push(FrameMeta {
            obs_id,
            local_path: local,
            mid_time_iso: mid_iso,
            time_sec: ts,
        });
    }
    loaded_meta.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));

    let t0 = loaded_meta[0].time_sec;
    let n_fr = loaded_meta.len();
    let first_img = load_science_image(&loaded_meta[0].local_path)?;
    let w = first_img.width;
    let h = first_img.height;
    let ref_wcs = first_img
        .wcs
        .clone()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Reference frame lacks WCS"))?;
    let detector = first_img
        .detector
        .clone()
        .unwrap_or_else(|| "WFI".to_string());
    let filter = first_img
        .filter
        .clone()
        .unwrap_or_else(|| "F146".to_string());

    // Sample 9 anchor sky coordinates on Frame 0 for exact global 2D affine alignment onto Frame 0!
    let anchors_xy: Vec<(f64, f64)> = [0.15, 0.5, 0.85]
        .iter()
        .flat_map(|&fy| {
            [0.15, 0.5, 0.85]
                .iter()
                .map(move |&fx| (fx * (w as f64 - 1.0), fy * (h as f64 - 1.0)))
        })
        .collect();
    let anchors_sky: Vec<(f64, f64)> = anchors_xy
        .iter()
        .map(|&(x, y)| ref_wcs.pixel_to_sky(x, y))
        .collect();

    let clean_and_sub = |data: &[f32], dq: Option<&[u32]>| -> (Vec<f32>, f32) {
        let mut samp = Vec::with_capacity(65536);
        let step = (data.len() / 65536).max(1);
        for idx in (0..data.len()).step_by(step) {
            let bad = dq.is_some_and(|d| (d[idx] & 0x0000_0003) != 0);
            let v = data[idx];
            if !bad && v.is_finite() {
                samp.push(v);
            }
        }
        samp.sort_by(|a, b| a.total_cmp(b));
        let bg = samp.get((samp.len() * 8) / 100).copied().unwrap_or(0.0);
        let mut devs: Vec<f32> = samp
            .iter()
            .take((samp.len() * 40) / 100)
            .map(|&v| (v - bg).abs())
            .collect();
        devs.sort_by(|a, b| a.total_cmp(b));
        let sig = (devs.get(devs.len() / 2).copied().unwrap_or(1.0) * 1.4826).max(1e-3);
        let out: Vec<f32> = data
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let bad = dq.is_some_and(|d| (d[i] & 0x0000_0003) != 0);
                if bad || !v.is_finite() {
                    f32::NAN
                } else {
                    v - bg
                }
            })
            .collect();
        (out, sig)
    };

    type AnchorPair = ((f64, f64), (f64, f64));
    let fit_affine = |pairs: &[AnchorPair]| -> ([f64; 3], [f64; 3]) {
        let mut ata = [[0.0f64; 3]; 3];
        let mut bx = [0.0f64; 3];
        let mut by = [0.0f64; 3];
        for &((rx, ry), (sx, sy)) in pairs {
            let row = [rx, ry, 1.0];
            for r in 0..3 {
                bx[r] += row[r] * sx;
                by[r] += row[r] * sy;
                for c in 0..3 {
                    ata[r][c] += row[r] * row[c];
                }
            }
        }
        let solve3 = |mut a: [[f64; 3]; 3], mut b: [f64; 3]| -> [f64; 3] {
            for col in 0..3 {
                let mut piv = col;
                for r in (col + 1)..3 {
                    if a[r][col].abs() > a[piv][col].abs() {
                        piv = r;
                    }
                }
                a.swap(col, piv);
                b.swap(col, piv);
                let diag = a[col][col];
                if diag.abs() < 1e-18 {
                    continue;
                }
                for r in (col + 1)..3 {
                    let f = a[r][col] / diag;
                    for c in col..3 {
                        a[r][c] -= f * a[col][c];
                    }
                    b[r] -= f * b[col];
                }
            }
            let mut x = [0.0; 3];
            for r in (0..3).rev() {
                let mut s = b[r];
                for c in (r + 1)..3 {
                    s -= a[r][c] * x[c];
                }
                x[r] = if a[r][r].abs() > 1e-18 {
                    s / a[r][r]
                } else {
                    0.0
                };
            }
            x
        };
        (solve3(ata, bx), solve3(ata, by))
    };

    let align_one_frame = |local: &Path, is_frame0: bool| -> io::Result<(Vec<f32>, f32)> {
        let img = load_science_image(local)?;
        // Use DATA + DUMO when present to recover flux clipped by jump detection on fast movers!
        let sci_plane = img.data_plus_dumo();
        let (clean_src, sig) = clean_and_sub(&sci_plane, img.dq.as_deref());
        if is_frame0 {
            return Ok((clean_src, sig));
        }
        let wcs = img
            .wcs
            .clone()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Exposure lacks WCS"))?;
        let mut pairs = Vec::with_capacity(anchors_xy.len());
        for (&rxy, &(ra, dec)) in anchors_xy.iter().zip(anchors_sky.iter()) {
            if let Some(sxy) = wcs.sky_to_pixel(ra, dec, img.width, img.height) {
                pairs.push((rxy, sxy));
            }
        }
        let (ax, ay) = fit_affine(&pairs);
        let mut aligned = vec![f32::NAN; w * h];
        let sw = img.width;
        let sh = img.height;
        for ry in 0..h {
            let fy = ry as f64;
            let base_sx = ax[1] * fy + ax[2];
            let base_sy = ay[1] * fy + ay[2];
            let row_out = ry * w;
            for rx in 0..w {
                let fx = rx as f64;
                let sx = ax[0] * fx + base_sx;
                let sy = ay[0] * fx + base_sy;
                if sx >= 0.0 && sy >= 0.0 && sx < (sw - 1) as f64 && sy < (sh - 1) as f64 {
                    let x0 = sx as usize;
                    let y0 = sy as usize;
                    let tx = (sx - x0 as f64) as f32;
                    let ty = (sy - y0 as f64) as f32;
                    let v00 = clean_src[y0 * sw + x0];
                    let v10 = clean_src[y0 * sw + x0 + 1];
                    let v01 = clean_src[(y0 + 1) * sw + x0];
                    let v11 = clean_src[(y0 + 1) * sw + x0 + 1];
                    if v00.is_finite() && v10.is_finite() && v01.is_finite() && v11.is_finite() {
                        let top = v00 + (v10 - v00) * tx;
                        let bot = v01 + (v11 - v01) * tx;
                        aligned[row_out + rx] = top + (bot - top) * ty;
                    }
                }
            }
        }
        Ok((aligned, sig))
    };

    drop(first_img);

    // Bounded-RAM reference median+MAD: sample at most 25 evenly spaced frames (~1.6 GB max!)
    // instead of holding all 648 aligned 4088x4088 float32 images (~43 GB!) in memory at once!
    const MAX_REF_FRAMES: usize = 25;
    let ref_indices: Vec<usize> = if n_fr <= MAX_REF_FRAMES {
        (0..n_fr).collect()
    } else {
        (0..MAX_REF_FRAMES)
            .map(|k| (k * (n_fr - 1)) / (MAX_REF_FRAMES - 1))
            .collect()
    };
    let keep_aligned_cache = n_fr <= MAX_REF_FRAMES;
    let mut ref_aligned: Vec<(usize, Vec<f32>, f32)> = Vec::with_capacity(ref_indices.len());
    for (k, &fi) in ref_indices.iter().enumerate() {
        eprintln!(
            "[find-moving ref {}/{}] Aligning {} ...",
            k + 1,
            ref_indices.len(),
            loaded_meta[fi].obs_id
        );
        let (aligned, sig) = align_one_frame(&loaded_meta[fi].local_path, fi == 0)?;
        ref_aligned.push((fi, aligned, sig));
    }

    eprintln!(
        "[find-moving] Building {}x{} pixel-wise median & MAD reference ({} ref frames)...",
        w,
        h,
        ref_aligned.len()
    );
    let n_pix = w * h;
    let mut ref_med = vec![f32::NAN; n_pix];
    let mut ref_mad = vec![0.0f32; n_pix];
    let mut vals = Vec::with_capacity(ref_aligned.len());
    let mut devs = Vec::with_capacity(ref_aligned.len());
    for i in 0..n_pix {
        vals.clear();
        for (_, al, _) in &ref_aligned {
            let v = al[i];
            if v.is_finite() {
                vals.push(v);
            }
        }
        if vals.len() >= 4 {
            vals.sort_by(|a, b| a.total_cmp(b));
            let med = vals[vals.len() / 2];
            ref_med[i] = med;
            devs.clear();
            for &v in &vals {
                devs.push((v - med).abs());
            }
            devs.sort_by(|a, b| a.total_cmp(b));
            ref_mad[i] = devs[devs.len() / 2] * 1.4826;
        }
    }

    let mut cached_by_frame: Vec<Option<(Vec<f32>, f32)>> = vec![None; n_fr];
    if keep_aligned_cache {
        for (fi, al, sig) in ref_aligned {
            cached_by_frame[fi] = Some((al, sig));
        }
    } else {
        drop(ref_aligned);
    }

    // Stream through every frame one at a time to extract clean PSF-shaped moving transients
    #[derive(Clone)]
    struct Det {
        x: f64,
        y: f64,
        snr: f64,
        flux: f64,
    }
    let mut dets_by_frame: Vec<Vec<Det>> = Vec::with_capacity(n_fr);
    let mut transients_per_frame = Vec::with_capacity(n_fr);
    for fi in 0..n_fr {
        let (aligned, sky_sigma) = match cached_by_frame[fi].take() {
            Some(pair) => pair,
            None => {
                eprintln!(
                    "[find-moving scan {}/{}] Streaming {} ...",
                    fi + 1,
                    n_fr,
                    loaded_meta[fi].obs_id
                );
                align_one_frame(&loaded_meta[fi].local_path, fi == 0)?
            }
        };
        let mut frame_dets = Vec::new();
        let floor_sig = sky_sigma.max(1e-3);
        let diff_at = |x: usize, y: usize| -> f32 {
            let idx = y * w + x;
            let v = aligned[idx];
            let m = ref_med[idx];
            if v.is_finite() && m.is_finite() {
                v - m
            } else {
                0.0
            }
        };
        for y in 8..(h - 8) {
            let row = y * w;
            for x in 8..(w - 8) {
                let idx = row + x;
                let v = aligned[idx];
                let m = ref_med[idx];
                if !v.is_finite() || !m.is_finite() {
                    continue;
                }
                let d = v - m;
                let local_sig = (floor_sig).max(ref_mad[idx] * 2.2).max(m.abs() * 0.12);
                if d < local_sig * 5.5 {
                    continue;
                }
                let mut is_max = true;
                'nbr: for dy in -2isize..=2 {
                    for dx in -2isize..=2 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        if diff_at((x as isize + dx) as usize, (y as isize + dy) as usize) > d {
                            is_max = false;
                            break 'nbr;
                        }
                    }
                }
                if !is_max {
                    continue;
                }
                let n4 = [
                    diff_at(x - 1, y),
                    diff_at(x + 1, y),
                    diff_at(x, y - 1),
                    diff_at(x, y + 1),
                ];
                let good_n = n4.iter().filter(|&&nv| nv > d * 0.05).count();
                if good_n < 2 {
                    continue;
                }
                let mut flux = 0.0f64;
                let mut cx = 0.0f64;
                let mut cy = 0.0f64;
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        let pv = diff_at((x as isize + dx) as usize, (y as isize + dy) as usize)
                            .max(0.0) as f64;
                        flux += pv;
                        cx += pv * (x as f64 + dx as f64);
                        cy += pv * (y as f64 + dy as f64);
                    }
                }
                if flux <= 0.0 {
                    continue;
                }
                frame_dets.push(Det {
                    x: cx / flux,
                    y: cy / flux,
                    snr: (d / local_sig) as f64,
                    flux,
                });
            }
        }
        frame_dets.sort_by(|a, b| b.snr.total_cmp(&a.snr));
        frame_dets.truncate(2400);
        transients_per_frame.push(frame_dets.len());
        dets_by_frame.push(frame_dets);
    }

    eprintln!(
        "[find-moving] Transients per frame: {:?}",
        transients_per_frame
    );

    // Time-distributed pair-seeded constant-velocity linear track linker across all frames!
    let hrs: Vec<f64> = loaded_meta
        .iter()
        .map(|f| (f.time_sec - t0) / 3600.0)
        .collect();
    struct RawTrack {
        matched: Vec<(usize, usize)>,
        mx: f64,
        my: f64,
        fvx: f64,
        fvy: f64,
        rms: f64,
    }
    let mut raw_tracks: Vec<RawTrack> = Vec::new();
    let seed_pairs = build_moving_seed_pairs(&hrs);

    for &(fa, fb) in &seed_pairs {
        if fb >= n_fr {
            continue;
        }
        let dt = hrs[fb] - hrs[fa];
        if dt < 0.05 {
            continue;
        }
        let min_dist = min_speed_px_hr * dt;
        let max_dist = max_speed_px_hr * dt;
        for (ia, da) in dets_by_frame[fa].iter().enumerate() {
            for (ib, db) in dets_by_frame[fb].iter().enumerate() {
                let dx = db.x - da.x;
                let dy = db.y - da.y;
                let dist = dx.hypot(dy);
                if dist < min_dist || dist > max_dist {
                    continue;
                }
                let vx = dx / dt;
                let vy = dy / dt;
                // Collect nearest matching detection in every frame within 2.8 px
                let mut matched: Vec<(usize, usize)> = Vec::with_capacity(n_fr);
                for fc in 0..n_fr {
                    if fc == fa {
                        matched.push((fa, ia));
                        continue;
                    }
                    if fc == fb {
                        matched.push((fb, ib));
                        continue;
                    }
                    let px = da.x + vx * (hrs[fc] - hrs[fa]);
                    let py = da.y + vy * (hrs[fc] - hrs[fa]);
                    if px < 4.0 || py < 4.0 || px > (w - 4) as f64 || py > (h - 4) as f64 {
                        continue;
                    }
                    let mut best_j = None;
                    let mut best_r2 = 2.8 * 2.8;
                    for (jc, dc) in dets_by_frame[fc].iter().enumerate() {
                        let r2 = (dc.x - px).powi(2) + (dc.y - py).powi(2);
                        if r2 < best_r2 {
                            best_r2 = r2;
                            best_j = Some(jc);
                        }
                    }
                    if let Some(jc) = best_j {
                        matched.push((fc, jc));
                    }
                }
                if matched.len() < min_frames {
                    continue;
                }
                // Linear OLS refit on matched detections
                let n = matched.len() as f64;
                let mt = matched.iter().map(|&(fc, _)| hrs[fc]).sum::<f64>() / n;
                let mx = matched
                    .iter()
                    .map(|&(fc, jc)| dets_by_frame[fc][jc].x)
                    .sum::<f64>()
                    / n;
                let my = matched
                    .iter()
                    .map(|&(fc, jc)| dets_by_frame[fc][jc].y)
                    .sum::<f64>()
                    / n;
                let mut stt = 0.0;
                let mut stx = 0.0;
                let mut sty = 0.0;
                for &(fc, jc) in &matched {
                    let dtc = hrs[fc] - mt;
                    stt += dtc * dtc;
                    stx += dtc * (dets_by_frame[fc][jc].x - mx);
                    sty += dtc * (dets_by_frame[fc][jc].y - my);
                }
                if stt < 1e-6 {
                    continue;
                }
                let fvx = stx / stt;
                let fvy = sty / stt;
                let spd = fvx.hypot(fvy);
                if spd < min_speed_px_hr || spd > max_speed_px_hr {
                    continue;
                }
                let rms = (matched
                    .iter()
                    .map(|&(fc, jc)| {
                        let dtc = hrs[fc] - mt;
                        let ex = dets_by_frame[fc][jc].x - (mx + fvx * dtc);
                        let ey = dets_by_frame[fc][jc].y - (my + fvy * dtc);
                        ex * ex + ey * ey
                    })
                    .sum::<f64>()
                    / n)
                    .sqrt();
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

    // Deduplicate overlapping tracks, keeping the best (most frames, lowest RMS)
    raw_tracks.sort_by(|a, b| {
        b.matched
            .len()
            .cmp(&a.matched.len())
            .then_with(|| a.rms.total_cmp(&b.rms))
    });
    let mut used = std::collections::HashSet::<(usize, usize)>::new();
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
            let d = &dets_by_frame[fc][jc];
            let (ra, dec) = ref_wcs.pixel_to_sky(d.x, d.y);
            snrs.push(d.snr);
            pts.push(MovingTrackPoint {
                frame_index: fc,
                obs_id: loaded_meta[fc].obs_id.clone(),
                start_time: loaded_meta[fc].mid_time_iso.clone(),
                hours: (hrs[fc] * 10000.0).round() / 10000.0,
                x: (d.x * 100.0).round() / 100.0,
                y: (d.y * 100.0).round() / 100.0,
                ra_deg: (ra * 1e6).round() / 1e6,
                dec_deg: (dec * 1e6).round() / 1e6,
                peak_snr: (d.snr * 10.0).round() / 10.0,
                flux: (d.flux * 10.0).round() / 10.0,
            });
        }
        pts.sort_by_key(|p| p.frame_index);
        snrs.sort_by(|a, b| a.total_cmp(b));
        let med_snr = snrs[snrs.len() / 2];
        let disp_px = (pts.last().unwrap().x - pts[0].x).hypot(pts.last().unwrap().y - pts[0].y);
        if disp_px < 4.0 {
            continue;
        }
        for &k in &matched {
            used.insert(k);
        }
        let spd = fvx.hypot(fvy);
        let (mid_ra, mid_dec) = ref_wcs.pixel_to_sky(mx, my);
        let conf_dec =
            crate::confidence::evaluate_mover_confidence(pts.len(), true, rms, disp_px, med_snr, 0);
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
            mid_ra_deg: (mid_ra * 1e6).round() / 1e6,
            mid_dec_deg: (mid_dec * 1e6).round() / 1e6,
            has_wcs: Some(true),
            clean_stamp_count: None,
            confidence: Some(conf_dec.confidence_label().to_string()),
            confidence_reasons: conf_dec.reason_strings(),
            confidence_policy_version: Some(conf_dec.policy_version),
            morphology: None,
            orbit_readiness: None,
            tangent_rms_arcsec: None,
            tangent_speed_arcsec_hr: None,
            points: pts,
        });
    }

    Ok(MovingObjectSearchReport {
        detector,
        filter,
        frames_scanned: n_fr,
        baseline_hours: (hrs.last().copied().unwrap_or(0.0) * 1000.0).round() / 1000.0,
        transients_per_frame,
        tracks,
    })
}
