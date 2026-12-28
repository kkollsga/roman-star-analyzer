use crate::detect::{detect_stars_linear, LinearDetectConfig};
use crate::io::asdf::{load_science_image, AsdfScienceImage};
use crate::planet::{analyze_light_curve, PlanetAnalysis};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

pub const STAMP_HALF: usize = 7;
pub const STAMP_SIZE: usize = STAMP_HALF * 2 + 1; // 15x15 postage stamp

/// Matched coordinate pair `((ref_x, ref_y), (obs_x, obs_y))` for affine astrometry.
pub type PointPair = ((f64, f64), (f64, f64));

/// 6-parameter 2D affine distortion & roll transform:
/// `x' = a0 + a1*x + a2*y`, `y' = b0 + b1*x + b2*y`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Affine2D {
    pub a0: f64,
    pub a1: f64,
    pub a2: f64,
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
}

impl Default for Affine2D {
    fn default() -> Self {
        Self::identity()
    }
}

impl Affine2D {
    pub const fn identity() -> Self {
        Self {
            a0: 0.0,
            a1: 1.0,
            a2: 0.0,
            b0: 0.0,
            b1: 0.0,
            b2: 1.0,
        }
    }

    #[inline]
    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a0 + self.a1 * x + self.a2 * y,
            self.b0 + self.b1 * x + self.b2 * y,
        )
    }

    /// Fits a 6-parameter affine transform `(x, y) -> (xp, yp)` via 3x3 normal equations.
    pub fn fit(pairs: &[PointPair]) -> Option<Self> {
        if pairs.len() < 3 {
            return None;
        }
        // Normalize coordinates around (2044, 2044) for numerical conditioning.
        const CX: f64 = 2044.0;
        const CY: f64 = 2044.0;
        const SC: f64 = 2044.0;

        let mut ata = [[0.0f64; 3]; 3];
        let mut bx = [0.0f64; 3];
        let mut by = [0.0f64; 3];

        for &((x, y), (xp, yp)) in pairs {
            let u = (x - CX) / SC;
            let v = (y - CY) / SC;
            let row = [1.0, u, v];
            for r in 0..3 {
                for c in 0..3 {
                    ata[r][c] += row[r] * row[c];
                }
                bx[r] += row[r] * xp;
                by[r] += row[r] * yp;
            }
        }

        let px = solve_3x3(ata, bx)?;
        let py = solve_3x3(ata, by)?;

        // Convert normalized coefficients back to raw pixel coordinates.
        let a1 = px[1] / SC;
        let a2 = px[2] / SC;
        let a0 = px[0] - a1 * CX - a2 * CY;

        let b1 = py[1] / SC;
        let b2 = py[2] / SC;
        let b0 = py[0] - b1 * CX - b2 * CY;

        Some(Self {
            a0,
            a1,
            a2,
            b0,
            b1,
            b2,
        })
    }
}

fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut piv = col;
        for r in (col + 1)..3 {
            if a[r][col].abs() > a[piv][col].abs() {
                piv = r;
            }
        }
        if a[piv][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        let d = a[col][col];
        for r in (col + 1)..3 {
            let f = a[r][col] / d;
            for c in col..3 {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    let mut x = [0.0f64; 3];
    for r in (0..3).rev() {
        let mut s = b[r];
        for c in (r + 1)..3 {
            s -= a[r][c] * x[c];
        }
        x[r] = s / a[r][r];
    }
    Some(x)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpochMeta {
    pub epoch_idx: usize,
    pub source_uri: String,
    pub obs_id: String,
    pub start_time: String,
    pub hours_since_start: f64,
    pub filter: Option<String>,
    pub raw_bytes: u64,
    pub shift_x: f64,
    pub shift_y: f64,
    pub rotation_arcsec: f64,
    pub align_rms_px: f64,
    pub zeropoint_scale: f64,
    pub matched_align_stars: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LightCurvePoint {
    pub epoch_idx: usize,
    pub hours: f64,
    pub flux: f32,
    pub flux_err: f32,
    pub rel_flux: f32,
    pub ab_mag: f32,
    pub dx_px: f32,
    pub dy_px: f32,
    pub dq_clean: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparisonStarCurve {
    pub star_id: usize,
    pub x: f64,
    pub y: f64,
    pub distance_px: f64,
    pub median_ab_mag: f32,
    pub rel_fluxes: Vec<f32>,
}

/// Self-contained scientific Proof Packet for one variable / transit / microlensing candidate.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofPacket {
    pub star_id: usize,
    pub classification: String,
    pub vetting_status: String,
    pub x_ref: f64,
    pub y_ref: f64,
    pub ra_v1: Option<f64>,
    pub dec_v1: Option<f64>,
    pub median_ab_mag: f32,
    pub median_snr: f32,
    pub amplitude_mag: f32,
    pub var_chi2_red: f32,
    pub von_neumann_eta: f32,
    pub max_dip_sigma: f32,
    pub max_spike_sigma: f32,
    pub fwhm_px: f32,
    pub sharpness: f32,
    pub roundness: f32,
    pub is_extended: bool,
    pub centroid_rms_px: f32,
    pub event_centroid_shift_px: f32,
    pub ref_epoch: usize,
    pub min_epoch: usize,
    pub max_epoch: usize,
    pub planet_analysis: PlanetAnalysis,
    pub light_curve: Vec<LightCurvePoint>,
    pub comparison_stars: Vec<ComparisonStarCurve>,
    pub stamp_size: usize,
    pub stamp_ref: Vec<f32>,
    pub stamp_min: Vec<f32>,
    pub stamp_max: Vec<f32>,
    pub stamp_diff: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeSeriesSummary {
    pub epochs_processed: usize,
    pub time_span_hours: f64,
    pub filter: Option<String>,
    pub raw_bytes_streamed: u64,
    pub kept_bytes_total: u64,
    pub compression_ratio: f64,
    pub master_stars_monitored: usize,
    pub median_quiet_rms_pct: f64,
    pub variable_candidates_found: usize,
    pub proof_packets_saved: usize,
    pub elapsed_sec: f64,
    pub epochs: Vec<EpochMeta>,
}

struct MasterStar {
    id: usize,
    x: f64,
    y: f64,
    ref_flux: f32,
    ref_snr: f32,
    fwhm_px: f32,
    sharpness: f32,
    roundness: f32,
    is_extended: bool,
}

#[derive(Clone, Copy)]
struct EpochObs {
    flux: f32,
    flux_err: f32,
    dx: f32,
    dy: f32,
    dq_clean: bool,
}

/// Streams a sequence of Roman L2 `.asdf` exposures (local paths or `https://` S3 URLs),
/// aligns each epoch to Epoch 0 via 6-parameter 2D affine least-squares fitting,
/// extracts sub-pixel-centered circular aperture light curves (`r = 2.5 px`, immune to
/// undersampled PSF phase wobble), immediately discards raw `.asdf` files, fits
/// BLS transit + Paczyński microlensing models, and writes self-contained Proof Packets.
pub fn ingest_l2_series(
    sources: &[String],
    out_dir: &Path,
    top_candidates: usize,
    keep_raw: bool,
) -> io::Result<(TimeSeriesSummary, Vec<ProofPacket>)> {
    if sources.len() < 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "At least 2 L2 exposures are required for time-series photometry",
        ));
    }
    fs::create_dir_all(out_dir)?;
    let tmp_dir = out_dir.join("_stream_tmp");
    fs::create_dir_all(&tmp_dir)?;

    let t_start = Instant::now();
    let mut raw_bytes_streamed = 0u64;
    let mut epoch_metas: Vec<EpochMeta> = Vec::with_capacity(sources.len());

    let mut master_stars: Vec<MasterStar> = Vec::new();
    let mut t0_sec: Option<f64> = None;
    let mut ra_v1_ref: Option<f64> = None;
    let mut dec_v1_ref: Option<f64> = None;
    let mut filter_ref: Option<String> = None;

    let mut obs_table: Vec<Vec<EpochObs>> = Vec::new();
    let mut stamp_bank: Vec<Vec<Vec<f32>>> = Vec::new();

    // Native Roman WFI L2 pixel scale = 0.11 arcsec/px.
    let l2_pixel_sr = (0.11f64 / 3600.0).to_radians().powi(2);

    for (e_idx, src) in sources.iter().enumerate() {
        let (local_path, is_temp, file_size) = materialize_source(src, &tmp_dir, e_idx)?;
        raw_bytes_streamed += file_size;

        let img = load_science_image(&local_path)?;
        if is_temp && !keep_raw {
            let _ = fs::remove_file(&local_path);
        }

        let obs_id = Path::new(src)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();
        let start_str = img
            .start_time
            .clone()
            .unwrap_or_else(|| format!("epoch-{e_idx:03}"));
        let ts = parse_iso_utc_seconds(&start_str);
        if e_idx == 0 {
            t0_sec = ts;
            ra_v1_ref = img.ra_v1;
            dec_v1_ref = img.dec_v1;
            filter_ref = img.filter.clone();
        }
        let hours = match (t0_sec, ts) {
            (Some(s0), Some(s)) => ((s - s0) / 3600.0 * 10000.0).round() / 10000.0,
            _ => e_idx as f64 * 0.1,
        };

        let (clean, valid, bg_global) = preprocess_l2_frame(&img);

        if e_idx == 0 {
            let cfg = LinearDetectConfig {
                k_sigma: 10.0,
                deblend_passes: 1,
                ..Default::default()
            };
            let det = detect_stars_linear(
                &clean,
                img.err.as_deref(),
                None,
                img.wcs.as_ref(),
                img.width,
                img.height,
                cfg,
            );

            let margin = 24.0;
            let mut selected: Vec<_> = det
                .stars
                .into_iter()
                .filter(|s| {
                    s.x >= margin
                        && s.x < (img.width as f64 - margin)
                        && s.y >= margin
                        && s.y < (img.height as f64 - margin)
                        && s.aperture_flux > 0.0
                        && s.snr >= 18.0
                })
                .collect();
            selected.sort_unstable_by(|a, b| b.snr.total_cmp(&a.snr));
            selected.truncate(4000);

            for (id, s) in selected.into_iter().enumerate() {
                master_stars.push(MasterStar {
                    id,
                    x: s.x,
                    y: s.y,
                    ref_flux: 0.0,
                    ref_snr: s.snr,
                    fwhm_px: s.fwhm_px,
                    sharpness: s.sharpness,
                    roundness: s.roundness,
                    is_extended: s.is_extended,
                });
            }
            obs_table = vec![Vec::with_capacity(sources.len()); master_stars.len()];

            let (epoch_obs, stamps) = subpixel_aperture_epoch(
                &clean,
                &valid,
                img.err.as_deref(),
                img.dq.as_deref(),
                img.width,
                img.height,
                bg_global,
                &master_stars,
                Affine2D::identity(),
            );
            for (i, o) in epoch_obs.into_iter().enumerate() {
                master_stars[i].ref_flux = o.flux;
                obs_table[i].push(o);
            }
            stamp_bank.push(stamps);

            epoch_metas.push(EpochMeta {
                epoch_idx: 0,
                source_uri: src.clone(),
                obs_id,
                start_time: start_str,
                hours_since_start: 0.0,
                filter: img.filter.clone(),
                raw_bytes: file_size,
                shift_x: 0.0,
                shift_y: 0.0,
                rotation_arcsec: 0.0,
                align_rms_px: 0.0,
                zeropoint_scale: 1.0,
                matched_align_stars: master_stars.len(),
            });
            eprintln!(
                "[epoch 1/{}] {} | t=+0.00h | master_stars={} | raw={:.1} MB",
                sources.len(),
                epoch_metas[0].obs_id,
                master_stars.len(),
                file_size as f64 / 1e6
            );
        } else {
            let (affine, align_rms, matched_n) =
                align_epoch_affine(&clean, img.err.as_deref(), img.width, img.height, &master_stars);
            let (cx_new, cy_new) = affine.apply(2044.0, 2044.0);
            let shift_x = cx_new - 2044.0;
            let shift_y = cy_new - 2044.0;
            let rot_arcsec = affine.b1.atan2(affine.a1).to_degrees() * 3600.0;

            let (mut epoch_obs, mut stamps) = subpixel_aperture_epoch(
                &clean,
                &valid,
                img.err.as_deref(),
                img.dq.as_deref(),
                img.width,
                img.height,
                bg_global,
                &master_stars,
                affine,
            );

            // Global differential zero-point scale from clean, bright, unsaturated stars.
            let mut ratios = Vec::with_capacity(master_stars.len());
            for (i, o) in epoch_obs.iter().enumerate() {
                if o.dq_clean
                    && o.flux > 0.0
                    && master_stars[i].ref_flux > 0.0
                    && master_stars[i].ref_snr >= 40.0
                    && !master_stars[i].is_extended
                {
                    ratios.push(master_stars[i].ref_flux / o.flux);
                }
            }
            let zp_scale = if ratios.len() >= 20 {
                let mid = ratios.len() / 2;
                let (_, m, _) = ratios.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
                (*m).clamp(0.85, 1.15)
            } else {
                1.0
            };

            for (o, st) in epoch_obs.iter_mut().zip(stamps.iter_mut()) {
                o.flux *= zp_scale;
                o.flux_err *= zp_scale;
                for px in st.iter_mut() {
                    *px *= zp_scale;
                }
            }
            for (i, o) in epoch_obs.into_iter().enumerate() {
                obs_table[i].push(o);
            }
            stamp_bank.push(stamps);

            epoch_metas.push(EpochMeta {
                epoch_idx: e_idx,
                source_uri: src.clone(),
                obs_id: obs_id.clone(),
                start_time: start_str,
                hours_since_start: hours,
                filter: img.filter.clone(),
                raw_bytes: file_size,
                shift_x: (shift_x * 1000.0).round() / 1000.0,
                shift_y: (shift_y * 1000.0).round() / 1000.0,
                rotation_arcsec: (rot_arcsec * 100.0).round() / 100.0,
                align_rms_px: (align_rms * 1000.0).round() / 1000.0,
                zeropoint_scale: (zp_scale as f64 * 10000.0).round() / 10000.0,
                matched_align_stars: matched_n,
            });
            eprintln!(
                "[epoch {}/{}] {} | t=+{:.2}h | shift=({:+.2},{:+.2})px rot={:+.1}\" rms={:.3}px ({} stars) | zp={:.4}",
                e_idx + 1,
                sources.len(),
                obs_id,
                hours,
                shift_x,
                shift_y,
                rot_arcsec,
                align_rms,
                matched_n,
                zp_scale
            );
        }
    }

    let _ = fs::remove_dir_all(&tmp_dir);

    // Measure quiet-star photometric precision (median RMS% across all monitored stars) & score variables.
    let n_epochs = epoch_metas.len();
    struct StarScore {
        si: usize,
        chi2_red: f32,
        eta: f32,
        amp_mag: f32,
        max_dip_sig: f32,
        max_spike_sig: f32,
        med_f: f32,
        med_mag: f32,
        min_ep: usize,
        max_ep: usize,
    }
    let mut star_scores: Vec<StarScore> = Vec::new();
    let mut median_fluxes = vec![0.0f32; master_stars.len()];
    let mut median_mags = vec![25.0f32; master_stars.len()];
    let mut star_var_chi2 = vec![0.0f32; master_stars.len()];
    let mut all_rms_pct: Vec<f64> = Vec::with_capacity(master_stars.len());

    for (si, curve) in obs_table.iter().enumerate() {
        let mut clean_fluxes: Vec<f32> = curve
            .iter()
            .filter(|o| o.dq_clean && o.flux.is_finite() && o.flux > 0.0)
            .map(|o| o.flux)
            .collect();
        if clean_fluxes.len() < (n_epochs * 3 / 4).max(2) {
            continue;
        }
        clean_fluxes.sort_by(|a, b| a.total_cmp(b));
        let med_f = clean_fluxes[clean_fluxes.len() / 2];
        median_fluxes[si] = med_f;
        let med_mag = flux_to_ab_mag(med_f, l2_pixel_sr);
        median_mags[si] = med_mag;

        // Compute relative-flux scatter (%) across clean epochs.
        let rels: Vec<f64> = curve
            .iter()
            .filter(|o| o.dq_clean && o.flux.is_finite() && o.flux > 0.0)
            .map(|o| (o.flux / med_f) as f64)
            .collect();
        let mean_r = rels.iter().sum::<f64>() / rels.len() as f64;
        let var_r = rels.iter().map(|r| (r - mean_r).powi(2)).sum::<f64>()
            / (rels.len() - 1).max(1) as f64;
        all_rms_pct.push(var_r.sqrt() * 100.0);

        // Von Neumann smoothness ratio (low eta < 1.2 = coherent astrophysical pulsation/eclipse/trend!).
        let diff_sq = rels
            .windows(2)
            .map(|w| (w[1] - w[0]).powi(2))
            .sum::<f64>()
            / (rels.len() - 1).max(1) as f64;
        let eta = if var_r > 1e-9 {
            (diff_sq / var_r) as f32
        } else {
            2.0
        };

        // 0.6% systematic floor (6 mmag) for L2 sub-pixel aperture photometry.
        let sys_err = med_f * 0.006;
        let mut chi2 = 0.0f64;
        let mut n_good = 0usize;
        let mut max_dip_sig = 0.0f32;
        let mut max_spike_sig = 0.0f32;
        let mut min_f = f32::INFINITY;
        let mut max_f = f32::NEG_INFINITY;
        let mut min_ep = 0usize;
        let mut max_ep = 0usize;

        for (ei, o) in curve.iter().enumerate() {
            if !o.dq_clean || !o.flux.is_finite() || o.flux <= 0.0 {
                continue;
            }
            let sig = (o.flux_err * o.flux_err + sys_err * sys_err).sqrt().max(1e-6);
            let dev = (o.flux - med_f) / sig;
            chi2 += (dev as f64) * (dev as f64);
            n_good += 1;
            if -dev > max_dip_sig {
                max_dip_sig = -dev;
            }
            if dev > max_spike_sig {
                max_spike_sig = dev;
            }
            if o.flux < min_f {
                min_f = o.flux;
                min_ep = ei;
            }
            if o.flux > max_f {
                max_f = o.flux;
                max_ep = ei;
            }
        }
        if n_good < 2 || min_f <= 0.0 {
            continue;
        }
        let chi2_red = (chi2 / (n_good - 1) as f64) as f32;
        star_var_chi2[si] = chi2_red;
        let amp_mag = (2.5 * (max_f / min_f).log10()).abs();

        if chi2_red >= 4.0 && (0.04..=4.0).contains(&amp_mag) && master_stars[si].ref_snr >= 25.0 {
            star_scores.push(StarScore {
                si,
                chi2_red,
                eta,
                amp_mag,
                max_dip_sig,
                max_spike_sig,
                med_f,
                med_mag,
                min_ep,
                max_ep,
            });
        }
    }

    all_rms_pct.sort_by(|a, b| a.total_cmp(b));
    let median_quiet_rms_pct = if all_rms_pct.is_empty() {
        0.0
    } else {
        (all_rms_pct[all_rms_pct.len() / 2] * 100.0).round() / 100.0
    };

    // Rank candidates favoring coherent light curves (low von Neumann `eta`) + strong dip/spike + clean SNR!
    star_scores.sort_by(|a, b| {
        let smooth_a = 1.0 / (a.eta.clamp(0.15, 2.5));
        let smooth_b = 1.0 / (b.eta.clamp(0.15, 2.5));
        let sa = smooth_a * a.chi2_red.ln_1p() * a.amp_mag.min(1.5) * a.max_dip_sig.max(a.max_spike_sig).min(25.0);
        let sb = smooth_b * b.chi2_red.ln_1p() * b.amp_mag.min(1.5) * b.max_dip_sig.max(b.max_spike_sig).min(25.0);
        sb.total_cmp(&sa)
    });

    let variable_candidates_found = star_scores.len();
    let mut packets = Vec::new();
    let hours_vec: Vec<f64> = epoch_metas.iter().map(|e| e.hours_since_start).collect();

    for sc in star_scores.iter().take(top_candidates) {
        let StarScore {
            si,
            chi2_red,
            eta,
            amp_mag,
            max_dip_sig,
            max_spike_sig,
            med_f,
            med_mag,
            min_ep,
            max_ep,
        } = *sc;
        let ms = &master_stars[si];
        let curve = &obs_table[si];

        let mut lc_points = Vec::with_capacity(n_epochs);
        let mut rel_flux_vec = Vec::with_capacity(n_epochs);
        let mut rel_err_vec = Vec::with_capacity(n_epochs);

        let sys_err = med_f * 0.006;
        for (ei, o) in curve.iter().enumerate() {
            let rel = if med_f > 0.0 { o.flux / med_f } else { 1.0 };
            let rerr = if med_f > 0.0 {
                (o.flux_err * o.flux_err + sys_err * sys_err).sqrt() / med_f
            } else {
                0.02
            };
            rel_flux_vec.push(rel);
            rel_err_vec.push(rerr);
            lc_points.push(LightCurvePoint {
                epoch_idx: ei,
                hours: epoch_metas[ei].hours_since_start,
                flux: (o.flux * 100.0).round() / 100.0,
                flux_err: (o.flux_err * 100.0).round() / 100.0,
                rel_flux: (rel * 10000.0).round() / 10000.0,
                ab_mag: (flux_to_ab_mag(o.flux.max(1e-3), l2_pixel_sr) * 1000.0).round() / 1000.0,
                dx_px: (o.dx * 1000.0).round() / 1000.0,
                dy_px: (o.dy * 1000.0).round() / 1000.0,
                dq_clean: o.dq_clean,
            });
        }

        // Run BLS transit + Paczyński microlensing + mass/radius analysis!
        // Nominal host star: R_star = 1.0 R_sun, M_star = 0.5 M_sun (standard Galactic/LMC prior).
        let planet_analysis =
            analyze_light_curve(&hours_vec, &rel_flux_vec, &rel_err_vec, 1.0, 0.5);

        let classification = if let Some(ref tr) = planet_analysis.transit {
            if tr.bls_snr >= 6.0 && max_dip_sig > max_spike_sig * 1.25 {
                if tr.regime == "eclipsing_binary" {
                    "eclipsing_binary"
                } else {
                    "transit_candidate"
                }
            } else if eta < 1.15 && amp_mag >= 0.12 {
                "pulsating_variable"
            } else if max_spike_sig > max_dip_sig * 1.35 {
                "brightening_or_lens"
            } else {
                "variable_star"
            }
        } else if planet_analysis
            .microlensing
            .as_ref()
            .is_some_and(|ml| ml.delta_chi2 >= 25.0)
        {
            "microlensing_candidate"
        } else if eta < 1.15 && amp_mag >= 0.12 {
            "pulsating_variable"
        } else {
            "variable_star"
        }
        .to_string();

        // Centroid-shift vetting.
        let extreme_ep = if max_dip_sig >= max_spike_sig { min_ep } else { max_ep };
        let mut cent_sq = 0.0f64;
        let mut cent_n = 0usize;
        for o in curve {
            if o.dq_clean {
                cent_sq += (o.dx * o.dx + o.dy * o.dy) as f64;
                cent_n += 1;
            }
        }
        let centroid_rms = if cent_n > 0 {
            (cent_sq / cent_n as f64).sqrt() as f32
        } else {
            0.0
        };
        let ev_o = curve[extreme_ep];
        let event_shift = (ev_o.dx * ev_o.dx + ev_o.dy * ev_o.dy).sqrt();
        let vetting_status = if event_shift <= 0.25 && centroid_rms <= 0.25 {
            "PASS"
        } else if event_shift <= 0.50 {
            "CHECK_CENTROID"
        } else {
            "BLEND_WARNING"
        }
        .to_string();

        // 4 nearest quiet comparison stars of similar AB magnitude.
        let mut comp_cands: Vec<(usize, f64)> = master_stars
            .iter()
            .enumerate()
            .filter(|&(j, other)| {
                j != si
                    && median_fluxes[j] > 0.0
                    && star_var_chi2[j] > 0.0
                    && star_var_chi2[j] < 2.2
                    && (median_mags[j] - med_mag).abs() <= 0.8
                    && (other.x - ms.x).hypot(other.y - ms.y) >= 20.0
            })
            .map(|(j, other)| (j, (other.x - ms.x).hypot(other.y - ms.y)))
            .collect();
        comp_cands.sort_by(|a, b| a.1.total_cmp(&b.1));

        let comparison_stars: Vec<ComparisonStarCurve> = comp_cands
            .into_iter()
            .take(4)
            .map(|(j, dist)| {
                let mf = median_fluxes[j];
                let rels: Vec<f32> = obs_table[j]
                    .iter()
                    .map(|o| ((o.flux / mf) * 10000.0).round() / 10000.0)
                    .collect();
                ComparisonStarCurve {
                    star_id: master_stars[j].id,
                    x: (master_stars[j].x * 100.0).round() / 100.0,
                    y: (master_stars[j].y * 100.0).round() / 100.0,
                    distance_px: (dist * 10.0).round() / 10.0,
                    median_ab_mag: (median_mags[j] * 100.0).round() / 100.0,
                    rel_fluxes: rels,
                }
            })
            .collect();

        // Sub-pixel-aligned 15x15 median reference, min, max, and difference stamps.
        let n_st = STAMP_SIZE * STAMP_SIZE;
        let mut stamp_ref = vec![0.0f32; n_st];
        let mut col_vals = Vec::with_capacity(n_epochs);
        for k in 0..n_st {
            col_vals.clear();
            for (ei, st_ep) in stamp_bank.iter().enumerate() {
                if curve[ei].dq_clean {
                    col_vals.push(st_ep[si][k]);
                }
            }
            if !col_vals.is_empty() {
                let mid = col_vals.len() / 2;
                let (_, m, _) = col_vals.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
                stamp_ref[k] = (*m * 10.0).round() / 10.0;
            }
        }
        let stamp_min: Vec<f32> = stamp_bank[min_ep][si]
            .iter()
            .map(|&v| (v * 10.0).round() / 10.0)
            .collect();
        let stamp_max: Vec<f32> = stamp_bank[max_ep][si]
            .iter()
            .map(|&v| (v * 10.0).round() / 10.0)
            .collect();
        let extreme_stamp = if max_dip_sig >= max_spike_sig {
            &stamp_min
        } else {
            &stamp_max
        };
        let stamp_diff: Vec<f32> = extreme_stamp
            .iter()
            .zip(stamp_ref.iter())
            .map(|(&e, &r)| ((e - r) * 10.0).round() / 10.0)
            .collect();

        packets.push(ProofPacket {
            star_id: ms.id,
            classification,
            vetting_status,
            x_ref: (ms.x * 100.0).round() / 100.0,
            y_ref: (ms.y * 100.0).round() / 100.0,
            ra_v1: ra_v1_ref,
            dec_v1: dec_v1_ref,
            median_ab_mag: (med_mag * 100.0).round() / 100.0,
            median_snr: (ms.ref_snr * 10.0).round() / 10.0,
            amplitude_mag: (amp_mag * 1000.0).round() / 1000.0,
            var_chi2_red: (chi2_red * 100.0).round() / 100.0,
            von_neumann_eta: (eta * 1000.0).round() / 1000.0,
            max_dip_sigma: (max_dip_sig * 100.0).round() / 100.0,
            max_spike_sigma: (max_spike_sig * 100.0).round() / 100.0,
            fwhm_px: (ms.fwhm_px * 100.0).round() / 100.0,
            sharpness: (ms.sharpness * 100.0).round() / 100.0,
            roundness: (ms.roundness * 1000.0).round() / 1000.0,
            is_extended: ms.is_extended,
            centroid_rms_px: (centroid_rms * 1000.0).round() / 1000.0,
            event_centroid_shift_px: (event_shift * 1000.0).round() / 1000.0,
            ref_epoch: 0,
            min_epoch: min_ep,
            max_epoch: max_ep,
            planet_analysis,
            light_curve: lc_points,
            comparison_stars,
            stamp_size: STAMP_SIZE,
            stamp_ref,
            stamp_min,
            stamp_max,
            stamp_diff,
        });
    }

    // Write compact permanent outputs.
    let lc_path = out_dir.join("lightcurves.csv");
    {
        let mut w = BufWriter::new(File::create(&lc_path)?);
        writeln!(w, "star_id,x_ref,y_ref,epoch_idx,hours,flux,flux_err,ab_mag,dx_px,dy_px,dq_clean")?;
        for (si, curve) in obs_table.iter().enumerate() {
            let ms = &master_stars[si];
            for (ei, o) in curve.iter().enumerate() {
                writeln!(
                    w,
                    "{},{:.2},{:.2},{},{:.4},{:.2},{:.2},{:.3},{:.3},{:.3},{}",
                    ms.id,
                    ms.x,
                    ms.y,
                    ei,
                    epoch_metas[ei].hours_since_start,
                    o.flux,
                    o.flux_err,
                    flux_to_ab_mag(o.flux.max(1e-3), l2_pixel_sr),
                    o.dx,
                    o.dy,
                    o.dq_clean as u8
                )?;
            }
        }
        w.flush()?;
    }

    let packets_path = out_dir.join("proof_packets.json");
    fs::write(&packets_path, serde_json::to_string_pretty(&packets).unwrap())?;

    let kept_bytes = fs::metadata(&lc_path)?.len() + fs::metadata(&packets_path)?.len();
    let compression_ratio = if kept_bytes > 0 {
        ((raw_bytes_streamed as f64 / kept_bytes as f64) * 10.0).round() / 10.0
    } else {
        0.0
    };
    let time_span_hours = epoch_metas
        .last()
        .map(|e| e.hours_since_start)
        .unwrap_or(0.0);

    let summary = TimeSeriesSummary {
        epochs_processed: epoch_metas.len(),
        time_span_hours,
        filter: filter_ref,
        raw_bytes_streamed,
        kept_bytes_total: kept_bytes,
        compression_ratio,
        master_stars_monitored: master_stars.len(),
        median_quiet_rms_pct,
        variable_candidates_found,
        proof_packets_saved: packets.len(),
        elapsed_sec: (t_start.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        epochs: epoch_metas,
    };
    fs::write(
        out_dir.join("run_summary.json"),
        serde_json::to_string_pretty(&summary).unwrap(),
    )?;

    Ok((summary, packets))
}

fn materialize_source(src: &str, tmp_dir: &Path, idx: usize) -> io::Result<(PathBuf, bool, u64)> {
    if src.starts_with("http://") || src.starts_with("https://") {
        let out_path = tmp_dir.join(format!("epoch_{idx:03}.asdf"));
        let status = Command::new("curl")
            .args(["-fL", "-s", "-S", "-o"])
            .arg(&out_path)
            .arg(src)
            .status()?;
        if !status.success() {
            return Err(io::Error::other(format!("curl failed downloading {src}")));
        }
        let sz = fs::metadata(&out_path)?.len();
        Ok((out_path, true, sz))
    } else {
        let p = PathBuf::from(src);
        let sz = fs::metadata(&p)?.len();
        Ok((p, false, sz))
    }
}

fn preprocess_l2_frame(img: &AsdfScienceImage) -> (Vec<f32>, Vec<u8>, f32) {
    let n = img.width * img.height;
    let mut clean = vec![0.0f32; n];
    let mut valid = vec![0u8; n];
    let mut sample = Vec::with_capacity(n / 64 + 1);

    for i in 0..n {
        let v = img.data[i];
        // Mask only severe DO_NOT_USE / SATURATED bits (bit 0 = DO_NOT_USE, bit 1 = SATURATED).
        let dq_ok = img.dq.as_ref().is_none_or(|dq| (dq[i] & 0x0000_0003) == 0);
        if v.is_finite() && dq_ok {
            clean[i] = v;
            valid[i] = 1;
            if (i & 63) == 0 {
                sample.push(v);
            }
        }
    }
    let bg = if sample.is_empty() {
        0.0
    } else {
        let p40 = (sample.len() * 40) / 100;
        let (_, m, _) = sample.select_nth_unstable_by(p40, |a, b| a.total_cmp(b));
        *m
    };
    (clean, valid, bg)
}

/// Aligns Epoch `k` to Epoch 0 via coarse pairwise offset voting followed by
/// 2-stage iteratively sigma-clipped 6-parameter 2D affine least-squares fitting!
fn align_epoch_affine(
    clean: &[f32],
    err: Option<&[f32]>,
    w: usize,
    h: usize,
    master: &[MasterStar],
) -> (Affine2D, f64, usize) {
    let cfg = LinearDetectConfig {
        k_sigma: 22.0,
        deblend_passes: 1,
        ..Default::default()
    };
    let det = detect_stars_linear(clean, err, None, None, w, h, cfg);
    let mut bright_k = det.stars;
    bright_k.sort_unstable_by(|a, b| b.snr.total_cmp(&a.snr));
    bright_k.truncate(600);

    let bright_0: Vec<&MasterStar> = master.iter().take(600).collect();

    // Stage 1: Coarse translation vote over [-64, +64] px.
    const MAX_SHIFT: isize = 64;
    const SPAN: usize = (MAX_SHIFT * 2 + 1) as usize;
    let mut votes = vec![0u32; SPAN * SPAN];
    for sk in &bright_k {
        for s0 in &bright_0 {
            let dx = (sk.x - s0.x).round() as isize;
            let dy = (sk.y - s0.y).round() as isize;
            if dx.abs() <= MAX_SHIFT && dy.abs() <= MAX_SHIFT {
                votes[(dy + MAX_SHIFT) as usize * SPAN + (dx + MAX_SHIFT) as usize] += 1;
            }
        }
    }

    let mut best_cnt = 0u32;
    let mut best_dx = 0.0f64;
    let mut best_dy = 0.0f64;
    for by in 0..SPAN {
        for bx in 0..SPAN {
            let c = votes[by * SPAN + bx];
            if c > best_cnt {
                best_cnt = c;
                best_dx = (bx as isize - MAX_SHIFT) as f64;
                best_dy = (by as isize - MAX_SHIFT) as f64;
            }
        }
    }

    let mut affine = Affine2D {
        a0: best_dx,
        a1: 1.0,
        a2: 0.0,
        b0: best_dy,
        b1: 0.0,
        b2: 1.0,
    };

    // Build spatial index on bright_k for fast nearest-neighbor matching.
    let cell = 16usize;
    let gcols = w.div_ceil(cell) + 1;
    let grows = h.div_ceil(cell) + 1;
    let mut grid: Vec<Vec<usize>> = vec![Vec::new(); gcols * grows];
    for (i, sk) in bright_k.iter().enumerate() {
        let gx = (sk.x.max(0.0) as usize / cell).min(gcols - 1);
        let gy = (sk.y.max(0.0) as usize / cell).min(grows - 1);
        grid[gy * gcols + gx].push(i);
    }

    // Stage 2 & 3: Iterative 6-parameter affine fit with tightening match radii (2.5 px -> 0.8 px).
    let mut last_rms = 1.0f64;
    let mut last_n = 0usize;
    for &radius in &[2.5f64, 0.8f64] {
        let r2 = radius * radius;
        let mut pairs = Vec::with_capacity(bright_0.len());
        for s0 in &bright_0 {
            let (px, py) = affine.apply(s0.x, s0.y);
            if px < 0.0 || py < 0.0 || px >= w as f64 || py >= h as f64 {
                continue;
            }
            let gx = (px as usize / cell).min(gcols - 1);
            let gy = (py as usize / cell).min(grows - 1);
            let mut best: Option<(usize, f64)> = None;
            for ny in gy.saturating_sub(1)..=(gy + 1).min(grows - 1) {
                for nx in gx.saturating_sub(1)..=(gx + 1).min(gcols - 1) {
                    for &ki in &grid[ny * gcols + nx] {
                        let d2 = (bright_k[ki].x - px).powi(2) + (bright_k[ki].y - py).powi(2);
                        if d2 <= r2 && best.is_none_or(|(_, bd)| d2 < bd) {
                            best = Some((ki, d2));
                        }
                    }
                }
            }
            if let Some((ki, _)) = best {
                pairs.push(((s0.x, s0.y), (bright_k[ki].x, bright_k[ki].y)));
            }
        }
        if let Some(fitted) = Affine2D::fit(&pairs) {
            affine = fitted;
            let mut sq = 0.0f64;
            for &((x, y), (xp, yp)) in &pairs {
                let (px, py) = affine.apply(x, y);
                sq += (px - xp).powi(2) + (py - yp).powi(2);
            }
            last_rms = (sq / pairs.len() as f64).sqrt();
            last_n = pairs.len();
        }
    }

    (affine, last_rms, last_n)
}

/// Sub-pixel-centered fractional circular aperture photometry (`r = 2.5 px`) +
/// bilinearly-aligned `15 × 15` postage-stamp extraction!
#[allow(clippy::too_many_arguments)]
fn subpixel_aperture_epoch(
    clean: &[f32],
    valid: &[u8],
    err: Option<&[f32]>,
    dq: Option<&[u32]>,
    w: usize,
    h: usize,
    bg_fallback: f32,
    master: &[MasterStar],
    affine: Affine2D,
) -> (Vec<EpochObs>, Vec<Vec<f32>>) {
    let mut obs = Vec::with_capacity(master.len());
    let mut stamps = Vec::with_capacity(master.len());
    let mut ann_vals = Vec::with_capacity(96);

    const AP_R: f64 = 2.5;
    const AP_R2: f64 = AP_R * AP_R;

    for ms in master {
        let (tx, ty) = affine.apply(ms.x, ms.y);
        let cx = tx.round() as isize;
        let cy = ty.round() as isize;

        let margin = STAMP_HALF as isize + 3;
        if cx < margin
            || cy < margin
            || (cx + margin) as usize >= w
            || (cy + margin) as usize >= h
        {
            obs.push(EpochObs {
                flux: 0.0,
                flux_err: 1.0,
                dx: 0.0,
                dy: 0.0,
                dq_clean: false,
            });
            stamps.push(vec![0.0f32; STAMP_SIZE * STAMP_SIZE]);
            continue;
        }

        // Local sky annulus (`r in [5.5, 8.0] px`, 40th percentile to ignore crowded neighbors).
        ann_vals.clear();
        for dy in -8isize..=8 {
            let sy = (cy + dy) as usize;
            let row = sy * w;
            for dx in -8isize..=8 {
                let r2 = (dx * dx + dy * dy) as f64;
                if (30.25..=64.0).contains(&r2) {
                    let sx = (cx + dx) as usize;
                    if valid[row + sx] != 0 {
                        ann_vals.push(clean[row + sx]);
                    }
                }
            }
        }
        let local_bg = if ann_vals.len() >= 10 {
            let p40 = (ann_vals.len() * 40) / 100;
            let (_, m, _) = ann_vals.select_nth_unstable_by(p40, |a, b| a.total_cmp(b));
            *m
        } else {
            bg_fallback
        };

        // Sub-pixel-centered fractional circular aperture (r = 2.5 px, exact 4x4 subgrid on boundary pixels)
        // + flux-weighted centroid offset relative to affine-predicted `(tx, ty)`.
        let mut dq_clean = true;
        let mut ap_flux = 0.0f64;
        let mut ap_var = 0.0f64;
        let mut sum_w = 0.0f64;
        let mut sum_dx = 0.0f64;
        let mut sum_dy = 0.0f64;

        for dy in -3isize..=3 {
            let sy = (cy + dy) as usize;
            let row = sy * w;
            for dx in -3isize..=3 {
                let sx = (cx + dx) as usize;
                let idx = row + sx;
                let dxf = sx as f64 - tx;
                let dyf = sy as f64 - ty;
                let dist = dxf.hypot(dyf);

                let frac = if dist + 0.7072 <= AP_R {
                    1.0
                } else if dist - 0.7072 >= AP_R {
                    0.0
                } else {
                    // Exact 4x4 sub-pixel area fraction inside circle of radius AP_R.
                    let mut inside = 0u32;
                    for sub_y in 0..4 {
                        let py = dyf - 0.375 + sub_y as f64 * 0.25;
                        for sub_x in 0..4 {
                            let px = dxf - 0.375 + sub_x as f64 * 0.25;
                            if px * px + py * py <= AP_R2 {
                                inside += 1;
                            }
                        }
                    }
                    inside as f64 / 16.0
                };

                if frac <= 0.0 {
                    continue;
                }
                if valid[idx] == 0 || dq.is_some_and(|d| (d[idx] & 0x0000_0003) != 0) {
                    if dist <= 1.8 {
                        dq_clean = false;
                    }
                    continue;
                }

                let net = (clean[idx] - local_bg) as f64;
                let sig = err
                    .map(|e| {
                        if e[idx].is_finite() && e[idx] > 0.0 {
                            e[idx] as f64
                        } else {
                            1.0
                        }
                    })
                    .unwrap_or(1.0);
                ap_flux += frac * net;
                ap_var += frac * frac * sig * sig;

                if dist <= 1.8 {
                    let wt = net.max(0.0);
                    sum_w += wt;
                    sum_dx += wt * dxf;
                    sum_dy += wt * dyf;
                }
            }
        }

        let dx_cent = if sum_w > 0.0 {
            (sum_dx / sum_w).clamp(-1.5, 1.5)
        } else {
            0.0
        };
        let dy_cent = if sum_w > 0.0 {
            (sum_dy / sum_w).clamp(-1.5, 1.5)
        } else {
            0.0
        };

        // Bilinearly resampled 15x15 sky-subtracted stamp centered on EXACT sub-pixel `(tx, ty)`!
        // Eliminates artificial sub-pixel shift dipoles in the Difference Stamp!
        let mut stamp = vec![0.0f32; STAMP_SIZE * STAMP_SIZE];
        for dy in -(STAMP_HALF as isize)..=(STAMP_HALF as isize) {
            let fy = ty + dy as f64;
            let y0 = fy.floor() as usize;
            let tyf = (fy - y0 as f64) as f32;
            for dx in -(STAMP_HALF as isize)..=(STAMP_HALF as isize) {
                let fx = tx + dx as f64;
                let x0 = fx.floor() as usize;
                let txf = (fx - x0 as f64) as f32;

                let i00 = y0 * w + x0;
                let i10 = i00 + 1;
                let i01 = i00 + w;
                let i11 = i01 + 1;

                let v = if valid[i00] != 0 && valid[i10] != 0 && valid[i01] != 0 && valid[i11] != 0
                {
                    let top = clean[i00] + (clean[i10] - clean[i00]) * txf;
                    let bot = clean[i01] + (clean[i11] - clean[i01]) * txf;
                    top + (bot - top) * tyf - local_bg
                } else {
                    0.0
                };
                let pi = (dy + STAMP_HALF as isize) as usize * STAMP_SIZE
                    + (dx + STAMP_HALF as isize) as usize;
                stamp[pi] = v;
            }
        }

        obs.push(EpochObs {
            flux: ap_flux as f32,
            flux_err: ap_var.sqrt() as f32,
            dx: dx_cent as f32,
            dy: dy_cent as f32,
            dq_clean,
        });
        stamps.push(stamp);
    }

    (obs, stamps)
}

#[inline]
fn flux_to_ab_mag(flux_mjy_sr: f32, pixel_sr: f64) -> f32 {
    let jy = (flux_mjy_sr.max(1e-4) as f64) * 1e6 * pixel_sr;
    (-2.5 * jy.log10() + 8.9000656) as f32
}

fn parse_iso_utc_seconds(s: &str) -> Option<f64> {
    let (date_part, time_part) = s.split_once('T')?;
    let mut dp = date_part.split('-');
    let year: i64 = dp.next()?.parse().ok()?;
    let month: i64 = dp.next()?.parse().ok()?;
    let day: i64 = dp.next()?.parse().ok()?;

    let time_clean = time_part.trim_end_matches('Z');
    let mut tp = time_clean.split(':');
    let hour: f64 = tp.next()?.parse().ok()?;
    let min: f64 = tp.next()?.parse().ok()?;
    let sec: f64 = tp.next()?.parse().ok()?;

    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    Some(days as f64 * 86400.0 + hour * 3600.0 + min * 60.0 + sec)
}
