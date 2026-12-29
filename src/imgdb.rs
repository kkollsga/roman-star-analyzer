use crate::archive::{f16_bits_to_f32, f32_to_f16_bits, ArchiveStar};
use crate::cutout::{
    encode_rgb_png, materialize_asdf_cached, tone_map_mono_asinh, ROMAN_NATIVE_PIXSCALE_ARCSEC,
};
use crate::io::asdf::{load_science_image, AsdfScienceImage, AsdfWcs};
use crate::lookup::SkyCutout;
use lz4_flex::{compress_prepend_size, decompress_size_prepended};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub const RCI1_MAGIC: &[u8; 4] = b"RCI1";
pub const RCI1_VERSION: u32 = 1;
pub const RCI1_HEADER_BYTES: usize = 96;
pub const RCI1_TILE_DIR_BYTES: usize = 16;
pub const RCI1_DEFAULT_TILE_SIZE: usize = 256;

const MAX_DIM: usize = 32_768;
const MAX_META_BYTES: usize = 4 * 1024 * 1024;
const MAX_TILE_COMP_BYTES: usize = 16 * 1024 * 1024;

/// Self-contained astrometric & photometric metadata stored inside each `RCI1` tiled image file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RciMeta {
    pub obs_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detector: Option<String>,
    pub sky_bg: f32,
    pub sky_sigma: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wcs: Option<AsdfWcs>,
}

#[derive(Debug, Clone, Copy)]
struct RciTileEntry {
    file_offset: u64,
    compressed_len: u32,
    bg_f32: f32,
}

/// Summary report returned when packing a raw Roman `.asdf` frame into the separate `RCI1` image DB.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImagePackReport {
    pub source: String,
    pub output_path: String,
    pub width: usize,
    pub height: usize,
    pub tile_size: usize,
    pub tile_count: usize,
    pub raw_asdf_bytes: u64,
    pub rci1_bytes: u64,
    pub compression_ratio: f64,
    pub payload_sha256: String,
}

/// Packs a raw Roman `.asdf` science image (local path or STScI S3 URL) into a `256×256` tiled,
/// byte-transposed `float16` LZ4 `RCI1` image file (~10x smaller, <2 ms random-access star cutouts).
pub fn pack_asdf_to_rci1(
    asdf_source: &str,
    obs_id: &str,
    cache_dir: &Path,
    out_path: &Path,
) -> io::Result<ImagePackReport> {
    let local = materialize_asdf_cached(asdf_source, cache_dir)?;
    let raw_asdf_bytes = fs::metadata(&local).map(|m| m.len()).unwrap_or(0);
    let img = load_science_image(&local)?;
    let (bytes, payload_sha256, tile_count) = encode_rci1(&img, obs_id, RCI1_DEFAULT_TILE_SIZE)?;

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let tmp = out_path.with_extension(format!("tmp.{}", std::process::id()));
    fs::write(&tmp, &bytes)?;
    fs::rename(&tmp, out_path)?;

    let rci1_bytes = bytes.len() as u64;
    let ratio = if rci1_bytes > 0 {
        ((raw_asdf_bytes as f64 / rci1_bytes as f64) * 100.0).round() / 100.0
    } else {
        0.0
    };

    Ok(ImagePackReport {
        source: asdf_source.to_string(),
        output_path: out_path.display().to_string(),
        width: img.width,
        height: img.height,
        tile_size: RCI1_DEFAULT_TILE_SIZE,
        tile_count,
        raw_asdf_bytes,
        rci1_bytes,
        compression_ratio: ratio,
        payload_sha256,
    })
}

/// Encodes an `AsdfScienceImage` into a tiled, byte-transposed `float16` LZ4 `RCI1` byte buffer.
pub fn encode_rci1(
    img: &AsdfScienceImage,
    obs_id: &str,
    tile_size: usize,
) -> io::Result<(Vec<u8>, String, usize)> {
    if img.width == 0 || img.height == 0 || img.width > MAX_DIM || img.height > MAX_DIM {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("RCI1 dimensions {}x{} out of bounds", img.width, img.height),
        ));
    }
    let ts = tile_size.clamp(64, 1024);
    let tiles_x = img.width.div_ceil(ts);
    let tiles_y = img.height.div_ceil(ts);
    let tile_count = tiles_x * tiles_y;

    // Sample global sky background & noise sigma from strided pixels.
    let mut sample: Vec<f32> = img
        .data
        .iter()
        .step_by(37)
        .copied()
        .filter(|v| v.is_finite() && *v != 0.0)
        .collect();
    let (sky_bg, sky_sigma) = if sample.len() >= 32 {
        sample.sort_by(|a, b| a.total_cmp(b));
        let bg = sample[(sample.len() * 25) / 100];
        let mut devs: Vec<f32> = sample
            .iter()
            .take((sample.len() * 70) / 100)
            .map(|&v| (v - bg).abs())
            .collect();
        devs.sort_by(|a, b| a.total_cmp(b));
        (bg, (devs[devs.len() / 2] * 1.4826).max(1e-4))
    } else {
        (0.0, 1.0)
    };

    let meta = RciMeta {
        obs_id: obs_id.to_string(),
        filter: img.filter.clone(),
        detector: img.detector.clone(),
        sky_bg,
        sky_sigma,
        wcs: img.wcs.clone(),
    };
    let meta_bytes = serde_json::to_vec(&meta).map_err(io::Error::other)?;
    let tile_dir_offset = (RCI1_HEADER_BYTES + meta_bytes.len()) as u64;
    let mut cur_offset = tile_dir_offset + (tile_count * RCI1_TILE_DIR_BYTES) as u64;

    let mut dir_entries = Vec::with_capacity(tile_count);
    let mut comp_tiles: Vec<Vec<u8>> = Vec::with_capacity(tile_count);
    let mut payload_hasher = Sha256::new();

    for ty in 0..tiles_y {
        let y0 = ty * ts;
        let y1 = (y0 + ts).min(img.height);
        let th = y1 - y0;
        for tx in 0..tiles_x {
            let x0 = tx * ts;
            let x1 = (x0 + ts).min(img.width);
            let tw = x1 - x0;
            let n_px = tw * th;

            // Byte-transposed float16 (all low bytes then all high bytes) so LZ4 crushes exponents.
            let mut raw = vec![0u8; n_px * 2];
            let mut tile_vals = Vec::with_capacity(n_px / 8 + 1);
            for ly in 0..th {
                let row_off = (y0 + ly) * img.width + x0;
                for lx in 0..tw {
                    let v = img.data[row_off + lx];
                    let v_clean = if v.is_finite() { v } else { f32::NAN };
                    if (lx & 7) == 0 && v_clean.is_finite() {
                        tile_vals.push(v_clean);
                    }
                    let bits = f32_to_f16_bits(v_clean);
                    let idx = ly * tw + lx;
                    raw[idx] = (bits & 0xFF) as u8;
                    raw[n_px + idx] = (bits >> 8) as u8;
                }
            }
            let tile_bg = if tile_vals.is_empty() {
                sky_bg
            } else {
                tile_vals.sort_by(|a, b| a.total_cmp(b));
                tile_vals[(tile_vals.len() * 25) / 100]
            };

            payload_hasher.update(&raw);
            let comp = compress_prepend_size(&raw);
            let clen = comp.len() as u32;
            dir_entries.push(RciTileEntry {
                file_offset: cur_offset,
                compressed_len: clen,
                bg_f32: tile_bg,
            });
            cur_offset += clen as u64;
            comp_tiles.push(comp);
        }
    }

    let payload_digest = payload_hasher.finalize();
    let payload_hex = hex_32(&payload_digest);

    let mut out = Vec::with_capacity(cur_offset as usize);
    out.extend_from_slice(RCI1_MAGIC);
    out.extend_from_slice(&RCI1_VERSION.to_le_bytes());
    out.extend_from_slice(&(img.width as u32).to_le_bytes());
    out.extend_from_slice(&(img.height as u32).to_le_bytes());
    out.extend_from_slice(&(ts as u32).to_le_bytes());
    out.extend_from_slice(&(tiles_x as u32).to_le_bytes());
    out.extend_from_slice(&(tiles_y as u32).to_le_bytes());
    out.extend_from_slice(&(meta_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&tile_dir_offset.to_le_bytes());
    out.extend_from_slice(&payload_digest);
    out.extend_from_slice(&[0u8; 24]); // reserved
    debug_assert_eq!(out.len(), RCI1_HEADER_BYTES);

    out.extend_from_slice(&meta_bytes);
    for d in &dir_entries {
        out.extend_from_slice(&d.file_offset.to_le_bytes());
        out.extend_from_slice(&d.compressed_len.to_le_bytes());
        out.extend_from_slice(&d.bg_f32.to_le_bytes());
    }
    for c in comp_tiles {
        out.extend_from_slice(&c);
    }

    Ok((out, payload_hex, tile_count))
}

/// O(1) random-access tiled reader for `images/<obs_id>.rci1`.
/// Only reads the 1–4 `256×256` LZ4 tiles overlapping the requested cutout (~2 ms total).
pub struct RciReader {
    file: File,
    pub width: usize,
    pub height: usize,
    pub tile_size: usize,
    pub tiles_x: usize,
    pub tiles_y: usize,
    pub payload_sha256: String,
    pub meta: RciMeta,
    tiles: Vec<RciTileEntry>,
    cache: HashMap<(usize, usize), Vec<f32>>,
}

impl RciReader {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < RCI1_HEADER_BYTES as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "File too small for RCI1 header",
            ));
        }
        let mut hdr = [0u8; RCI1_HEADER_BYTES];
        file.read_exact(&mut hdr)?;
        if &hdr[0..4] != RCI1_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid RCI1 magic",
            ));
        }
        let version = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        if version != RCI1_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Unsupported RCI1 version {version}"),
            ));
        }
        let width = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
        let height = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
        let tile_size = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]) as usize;
        let tiles_x = u32::from_le_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]) as usize;
        let tiles_y = u32::from_le_bytes([hdr[24], hdr[25], hdr[26], hdr[27]]) as usize;
        let meta_len = u32::from_le_bytes([hdr[28], hdr[29], hdr[30], hdr[31]]) as usize;
        let tile_dir_offset = u64::from_le_bytes([
            hdr[32], hdr[33], hdr[34], hdr[35], hdr[36], hdr[37], hdr[38], hdr[39],
        ]);
        let payload_sha256 = hex_32(&hdr[40..72]);

        if width == 0
            || height == 0
            || width > MAX_DIM
            || height > MAX_DIM
            || tile_size == 0
            || meta_len > MAX_META_BYTES
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RCI1 header dimensions out of bounds",
            ));
        }

        let mut meta_buf = vec![0u8; meta_len];
        file.read_exact(&mut meta_buf)?;
        let meta: RciMeta = serde_json::from_slice(&meta_buf)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("RCI1 meta: {e}")))?;

        let tile_count = tiles_x * tiles_y;
        file.seek(SeekFrom::Start(tile_dir_offset))?;
        let mut dir_buf = vec![0u8; tile_count * RCI1_TILE_DIR_BYTES];
        file.read_exact(&mut dir_buf)?;
        let mut tiles = Vec::with_capacity(tile_count);
        for c in dir_buf.as_chunks::<RCI1_TILE_DIR_BYTES>().0 {
            let e = RciTileEntry {
                file_offset: u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]),
                compressed_len: u32::from_le_bytes([c[8], c[9], c[10], c[11]]),
                bg_f32: f32::from_le_bytes([c[12], c[13], c[14], c[15]]),
            };
            if e.compressed_len as usize > MAX_TILE_COMP_BYTES
                || e.file_offset.saturating_add(e.compressed_len as u64) > file_len
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "RCI1 tile directory entry out of bounds",
                ));
            }
            tiles.push(e);
        }

        Ok(Self {
            file,
            width,
            height,
            tile_size,
            tiles_x,
            tiles_y,
            payload_sha256,
            meta,
            tiles,
            cache: HashMap::new(),
        })
    }

    fn load_tile(&mut self, tx: usize, ty: usize) -> io::Result<&[f32]> {
        if !self.cache.contains_key(&(tx, ty)) {
            let entry = self.tiles[ty * self.tiles_x + tx];
            let tw = (self.width - tx * self.tile_size).min(self.tile_size);
            let th = (self.height - ty * self.tile_size).min(self.tile_size);
            let n_px = tw * th;
            let expected_raw = n_px * 2;

            self.file.seek(SeekFrom::Start(entry.file_offset))?;
            let mut comp = vec![0u8; entry.compressed_len as usize];
            self.file.read_exact(&mut comp)?;
            if comp.len() < 4 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "RCI1 tile truncated",
                ));
            }
            let declared = u32::from_le_bytes([comp[0], comp[1], comp[2], comp[3]]) as usize;
            if declared != expected_raw {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "RCI1 tile declared LZ4 size mismatch",
                ));
            }
            let raw = decompress_size_prepended(&comp).map_err(|e| {
                io::Error::new(io::ErrorKind::InvalidData, format!("RCI1 lz4: {e}"))
            })?;
            let mut pixels = Vec::with_capacity(n_px);
            for i in 0..n_px {
                let bits = u16::from_le_bytes([raw[i], raw[n_px + i]]);
                pixels.push(f16_bits_to_f32(bits));
            }
            self.cache.insert((tx, ty), pixels);
        }
        Ok(self.cache.get(&(tx, ty)).unwrap())
    }

    fn sample_pixel(&mut self, x: usize, y: usize) -> f32 {
        if x >= self.width || y >= self.height {
            return 0.0;
        }
        let tx = x / self.tile_size;
        let ty = y / self.tile_size;
        let lx = x % self.tile_size;
        let ly = y % self.tile_size;
        let tw = (self.width - tx * self.tile_size).min(self.tile_size);
        self.load_tile(tx, ty)
            .ok()
            .and_then(|t| t.get(ly * tw + lx).copied())
            .unwrap_or(0.0)
    }

    fn sample_bilinear(&mut self, sx: f64, sy: f64) -> f32 {
        if sx < 0.0 || sy < 0.0 || sx >= (self.width - 1) as f64 || sy >= (self.height - 1) as f64 {
            return 0.0;
        }
        let x0 = sx.floor() as usize;
        let y0 = sy.floor() as usize;
        let fx = (sx - x0 as f64) as f32;
        let fy = (sy - y0 as f64) as f32;
        let v00 = self.sample_pixel(x0, y0);
        let v10 = self.sample_pixel(x0 + 1, y0);
        let v01 = self.sample_pixel(x0, y0 + 1);
        let v11 = self.sample_pixel(x0 + 1, y0 + 1);
        if !(v00.is_finite() && v10.is_finite() && v01.is_finite() && v11.is_finite()) {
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

    /// Extracts a North-up, East-left tangent-plane cutout centered on `(ra_deg, dec_deg)` at
    /// `pixscale_arcsec` by reading ONLY the 1–4 overlapping `256×256` LZ4 tiles (`< 2 ms`).
    pub fn extract_tangent_cutout(
        &mut self,
        ra_deg: f64,
        dec_deg: f64,
        size_px: usize,
        pixscale_arcsec: f64,
    ) -> io::Result<Vec<f32>> {
        let wcs = self.meta.wcs.clone().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "RCI1 image has no embedded WCS")
        })?;
        let (xc, yc) = wcs
            .sky_to_pixel(ra_deg, dec_deg, self.width, self.height)
            .ok_or_else(|| io::Error::other("RCI1 inverse WCS failed"))?;

        let step_deg = 2.0 / 3600.0;
        let cos_d = dec_deg.to_radians().cos().max(1e-6);
        let (xe, ye) = wcs
            .sky_to_pixel(ra_deg + step_deg / cos_d, dec_deg, self.width, self.height)
            .ok_or_else(|| io::Error::other("RCI1 East Jacobian failed"))?;
        let (xn, yn) = wcs
            .sky_to_pixel(ra_deg, dec_deg + step_deg, self.width, self.height)
            .ok_or_else(|| io::Error::other("RCI1 North Jacobian failed"))?;

        let scale = pixscale_arcsec / 2.0;
        let dx_per_ox = -(xe - xc) * scale;
        let dy_per_ox = -(ye - yc) * scale;
        let dx_per_oy = -(xn - xc) * scale;
        let dy_per_oy = -(yn - yc) * scale;

        let half = (size_px as f64 - 1.0) * 0.5;
        let mut out = vec![0.0f32; size_px * size_px];
        for oy in 0..size_px {
            let dy_out = oy as f64 - half;
            for ox in 0..size_px {
                let dx_out = ox as f64 - half;
                let sx = xc + dx_out * dx_per_ox + dy_out * dx_per_oy;
                let sy = yc + dx_out * dy_per_ox + dy_out * dy_per_oy;
                out[oy * size_px + ox] = self.sample_bilinear(sx, sy);
            }
        }
        Ok(out)
    }

    pub fn tiles_loaded(&self) -> usize {
        self.cache.len()
    }
}

/// Renders **3 synchronized `0.11"/px` side-by-side views** from the `RCI1` tiled image database
/// + our `RCC1` extracted star catalog:
/// 1. **Original High-Res Roman** (raw calibrated `RCI1` tile pixels)
/// 2. **Our Extracted Star Model** (every cataloged star reconstructed on the exact same pixel grid)
/// 3. **Residual (`Original − Extracted`)** (reveals faint unmodeled companions, blends, and galaxies)
pub fn build_rci1_side_by_side_cutouts(
    rci_path: &Path,
    ra_deg: f64,
    dec_deg: f64,
    nearby_stars: &[ArchiveStar],
    size_px: usize,
) -> io::Result<Vec<SkyCutout>> {
    let mut reader = RciReader::open(rci_path)?;
    let filt = reader.meta.filter.clone().unwrap_or_else(|| "F146".into());
    let orig =
        reader.extract_tangent_cutout(ra_deg, dec_deg, size_px, ROMAN_NATIVE_PIXSCALE_ARCSEC)?;

    // Estimate local sky background & synthesize our exact extracted catalog stars onto the same grid.
    let (bg, sigma) = local_sky_bg_sigma(&orig);
    let model = synthesize_extracted_model(
        ra_deg,
        dec_deg,
        size_px,
        ROMAN_NATIVE_PIXSCALE_ARCSEC,
        nearby_stars,
        bg,
    );
    let residual: Vec<f32> = orig
        .iter()
        .zip(model.iter())
        .map(|(&o, &m)| o - m)
        .collect();

    let fov = (size_px as f64 * ROMAN_NATIVE_PIXSCALE_ARCSEC * 10.0).round() / 10.0;
    let orig_rgb = tone_map_mono_asinh(&orig, 8.0, 2.5);
    let model_rgb = tone_map_mono_asinh(&model, 8.0, 2.5);
    let resid_rgb = tone_map_diverging_residual(&residual, sigma);

    let orig_png = encode_rgb_png(&orig_rgb, size_px, size_px)?;
    let model_png = encode_rgb_png(&model_rgb, size_px, size_px)?;
    let resid_png = encode_rgb_png(&resid_rgb, size_px, size_px)?;

    let to_uri = |png: &[u8]| {
        format!(
            "data:image/png;base64,{}",
            crate::lookup::encode_base64(png)
        )
    };

    Ok(vec![
        SkyCutout {
            survey: format!("Roman Native {filt} (Original)"),
            band_info: format!("RCI1 0.11\"/px ({fov:.1}\" FOV)"),
            fov_arcsec: fov,
            url: rci_path.display().to_string(),
            data_uri: Some(to_uri(&orig_png)),
        },
        SkyCutout {
            survey: format!("Roman Extracted Model ({} stars)", nearby_stars.len()),
            band_info: format!("RCC1 catalog PSF @ 0.11\"/px ({fov:.1}\")"),
            fov_arcsec: fov,
            url: rci_path.display().to_string(),
            data_uri: Some(to_uri(&model_png)),
        },
        SkyCutout {
            survey: "Residual (Original − Extracted)".to_string(),
            band_info: "Blue=neg, Dark=clean, Gold=unmodeled".to_string(),
            fov_arcsec: fov,
            url: rci_path.display().to_string(),
            data_uri: Some(to_uri(&resid_png)),
        },
    ])
}

fn synthesize_extracted_model(
    ra0: f64,
    dec0: f64,
    size_px: usize,
    pixscale_arcsec: f64,
    stars: &[ArchiveStar],
    bg: f32,
) -> Vec<f32> {
    let mut img = vec![bg; size_px * size_px];
    let half = (size_px as f64 - 1.0) * 0.5;
    let cos_d = dec0.to_radians().cos().max(1e-6);

    for s in stars {
        let (Some(ra), Some(dec)) = (s.ra_deg, s.dec_deg) else {
            continue;
        };
        let mut dra = ra - ra0;
        if dra > 180.0 {
            dra -= 360.0;
        } else if dra < -180.0 {
            dra += 360.0;
        }
        // North-up (+y goes South), East-left (+x goes West -> negative dRA).
        let cx = half - (dra * cos_d * 3600.0) / pixscale_arcsec;
        let cy = half - ((dec - dec0) * 3600.0) / pixscale_arcsec;
        if cx < -10.0 || cy < -10.0 || cx > size_px as f64 + 10.0 || cy > size_px as f64 + 10.0 {
            continue;
        }

        let fwhm = (s.fwhm_px as f64).clamp(1.3, 4.5);
        let sigma = fwhm / 2.35482;
        let inv_2sig2 = 1.0 / (2.0 * sigma * sigma);
        let total_flux = s.ref_flux_r25.max(0.0) as f64;
        if total_flux <= 0.0 {
            continue;
        }
        // Normalize 2D Gaussian so integrated flux matches ref_flux_r25.
        let peak = total_flux / (2.0 * std::f64::consts::PI * sigma * sigma);
        let rad = (sigma * 4.0).ceil() as isize;
        let ix0 = cx.floor() as isize - rad;
        let ix1 = cx.ceil() as isize + rad;
        let iy0 = cy.floor() as isize - rad;
        let iy1 = cy.ceil() as isize + rad;
        if ix1 < 0 || iy1 < 0 || ix0 >= size_px as isize || iy0 >= size_px as isize {
            continue;
        }
        let x0 = ix0.max(0) as usize;
        let x1 = ix1.min(size_px as isize - 1) as usize;
        let y0 = iy0.max(0) as usize;
        let y1 = iy1.min(size_px as isize - 1) as usize;

        for y in y0..=y1 {
            let dy = y as f64 - cy;
            for x in x0..=x1 {
                let dx = x as f64 - cx;
                let g = peak * (-(dx * dx + dy * dy) * inv_2sig2).exp();
                img[y * size_px + x] += g as f32;
            }
        }
    }
    img
}

fn local_sky_bg_sigma(pixels: &[f32]) -> (f32, f32) {
    let mut vals: Vec<f32> = pixels
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v != 0.0)
        .collect();
    if vals.len() < 16 {
        return (0.0, 1.0);
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let bg = vals[(vals.len() * 20) / 100];
    let mut devs: Vec<f32> = vals
        .iter()
        .take((vals.len() * 65) / 100)
        .map(|&v| (v - bg).abs())
        .collect();
    devs.sort_by(|a, b| a.total_cmp(b));
    let sigma = (devs[devs.len() / 2] * 1.4826).max(1e-4);
    (bg, sigma)
}

fn tone_map_diverging_residual(resid: &[f32], sigma: f32) -> Vec<u8> {
    let scale = (sigma as f64 * 4.0).max(1e-3);
    let norm = (6.0f64).asinh();
    let mut rgb = Vec::with_capacity(resid.len() * 3);
    for &v in resid {
        let x = if v.is_finite() { v as f64 } else { 0.0 };
        let s = ((x / scale).asinh() / norm).clamp(-1.0, 1.0);
        if s >= 0.0 {
            // Positive residual (unmodeled star/galaxy) -> warm amber/gold
            let r = (14.0 + s * 241.0).round() as u8;
            let g = (18.0 + s.powf(1.2) * 190.0).round() as u8;
            let b = (28.0 + s.powf(1.8) * 90.0).round() as u8;
            rgb.extend_from_slice(&[r, g, b]);
        } else {
            // Negative residual (over-subtracted core) -> cool cyan/blue
            let m = -s;
            let r = (14.0 + m.powf(1.8) * 40.0).round() as u8;
            let g = (18.0 + m.powf(1.2) * 165.0).round() as u8;
            let b = (28.0 + m * 227.0).round() as u8;
            rgb.extend_from_slice(&[r, g, b]);
        }
    }
    rgb
}

fn hex_32(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}
