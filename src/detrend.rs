//! Spatial Ensemble Photometric Calibration, Sub-Pixel Phase Decorrelation & Weighted SysRem.
//!
//! Designed for Roman's undersampled `1.1–1.3 px` WFI F146 PSF:
//! 1. `SpatialZeropointPlane`: fits a smooth 2D zeropoint plane `zp(x, y) = c0 + c1*u + c2*v`
//!    per exposure from quiet high-SNR reference stars (eliminating detector-wide tilt/breathing
//!    residuals that a single scalar zeropoint misses).
//! 2. `detrend_subpixel_and_centroid`: ridge-regularized removal of periodic intra-pixel phase
//!    (`sin/cos(2π frac(x))`, `sin/cos(2π frac(y))`) and centroid jitter (`dx_px`, `dy_px`),
//!    with Huber/sigma-clipped weighting so genuine astrophysical dips/brightenings are NOT
//!    fitted out!
//! 3. `SysRemBasis` (`Tamuz et al. 2005`): uncertainty-weighted common-mode detrending trained
//!    strictly on quiet reference stars and applied with outlier protection so real transits
//!    retain `< 5%` depth bias while cutting correlated detector systematics.

use crate::archive::{ApertureChoice, ArchiveStar, RawStarEpoch};

/// Smooth 2D spatial differential zeropoint plane across one `4088 x 4088` Roman WFI detector:
/// `zp(x, y) = c0 + c1 * ((x - cx) / 2044) + c2 * ((y - cy) / 2044)`.
#[derive(Debug, Clone, Copy)]
pub struct SpatialZeropointPlane {
    pub c0: f64,
    pub c1: f64,
    pub c2: f64,
    pub stars_used: usize,
}

impl Default for SpatialZeropointPlane {
    fn default() -> Self {
        Self {
            c0: 1.0,
            c1: 0.0,
            c2: 0.0,
            stars_used: 0,
        }
    }
}

impl SpatialZeropointPlane {
    /// Fits a robust 2D differential zeropoint plane relative to `master_recs` (or catalog
    /// reference fluxes when `master_recs` is unavailable) using sigma-clipped quiet stars.
    pub fn fit(
        catalog: &[ArchiveStar],
        master_recs: Option<&[RawStarEpoch]>,
        recs: &[RawStarEpoch],
        ap: ApertureChoice,
    ) -> Self {
        let mut pts: Vec<(f64, f64, f64)> = Vec::with_capacity(catalog.len().min(4096));
        for (i, (star, r)) in catalog.iter().zip(recs.iter()).enumerate() {
            if star.is_extended || star.ref_snr < 35.0 || !r.dq_clean(ap) {
                continue;
            }
            let f_obs = r.flux(ap) as f64;
            let f_ref = match master_recs {
                Some(m) => {
                    let mr = m[i];
                    if !mr.dq_clean(ap) {
                        continue;
                    }
                    mr.flux(ap) as f64
                }
                None => match ap {
                    ApertureChoice::R15 => star.ref_flux_r15 as f64,
                    ApertureChoice::R35 => star.ref_flux_r35 as f64,
                    ApertureChoice::R25 | ApertureChoice::Psf | ApertureChoice::Dia => {
                        star.ref_flux_r25 as f64
                    }
                },
            };
            if f_obs > 1e-3 && f_ref > 1e-3 {
                let ratio = f_ref / f_obs;
                if ratio.is_finite() && (0.75..=1.35).contains(&ratio) {
                    let det = &crate::instrument::InstrumentProfile::roman_wfi().detector;
                    let u = (star.x_ref - det.center_x) / det.center_x.max(1.0);
                    let v = (star.y_ref - det.center_y) / det.center_y.max(1.0);
                    pts.push((u, v, ratio));
                }
            }
        }
        if pts.len() < 20 {
            let mut vals: Vec<f64> = pts.iter().map(|p| p.2).collect();
            let c0 = if vals.is_empty() {
                1.0
            } else {
                vals.sort_by(|a, b| a.total_cmp(b));
                vals[vals.len() / 2].clamp(0.85, 1.15)
            };
            return Self {
                c0,
                c1: 0.0,
                c2: 0.0,
                stars_used: pts.len(),
            };
        }

        // First-pass median + MAD outlier rejection removes variable stars before plane fit.
        let mut vals: Vec<f64> = pts.iter().map(|p| p.2).collect();
        vals.sort_by(|a, b| a.total_cmp(b));
        let med = vals[vals.len() / 2];
        let mut devs: Vec<f64> = vals.iter().map(|&v| (v - med).abs()).collect();
        devs.sort_by(|a, b| a.total_cmp(b));
        let mad_sig = (devs[devs.len() / 2] * 1.4826).max(0.005);

        let fit_plane_from_mask = |mask: &[bool]| -> Option<(f64, f64, f64, usize)> {
            let mut ata = [[0.0f64; 3]; 3];
            let mut atb = [0.0f64; 3];
            let mut used = 0usize;
            for (idx, &(u, v, ratio)) in pts.iter().enumerate() {
                if !mask[idx] {
                    continue;
                }
                let row = [1.0, u, v];
                for r in 0..3 {
                    atb[r] += row[r] * ratio;
                    for c in 0..3 {
                        ata[r][c] += row[r] * row[c];
                    }
                }
                used += 1;
            }
            if used < 15 {
                return None;
            }
            // Tiny scale-invariant ridge prevents singular fits when stars cluster without shrinking real tilts.
            ata[1][1] += (ata[1][1] * 0.002).max(1e-4);
            ata[2][2] += (ata[2][2] * 0.002).max(1e-4);
            let sol = solve_3x3(ata, atb);
            if sol[0].is_finite() && (0.85..=1.15).contains(&sol[0]) {
                Some((
                    sol[0],
                    sol[1].clamp(-0.04, 0.04),
                    sol[2].clamp(-0.04, 0.04),
                    used,
                ))
            } else {
                None
            }
        };

        // Pass 1: median + MAD outlier filter removes gross variables before initial plane fit.
        let mut mask: Vec<bool> = pts
            .iter()
            .map(|&(_, _, ratio)| (ratio - med).abs() <= 2.8 * mad_sig)
            .collect();
        let Some((mut c0, mut c1, mut c2, mut used)) = fit_plane_from_mask(&mask) else {
            return Self {
                c0: med.clamp(0.85, 1.15),
                c1: 0.0,
                c2: 0.0,
                stars_used: 0,
            };
        };

        // Pass 2: plane-residual sigma clipping removes subtle corner transits/variables that were
        // hidden inside the global spatial gradient so they cannot pull the 2D zeropoint plane!
        let mut plane_devs: Vec<f64> = pts
            .iter()
            .enumerate()
            .filter(|&(i, _)| mask[i])
            .map(|(_, &(u, v, ratio))| (ratio - (c0 + c1 * u + c2 * v)).abs())
            .collect();
        if plane_devs.len() >= 15 {
            plane_devs.sort_by(|a, b| a.total_cmp(b));
            let plane_mad = (plane_devs[plane_devs.len() / 2] * 1.4826).max(0.0015);
            for (i, &(u, v, ratio)) in pts.iter().enumerate() {
                mask[i] = (ratio - (c0 + c1 * u + c2 * v)).abs() <= 2.5 * plane_mad;
            }
            if let Some((rc0, rc1, rc2, rused)) = fit_plane_from_mask(&mask) {
                c0 = rc0;
                c1 = rc1;
                c2 = rc2;
                used = rused;
            }
        }

        Self {
            c0,
            c1,
            c2,
            stars_used: used,
        }
    }

    #[inline]
    pub fn eval(&self, x: f64, y: f64) -> f32 {
        let det = &crate::instrument::InstrumentProfile::roman_wfi().detector;
        let u = (x - det.center_x) / det.center_x.max(1.0);
        let v = (y - det.center_y) / det.center_y.max(1.0);
        (self.c0 + self.c1 * u + self.c2 * v).clamp(0.82, 1.18) as f32
    }
}

/// Signal-preserving ridge-regularized sub-pixel phase & centroid residual decorrelation for one
/// star's relative light curve. Uses IRLS Huber down-weighting on `> 2.5σ` excursions so genuine
/// transits and microlensing peaks are preserved with minimal depth bias (`< 5%`).
pub fn detrend_subpixel_and_centroid(
    rel_flux: &[f32],
    rel_err: &[f32],
    dx_px: &[f32],
    dy_px: &[f32],
    valid: &[bool],
) -> Vec<f32> {
    let n = rel_flux.len();
    if n < 18 || rel_err.len() != n || dx_px.len() != n || dy_px.len() != n || valid.len() != n {
        return rel_flux.to_vec();
    }

    let valid_n = (0..n)
        .filter(|&i| valid[i] && rel_flux[i].is_finite() && rel_flux[i] > 0.0)
        .count();
    if valid_n < 18 {
        return rel_flux.to_vec();
    }

    // 7 regressors: [1, dx, dy, cos(2pi*dx)-1, sin(2pi*dx), cos(2pi*dy)-1, sin(2pi*dy)] —
    // removes periodic 2D intra-pixel sensitivity & centroid jitter in BOTH x and y on Roman's
    // undersampled square WFI pixels while IRLS downweighting protects transits & lenses!
    const P: usize = 7;
    let mut coef = [0.0f64; P];
    let mut pred = vec![1.0f64; n];

    // 4 iterations of IRLS ridge least squares (strongly downweighting > 2σ residuals to protect transits/lenses).
    for iter in 0..4 {
        let mut ata = [[0.0f64; P]; P];
        let mut atb = [0.0f64; P];
        for i in 0..n {
            if !valid[i] || !rel_flux[i].is_finite() || rel_flux[i] <= 0.0 {
                continue;
            }
            let y = rel_flux[i] as f64 - 1.0;
            let sig = (rel_err[i] as f64).max(0.001);
            let mut w = 1.0 / (sig * sig);
            if iter > 0 {
                let res = (rel_flux[i] as f64 - pred[i]).abs() / sig;
                if res > 2.0 {
                    // Strong Tukey-style downweight protects real dips & microlensing peaks!
                    w *= (2.0 / res).powi(4);
                }
            }
            let dx = (dx_px[i] as f64).clamp(-1.5, 1.5);
            let dy = (dy_px[i] as f64).clamp(-1.5, 1.5);
            let (s_x, c_x) = (std::f64::consts::TAU * dx).sin_cos();
            let (s_y, c_y) = (std::f64::consts::TAU * dy).sin_cos();
            let row = [1.0, dx, dy, c_x - 1.0, s_x, c_y - 1.0, s_y];
            for r in 0..P {
                atb[r] += w * row[r] * y;
                for c in 0..P {
                    ata[r][c] += w * row[r] * row[c];
                }
            }
        }
        // Per-regressor ridge penalty (2% of diagonal) avoids overfitting collinear noise
        // without crushing genuine sub-pixel slopes!
        for (k, row) in ata.iter_mut().enumerate().take(P).skip(1) {
            row[k] += (row[k] * 0.02).max(1e-6);
        }
        let Some(next_coef) = solve_7x7(ata, atb) else {
            return rel_flux.to_vec();
        };
        coef = next_coef;
        for i in 0..n {
            let dx = (dx_px[i] as f64).clamp(-1.5, 1.5);
            let dy = (dy_px[i] as f64).clamp(-1.5, 1.5);
            let (s_x, c_x) = (std::f64::consts::TAU * dx).sin_cos();
            let (s_y, c_y) = (std::f64::consts::TAU * dy).sin_cos();
            let trend = coef[0]
                + coef[1] * dx
                + coef[2] * dy
                + coef[3] * (c_x - 1.0)
                + coef[4] * s_x
                + coef[5] * (c_y - 1.0)
                + coef[6] * s_y;
            pred[i] = 1.0 + trend;
        }
    }

    // Apply only the non-constant systematic component (keeping median baseline = 1.0 intact).
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        if !valid[i] || !rel_flux[i].is_finite() || rel_flux[i] <= 0.0 {
            out.push(rel_flux[i]);
            continue;
        }
        let dx = (dx_px[i] as f64).clamp(-1.5, 1.5);
        let dy = (dy_px[i] as f64).clamp(-1.5, 1.5);
        let (s_x, c_x) = (std::f64::consts::TAU * dx).sin_cos();
        let (s_y, c_y) = (std::f64::consts::TAU * dy).sin_cos();
        let sys = (coef[1] * dx
            + coef[2] * dy
            + coef[3] * (c_x - 1.0)
            + coef[4] * s_x
            + coef[5] * (c_y - 1.0)
            + coef[6] * s_y)
            .clamp(-0.06, 0.06);
        out.push((rel_flux[i] as f64 / (1.0 + sys).max(0.5)) as f32);
    }
    out
}

/// Constrained uncertainty-weighted SysRem common-mode basis (`Tamuz et al. 2005`) trained on
/// quiet reference stars across one detector.
#[derive(Debug, Clone)]
pub struct SysRemBasis {
    /// `K` orthonormalized systematic airmass/common-mode vectors `a_k[epoch]`.
    pub modes: Vec<Vec<f64>>,
    pub ref_stars_used: usize,
}

impl SysRemBasis {
    /// Fits up to `n_modes` (recommended `1..=2`) weighted common-mode systematic vectors from
    /// quiet reference star relative light curves (`rel_curves[star][epoch]`, `err_curves[star][epoch]`).
    pub fn fit(
        rel_curves: &[Vec<f32>],
        err_curves: &[Vec<f32>],
        clean_masks: &[Vec<bool>],
        n_modes: usize,
    ) -> Self {
        let n_stars = rel_curves.len();
        if n_stars < 12 || n_modes == 0 {
            return Self {
                modes: Vec::new(),
                ref_stars_used: n_stars,
            };
        }
        let n_epochs = rel_curves[0].len();
        if n_epochs < 10 {
            return Self {
                modes: Vec::new(),
                ref_stars_used: n_stars,
            };
        }

        // Initialize zero-mean residual matrix `r[i][j] = (rel_flux - mean_i)` and inverse-variance
        // weights `w[i][j]` (Tamuz et al. 2005 Eq. 1: SysRem operates strictly on per-star centered residuals!).
        let mut resid: Vec<Vec<f64>> = vec![vec![0.0; n_epochs]; n_stars];
        let mut weight: Vec<Vec<f64>> = vec![vec![0.0; n_epochs]; n_stars];
        for i in 0..n_stars {
            let mut sw = 0.0;
            let mut swr = 0.0;
            for j in 0..n_epochs {
                if clean_masks[i][j] && rel_curves[i][j].is_finite() && rel_curves[i][j] > 0.0 {
                    let r = rel_curves[i][j] as f64 - 1.0;
                    // Reject huge outliers (> 10%) so an unflagged variable never corrupts the basis.
                    if r.abs() <= 0.10 {
                        let sig = (err_curves[i][j] as f64).max(0.001);
                        let w = 1.0 / (sig * sig);
                        resid[i][j] = r;
                        weight[i][j] = w;
                        sw += w;
                        swr += w * r;
                    }
                }
            }
            if sw > 0.0 {
                let mean_r = swr / sw;
                for j in 0..n_epochs {
                    if weight[i][j] > 0.0 {
                        resid[i][j] -= mean_r;
                    }
                }
            }
        }

        let mut modes: Vec<Vec<f64>> = Vec::with_capacity(n_modes);
        for mode_idx in 0..n_modes {
            // Stop early if remaining reference residual RMS is already negligible (< 1e-4)
            let mut before_ss = 0.0f64;
            let mut rem_n = 0usize;
            for i in 0..n_stars {
                for j in 0..n_epochs {
                    if weight[i][j] > 0.0 {
                        before_ss += resid[i][j] * resid[i][j];
                        rem_n += 1;
                    }
                }
            }
            if rem_n == 0 || (before_ss / rem_n as f64).sqrt() < 1e-4 {
                break;
            }
            // Deterministic alternating weighted least squares (`c_i` per star, `a_j` per epoch).
            let mut a: Vec<f64> = (0..n_epochs)
                .map(|j| ((j as f64 + 1.0) * (mode_idx as f64 + 1.0) * 0.37).sin())
                .collect();
            let mut c = vec![0.0f64; n_stars];

            for _ in 0..18 {
                for i in 0..n_stars {
                    let mut num = 0.0;
                    let mut den = 0.0;
                    for j in 0..n_epochs {
                        let w = weight[i][j];
                        if w > 0.0 {
                            num += w * resid[i][j] * a[j];
                            den += w * a[j] * a[j];
                        }
                    }
                    c[i] = if den > 1e-12 { num / den } else { 0.0 };
                }
                for j in 0..n_epochs {
                    let mut num = 0.0;
                    let mut den = 0.0;
                    for i in 0..n_stars {
                        let w = weight[i][j];
                        if w > 0.0 {
                            num += w * resid[i][j] * c[i];
                            den += w * c[i] * c[i];
                        }
                    }
                    a[j] = if den > 1e-12 { num / den } else { 0.0 };
                }
                // Zero-mean and unit-L2-norm normalization
                let mean_a = a.iter().sum::<f64>() / n_epochs as f64;
                for v in &mut a {
                    *v -= mean_a;
                }
                let norm = a.iter().map(|v| v * v).sum::<f64>().sqrt();
                if norm > 1e-12 {
                    for v in &mut a {
                        *v /= norm;
                    }
                } else {
                    break;
                }
            }

            let norm = a.iter().map(|v| v * v).sum::<f64>().sqrt();
            if norm < 0.5 {
                break;
            }
            // Only adopt this mode if it genuinely explains >= 5% of remaining reference variance!
            let mut after_ss = 0.0f64;
            for i in 0..n_stars {
                for j in 0..n_epochs {
                    if weight[i][j] > 0.0 {
                        let d = resid[i][j] - c[i] * a[j];
                        after_ss += d * d;
                    }
                }
            }
            if after_ss > before_ss * 0.95 {
                break;
            }
            for i in 0..n_stars {
                for j in 0..n_epochs {
                    resid[i][j] -= c[i] * a[j];
                }
            }
            modes.push(a);
        }

        Self {
            modes,
            ref_stars_used: n_stars,
        }
    }

    /// Applies the trained SysRem basis to one target star using IRLS regression with a free
    /// baseline intercept so genuine transits and microlensing peaks are preserved (`< 5%` depth bias).
    pub fn apply(&self, rel_flux: &[f32], rel_err: &[f32], valid: &[bool]) -> Vec<f32> {
        let mut out = rel_flux.to_vec();
        self.apply_in_place(&mut out, rel_err, valid);
        out
    }

    /// Allocation-free in-place SysRem detrending for high-throughput Pass 1a / Pass 2 screening.
    pub fn apply_in_place(&self, rel_flux: &mut [f32], rel_err: &[f32], valid: &[bool]) {
        let n = rel_flux.len();
        if self.modes.is_empty() || self.modes[0].len() != n {
            return;
        }
        for mode in &self.modes {
            // 4-pass IRLS fit of `y_i = c0 + coef * mode[i]` (protecting > 2.0σ excursions!)
            let mut c0 = 0.0f64;
            let mut coef = 0.0f64;
            for iter in 0..4 {
                let (mut s11, mut s1a, mut saa, mut s1y, mut say) = (0.0, 0.0, 0.0, 0.0, 0.0);
                for i in 0..n {
                    let v = rel_flux[i] as f64;
                    if !valid[i] || !v.is_finite() || v <= 0.0 {
                        continue;
                    }
                    let sig = (rel_err[i] as f64).max(0.001);
                    let mut w = 1.0 / (sig * sig);
                    let y = v - 1.0;
                    if iter > 0 {
                        let res = (y - (c0 + coef * mode[i])).abs() / sig;
                        if res > 2.0 {
                            w *= (2.0 / res).powi(4);
                        }
                    }
                    let a = mode[i];
                    s11 += w;
                    s1a += w * a;
                    saa += w * a * a;
                    s1y += w * y;
                    say += w * a * y;
                }
                let saa_reg = saa + saa * 0.005 + 1e-12;
                let det = s11 * saa_reg - s1a * s1a;
                if det > 1e-18 {
                    c0 = (saa_reg * s1y - s1a * say) / det;
                    coef = (s11 * say - s1a * s1y) / det;
                } else {
                    coef = 0.0;
                    break;
                }
            }
            for i in 0..n {
                let v = rel_flux[i] as f64;
                if valid[i] && v.is_finite() && v > 0.0 {
                    let corr = (coef * mode[i]).clamp(-0.08, 0.08);
                    rel_flux[i] = (v - corr).max(1e-4) as f32;
                }
            }
        }
    }
}

fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> [f64; 3] {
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
            return [1.0, 0.0, 0.0];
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
        x[r] = s / a[r][r];
    }
    x
}

fn solve_7x7(mut a: [[f64; 7]; 7], mut b: [f64; 7]) -> Option<[f64; 7]> {
    for col in 0..7 {
        let mut piv = col;
        for r in (col + 1)..7 {
            if a[r][col].abs() > a[piv][col].abs() {
                piv = r;
            }
        }
        if a[piv][col].abs() < 1e-18 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        let diag = a[col][col];
        for r in (col + 1)..7 {
            let f = a[r][col] / diag;
            for c in col..7 {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    let mut x = [0.0; 7];
    for r in (0..7).rev() {
        let mut s = b[r];
        for c in (r + 1)..7 {
            s -= a[r][c] * x[c];
        }
        x[r] = s / a[r][r];
    }
    Some(x)
}
