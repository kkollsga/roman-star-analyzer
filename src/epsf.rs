//! Empirical Spatially-Varying Oversampled ePSF & Simultaneous Crowded-Field Scene Modeling.
//!
//! Replaces the single circular Gaussian PSF approximation with:
//! 1. `EmpiricalPsfGrid`: a spatially varying (`grid_n x grid_n`, default `2x2`), `4x` oversampled
//!    effective PSF (`ePSF`, Anderson & King 2000) built directly from clean isolated high-SNR
//!    stars on each Roman WFI detector exposure, capturing Roman's real undersampled asymmetric
//!    diffraction PSF and field-dependent optical distortion.
//! 2. `fit_crowded_scene_flux`: simultaneous linear least-squares fitting of a target star plus
//!    up to 4 bright neighboring stars within `4.5 px` + local sky residual using the spatially
//!    interpolated ePSF evaluated at each star's exact subpixel position.

use crate::archive::ArchiveStar;

/// Oversampling factor for empirical ePSF lookup tables (`4x` = 0.25 px grid spacing).
pub const EPSF_OVERSAMPLE: usize = 4;
/// Half-width of the ePSF stamp in native detector pixels (`[-4, +4]` -> `9 x 9` native pixels).
pub const EPSF_HALF_PX: usize = 4;
/// Dimension of one oversampled ePSF stamp (`(2 * 4 + 1) * 4 = 36`, centered at index `17.5`).
pub const EPSF_DIM: usize = (EPSF_HALF_PX * 2 + 1) * EPSF_OVERSAMPLE;
/// Center coordinate in oversampled ePSF pixel units.
const EPSF_CENTER: f64 = (EPSF_DIM as f64 - 1.0) * 0.5;

/// One normalized `4x` oversampled 2D effective PSF kernel.
#[derive(Debug, Clone)]
pub struct OversampledPsf {
    pub data: Vec<f32>,
    pub stars_used: usize,
    pub fwhm_px: f32,
}

impl OversampledPsf {
    /// Analytic fallback (asymmetric-safe circular Gaussian) when too few isolated stars exist.
    pub fn gaussian_fallback(fwhm_px: f32) -> Self {
        let sigma = (fwhm_px.clamp(1.0, 4.0) as f64) / 2.35482;
        let inv_2sig2 = 1.0 / (2.0 * sigma * sigma);
        let mut data = vec![0.0f32; EPSF_DIM * EPSF_DIM];
        let mut sum = 0.0f64;
        for oy in 0..EPSF_DIM {
            let dy = (oy as f64 - EPSF_CENTER) / EPSF_OVERSAMPLE as f64;
            for ox in 0..EPSF_DIM {
                let dx = (ox as f64 - EPSF_CENTER) / EPSF_OVERSAMPLE as f64;
                let v = (-(dx * dx + dy * dy) * inv_2sig2).exp();
                data[oy * EPSF_DIM + ox] = v as f32;
                sum += v;
            }
        }
        // Normalize so summing native-pixel samples (stride = EPSF_OVERSAMPLE) integrates to 1.0.
        let norm = sum / (EPSF_OVERSAMPLE * EPSF_OVERSAMPLE) as f64;
        if norm > 1e-12 {
            for v in &mut data {
                *v = (*v as f64 / norm) as f32;
            }
        }
        Self {
            data,
            stars_used: 0,
            fwhm_px,
        }
    }

    /// Evaluates the ePSF at native subpixel offset `(dx_px, dy_px)` via bilinear interpolation.
    #[inline]
    pub fn eval(&self, dx_px: f64, dy_px: f64) -> f64 {
        let fx = EPSF_CENTER + dx_px * EPSF_OVERSAMPLE as f64;
        let fy = EPSF_CENTER + dy_px * EPSF_OVERSAMPLE as f64;
        if fx < 0.0 || fy < 0.0 || fx >= (EPSF_DIM - 1) as f64 || fy >= (EPSF_DIM - 1) as f64 {
            return 0.0;
        }
        let x0 = fx as usize;
        let y0 = fy as usize;
        let tx = fx - x0 as f64;
        let ty = fy - y0 as f64;
        let row0 = y0 * EPSF_DIM + x0;
        let row1 = row0 + EPSF_DIM;
        let v00 = self.data[row0] as f64;
        let v10 = self.data[row0 + 1] as f64;
        let v01 = self.data[row1] as f64;
        let v11 = self.data[row1 + 1] as f64;
        let top = v00 + (v10 - v00) * tx;
        let bot = v01 + (v11 - v01) * tx;
        (top + (bot - top) * ty).max(0.0)
    }
}

/// Spatially varying (`grid_n x grid_n`) empirical effective PSF model across one WFI detector.
#[derive(Debug, Clone)]
pub struct EmpiricalPsfGrid {
    pub width: usize,
    pub height: usize,
    pub grid_n: usize,
    pub cells: Vec<OversampledPsf>,
    pub total_stars_used: usize,
}

impl EmpiricalPsfGrid {
    /// Builds a spatially varying `2x2` empirical ePSF from clean, isolated, bright, non-extended
    /// catalog stars on the current frame. Falls back cleanly to a global or Gaussian ePSF on
    /// sparse/synthetic frames.
    pub fn build(
        clean: &[f32],
        valid: &[u8],
        w: usize,
        h: usize,
        catalog: &[ArchiveStar],
        positions: &[(f64, f64)],
        grid_n: usize,
    ) -> Self {
        let gn = grid_n.clamp(1, 3);
        let fallback_fwhm = estimate_median_fwhm(catalog);
        if catalog.len() < 12 || positions.len() != catalog.len() || w < 32 || h < 32 {
            let fb = OversampledPsf::gaussian_fallback(fallback_fwhm);
            return Self {
                width: w,
                height: h,
                grid_n: gn,
                cells: vec![fb; gn * gn],
                total_stars_used: 0,
            };
        }

        // Spatial isolation index (`8 px` cells) to reject stars with bright companions within 6 px.
        let cell_sz = 8usize;
        let scols = w.div_ceil(cell_sz) + 1;
        let srows = h.div_ceil(cell_sz) + 1;
        let mut sgrid: Vec<Vec<usize>> = vec![Vec::new(); scols * srows];
        for (i, &(x, y)) in positions.iter().enumerate() {
            if x >= 0.0 && y >= 0.0 && x < w as f64 && y < h as f64 {
                let gx = (x as usize / cell_sz).min(scols - 1);
                let gy = (y as usize / cell_sz).min(srows - 1);
                sgrid[gy * scols + gx].push(i);
            }
        }

        // Select clean, bright, compact, isolated PSF stars (up to 120 per grid cell).
        type PsfStarSample = (usize, f64, f64, f64, f64);
        let mut cell_stars: Vec<Vec<PsfStarSample>> = vec![Vec::new(); gn * gn];
        let mut global_stars: Vec<PsfStarSample> = Vec::new();
        let mut ranked: Vec<usize> = catalog
            .iter()
            .enumerate()
            .filter(|&(_, s)| !s.is_extended && s.ref_snr >= 45.0 && s.fwhm_px <= 3.2)
            .map(|(i, _)| i)
            .collect();
        ranked.sort_by(|&a, &b| catalog[b].ref_snr.total_cmp(&catalog[a].ref_snr));

        let margin = (EPSF_HALF_PX + 4) as f64;
        let mut ann = Vec::with_capacity(64);
        for si in ranked {
            if global_stars.len() >= 480 {
                break;
            }
            let (tx, ty) = positions[si];
            if tx < margin || ty < margin || tx >= w as f64 - margin || ty >= h as f64 - margin {
                continue;
            }
            // Reject any star with a neighbor > 15% as bright within 6.0 px.
            let gx = (tx as usize / cell_sz).min(scols - 1);
            let gy = (ty as usize / cell_sz).min(srows - 1);
            let my_snr = catalog[si].ref_snr;
            let mut crowded = false;
            'iso: for ny in gy.saturating_sub(1)..=(gy + 1).min(srows - 1) {
                for nx in gx.saturating_sub(1)..=(gx + 1).min(scols - 1) {
                    for &j in &sgrid[ny * scols + nx] {
                        if j == si {
                            continue;
                        }
                        let (ox, oy) = positions[j];
                        if (ox - tx).hypot(oy - ty) < 6.0 && catalog[j].ref_snr > my_snr * 0.15 {
                            crowded = true;
                            break 'iso;
                        }
                    }
                }
            }
            if crowded {
                continue;
            }

            let cx = tx.round() as isize;
            let cy = ty.round() as isize;
            // Verify entire 9x9 patch is DQ-valid and estimate local sky + core flux.
            let mut patch_ok = true;
            for dy in -(EPSF_HALF_PX as isize)..=(EPSF_HALF_PX as isize) {
                let row = (cy + dy) as usize * w;
                for dx in -(EPSF_HALF_PX as isize)..=(EPSF_HALF_PX as isize) {
                    let idx = row + (cx + dx) as usize;
                    if valid[idx] == 0 || !clean[idx].is_finite() {
                        patch_ok = false;
                        break;
                    }
                }
                if !patch_ok {
                    break;
                }
            }
            if !patch_ok {
                continue;
            }

            ann.clear();
            for dy in -7isize..=7 {
                let sy = (cy + dy) as usize;
                let row = sy * w;
                for dx in -7isize..=7 {
                    let r2 = dx * dx + dy * dy;
                    if (25..=49).contains(&r2) {
                        let idx = row + (cx + dx) as usize;
                        if valid[idx] != 0 {
                            ann.push(clean[idx]);
                        }
                    }
                }
            }
            if ann.len() < 12 {
                continue;
            }
            ann.sort_by(|a, b| a.total_cmp(b));
            let bg = ann[(ann.len() * 40) / 100] as f64;
            let mut flux_sum = 0.0f64;
            for dy in -3isize..=3 {
                let row = (cy + dy) as usize * w;
                for dx in -3isize..=3 {
                    if dx * dx + dy * dy <= 10 {
                        flux_sum += (clean[row + (cx + dx) as usize] as f64 - bg).max(0.0);
                    }
                }
            }
            if flux_sum <= 1e-3 {
                continue;
            }

            let cell_x = ((tx / w as f64) * gn as f64)
                .floor()
                .clamp(0.0, (gn - 1) as f64) as usize;
            let cell_y = ((ty / h as f64) * gn as f64)
                .floor()
                .clamp(0.0, (gn - 1) as f64) as usize;
            let cidx = cell_y * gn + cell_x;
            if cell_stars[cidx].len() < 120 {
                cell_stars[cidx].push((si, tx, ty, bg, flux_sum));
            }
            global_stars.push((si, tx, ty, bg, flux_sum));
        }

        let global_psf = if global_stars.len() >= 10 {
            stack_oversampled_psf(clean, w, &global_stars, fallback_fwhm)
        } else {
            OversampledPsf::gaussian_fallback(fallback_fwhm)
        };

        let mut cells = Vec::with_capacity(gn * gn);
        let mut total_used = 0usize;
        for c_list in &cell_stars {
            if c_list.len() >= 10 {
                let p = stack_oversampled_psf(clean, w, c_list, fallback_fwhm);
                total_used += p.stars_used;
                cells.push(p);
            } else {
                cells.push(global_psf.clone());
            }
        }
        if total_used == 0 {
            total_used = global_psf.stars_used;
        }

        Self {
            width: w,
            height: h,
            grid_n: gn,
            cells,
            total_stars_used: total_used,
        }
    }

    /// Evaluates the spatially interpolated ePSF at detector position `(x, y)` and subpixel offset
    /// `(dx_px, dy_px)`.
    #[inline]
    pub fn eval_at(&self, x: f64, y: f64, dx_px: f64, dy_px: f64) -> f64 {
        if self.grid_n == 1 {
            return self.cells[0].eval(dx_px, dy_px);
        }
        let gn = self.grid_n;
        let gx = ((x / self.width.max(1) as f64) * gn as f64 - 0.5).clamp(0.0, (gn - 1) as f64);
        let gy = ((y / self.height.max(1) as f64) * gn as f64 - 0.5).clamp(0.0, (gn - 1) as f64);
        let x0 = gx.floor() as usize;
        let y0 = gy.floor() as usize;
        let x1 = (x0 + 1).min(gn - 1);
        let y1 = (y0 + 1).min(gn - 1);
        let tx = gx - x0 as f64;
        let ty = gy - y0 as f64;

        let p00 = self.cells[y0 * gn + x0].eval(dx_px, dy_px);
        let p10 = self.cells[y0 * gn + x1].eval(dx_px, dy_px);
        let p01 = self.cells[y1 * gn + x0].eval(dx_px, dy_px);
        let p11 = self.cells[y1 * gn + x1].eval(dx_px, dy_px);
        let top = p00 + (p10 - p00) * tx;
        let bot = p01 + (p11 - p01) * tx;
        top + (bot - top) * ty
    }
}

fn estimate_median_fwhm(catalog: &[ArchiveStar]) -> f32 {
    let mut fwhms: Vec<f32> = catalog
        .iter()
        .filter(|s| !s.is_extended && s.fwhm_px.is_finite() && s.fwhm_px > 0.8 && s.fwhm_px < 4.0)
        .map(|s| s.fwhm_px)
        .collect();
    if fwhms.is_empty() {
        return 1.5;
    }
    let mid = fwhms.len() / 2;
    let (_, m, _) = fwhms.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
    *m
}

/// Stacks normalized subpixel-aligned star cutouts into a `4x` oversampled ePSF using
/// robust per-bin medians + gentle 3x3 smoothing to suppress empty-bin gaps.
fn stack_oversampled_psf(
    clean: &[f32],
    w: usize,
    stars: &[(usize, f64, f64, f64, f64)],
    fallback_fwhm: f32,
) -> OversampledPsf {
    let mut bins: Vec<Vec<f32>> = vec![Vec::new(); EPSF_DIM * EPSF_DIM];
    for &(_, tx, ty, bg, flux_sum) in stars {
        let cx = tx.round() as isize;
        let cy = ty.round() as isize;
        let inv_f = 1.0 / flux_sum;
        for dy in -(EPSF_HALF_PX as isize)..=(EPSF_HALF_PX as isize) {
            let sy = (cy + dy) as usize;
            let row = sy * w;
            let dyp = sy as f64 - ty;
            let oy = (EPSF_CENTER + dyp * EPSF_OVERSAMPLE as f64).round() as isize;
            if oy < 0 || oy >= EPSF_DIM as isize {
                continue;
            }
            for dx in -(EPSF_HALF_PX as isize)..=(EPSF_HALF_PX as isize) {
                let sx = (cx + dx) as usize;
                let dxp = sx as f64 - tx;
                let ox = (EPSF_CENTER + dxp * EPSF_OVERSAMPLE as f64).round() as isize;
                if ox < 0 || ox >= EPSF_DIM as isize {
                    continue;
                }
                let val = ((clean[row + sx] as f64 - bg) * inv_f) as f32;
                if val.is_finite() {
                    bins[oy as usize * EPSF_DIM + ox as usize].push(val);
                }
            }
        }
    }

    let fb = OversampledPsf::gaussian_fallback(fallback_fwhm);
    let mut raw = vec![0.0f32; EPSF_DIM * EPSF_DIM];
    for (i, b) in bins.iter_mut().enumerate() {
        if b.len() >= 3 {
            let mid = b.len() / 2;
            let (_, m, _) = b.select_nth_unstable_by(mid, |a, c| a.total_cmp(c));
            raw[i] = (*m).max(0.0);
        } else {
            raw[i] = fb.data[i];
        }
    }

    // Light 3x3 binomial smoothing (0.5 center, 0.0625 neighbors) preserves Roman's sharp core
    // while removing discrete subpixel binning jitter.
    let mut smooth = vec![0.0f32; EPSF_DIM * EPSF_DIM];
    let mut sum = 0.0f64;
    for y in 0..EPSF_DIM {
        for x in 0..EPSF_DIM {
            let mut acc = 0.0f64;
            let mut wt = 0.0f64;
            for dy in -1isize..=1 {
                let ny = y as isize + dy;
                if ny < 0 || ny >= EPSF_DIM as isize {
                    continue;
                }
                for dx in -1isize..=1 {
                    let nx = x as isize + dx;
                    if nx < 0 || nx >= EPSF_DIM as isize {
                        continue;
                    }
                    let k = if dx == 0 && dy == 0 {
                        4.0
                    } else if dx == 0 || dy == 0 {
                        1.0
                    } else {
                        0.5
                    };
                    acc += raw[ny as usize * EPSF_DIM + nx as usize] as f64 * k;
                    wt += k;
                }
            }
            let v = (acc / wt).max(0.0);
            smooth[y * EPSF_DIM + x] = v as f32;
            sum += v;
        }
    }

    let norm = sum / (EPSF_OVERSAMPLE * EPSF_OVERSAMPLE) as f64;
    if norm > 1e-12 {
        for v in &mut smooth {
            *v = (*v as f64 / norm) as f32;
        }
    }

    OversampledPsf {
        data: smooth,
        stars_used: stars.len(),
        fwhm_px: fallback_fwhm,
    }
}

/// Spatial index over catalog star positions for O(1) crowded-neighbor lookup (`4.5 px` radius).
pub struct StarSpatialIndex {
    cell_sz: usize,
    cols: usize,
    rows: usize,
    cells: Vec<Vec<usize>>,
}

impl StarSpatialIndex {
    pub fn build(w: usize, h: usize, positions: &[(f64, f64)]) -> Self {
        let cell_sz = 8usize;
        let cols = w.div_ceil(cell_sz) + 1;
        let rows = h.div_ceil(cell_sz) + 1;
        let mut cells: Vec<Vec<usize>> = vec![Vec::new(); cols * rows];
        for (i, &(x, y)) in positions.iter().enumerate() {
            if x >= 0.0 && y >= 0.0 && x < w as f64 && y < h as f64 {
                let gx = (x as usize / cell_sz).min(cols - 1);
                let gy = (y as usize / cell_sz).min(rows - 1);
                cells[gy * cols + gx].push(i);
            }
        }
        Self {
            cell_sz,
            cols,
            rows,
            cells,
        }
    }

    /// Returns up to `max_neighbors` closest neighbors within `radius_px` (excluding `target_idx`).
    pub fn neighbors_within(
        &self,
        target_idx: usize,
        tx: f64,
        ty: f64,
        positions: &[(f64, f64)],
        radius_px: f64,
        max_neighbors: usize,
    ) -> Vec<(usize, f64, f64)> {
        let gx = (tx.max(0.0) as usize / self.cell_sz).min(self.cols - 1);
        let gy = (ty.max(0.0) as usize / self.cell_sz).min(self.rows - 1);
        let r2 = radius_px * radius_px;
        let mut cands: Vec<(usize, f64, f64, f64)> = Vec::new();
        for ny in gy.saturating_sub(1)..=(gy + 1).min(self.rows - 1) {
            for nx in gx.saturating_sub(1)..=(gx + 1).min(self.cols - 1) {
                for &j in &self.cells[ny * self.cols + nx] {
                    if j == target_idx {
                        continue;
                    }
                    let (ox, oy) = positions[j];
                    let d2 = (ox - tx).powi(2) + (oy - ty).powi(2);
                    if d2 > 0.04 && d2 <= r2 {
                        cands.push((j, ox, oy, d2));
                    }
                }
            }
        }
        cands.sort_by(|a, b| a.3.total_cmp(&b.3));
        cands.truncate(max_neighbors);
        cands.into_iter().map(|(j, x, y, _)| (j, x, y)).collect()
    }
}

/// Simultaneous crowded-field ePSF scene photometry for one target star + up to 4 bright nearby
/// companions (`radius <= 4.5 px`) + local sky residual offset:
/// solves `min Σ_p w_p * (I_p - bg - Σ_k F_k * ePSF_k(p) - Δbg)^2` via exact Cholesky/Gaussian
/// elimination on a tiny `(1 + N_nbr + 1) <= 6` normal matrix and returns `(flux_scene, err_scene)`.
#[allow(clippy::too_many_arguments)]
pub fn fit_crowded_scene_flux(
    clean: &[f32],
    valid: &[u8],
    err: Option<&[f32]>,
    dq: Option<&[u32]>,
    w: usize,
    h: usize,
    tx: f64,
    ty: f64,
    local_bg: f64,
    sky_rms: f64,
    epsf: &EmpiricalPsfGrid,
    neighbors: &[(usize, f64, f64)],
) -> Option<(f32, f32)> {
    let cx = tx.round() as isize;
    let cy = ty.round() as isize;
    let r_fit = 3isize;
    if cx < r_fit + 1
        || cy < r_fit + 1
        || (cx + r_fit + 1) as usize >= w
        || (cy + r_fit + 1) as usize >= h
    {
        return None;
    }

    let n_nbr = neighbors.len().min(4);
    // Parameters: [0 = target flux, 1..=n_nbr = neighbor fluxes, n_nbr+1 = local sky residual]
    let m = 2 + n_nbr;
    let mut ata = [[0.0f64; 6]; 6];
    let mut atb = [0.0f64; 6];
    let mut used_px = 0usize;

    for dy in -r_fit..=r_fit {
        let sy = (cy + dy) as usize;
        let row = sy * w;
        for dx in -r_fit..=r_fit {
            let sx = (cx + dx) as usize;
            let idx = row + sx;
            if valid[idx] == 0 {
                continue;
            }
            if dq.is_some_and(|d| (d[idx] & 0x0000_0003) != 0) {
                continue;
            }
            let dxf = sx as f64 - tx;
            let dyf = sy as f64 - ty;
            if dxf * dxf + dyf * dyf > 12.25 {
                continue;
            }
            let net = clean[idx] as f64 - local_bg;
            let sig = err
                .map(|e| {
                    if e[idx].is_finite() && e[idx] > 0.0 {
                        e[idx] as f64
                    } else {
                        sky_rms
                    }
                })
                .unwrap_or(sky_rms)
                .max(1e-4);
            let wt = 1.0 / (sig * sig);

            let mut basis = [0.0f64; 6];
            basis[0] = epsf.eval_at(tx, ty, dxf, dyf);
            for (k, &(_, nx, ny)) in neighbors.iter().take(n_nbr).enumerate() {
                basis[1 + k] = epsf.eval_at(nx, ny, sx as f64 - nx, sy as f64 - ny);
            }
            basis[1 + n_nbr] = 1.0;

            for r in 0..m {
                atb[r] += wt * basis[r] * net;
                for c in 0..m {
                    ata[r][c] += wt * basis[r] * basis[c];
                }
            }
            used_px += 1;
        }
    }

    if used_px < m + 2 || ata[0][0] <= 1e-12 {
        return None;
    }

    // Tiny ridge on neighbor & background terms prevents singular fits if a neighbor falls on masked pixels.
    for (k, row) in ata.iter_mut().enumerate().take(m).skip(1) {
        row[k] += 1e-10;
    }

    let (sol, cov00) = solve_linear_with_cov00(&ata, &atb, m)?;
    let flux = sol[0];
    if !flux.is_finite() || cov00 <= 0.0 || !cov00.is_finite() {
        return None;
    }
    Some((flux as f32, cov00.sqrt() as f32))
}

fn solve_linear_with_cov00(
    a_in: &[[f64; 6]; 6],
    b_in: &[f64; 6],
    m: usize,
) -> Option<([f64; 6], f64)> {
    // Augmented matrix [A | b | e_0] to obtain both solution vector and exact variance (A^-1)_00.
    let mut aug = [[0.0f64; 8]; 6];
    for r in 0..m {
        for c in 0..m {
            aug[r][c] = a_in[r][c];
        }
        aug[r][m] = b_in[r];
        aug[r][m + 1] = if r == 0 { 1.0 } else { 0.0 };
    }
    for col in 0..m {
        let mut piv = col;
        for r in (col + 1)..m {
            if aug[r][col].abs() > aug[piv][col].abs() {
                piv = r;
            }
        }
        if aug[piv][col].abs() < 1e-18 {
            return None;
        }
        aug.swap(col, piv);
        let diag = aug[col][col];
        for v in aug[col].iter_mut().take(m + 2).skip(col) {
            *v /= diag;
        }
        for r in 0..m {
            if r == col {
                continue;
            }
            let f = aug[r][col];
            if f.abs() > 0.0 {
                for c in col..(m + 2) {
                    aug[r][c] -= f * aug[col][c];
                }
            }
        }
    }
    let mut sol = [0.0f64; 6];
    for r in 0..m {
        sol[r] = aug[r][m];
    }
    Some((sol, aug[0][m + 1]))
}
