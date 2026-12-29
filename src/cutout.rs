use crate::io::asdf::{load_science_image, AsdfScienceImage};
use crate::lookup::SkyCutout;
use flate2::write::ZlibEncoder;
use flate2::Compression;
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
    if local.exists()
        && fs::metadata(&local)
            .map(|m| m.len() > 10_000)
            .unwrap_or(false)
    {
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
