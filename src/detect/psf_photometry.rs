use crate::io::asdf::AsdfWcs;
use crate::stats::{CompletenessBin, LinearStar, MagBin};

pub const PSF_HALF: usize = 5;
pub const PSF_SIZE: usize = PSF_HALF * 2 + 1; // 11x11 stamp

/// Configuration for linear float32 PSF-photometry & iterative deblending.
#[derive(Debug, Clone, Copy)]
pub struct LinearDetectConfig {
    pub k_sigma: f32,
    pub deblend_passes: usize,
    pub max_abs_roundness: f32,
    pub min_sharpness: f32,
    pub max_sharpness: f32,
}

impl Default for LinearDetectConfig {
    fn default() -> Self {
        Self {
            k_sigma: 5.0,
            deblend_passes: 2,
            max_abs_roundness: 0.72,
            min_sharpness: 0.85,
            max_sharpness: 6.5,
        }
    }
}

/// Output of `detect_and_measure_linear`.
pub struct LinearDetectionOutput {
    pub stars: Vec<LinearStar>,
    pub valid_pixels: usize,
    pub psf_stars_used: usize,
    pub psf_fwhm_px: f32,
    pub psf_stamp: [f32; PSF_SIZE * PSF_SIZE],
    pub luminosity_function: Vec<MagBin>,
}

/// Full scientific star detection, empirical PSF modeling, iterative PSF-subtraction
/// deblending, DAOFIND morphology, WCS sky astrometry, and calibrated AB magnitudes.
pub fn detect_and_measure_linear(
    data: &[f32],
    err: Option<&[f32]>,
    weight: Option<&[f32]>,
    wcs: Option<&AsdfWcs>,
    w: usize,
    h: usize,
    cfg: LinearDetectConfig,
) -> LinearDetectionOutput {
    let default_psf = gaussian_psf(1.15);
    if w < 15 || h < 15 || data.len() < w * h {
        return LinearDetectionOutput {
            stars: Vec::new(),
            valid_pixels: 0,
            psf_stars_used: 0,
            psf_fwhm_px: 2.7,
            psf_stamp: default_psf,
            luminosity_function: Vec::new(),
        };
    }

    let n = w * h;
    let mut clean = vec![0.0f32; n];
    let mut valid = vec![0u8; n];
    let mut valid_pixels = 0usize;

    for i in 0..n {
        let v = data[i];
        let w_ok = weight.is_none_or(|wt| wt[i].is_finite() && wt[i] > 0.0);
        if v.is_finite() && w_ok {
            clean[i] = v;
            valid[i] = 1;
            valid_pixels += 1;
        }
    }
    if valid_pixels < 64 {
        return LinearDetectionOutput {
            stars: Vec::new(),
            valid_pixels,
            psf_stars_used: 0,
            psf_fwhm_px: 2.7,
            psf_stamp: default_psf,
            luminosity_function: Vec::new(),
        };
    }

    // Step 1: 64x64 cell sky background & negative-half RMS noise floor.
    let grid_cols = w.div_ceil(64);
    let grid_rows = h.div_ceil(64);
    let (cell_bg, cell_rms) = estimate_background_grid(&clean, &valid, w, h, grid_cols, grid_rows);

    // Step 2: Build initial sky-subtracted residual image.
    let mut residual = vec![0.0f32; n];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let idx = row + x;
            if valid[idx] != 0 {
                let bg = sample_bilinear_grid(&cell_bg, grid_cols, grid_rows, x, y);
                residual[idx] = clean[idx] - bg;
            }
        }
    }

    // Step 3: Pass 1 detection on matched-filter smoothed residual with per-pixel `err`.
    let pass1_raw = find_peaks_on_residual(
        &residual, &valid, err, &cell_rms, w, h, grid_cols, grid_rows, cfg, None,
    );

    // Step 4: Build empirical 11x11 Roman PSF from clean, isolated, high-SNR Pass-1 stars.
    let (psf_stamp, psf_stars_used) =
        build_empirical_psf(&residual, &valid, &pass1_raw, w, h).unwrap_or((default_psf, 0));
    let psf_fwhm_px = estimate_stamp_fwhm(&psf_stamp);

    // Pixel solid angle (sr) for MJy/sr -> Jy -> AB magnitude conversion.
    let pixel_sr = wcs
        .map(|wc| wc.pixel_area_sr())
        .unwrap_or_else(|| (0.055f64 / 3600.0).to_radians().powi(2));

    // Step 5: Measure Pass-1 stars (sub-pixel centroid, PSF fit, aperture flux, morphology)
    // and subtract fitted PSF models from `residual` to uncover blended neighbors.
    let mut stars: Vec<LinearStar> = Vec::with_capacity(pass1_raw.len() * 3 / 2);
    let mut claimed_grid: Vec<Vec<(f64, f64)>> = vec![Vec::new(); w.div_ceil(8) * h.div_ceil(8)];
    let cg_cols = w.div_ceil(8);

    // Sort descending by peak flux so bright stars are fitted & subtracted before fainter wings.
    let mut pass1_sorted = pass1_raw;
    pass1_sorted.sort_unstable_by(|a, b| b.peak_val.total_cmp(&a.peak_val));

    let do_subtract = cfg.deblend_passes >= 2;
    let halo_grid_cols = w.div_ceil(16);
    let halo_grid_rows = h.div_ceil(16);
    let mut bright_halos: Vec<Vec<(f64, f64, f32)>> =
        vec![Vec::new(); halo_grid_cols * halo_grid_rows];

    for cand in &pass1_sorted {
        let star = measure_star(
            &clean, &residual, &valid, err, &cell_bg, &cell_rms, wcs, pixel_sr, &psf_stamp, w, h,
            grid_cols, grid_rows, cand, 1, false,
        );
        if do_subtract && star.psf_flux > 0.0 {
            subtract_psf_bilinear(
                &mut residual,
                &valid,
                &psf_stamp,
                w,
                h,
                star.x,
                star.y,
                star.psf_flux,
            );
            // Record bright Pass-1 stars (SNR >= 60) so Pass-2 suppresses saturated/diffraction halo ringing.
            if star.snr >= 60.0 && cand.peak_val > 0.0 {
                let hx = (star.x as usize / 16).min(halo_grid_cols - 1);
                let hy = (star.y as usize / 16).min(halo_grid_rows - 1);
                bright_halos[hy * halo_grid_cols + hx].push((star.x, star.y, cand.peak_val));
            }
        }
        let gx = (star.x as usize / 8).min(cg_cols - 1);
        let gy = (star.y as usize / 8).min(h.div_ceil(8) - 1);
        claimed_grid[gy * cg_cols + gx].push((star.x, star.y));
        stars.push(star);
    }

    // Step 6: Pass 2+ iterative PSF-subtraction deblending on the residual image!
    let halo_r_max = (psf_fwhm_px as f64 * 4.5).clamp(9.0, 18.0);
    let halo_r_max2 = halo_r_max * halo_r_max;
    for pass_idx in 2..=cfg.deblend_passes {
        let pass_n_raw = find_peaks_on_residual(
            &residual,
            &valid,
            err,
            &cell_rms,
            w,
            h,
            grid_cols,
            grid_rows,
            cfg,
            Some((&claimed_grid, cg_cols, h.div_ceil(8))),
        );
        if pass_n_raw.is_empty() {
            break;
        }
        let mut sorted = pass_n_raw;
        sorted.sort_unstable_by(|a, b| b.peak_val.total_cmp(&a.peak_val));

        for cand in &sorted {
            // Suppress Pass-2 PSF-wing / diffraction-halo ringing around saturated/very bright Pass-1 stars.
            let hx = (cand.x / 16).min(halo_grid_cols - 1);
            let hy = (cand.y / 16).min(halo_grid_rows - 1);
            let mut in_bright_halo = false;
            for ny in hy.saturating_sub(1)..=(hy + 1).min(halo_grid_rows - 1) {
                for nx in hx.saturating_sub(1)..=(hx + 1).min(halo_grid_cols - 1) {
                    for &(bx, by, bpeak) in &bright_halos[ny * halo_grid_cols + nx] {
                        let d2 = (cand.x as f64 - bx).powi(2) + (cand.y as f64 - by).powi(2);
                        if d2 <= halo_r_max2 {
                            // Wings decay roughly as 1 / (1 + (r/FWHM)^2); require genuine companion contrast.
                            let wing_floor = bpeak * 0.045
                                / (1.0 + (d2 as f32) / (psf_fwhm_px * psf_fwhm_px * 2.5));
                            if cand.peak_val < wing_floor {
                                in_bright_halo = true;
                                break;
                            }
                        }
                    }
                    if in_bright_halo {
                        break;
                    }
                }
                if in_bright_halo {
                    break;
                }
            }
            if in_bright_halo {
                continue;
            }

            let star = measure_star(
                &clean,
                &residual,
                &valid,
                err,
                &cell_bg,
                &cell_rms,
                wcs,
                pixel_sr,
                &psf_stamp,
                w,
                h,
                grid_cols,
                grid_rows,
                cand,
                pass_idx as u8,
                true,
            );
            // Reject residual subtraction dipoles, negative-ring artifacts, and broad halo knots.
            if star.psf_flux <= 0.0
                || star.snr < cfg.k_sigma
                || (star.is_extended && star.snr < cfg.k_sigma * 2.0)
            {
                continue;
            }
            if pass_idx < cfg.deblend_passes {
                subtract_psf_bilinear(
                    &mut residual,
                    &valid,
                    &psf_stamp,
                    w,
                    h,
                    star.x,
                    star.y,
                    star.psf_flux,
                );
            }
            let gx = (star.x as usize / 8).min(cg_cols - 1);
            let gy = (star.y as usize / 8).min(h.div_ceil(8) - 1);
            claimed_grid[gy * cg_cols + gx].push((star.x, star.y));
            stars.push(star);
        }
    }

    stars.sort_unstable_by(|a, b| b.snr.total_cmp(&a.snr));
    let luminosity_function = build_luminosity_function(&stars);

    LinearDetectionOutput {
        stars,
        valid_pixels,
        psf_stars_used,
        psf_fwhm_px,
        psf_stamp,
        luminosity_function,
    }
}

/// Runs an artificial-star injection completeness test using the frame's own empirical PSF.
#[allow(clippy::too_many_arguments)]
pub fn run_completeness_test(
    data: &[f32],
    err: Option<&[f32]>,
    weight: Option<&[f32]>,
    wcs: Option<&AsdfWcs>,
    w: usize,
    h: usize,
    cfg: LinearDetectConfig,
    stars_per_bin: usize,
) -> Vec<CompletenessBin> {
    let baseline = detect_and_measure_linear(data, err, weight, wcs, w, h, cfg);
    let psf = baseline.psf_stamp;
    let pixel_sr = wcs
        .map(|wc| wc.pixel_area_sr())
        .unwrap_or_else(|| (0.055f64 / 3600.0).to_radians().powi(2));

    // Collect valid interior pixel indices safe for injection (margin 12 px).
    let mut valid_coords = Vec::new();
    for y in 12..h.saturating_sub(12) {
        let row = y * w;
        for x in 12..w.saturating_sub(12) {
            let idx = row + x;
            let w_ok = weight.is_none_or(|wt| wt[idx].is_finite() && wt[idx] > 0.0);
            if data[idx].is_finite() && w_ok {
                valid_coords.push((x, y));
            }
        }
    }
    if valid_coords.is_empty() {
        return Vec::new();
    }

    let mag_bins = [18.0f32, 19.5, 21.0, 22.5, 24.0, 25.5];
    let mut results = Vec::with_capacity(mag_bins.len());
    let mut rng: u64 = 0x9E37_79B9_7F4A_7C15;

    for &target_mag in &mag_bins {
        let mut injected_img = data.to_vec();
        let flux_jy = 10.0f64.powf((8.9000656 - target_mag as f64) / 2.5);
        let total_flux_mjy_sr = (flux_jy / (1e6 * pixel_sr)) as f32;

        let mut injected_pos = Vec::with_capacity(stars_per_bin);
        for _ in 0..stars_per_bin {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let pick = (rng >> 33) as usize % valid_coords.len();
            let (ix, iy) = valid_coords[pick];
            let sub_dx = ((rng & 0xFF) as f64 / 255.0) - 0.5;
            let sub_dy = (((rng >> 8) & 0xFF) as f64 / 255.0) - 0.5;
            let fx = ix as f64 + sub_dx;
            let fy = iy as f64 + sub_dy;
            add_psf_bilinear(&mut injected_img, &psf, w, h, fx, fy, total_flux_mjy_sr);
            injected_pos.push((fx, fy));
        }

        let det = detect_and_measure_linear(&injected_img, err, weight, wcs, w, h, cfg);

        // Index detected stars for fast lookup.
        let gcols = w.div_ceil(8);
        let grows = h.div_ceil(8);
        let mut grid: Vec<Vec<usize>> = vec![Vec::new(); gcols * grows];
        for (i, s) in det.stars.iter().enumerate() {
            let gx = (s.x as usize / 8).min(gcols - 1);
            let gy = (s.y as usize / 8).min(grows - 1);
            grid[gy * gcols + gx].push(i);
        }

        let mut pos_errs = Vec::new();
        let mut mag_errs = Vec::new();
        for &(fx, fy) in &injected_pos {
            let gx = (fx as usize / 8).min(gcols - 1);
            let gy = (fy as usize / 8).min(grows - 1);
            let mut best: Option<(f64, Option<f32>)> = None;
            for ny in gy.saturating_sub(1)..=(gy + 1).min(grows - 1) {
                for nx in gx.saturating_sub(1)..=(gx + 1).min(gcols - 1) {
                    for &si in &grid[ny * gcols + nx] {
                        let s = &det.stars[si];
                        let d2 = (s.x - fx).powi(2) + (s.y - fy).powi(2);
                        if d2 <= 2.25 && best.is_none_or(|(bd, _)| d2 < bd) {
                            best = Some((d2, s.ab_mag));
                        }
                    }
                }
            }
            if let Some((d2, rec_mag)) = best {
                pos_errs.push(d2.sqrt());
                if let Some(m) = rec_mag {
                    mag_errs.push((m - target_mag).abs() as f64);
                }
            }
        }

        pos_errs.sort_by(|a, b| a.total_cmp(b));
        mag_errs.sort_by(|a, b| a.total_cmp(b));
        let recovered = pos_errs.len();
        let comp = 100.0 * recovered as f64 / stars_per_bin.max(1) as f64;
        let med_pos = pos_errs.get(pos_errs.len() / 2).copied().unwrap_or(0.0);
        let med_mag = mag_errs.get(mag_errs.len() / 2).copied().unwrap_or(0.0);

        results.push(CompletenessBin {
            ab_mag: target_mag,
            injected: stars_per_bin,
            recovered,
            completeness_pct: (comp * 100.0).round() / 100.0,
            median_pos_err_px: (med_pos * 1000.0).round() / 1000.0,
            median_mag_err: (med_mag * 1000.0).round() / 1000.0,
        });
    }

    results
}

struct RawPeak {
    x: usize,
    y: usize,
    peak_val: f32,
    snr: f32,
    sharpness: f32,
    roundness: f32,
}

fn estimate_background_grid(
    clean: &[f32],
    valid: &[u8],
    w: usize,
    h: usize,
    grid_cols: usize,
    grid_rows: usize,
) -> (Vec<f32>, Vec<f32>) {
    let mut cell_bg = vec![0.0f32; grid_cols * grid_rows];
    let mut cell_rms = vec![f32::INFINITY; grid_cols * grid_rows];
    let mut vals = Vec::with_capacity(4096);

    for gy in 0..grid_rows {
        let cy0 = gy * 64;
        let cy1 = (cy0 + 64).min(h);
        for gx in 0..grid_cols {
            let cx0 = gx * 64;
            let cx1 = (cx0 + 64).min(w);
            vals.clear();
            for y in cy0..cy1 {
                let off = y * w;
                for x in cx0..cx1 {
                    if valid[off + x] != 0 {
                        vals.push(clean[off + x]);
                    }
                }
            }
            let cidx = gy * grid_cols + gx;
            if vals.len() < 16 {
                continue;
            }
            // Use 40th percentile in crowded Galactic Center fields (median is biased high by dense stars!).
            let p40 = (vals.len() * 40) / 100;
            let (_, bg_ref, _) = vals.select_nth_unstable_by(p40, |a, b| a.total_cmp(b));
            let bg = *bg_ref;
            cell_bg[cidx] = bg;

            let mut neg_sq = 0.0f64;
            let mut neg_cnt = 0usize;
            for &v in &vals {
                let d = v - bg;
                if d < 0.0 {
                    neg_sq += (d as f64) * (d as f64);
                    neg_cnt += 1;
                }
            }
            if neg_cnt >= 8 {
                cell_rms[cidx] = ((neg_sq / neg_cnt as f64).sqrt() as f32).max(1e-7);
            }
        }
    }

    // Fill empty border cells from nearest valid neighbor so bilinear interpolation never pulls 0.
    for gy in 0..grid_rows {
        for gx in 0..grid_cols {
            let cidx = gy * grid_cols + gx;
            if cell_rms[cidx].is_finite() {
                continue;
            }
            let mut best = None;
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    let ny = gy as isize + dy;
                    let nx = gx as isize + dx;
                    if ny >= 0 && nx >= 0 && (ny as usize) < grid_rows && (nx as usize) < grid_cols
                    {
                        let nidx = ny as usize * grid_cols + nx as usize;
                        if cell_rms[nidx].is_finite() {
                            best = Some((cell_bg[nidx], cell_rms[nidx]));
                            break;
                        }
                    }
                }
            }
            if let Some((b, r)) = best {
                cell_bg[cidx] = b;
                cell_rms[cidx] = r;
            }
        }
    }

    (cell_bg, cell_rms)
}

#[inline]
fn sample_bilinear_grid(
    grid: &[f32],
    grid_cols: usize,
    grid_rows: usize,
    x: usize,
    y: usize,
) -> f32 {
    let fx = ((x as f32 - 31.5) / 64.0).clamp(0.0, (grid_cols - 1) as f32);
    let fy = ((y as f32 - 31.5) / 64.0).clamp(0.0, (grid_rows - 1) as f32);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(grid_cols - 1);
    let y1 = (y0 + 1).min(grid_rows - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let v00 = grid[y0 * grid_cols + x0];
    let v10 = grid[y0 * grid_cols + x1];
    let v01 = grid[y1 * grid_cols + x0];
    let v11 = grid[y1 * grid_cols + x1];

    let top = v00 + (v10 - v00) * tx;
    let bot = v01 + (v11 - v01) * tx;
    top + (bot - top) * ty
}

type ClaimedGrid<'a> = (&'a [Vec<(f64, f64)>], usize, usize);

#[allow(clippy::too_many_arguments)]
fn find_peaks_on_residual(
    residual: &[f32],
    valid: &[u8],
    err: Option<&[f32]>,
    cell_rms: &[f32],
    w: usize,
    h: usize,
    grid_cols: usize,
    grid_rows: usize,
    cfg: LinearDetectConfig,
    existing: Option<ClaimedGrid<'_>>,
) -> Vec<RawPeak> {
    let n = w * h;
    let mut smooth = vec![0.0f32; n];
    for y in 1..h - 1 {
        let row = y * w;
        for x in 1..w - 1 {
            let idx = row + x;
            if valid[idx] == 0 {
                continue;
            }
            smooth[idx] = (residual[idx - w - 1]
                + 2.0 * residual[idx - w]
                + residual[idx - w + 1]
                + 2.0 * residual[idx - 1]
                + 4.0 * residual[idx]
                + 2.0 * residual[idx + 1]
                + residual[idx + w - 1]
                + 2.0 * residual[idx + w]
                + residual[idx + w + 1])
                * 0.0625;
        }
    }

    // 3x3 matched-filter noise reduction factor sqrt(sum(w_i^2)) = sqrt(36/256) = 0.375.
    const MATCHED_NOISE_SCALE: f32 = 0.375;
    let mut peaks = Vec::new();

    for y in 4..h - 4 {
        let row = y * w;
        let gy = (y >> 6).min(grid_rows - 1);
        for x in 4..w - 4 {
            let idx = row + x;
            if valid[idx] == 0
                || valid[idx - 1] == 0
                || valid[idx + 1] == 0
                || valid[idx - w] == 0
                || valid[idx + w] == 0
            {
                continue;
            }

            let v = smooth[idx];
            if v <= 0.0 {
                continue;
            }

            // Tie-broken 3x3 local maximum.
            if v <= smooth[idx - w - 1]
                || v <= smooth[idx - w]
                || v <= smooth[idx - w + 1]
                || v <= smooth[idx - 1]
                || v < smooth[idx + 1]
                || v < smooth[idx + w - 1]
                || v < smooth[idx + w]
                || v < smooth[idx + w + 1]
            {
                continue;
            }

            let c_rms = cell_rms[gy * grid_cols + (x >> 6).min(grid_cols - 1)];
            if !c_rms.is_finite() {
                continue;
            }
            let pix_sigma = match err {
                Some(e) if e[idx].is_finite() && e[idx] > 0.0 => {
                    (e[idx] * MATCHED_NOISE_SCALE).max(c_rms * 0.45)
                }
                _ => c_rms * MATCHED_NOISE_SCALE,
            };
            let snr = v / pix_sigma;
            if snr < cfg.k_sigma {
                continue;
            }

            // On Pass 2+, skip residual ringing within 1.8 px of an already-fitted star.
            if let Some((grid, gcols, grows)) = existing {
                let gx = (x / 8).min(gcols - 1);
                let gyy = (y / 8).min(grows - 1);
                let mut too_close = false;
                'outer: for ny in gyy.saturating_sub(1)..=(gyy + 1).min(grows - 1) {
                    for nx in gx.saturating_sub(1)..=(gx + 1).min(gcols - 1) {
                        for &(ex, ey) in &grid[ny * gcols + nx] {
                            let d2 = (ex - x as f64).powi(2) + (ey - y as f64).powi(2);
                            if d2 < 3.24 {
                                too_close = true;
                                break 'outer;
                            }
                        }
                    }
                }
                if too_close {
                    continue;
                }
            }

            // DAOFIND-style sharpness & roundness on unsmoothed residual + smoothed core.
            let ring_mean = (residual[idx - w - 1]
                + residual[idx - w]
                + residual[idx - w + 1]
                + residual[idx - 1]
                + residual[idx + 1]
                + residual[idx + w - 1]
                + residual[idx + w]
                + residual[idx + w + 1])
                * 0.125;
            let sharpness = residual[idx] / ring_mean.abs().max(pix_sigma);

            let hx = (v - 0.5 * (smooth[idx - 2] + smooth[idx + 2])).max(0.0);
            let hy = (v - 0.5 * (smooth[idx - 2 * w] + smooth[idx + 2 * w])).max(0.0);
            let roundness = if hx + hy > 1e-6 {
                (hx - hy) / (hx + hy)
            } else {
                0.0
            };

            if sharpness < cfg.min_sharpness
                || sharpness > cfg.max_sharpness
                || roundness.abs() > cfg.max_abs_roundness
            {
                continue;
            }

            peaks.push(RawPeak {
                x,
                y,
                peak_val: residual[idx],
                snr,
                sharpness,
                roundness,
            });
        }
    }

    peaks
}

fn build_empirical_psf(
    residual: &[f32],
    valid: &[u8],
    peaks: &[RawPeak],
    w: usize,
    h: usize,
) -> Option<([f32; PSF_SIZE * PSF_SIZE], usize)> {
    // Select clean, bright, unsaturated, round, isolated stars.
    let mut candidates: Vec<&RawPeak> = peaks
        .iter()
        .filter(|p| {
            p.x >= PSF_HALF + 2
                && p.x + PSF_HALF + 2 < w
                && p.y >= PSF_HALF + 2
                && p.y + PSF_HALF + 2 < h
                && p.snr >= 25.0
                && p.snr <= 350.0
                && p.roundness.abs() < 0.22
                && p.sharpness >= 1.1
                && p.sharpness <= 4.0
        })
        .collect();
    candidates.sort_unstable_by(|a, b| b.snr.total_cmp(&a.snr));

    let mut stamps: Vec<[f32; PSF_SIZE * PSF_SIZE]> = Vec::new();
    for &p in candidates.iter().take(400) {
        if stamps.len() >= 64 {
            break;
        }
        // Reject if any pixel in the 11x11 stamp is invalid or brighter than the center.
        let mut ok = true;
        let mut core_sum = 0.0f32;
        let mut patch = [0.0f32; PSF_SIZE * PSF_SIZE];
        for dy in -(PSF_HALF as isize)..=(PSF_HALF as isize) {
            let sy = (p.y as isize + dy) as usize;
            let srow = sy * w;
            for dx in -(PSF_HALF as isize)..=(PSF_HALF as isize) {
                let sx = (p.x as isize + dx) as usize;
                if valid[srow + sx] == 0 {
                    ok = false;
                    break;
                }
                let val = residual[srow + sx];
                if (dx.abs() >= 3 || dy.abs() >= 3) && val > p.peak_val * 0.35 {
                    // Crowded neighbor inside PSF wings.
                    ok = false;
                    break;
                }
                let pi = (dy + PSF_HALF as isize) as usize * PSF_SIZE
                    + (dx + PSF_HALF as isize) as usize;
                patch[pi] = val;
                if dx.abs() <= 2 && dy.abs() <= 2 {
                    core_sum += val.max(0.0);
                }
            }
            if !ok {
                break;
            }
        }
        if !ok || core_sum <= 0.0 {
            continue;
        }
        for v in &mut patch {
            *v /= core_sum;
        }
        stamps.push(patch);
    }

    if stamps.len() < 5 {
        return None;
    }

    // Pixel-wise median across all selected star stamps -> robust empirical PSF.
    let mut median_psf = [0.0f32; PSF_SIZE * PSF_SIZE];
    let mut col = Vec::with_capacity(stamps.len());
    let mut sum = 0.0f32;
    for k in 0..(PSF_SIZE * PSF_SIZE) {
        col.clear();
        for st in &stamps {
            col.push(st[k]);
        }
        let mid = col.len() / 2;
        let (_, m, _) = col.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
        let v = (*m).max(0.0);
        median_psf[k] = v;
        sum += v;
    }
    if sum <= 0.0 {
        return None;
    }
    for v in &mut median_psf {
        *v /= sum;
    }
    Some((median_psf, stamps.len()))
}

fn gaussian_psf(sigma: f32) -> [f32; PSF_SIZE * PSF_SIZE] {
    let mut stamp = [0.0f32; PSF_SIZE * PSF_SIZE];
    let inv2s2 = 1.0 / (2.0 * sigma * sigma);
    let mut sum = 0.0f32;
    for dy in -(PSF_HALF as isize)..=(PSF_HALF as isize) {
        for dx in -(PSF_HALF as isize)..=(PSF_HALF as isize) {
            let r2 = (dx * dx + dy * dy) as f32;
            let v = (-r2 * inv2s2).exp();
            stamp[(dy + PSF_HALF as isize) as usize * PSF_SIZE
                + (dx + PSF_HALF as isize) as usize] = v;
            sum += v;
        }
    }
    for v in &mut stamp {
        *v /= sum;
    }
    stamp
}

fn estimate_stamp_fwhm(psf: &[f32; PSF_SIZE * PSF_SIZE]) -> f32 {
    let c = psf[PSF_HALF * PSF_SIZE + PSF_HALF];
    if c <= 0.0 {
        return 2.5;
    }
    let half = 0.5 * c;
    let r1 = 0.25
        * (psf[PSF_HALF * PSF_SIZE + PSF_HALF - 1]
            + psf[PSF_HALF * PSF_SIZE + PSF_HALF + 1]
            + psf[(PSF_HALF - 1) * PSF_SIZE + PSF_HALF]
            + psf[(PSF_HALF + 1) * PSF_SIZE + PSF_HALF]);
    let r2 = 0.25
        * (psf[PSF_HALF * PSF_SIZE + PSF_HALF - 2]
            + psf[PSF_HALF * PSF_SIZE + PSF_HALF + 2]
            + psf[(PSF_HALF - 2) * PSF_SIZE + PSF_HALF]
            + psf[(PSF_HALF + 2) * PSF_SIZE + PSF_HALF]);
    let r3 = 0.25
        * (psf[PSF_HALF * PSF_SIZE + PSF_HALF - 3]
            + psf[PSF_HALF * PSF_SIZE + PSF_HALF + 3]
            + psf[(PSF_HALF - 3) * PSF_SIZE + PSF_HALF]
            + psf[(PSF_HALF + 3) * PSF_SIZE + PSF_HALF]);

    let hwhm = if r1 <= half {
        (c - half) / (c - r1).max(1e-6)
    } else if r2 <= half {
        1.0 + (r1 - half) / (r1 - r2).max(1e-6)
    } else if r3 <= half {
        2.0 + (r2 - half) / (r2 - r3).max(1e-6)
    } else {
        3.0
    };
    (2.0 * hwhm).clamp(1.2, 8.0)
}

#[allow(clippy::too_many_arguments)]
fn measure_star(
    clean: &[f32],
    residual: &[f32],
    valid: &[u8],
    err: Option<&[f32]>,
    cell_bg: &[f32],
    cell_rms: &[f32],
    wcs: Option<&AsdfWcs>,
    pixel_sr: f64,
    psf: &[f32; PSF_SIZE * PSF_SIZE],
    w: usize,
    h: usize,
    grid_cols: usize,
    grid_rows: usize,
    cand: &RawPeak,
    pass: u8,
    is_blended: bool,
) -> LinearStar {
    let px = cand.x;
    let py = cand.y;

    // 1. Sub-pixel flux-weighted centroid inside 3x3 window (clamped to +/- 0.5 px).
    let mut sum_w = 0.0f64;
    let mut sum_dx = 0.0f64;
    let mut sum_dy = 0.0f64;
    for dy in -1isize..=1 {
        let sy = (py as isize + dy) as usize;
        let srow = sy * w;
        for dx in -1isize..=1 {
            let sx = (px as isize + dx) as usize;
            if valid[srow + sx] != 0 {
                let wt = residual[srow + sx].max(0.0) as f64;
                sum_w += wt;
                sum_dx += wt * dx as f64;
                sum_dy += wt * dy as f64;
            }
        }
    }
    let x_sub = px as f64
        + if sum_w > 0.0 {
            (sum_dx / sum_w).clamp(-0.5, 0.5)
        } else {
            0.0
        };
    let y_sub = py as f64
        + if sum_w > 0.0 {
            (sum_dy / sum_w).clamp(-0.5, 0.5)
        } else {
            0.0
        };

    // 2. Local background from bilinear grid + refined local annulus (r in [5, 7]).
    let base_bg = sample_bilinear_grid(cell_bg, grid_cols, grid_rows, px, py);
    let c_rms = cell_rms[(py >> 6).min(grid_rows - 1) * grid_cols + (px >> 6).min(grid_cols - 1)];

    // 3. Weighted least-squares PSF amplitude fit + reduced chi2 inside 7x7 core.
    let mut num = 0.0f64;
    let mut den = 0.0f64;
    let mut ap_flux = 0.0f64;
    let mut ap_var = 0.0f64;
    let mut dof = 0usize;

    let sub_dx = x_sub - px as f64;
    let sub_dy = y_sub - py as f64;

    for dy in -3isize..=3 {
        let sy = py as isize + dy;
        if sy < 0 || sy as usize >= h {
            continue;
        }
        let srow = sy as usize * w;
        for dx in -3isize..=3 {
            let sx = px as isize + dx;
            if sx < 0 || sx as usize >= w {
                continue;
            }
            let idx = srow + sx as usize;
            if valid[idx] == 0 {
                continue;
            }
            let obs = residual[idx] as f64;
            let sig = match err {
                Some(e) if e[idx].is_finite() && e[idx] > 0.0 => e[idx] as f64,
                _ => c_rms.max(1e-6) as f64,
            };
            let inv_var = 1.0 / (sig * sig);
            let p_val = sample_psf_shifted(psf, dx as f64 - sub_dx, dy as f64 - sub_dy) as f64;
            num += inv_var * obs * p_val;
            den += inv_var * p_val * p_val;
            dof += 1;

            if dx * dx + dy * dy <= 9 {
                ap_flux += obs;
                ap_var += sig * sig;
            }
        }
    }

    let psf_flux = if den > 0.0 {
        (num / den) as f32
    } else {
        ap_flux as f32
    };
    let flux_err = if den > 0.0 {
        (1.0 / den).sqrt() as f32
    } else {
        ap_var.sqrt() as f32
    };

    // Reduced chi-squared of PSF fit inside 7x7 core.
    let mut chi2_sum = 0.0f64;
    if den > 0.0 && dof > 2 {
        for dy in -3isize..=3 {
            let sy = py as isize + dy;
            if sy < 0 || sy as usize >= h {
                continue;
            }
            let srow = sy as usize * w;
            for dx in -3isize..=3 {
                let sx = px as isize + dx;
                if sx < 0 || sx as usize >= w {
                    continue;
                }
                let idx = srow + sx as usize;
                if valid[idx] == 0 {
                    continue;
                }
                let obs = residual[idx] as f64;
                let sig = match err {
                    Some(e) if e[idx].is_finite() && e[idx] > 0.0 => e[idx] as f64,
                    _ => c_rms.max(1e-6) as f64,
                };
                let model = psf_flux as f64
                    * sample_psf_shifted(psf, dx as f64 - sub_dx, dy as f64 - sub_dy) as f64;
                let r = (obs - model) / sig;
                chi2_sum += r * r;
            }
        }
    }
    let psf_chi2 = if dof > 2 {
        (chi2_sum / (dof - 1) as f64) as f32
    } else {
        1.0
    };

    // Local star FWHM from radial profile.
    let c0 = residual[py * w + px].max(1e-6);
    let r1 = 0.25
        * (residual[py * w + px - 1]
            + residual[py * w + px + 1]
            + residual[(py - 1) * w + px]
            + residual[(py + 1) * w + px]);
    let r2 = 0.25
        * (residual[py * w + px - 2]
            + residual[py * w + px + 2]
            + residual[(py - 2) * w + px]
            + residual[(py + 2) * w + px]);
    let half = 0.5 * c0;
    let hwhm = if r1 <= half {
        (c0 - half) / (c0 - r1).max(1e-6)
    } else if r2 <= half {
        1.0 + (r1 - half) / (r1 - r2).max(1e-6)
    } else {
        2.5
    };
    let fwhm_px = (2.0 * hwhm).clamp(1.0, 10.0);

    // Calibrated AB magnitude from PSF flux (fallback to aperture flux).
    let best_flux = if psf_flux > 0.0 {
        psf_flux as f64
    } else {
        ap_flux
    };
    let ab_mag = if best_flux > 0.0 {
        let flux_jy = best_flux * 1e6 * pixel_sr;
        if flux_jy > 0.0 {
            Some((-2.5 * flux_jy.log10() + 8.9000656) as f32)
        } else {
            None
        }
    } else {
        None
    };

    let (ra_deg, dec_deg) = match wcs {
        Some(wc) => {
            let (ra, dec) = wc.pixel_to_sky(x_sub, y_sub);
            (Some(ra), Some(dec))
        }
        None => (None, None),
    };

    let is_extended = fwhm_px > 4.2 || (cand.sharpness < 1.02 && psf_chi2 > 8.0);

    LinearStar {
        x: x_sub,
        y: y_sub,
        ra_deg,
        dec_deg,
        peak_flux: clean[py * w + px],
        background: base_bg,
        net_flux: cand.peak_val,
        snr: cand.snr,
        aperture_flux: ap_flux as f32,
        psf_flux,
        flux_err,
        ab_mag,
        fwhm_px,
        sharpness: cand.sharpness,
        roundness: cand.roundness,
        psf_chi2,
        detection_pass: pass,
        is_blended,
        is_extended,
    }
}

#[inline]
fn sample_psf_shifted(psf: &[f32; PSF_SIZE * PSF_SIZE], fx: f64, fy: f64) -> f32 {
    let sx = fx + PSF_HALF as f64;
    let sy = fy + PSF_HALF as f64;
    if sx < 0.0 || sy < 0.0 || sx >= (PSF_SIZE - 1) as f64 || sy >= (PSF_SIZE - 1) as f64 {
        return 0.0;
    }
    let x0 = sx.floor() as usize;
    let y0 = sy.floor() as usize;
    let tx = (sx - x0 as f64) as f32;
    let ty = (sy - y0 as f64) as f32;

    let v00 = psf[y0 * PSF_SIZE + x0];
    let v10 = psf[y0 * PSF_SIZE + x0 + 1];
    let v01 = psf[(y0 + 1) * PSF_SIZE + x0];
    let v11 = psf[(y0 + 1) * PSF_SIZE + x0 + 1];
    let top = v00 + (v10 - v00) * tx;
    let bot = v01 + (v11 - v01) * tx;
    top + (bot - top) * ty
}

#[allow(clippy::too_many_arguments)]
fn subtract_psf_bilinear(
    residual: &mut [f32],
    valid: &[u8],
    psf: &[f32; PSF_SIZE * PSF_SIZE],
    w: usize,
    h: usize,
    x_sub: f64,
    y_sub: f64,
    amplitude: f32,
) {
    let cx = x_sub.round() as isize;
    let cy = y_sub.round() as isize;
    for dy in -(PSF_HALF as isize)..=(PSF_HALF as isize) {
        let sy = cy + dy;
        if sy < 0 || sy as usize >= h {
            continue;
        }
        let srow = sy as usize * w;
        for dx in -(PSF_HALF as isize)..=(PSF_HALF as isize) {
            let sx = cx + dx;
            if sx < 0 || sx as usize >= w {
                continue;
            }
            let idx = srow + sx as usize;
            if valid[idx] != 0 {
                let p = sample_psf_shifted(psf, sx as f64 - x_sub, sy as f64 - y_sub);
                residual[idx] -= amplitude * p;
            }
        }
    }
}

fn add_psf_bilinear(
    img: &mut [f32],
    psf: &[f32; PSF_SIZE * PSF_SIZE],
    w: usize,
    h: usize,
    x_sub: f64,
    y_sub: f64,
    amplitude: f32,
) {
    let cx = x_sub.round() as isize;
    let cy = y_sub.round() as isize;
    for dy in -(PSF_HALF as isize)..=(PSF_HALF as isize) {
        let sy = cy + dy;
        if sy < 0 || sy as usize >= h {
            continue;
        }
        let srow = sy as usize * w;
        for dx in -(PSF_HALF as isize)..=(PSF_HALF as isize) {
            let sx = cx + dx;
            if sx < 0 || sx as usize >= w {
                continue;
            }
            let idx = srow + sx as usize;
            if img[idx].is_finite() {
                let p = sample_psf_shifted(psf, sx as f64 - x_sub, sy as f64 - y_sub);
                img[idx] += amplitude * p;
            }
        }
    }
}

fn build_luminosity_function(stars: &[LinearStar]) -> Vec<MagBin> {
    // 1-magnitude bins from AB 12 to 28.
    let mut bins: Vec<MagBin> = (12..28)
        .map(|m| MagBin {
            mag_min: m as f32,
            mag_max: (m + 1) as f32,
            count: 0,
        })
        .collect();
    for s in stars {
        if let Some(m) = s.ab_mag {
            if (12.0..28.0).contains(&m) {
                let bi = (m - 12.0).floor() as usize;
                bins[bi].count += 1;
            }
        }
    }
    bins.into_iter().filter(|b| b.count > 0).collect()
}
