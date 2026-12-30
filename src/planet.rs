use serde::{Deserialize, Serialize};

/// Transit fit & exploratory planet-size estimate from a strictly masked light curve.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitFit {
    /// Best-fit transit mid-time (hours since epoch 0).
    pub t_mid_hr: f64,
    /// Best-fit transit duration (hours).
    pub duration_hr: f64,
    /// Period in hours (`None` for single-transit event within current time span).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_hr: Option<f64>,
    /// Measured fractional flux depth `(F_out - F_in) / F_out`.
    pub depth: f64,
    /// Two-sample weighted box detection significance in sigma.
    pub bls_snr: f64,
    /// Number of valid (`dq_clean`) epochs inside the fitted transit window.
    pub valid_in_transit: usize,
    /// Odd vs. even transit depth ratio (periodic fits only; ~1.0 for real planets).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub odd_even_ratio: Option<f64>,
    /// Direct radius ratio `sqrt(depth)` (assuming negligible blend dilution).
    pub rp_over_rs: f64,
    /// Exploratory planet radius in Earth radii (assuming `assumed_host_r_sun`).
    pub est_radius_earth: f64,
    /// Exploratory planet radius in Jupiter radii.
    pub est_radius_jupiter: f64,
    /// Exploratory approximate mass in Earth masses (Chen & Kipping 2017 deterministic median).
    pub est_mass_earth: f64,
    /// Exploratory approximate mass in Jupiter masses.
    pub est_mass_jupiter: f64,
    /// Assumed host star radius in solar radii used for exploratory conversion.
    pub assumed_host_r_sun: f64,
    /// Physical regime (`terrestrial`, `sub_neptune`, `neptune`, `jupiter`, `eclipsing_binary`).
    pub regime: String,
    /// Model relative flux evaluated at every observation timestamp (for plotting overlay).
    pub model_rel_flux: Vec<f32>,
}

/// Blended Paczyński point-source point-lens gravitational microlensing fit:
/// `F(t) = F_s * A(t; t0, u0, tE) + F_b`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MicrolensingFit {
    /// Peak magnification time `t0` (hours since epoch 0).
    pub t0_hr: f64,
    /// Einstein crossing time `tE` (hours).
    pub t_e_hr: f64,
    /// Impact parameter `u0` (smaller = higher peak magnification).
    pub u0: f64,
    /// Peak source magnification `A_max`.
    pub a_max: f64,
    /// Fitted source baseline flux `F_s` (relative units).
    pub f_source: f64,
    /// Fitted unmagnified blend flux `F_b` (relative units).
    pub f_blend: f64,
    /// Improvement in chi-squared over weighted flat baseline (`chi2_flat - chi2_lens`).
    pub delta_chi2: f64,
    /// Reduced chi-squared of the smooth Paczyński fit outside any localized anomaly.
    pub outside_chi2_red: f64,
    /// Peak localized contiguous residual significance (sigma).
    pub anomaly_snr: f64,
    /// Estimated duration of a localized contiguous planetary caustic anomaly (hours).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anomaly_duration_hr: Option<f64>,
    /// Exploratory mass ratio `q = M_p / M_star` (only populated when a localized caustic anomaly
    /// sits on top of a well-fitted smooth Paczyński curve).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub est_mass_ratio_q: Option<f64>,
    /// Exploratory planet mass in Earth masses assuming `assumed_host_m_sun`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub est_mass_earth: Option<f64>,
    /// Exploratory planet mass in Jupiter masses assuming `assumed_host_m_sun`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub est_mass_jupiter: Option<f64>,
    /// Model relative flux evaluated at every observation timestamp (for plotting overlay).
    pub model_rel_flux: Vec<f32>,
}

/// Combined planetary & astrophysical model evaluation attached to a Proof Packet.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanetAnalysis {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transit: Option<TransitFit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microlensing: Option<MicrolensingFit>,
    pub valid_epochs_used: usize,
    pub summary_note: String,
    pub model_caveat: String,
}

/// Runs weighted two-level BLS transit search and blended Paczyński microlensing fitting
/// strictly on valid (`valid[i] == true`) epochs so flagged/DQ-bad points can never create
/// false transit or lens detections.
pub fn analyze_light_curve(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    valid: &[bool],
    assumed_host_r_sun: f64,
    assumed_host_m_sun: f64,
) -> PlanetAnalysis {
    let n = hours.len();
    if n < 6 || rel_flux.len() != n || rel_err.len() != n || valid.len() != n {
        return PlanetAnalysis {
            transit: None,
            microlensing: None,
            valid_epochs_used: 0,
            summary_note: "Too few epochs for planetary model fitting.".to_string(),
            model_caveat: "No model evaluated.".to_string(),
        };
    }

    let valid_mask: Vec<bool> = (0..n)
        .map(|i| {
            valid[i]
                && hours[i].is_finite()
                && rel_flux[i].is_finite()
                && rel_flux[i] > 0.0
                && rel_err[i].is_finite()
                && rel_err[i] > 0.0
        })
        .collect();
    let valid_epochs_used = valid_mask.iter().filter(|&&v| v).count();
    if valid_epochs_used < 6 {
        return PlanetAnalysis {
            transit: None,
            microlensing: None,
            valid_epochs_used,
            summary_note: "Too few clean valid epochs for planetary model fitting.".to_string(),
            model_caveat: "Masked invalid/DQ-flagged epochs excluded.".to_string(),
        };
    }

    let transit = fit_transit_bls(hours, rel_flux, rel_err, &valid_mask, assumed_host_r_sun);
    let microlensing =
        fit_paczynski_microlensing(hours, rel_flux, rel_err, &valid_mask, assumed_host_m_sun);

    let summary_note = match (&transit, &microlensing) {
        (Some(tr), _) if tr.bls_snr >= 6.0 && tr.regime != "eclipsing_binary" => format!(
            "Transit-like dip ({:.2}% depth, {:.1}σ, {} clean pts): exploratory ~{:.1} R⊕ ({}).",
            tr.depth * 100.0,
            tr.bls_snr,
            tr.valid_in_transit,
            tr.est_radius_earth,
            tr.regime
        ),
        (Some(tr), _) if tr.bls_snr >= 6.0 => format!(
            "Deep eclipse ({:.1}% depth, {:.1}σ, {} clean pts): likely eclipsing binary (~{:.1} R_J).",
            tr.depth * 100.0,
            tr.bls_snr,
            tr.valid_in_transit,
            tr.est_radius_jupiter
        ),
        (_, Some(ml)) if ml.delta_chi2 >= 25.0 => {
            if let (Some(q), Some(me)) = (ml.est_mass_ratio_q, ml.est_mass_earth) {
                format!(
                    "Blended Paczyński brightening (A_max={:.2}×, Δχ²={:.0}) with localized {:.1}σ anomaly (exploratory q≈{:.2e}, ~{:.1} M⊕).",
                    ml.a_max, ml.delta_chi2, ml.anomaly_snr, q, me
                )
            } else {
                format!(
                    "Smooth blended Paczyński brightening (A_max={:.2}×, tE={:.1}h, Δχ²={:.0}, χ²_red={:.2}).",
                    ml.a_max, ml.t_e_hr, ml.delta_chi2, ml.outside_chi2_red
                )
            }
        }
        _ => "Stellar variability / baseline scatter (no high-significance planet model fit)."
            .to_string(),
    };

    PlanetAnalysis {
        transit,
        microlensing,
        valid_epochs_used,
        summary_note,
        model_caveat: format!(
            "Derived radii/masses are exploratory (assumes R*={assumed_host_r_sun:.1} R☉, M*={assumed_host_m_sun:.1} M☉, zero blend dilution); confirm with Gaia/multi-band host properties & full binary-lens/limb-darkened modeling."
        ),
    }
}

/// Sign-symmetric integrated box/matched-filter screening result across logarithmic durations.
#[derive(Debug, Clone, Copy, Default)]
pub struct IntegratedEventScreen {
    pub dip_snr: f32,
    pub dip_depth: f32,
    pub dip_n: usize,
    pub bright_snr: f32,
    pub bright_amp: f32,
    pub bright_n: usize,
}

/// Fast O(m) sign-symmetric integrated matched-filter screen for BOTH coherent shallow transits
/// (dips) and coherent microlensing brightenings across logarithmic durations (6 min .. 12 h).
///
/// Crucially, does NOT require any single exposure to exceed 3.5σ — coherent multi-exposure
/// 0.3%–0.7% transits and 1.7%–6% microlensing bumps trigger cleanly, while leave-top-2-points-out
/// checks prevent 1- or 2-point cosmic-ray spikes from triggering false brightenings.
pub fn fast_integrated_event_screen(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    valid: &[bool],
) -> Option<IntegratedEventScreen> {
    let n = hours.len();
    if n < 6 || rel_flux.len() != n || rel_err.len() != n || valid.len() != n {
        return None;
    }

    let mut vt = Vec::with_capacity(n);
    let mut vf = Vec::with_capacity(n);
    let mut vw = Vec::with_capacity(n);
    let mut sum_w_all = 0.0f64;
    let mut sum_wf_all = 0.0f64;

    for i in 0..n {
        if valid[i]
            && hours[i].is_finite()
            && rel_flux[i].is_finite()
            && rel_flux[i] > 0.0
            && rel_err[i].is_finite()
            && rel_err[i] > 0.0
        {
            let sig = (rel_err[i] as f64).max(0.00003);
            let w = 1.0 / (sig * sig);
            vt.push(hours[i]);
            vf.push(rel_flux[i] as f64);
            vw.push(w);
            sum_w_all += w;
            sum_wf_all += w * (rel_flux[i] as f64);
        }
    }

    let m = vt.len();
    if m < 6 {
        return None;
    }
    let span = vt[m - 1] - vt[0];
    if span <= 0.0 {
        return None;
    }

    let mut pref_w = vec![0.0f64; m + 1];
    let mut pref_wf = vec![0.0f64; m + 1];
    for i in 0..m {
        pref_w[i + 1] = pref_w[i] + vw[i];
        pref_wf[i + 1] = pref_wf[i] + vw[i] * vf[i];
    }

    let max_dur = (span * 0.45).clamp(0.10, 12.0);
    let mut durations = Vec::new();
    let mut d = 0.10f64;
    while d <= max_dur + 1e-6 {
        durations.push(d);
        d *= 1.5;
    }
    if durations.last().copied().unwrap_or(0.0) < max_dur * 0.9 {
        durations.push(max_dur);
    }

    let mut out = IntegratedEventScreen::default();
    for &dur in &durations {
        let mut r = 0usize;
        for l in 0..m {
            let t_end = vt[l] + dur;
            while r < m && vt[r] <= t_end {
                r += 1;
            }
            let n_in = r - l;
            if n_in < 3 || m - n_in < 3 {
                continue;
            }
            let w_in = pref_w[r] - pref_w[l];
            let w_out = sum_w_all - w_in;
            if w_in <= 0.0 || w_out <= 0.0 {
                continue;
            }
            let f_in = (pref_wf[r] - pref_wf[l]) / w_in;
            let f_out = (sum_wf_all - (pref_wf[r] - pref_wf[l])) / w_out;
            if f_out <= 0.0 {
                continue;
            }
            let sigma_diff = (1.0 / w_in + 1.0 / w_out).sqrt();
            let diff = f_in - f_out;
            if diff < 0.0 && dur <= (span * 0.35).max(0.4) {
                let snr = (-diff) / sigma_diff;
                let depth = (-diff) / f_out;
                if depth <= 0.65 && snr > out.dip_snr as f64 {
                    out.dip_snr = snr as f32;
                    out.dip_depth = depth as f32;
                    out.dip_n = n_in;
                }
            } else if diff > 0.0 {
                let snr = diff / sigma_diff;
                let amp = diff / f_out;
                if snr > out.bright_snr as f64 && amp >= 0.012 {
                    // Quick leave-top-2-points-out check inside window so 1-2 cosmic rays never trigger!
                    let (mut max1_w, mut max1_wf) = (0.0f64, 0.0f64);
                    let (mut max2_w, mut max2_wf) = (0.0f64, 0.0f64);
                    let (mut max1_f, mut max2_f) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
                    for k in l..r {
                        if vf[k] > max1_f {
                            max2_f = max1_f;
                            max2_w = max1_w;
                            max2_wf = max1_wf;
                            max1_f = vf[k];
                            max1_w = vw[k];
                            max1_wf = vw[k] * vf[k];
                        } else if vf[k] > max2_f {
                            max2_f = vf[k];
                            max2_w = vw[k];
                            max2_wf = vw[k] * vf[k];
                        }
                    }
                    let w_rem = w_in - max1_w - max2_w;
                    if w_rem > 0.0 {
                        let f_rem = ((pref_wf[r] - pref_wf[l]) - max1_wf - max2_wf) / w_rem;
                        let l2o_snr = (f_rem - f_out) / (1.0 / w_rem + 1.0 / w_out).sqrt();
                        if l2o_snr >= 3.5 {
                            out.bright_snr = snr as f32;
                            out.bright_amp = amp as f32;
                            out.bright_n = n_in;
                        }
                    }
                }
            }
        }
    }
    Some(out)
}

/// Fast weighted two-level BLS screening score (returns `(best_snr, best_depth)`) for scanning
/// all catalog stars before selecting top Proof Packet candidates.
pub fn fast_bls_screen(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    valid: &[bool],
) -> Option<(f32, f32)> {
    let fit = fit_transit_bls_impl(hours, rel_flux, rel_err, valid, 1.0, 240, false)?;
    Some((fit.bls_snr as f32, fit.depth as f32))
}

/// Weighted two-level Box Least Squares (BLS) single-event & periodic transit search.
///
/// Independently fits out-of-transit (`F_out`) and in-transit (`F_in`) weighted means on
/// strictly valid epochs and computes exact two-sample significance `depth / sqrt(1/W_in + 1/W_out)`.
pub fn fit_transit_bls(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    valid: &[bool],
    assumed_host_r_sun: f64,
) -> Option<TransitFit> {
    fit_transit_bls_impl(
        hours,
        rel_flux,
        rel_err,
        valid,
        assumed_host_r_sun,
        10_000,
        true,
    )
}

fn fit_transit_bls_impl(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    valid: &[bool],
    assumed_host_r_sun: f64,
    max_freq_trials: usize,
    refine_local: bool,
) -> Option<TransitFit> {
    let n = hours.len();
    if n < 6 || rel_flux.len() != n || rel_err.len() != n || valid.len() != n {
        return None;
    }

    // Compact valid points (preserving chronological order).
    let mut vt = Vec::with_capacity(n);
    let mut vf = Vec::with_capacity(n);
    let mut vw = Vec::with_capacity(n);
    let mut sum_w_all = 0.0f64;
    let mut sum_wf_all = 0.0f64;

    for i in 0..n {
        if valid[i]
            && hours[i].is_finite()
            && rel_flux[i].is_finite()
            && rel_flux[i] > 0.0
            && rel_err[i].is_finite()
            && rel_err[i] > 0.0
        {
            // Preserve genuine high-precision uncertainties down to 30 ppm (0.00003)
            // so 150-200 ppm terrestrial transits are detectable when photometry supports them!
            let sig = (rel_err[i] as f64).max(0.00003);
            let w = 1.0 / (sig * sig);
            vt.push(hours[i]);
            vf.push(rel_flux[i] as f64);
            vw.push(w);
            sum_w_all += w;
            sum_wf_all += w * (rel_flux[i] as f64);
        }
    }

    let m = vt.len();
    if m < 6 {
        return None;
    }
    let span = vt[m - 1] - vt[0];
    if span <= 0.0 {
        return None;
    }

    // Prefix sums for O(1) single-transit window evaluation!
    let mut pref_w = vec![0.0f64; m + 1];
    let mut pref_wf = vec![0.0f64; m + 1];
    for i in 0..m {
        pref_w[i + 1] = pref_w[i] + vw[i];
        pref_wf[i + 1] = pref_wf[i] + vw[i] * vf[i];
    }

    let mut best_snr = 0.0f64;
    let mut best_tmid = 0.0f64;
    let mut best_dur = 0.0f64;
    let mut best_period: Option<f64> = None;
    let mut best_depth = 0.0f64;
    let mut best_f_out = 1.0f64;
    let mut best_n_in = 0usize;
    let mut best_odd_even: Option<f64> = None;
    let mut best_odd_even_sig: f64 = 0.0;

    // 1. Single-transit O(m) sliding-window scan across physically meaningful transit durations (0.4h .. min(12h, 0.35*span)).
    let max_single_dur = (span * 0.35).clamp(0.4, 12.0);
    let mut durations = Vec::new();
    let mut d = 0.4f64;
    while d <= max_single_dur + 1e-6 {
        durations.push(d);
        d *= 1.45;
    }
    if durations.is_empty() {
        durations.push(max_single_dur);
    }

    let max_in_pts = (m * 40 / 100).max(2);
    for &dur in &durations {
        let mut r = 0usize;
        for l in 0..m {
            let t_end = vt[l] + dur;
            while r < m && vt[r] <= t_end {
                r += 1;
            }
            let n_in = r - l;
            let n_out = m - n_in;
            if n_in < 2 || n_in > max_in_pts || n_out < 4 {
                continue;
            }
            let w_in = pref_w[r] - pref_w[l];
            let w_out = sum_w_all - w_in;
            if w_in <= 0.0 || w_out <= 0.0 {
                continue;
            }
            let f_in = (pref_wf[r] - pref_wf[l]) / w_in;
            let f_out = (sum_wf_all - (pref_wf[r] - pref_wf[l])) / w_out;
            if f_out <= 1e-4 {
                continue;
            }
            let diff = f_out - f_in;
            let depth = diff / f_out;
            // Allow terrestrial/sub-Neptune depths down to 150 ppm (0.015%) when photometric precision permits!
            if depth <= 0.00015 || depth >= 0.95 {
                continue;
            }
            let var_diff = (1.0 / w_in) + (1.0 / w_out);
            let snr = diff / var_diff.sqrt();
            if snr > best_snr {
                // Preserve exact sample-membership window `[vt[l], vt[r-1]]` so regenerated model
                // matches `valid_in_transit` identically (fixes Astra P1 recentering mismatch!).
                let exact_span = (vt[r - 1] - vt[l]).max(1e-4);
                best_snr = snr;
                best_tmid = 0.5 * (vt[l] + vt[r - 1]);
                best_dur = exact_span + 1e-4;
                best_period = None;
                best_depth = depth;
                best_f_out = f_out;
                best_n_in = n_in;
                best_odd_even = None;
            }
        }
    }

    // 2. Periodic phase-binned BLS scan when span >= 6 hours (at least 2 independent transits).
    // Uses Ofir (2014) Keplerian-optimal non-uniform frequency sampling (`df(f) ∝ q_min(f) / T`)
    // and 128 phase bins so narrow 1.5-3.5h Super-Earth transits on 3-15 day orbits are never
    // smeared out by uniform high-frequency-dominated grids!
    if span >= 6.0 && m >= 10 {
        let p_min = 3.0f64;
        let p_max = (span / 1.85).max(p_min + 0.1);
        let f_min = 1.0 / p_max;
        let f_max = 1.0 / p_min;

        let q_min_at = |f: f64| -> f64 { (0.016 * (f * 24.0).powf(2.0 / 3.0)).clamp(0.007, 0.12) };
        let build_freq_grid = |scale: f64| -> Vec<f64> {
            let mut grid = Vec::with_capacity(max_freq_trials.min(12_000));
            let mut f = f_min;
            while f <= f_max && grid.len() < max_freq_trials {
                grid.push(f);
                let df = (scale * q_min_at(f) / span).max(1e-6);
                f += df;
            }
            if grid.last().copied().unwrap_or(0.0) < f_max - 1e-9 && grid.len() < max_freq_trials {
                grid.push(f_max);
            }
            grid
        };
        // Estimate natural step count with oversample=0.35; if it exceeds `max_freq_trials`,
        // stretch uniformly in Keplerian phase space so `[f_min, f_max]` is covered end-to-end.
        let natural_steps = {
            let mut cnt = 0usize;
            let mut f = f_min;
            while f <= f_max {
                cnt += 1;
                f += (0.35 * q_min_at(f) / span).max(1e-6);
                if cnt > 200_000 {
                    break;
                }
            }
            cnt
        };
        let scale = if natural_steps <= max_freq_trials {
            0.35
        } else {
            0.35 * (natural_steps as f64 / (max_freq_trials.saturating_sub(2).max(1)) as f64)
        };
        let freq_grid = build_freq_grid(scale);

        const N_BINS: usize = 128;
        let mut bin_w = [0.0f64; N_BINS];
        let mut bin_wf = [0.0f64; N_BINS];
        let mut bin_cnt = [0usize; N_BINS];

        let mut eval_freq = |freq: f64,
                             best_snr: &mut f64,
                             best_tmid: &mut f64,
                             best_dur: &mut f64,
                             best_period: &mut Option<f64>,
                             best_depth: &mut f64,
                             best_f_out: &mut f64,
                             best_n_in: &mut usize,
                             best_odd_even: &mut Option<f64>,
                             best_odd_even_sig: &mut f64,
                             req_boost: f64| {
            let p = 1.0 / freq;
            bin_w.fill(0.0);
            bin_wf.fill(0.0);
            bin_cnt.fill(0);

            for i in 0..m {
                let phase = ((vt[i] - vt[0]) * freq).fract();
                let b = ((phase * N_BINS as f64) as usize).min(N_BINS - 1);
                bin_w[b] += vw[i];
                bin_wf[b] += vw[i] * vf[i];
                bin_cnt[b] += 1;
            }

            // Test transit duty cycles q in [0.78%, 14.1%] -> 1..=18 phase bins.
            for width_bins in [1usize, 2, 3, 5, 8, 12, 18] {
                let mut w_in = 0.0f64;
                let mut wf_in = 0.0f64;
                let mut cnt_in = 0usize;
                for k in 0..width_bins {
                    w_in += bin_w[k];
                    wf_in += bin_wf[k];
                    cnt_in += bin_cnt[k];
                }
                for start_b in 0..N_BINS {
                    if cnt_in >= 3 && cnt_in <= max_in_pts && (m - cnt_in) >= 5 {
                        let w_out = sum_w_all - w_in;
                        if w_in > 0.0 && w_out > 0.0 {
                            let f_in = wf_in / w_in;
                            let f_out = (sum_wf_all - wf_in) / w_out;
                            if f_out > 1e-4 {
                                let diff = f_out - f_in;
                                let depth = diff / f_out;
                                if depth > 0.00015 && depth < 0.95 {
                                    let snr = diff / ((1.0 / w_in) + (1.0 / w_out)).sqrt();
                                    if snr > *best_snr * req_boost {
                                        let dur = p * (width_bins as f64 / N_BINS as f64);
                                        let t0 = vt[0]
                                            + p * ((start_b as f64 + 0.5 * width_bins as f64)
                                                / N_BINS as f64);
                                        let (n_cycles, odd_even, oe_sig) = verify_periodic_cycles(
                                            &vt, &vf, &vw, t0, p, dur, f_out,
                                        );
                                        if n_cycles >= 2 {
                                            *best_snr = snr;
                                            *best_tmid = t0;
                                            *best_dur = dur;
                                            *best_period = Some(p);
                                            *best_depth = depth;
                                            *best_f_out = f_out;
                                            *best_n_in = cnt_in;
                                            *best_odd_even = odd_even;
                                            *best_odd_even_sig = oe_sig;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let next_b = (start_b + width_bins) % N_BINS;
                    w_in += bin_w[next_b] - bin_w[start_b];
                    wf_in += bin_wf[next_b] - bin_wf[start_b];
                    cnt_in = cnt_in + bin_cnt[next_b] - bin_cnt[start_b];
                }
            }
        };

        for &freq in &freq_grid {
            let req_boost = if best_period.is_some() { 1.0 } else { 1.03 };
            eval_freq(
                freq,
                &mut best_snr,
                &mut best_tmid,
                &mut best_dur,
                &mut best_period,
                &mut best_depth,
                &mut best_f_out,
                &mut best_n_in,
                &mut best_odd_even,
                &mut best_odd_even_sig,
                req_boost,
            );
        }

        // Fine local frequency refinement around the top periodic detection!
        if refine_local {
            if let Some(p0) = best_period {
                let f0 = 1.0 / p0;
                let df_local = (scale * q_min_at(f0) / span).max(1e-6);
                let half_win = (df_local * 2.0).max(1e-5);
                for ri in 0..=32 {
                    let frac = (ri as f64 / 32.0) * 2.0 - 1.0;
                    let f_try = (f0 + frac * half_win).clamp(f_min, f_max);
                    eval_freq(
                        f_try,
                        &mut best_snr,
                        &mut best_tmid,
                        &mut best_dur,
                        &mut best_period,
                        &mut best_depth,
                        &mut best_f_out,
                        &mut best_n_in,
                        &mut best_odd_even,
                        &mut best_odd_even_sig,
                        1.0,
                    );
                }
            }
        }
    }

    if best_snr < 3.5 || best_n_in < 2 {
        return None;
    }

    let rp_over_rs = best_depth.sqrt();
    let est_radius_earth = rp_over_rs * assumed_host_r_sun * 109.076;
    let est_radius_jupiter = est_radius_earth / 11.209;
    let est_mass_earth = chen_kipping_mass_earth(est_radius_earth);
    let est_mass_jupiter = est_mass_earth / 317.828;

    // Odd/even depth veto: strongly unequal odd vs even transit depths indicate an eclipsing binary!
    // Also check phase 0.5 (half-period secondary eclipse) to catch alternating eclipsing binaries
    // that alias to 2*P (e.g., 2% primary / 0.4% secondary doubling period)!
    let mut secondary_eclipse_binary = false;
    if let Some(p) = best_period {
        let mut w_sec = 0.0f64;
        let mut wf_sec = 0.0f64;
        let mut cnt_sec = 0usize;
        let t_sec = best_tmid + 0.5 * p;
        for i in 0..m {
            let dt = vt[i] - t_sec;
            let cyc = (dt / p).round();
            if (dt - cyc * p).abs() <= 0.5 * best_dur {
                w_sec += vw[i];
                wf_sec += vw[i] * vf[i];
                cnt_sec += 1;
            }
        }
        if cnt_sec >= 2 && w_sec > 0.0 && best_f_out > 1e-4 {
            let f_sec = wf_sec / w_sec;
            let diff_sec = best_f_out - f_sec;
            let depth_sec = diff_sec / best_f_out;
            let snr_sec = diff_sec * w_sec.sqrt();
            if depth_sec >= 0.002 && snr_sec >= 4.0 {
                let ratio = depth_sec / best_depth.max(1e-6);
                if !(0.5..=2.0).contains(&ratio) || depth_sec >= 0.003 {
                    secondary_eclipse_binary = true;
                }
            }
        }
    }
    let odd_even_binary = secondary_eclipse_binary
        || (best_odd_even.is_some_and(|oe| !(0.5..=2.0).contains(&oe))
            && (best_odd_even_sig >= 3.5 || best_depth >= 0.015));
    let regime = if odd_even_binary || est_radius_earth > 22.0 {
        "eclipsing_binary"
    } else if est_radius_earth < 1.6 {
        "terrestrial"
    } else if est_radius_earth < 3.8 {
        "sub_neptune"
    } else if est_radius_earth < 8.0 {
        "neptune"
    } else {
        "jupiter"
    }
    .to_string();

    // Ensure exported `valid_in_transit` matches exact model in-transit count on clean observations
    // with valid positive uncertainties (matching the exact filter used to build `vt`/`vf`/`vw`)!
    let mut model_valid_in = 0usize;
    let model_rel_flux: Vec<f32> = hours
        .iter()
        .enumerate()
        .map(|(i, &h)| {
            let in_tr = match best_period {
                Some(p) => {
                    let dt = h - best_tmid;
                    let cycle = (dt / p).round();
                    (dt - cycle * p).abs() <= 0.5 * best_dur
                }
                None => (h - best_tmid).abs() <= 0.5 * best_dur,
            };
            if in_tr
                && valid[i]
                && h.is_finite()
                && rel_flux[i].is_finite()
                && rel_flux[i] > 0.0
                && rel_err[i].is_finite()
                && rel_err[i] > 0.0
            {
                model_valid_in += 1;
            }
            let v = if in_tr {
                best_f_out * (1.0 - best_depth)
            } else {
                best_f_out
            };
            (v as f32 * 10000.0).round() / 10000.0
        })
        .collect();
    best_n_in = model_valid_in;

    Some(TransitFit {
        t_mid_hr: (best_tmid * 1000.0).round() / 1000.0,
        duration_hr: (best_dur * 1000.0).round() / 1000.0,
        period_hr: best_period.map(|p| (p * 1000.0).round() / 1000.0),
        depth: (best_depth * 100000.0).round() / 100000.0,
        bls_snr: (best_snr * 100.0).round() / 100.0,
        valid_in_transit: best_n_in,
        odd_even_ratio: best_odd_even.map(|v| (v * 1000.0).round() / 1000.0),
        rp_over_rs: (rp_over_rs * 10000.0).round() / 10000.0,
        est_radius_earth: (est_radius_earth * 100.0).round() / 100.0,
        est_radius_jupiter: (est_radius_jupiter * 1000.0).round() / 1000.0,
        est_mass_earth: (est_mass_earth * 10.0).round() / 10.0,
        est_mass_jupiter: (est_mass_jupiter * 1000.0).round() / 1000.0,
        assumed_host_r_sun,
        regime,
        model_rel_flux,
    })
}

fn verify_periodic_cycles(
    vt: &[f64],
    vf: &[f64],
    vw: &[f64],
    t0: f64,
    p: f64,
    dur: f64,
    f_out: f64,
) -> (usize, Option<f64>, f64) {
    let mut last_cycle = i64::MIN;
    let mut distinct_cycles = 0usize;
    let mut w_even = 0.0f64;
    let mut wd_even = 0.0f64;
    let mut w_odd = 0.0f64;
    let mut wd_odd = 0.0f64;

    for i in 0..vt.len() {
        let dt = vt[i] - t0;
        let cyc = (dt / p).round() as i64;
        if (dt - cyc as f64 * p).abs() <= 0.5 * dur {
            if cyc != last_cycle {
                distinct_cycles += 1;
                last_cycle = cyc;
            }
            let dip = (f_out - vf[i]) / f_out;
            if cyc.rem_euclid(2) == 0 {
                w_even += vw[i];
                wd_even += vw[i] * dip;
            } else {
                w_odd += vw[i];
                wd_odd += vw[i] * dip;
            }
        }
    }

    let (odd_even, odd_even_sig) = if w_even > 0.0 && w_odd > 0.0 {
        let de = (wd_even / w_even).abs();
        let do_ = (wd_odd / w_odd).abs();
        let hi = de.max(do_);
        let sig_diff = (de - do_).abs() * f_out / ((1.0 / w_even) + (1.0 / w_odd)).sqrt();
        if hi > 1e-5 {
            (Some(de.min(do_) / hi), sig_diff)
        } else {
            (None, 0.0)
        }
    } else {
        (None, 0.0)
    };

    (distinct_cycles, odd_even, odd_even_sig)
}

/// Deterministic median Chen & Kipping (2017) mass-radius scaling (exploratory only).
fn chen_kipping_mass_earth(r_earth: f64) -> f64 {
    if r_earth <= 0.0 {
        return 0.0;
    }
    if r_earth < 1.23 {
        (r_earth / 1.008).powf(1.0 / 0.279)
    } else if r_earth < 11.1 {
        (r_earth / 0.808).powf(1.0 / 0.589)
    } else if r_earth < 16.0 {
        317.828 * ((r_earth / 11.209).powf(2.0)).clamp(0.4, 8.0)
    } else {
        317.828 * 15.0 * (r_earth / 16.0).powf(1.5)
    }
}

/// Blended Paczyński point-source point-lens gravitational microlensing fitter:
/// `F(t) = F_s * A(t; t0, u0, tE) + F_b`, solved via exact weighted linear least squares
/// for `(F_s, F_b)` at each nonlinear `(t0, tE, u0)` trial, followed by continuous
/// coordinate-descent refinement and a localized contiguous planetary anomaly check.
pub fn fit_paczynski_microlensing(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    valid: &[bool],
    assumed_host_m_sun: f64,
) -> Option<MicrolensingFit> {
    let n = hours.len();
    if n < 6 || rel_flux.len() != n || rel_err.len() != n || valid.len() != n {
        return None;
    }

    let mut vt = Vec::with_capacity(n);
    let mut vf = Vec::with_capacity(n);
    let mut vsig = Vec::with_capacity(n);
    let mut vw = Vec::with_capacity(n);

    for i in 0..n {
        if valid[i]
            && hours[i].is_finite()
            && rel_flux[i].is_finite()
            && rel_flux[i] > 0.0
            && rel_err[i].is_finite()
            && rel_err[i] > 0.0
        {
            let sig = (rel_err[i] as f64).max(0.003);
            vt.push(hours[i]);
            vf.push(rel_flux[i] as f64);
            vsig.push(sig);
            vw.push(1.0 / (sig * sig));
        }
    }

    let m = vt.len();
    if m < 6 {
        return None;
    }
    let span = vt[m - 1] - vt[0];
    if span <= 0.0 {
        return None;
    }

    // Weighted constant baseline chi-squared (`chi2_flat`).
    let sum_w: f64 = vw.iter().sum();
    let f_const = vw.iter().zip(vf.iter()).map(|(&w, &f)| w * f).sum::<f64>() / sum_w;
    let mut chi2_flat = 0.0f64;
    let mut peak_idx = 0usize;
    let mut peak_val = f64::NEG_INFINITY;
    for i in 0..m {
        let r = (vf[i] - f_const) / vsig[i];
        chi2_flat += r * r;
        if vf[i] > peak_val {
            peak_val = vf[i];
            peak_idx = i;
        }
    }

    let mut sorted = vf.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let f_p25 = sorted[m / 4].max(1e-4);
    // Relaxed from 1.06 to 1.015 so shallow high-impact-parameter / finite-source Roman LMC
    // microlensing events (e.g. 1.77%–6.11% excess in Rubin & Szapudi 2026) are not excluded!
    if peak_val / f_p25 < 1.015 {
        return None;
    }

    let eval_trial_masked = |t0: f64,
                             te: f64,
                             u0: f64,
                             rho: f64,
                             mask: &[bool],
                             allow_blend: bool|
     -> (f64, f64, f64) {
        let mut s_aa = 0.0f64;
        let mut s_a1 = 0.0f64;
        let mut s_11 = 0.0f64;
        let mut s_af = 0.0f64;
        let mut s_1f = 0.0f64;
        for i in 0..m {
            if !mask[i] {
                continue;
            }
            let a = paczynski_amp_fs(vt[i], t0, te, u0, rho);
            let w = vw[i];
            s_aa += w * a * a;
            s_a1 += w * a;
            s_11 += w;
            s_af += w * a * vf[i];
            s_1f += w * vf[i];
        }
        let fs_unb = (s_af / s_aa.max(1e-12)).max(1e-4);
        let mut c2_unb = 0.0f64;
        for i in 0..m {
            if !mask[i] {
                continue;
            }
            let r = (vf[i] - fs_unb * paczynski_amp_fs(vt[i], t0, te, u0, rho)) / vsig[i];
            c2_unb += r * r;
        }
        if !allow_blend {
            return (c2_unb, fs_unb, 0.0);
        }

        let det = s_aa * s_11 - s_a1 * s_a1;
        if det > 1e-12 {
            let fs_b = (s_11 * s_af - s_a1 * s_1f) / det;
            let fb_b = (s_aa * s_1f - s_a1 * s_af) / det;
            if fs_b > 1e-4 && fb_b > 0.0 {
                let mut c2_b = 0.0f64;
                for i in 0..m {
                    if !mask[i] {
                        continue;
                    }
                    let pred = fs_b * paczynski_amp_fs(vt[i], t0, te, u0, rho) + fb_b;
                    let r = (vf[i] - pred) / vsig[i];
                    c2_b += r * r;
                }
                if c2_b + 6.0 < c2_unb {
                    return (c2_b, fs_b, fb_b);
                }
            }
        }
        (c2_unb, fs_unb, 0.0)
    };

    let all_mask = vec![true; m];

    let fit_one_mode = |mask: &[bool], allow_blend: bool| -> (f64, f64, f64, f64, f64, f64, f64) {
        let t0_center = vt[peak_idx];
        let te_grid = [
            (span * 0.02).max(0.15),
            (span * 0.05).max(0.3),
            (span * 0.12).max(0.5),
            (span * 0.25).max(0.8),
            (span * 0.50).max(1.2),
            span,
            span * 2.0,
        ];
        // Extended u0 grid up to 5.5 so high-u0 shallow Roman microlensing events (u0 > 3) fit cleanly!
        let u0_grid = [0.08, 0.16, 0.3, 0.5, 0.85, 1.3, 2.0, 3.0, 4.2, 5.5];
        let dt0_fracs = [-0.20, -0.08, 0.0, 0.08, 0.20];

        let refine_for_rho = |init_rho: f64| -> (f64, f64, f64, f64, f64, f64, f64) {
            let mut best_chi2 = f64::INFINITY;
            let mut best_t0 = t0_center;
            let mut best_te = (span * 0.25).max(0.5);
            let mut best_u0 = 0.5f64;
            let mut best_rho = init_rho;
            let mut best_fs = f_const;
            let mut best_fb = 0.0f64;

            for &te in &te_grid {
                for &dt_f in &dt0_fracs {
                    let t0 = t0_center + dt_f * te;
                    for &u0 in &u0_grid {
                        let (c2, fs, fb) =
                            eval_trial_masked(t0, te, u0, init_rho, mask, allow_blend);
                        if c2 < best_chi2 {
                            best_chi2 = c2;
                            best_t0 = t0;
                            best_te = te;
                            best_u0 = u0;
                            best_fs = fs;
                            best_fb = fb;
                        }
                    }
                }
            }

            let mut step_t0 = (best_te * 0.15).max(0.05);
            let mut step_log_te = 0.25f64;
            let mut step_log_u0 = 0.25f64;
            let mut step_rho = if init_rho > 0.0 { 0.25f64 } else { 0.0f64 };
            for _ in 0..28 {
                let mut improved = false;
                for &dir in &[-1.0f64, 1.0] {
                    let cand_t0 = best_t0 + dir * step_t0;
                    let (c2, fs, fb) =
                        eval_trial_masked(cand_t0, best_te, best_u0, best_rho, mask, allow_blend);
                    if c2 + 1e-9 < best_chi2 {
                        best_chi2 = c2;
                        best_t0 = cand_t0;
                        best_fs = fs;
                        best_fb = fb;
                        improved = true;
                    }
                }
                for &dir in &[-1.0f64, 1.0] {
                    let cand_te = (best_te * (dir * step_log_te).exp()).clamp(0.10, span * 10.0);
                    let (c2, fs, fb) =
                        eval_trial_masked(best_t0, cand_te, best_u0, best_rho, mask, allow_blend);
                    if c2 + 1e-9 < best_chi2 {
                        best_chi2 = c2;
                        best_te = cand_te;
                        best_fs = fs;
                        best_fb = fb;
                        improved = true;
                    }
                }
                for &dir in &[-1.0f64, 1.0] {
                    let cand_u0 = (best_u0 * (dir * step_log_u0).exp()).clamp(0.01, 6.0);
                    let (c2, fs, fb) =
                        eval_trial_masked(best_t0, best_te, cand_u0, best_rho, mask, allow_blend);
                    if c2 + 1e-9 < best_chi2 {
                        best_chi2 = c2;
                        best_u0 = cand_u0;
                        best_fs = fs;
                        best_fb = fb;
                        improved = true;
                    }
                }
                if step_rho > 0.0 {
                    for &dir in &[-1.0f64, 1.0] {
                        let cand_rho = (best_rho + dir * step_rho).clamp(0.0, 4.0);
                        let (c2, fs, fb) = eval_trial_masked(
                            best_t0,
                            best_te,
                            best_u0,
                            cand_rho,
                            mask,
                            allow_blend,
                        );
                        if c2 + 1e-9 < best_chi2 {
                            best_chi2 = c2;
                            best_rho = cand_rho;
                            best_fs = fs;
                            best_fb = fb;
                            improved = true;
                        }
                    }
                }
                if !improved {
                    step_t0 *= 0.5;
                    step_log_te *= 0.5;
                    step_log_u0 *= 0.5;
                    step_rho *= 0.5;
                    if step_log_te < 1e-4 {
                        break;
                    }
                }
            }
            (
                best_chi2, best_t0, best_te, best_u0, best_rho, best_fs, best_fb,
            )
        };

        // Always fit exact point-source Paczyński (rho = 0) first; only adopt finite-source rho > 0
        // if it genuinely improves chi2 by >= 2.0 over the converged point-source fit!
        let mut best = refine_for_rho(0.0);
        if best.0 > 2.0 {
            for &init_rho in &[0.5f64, 1.5] {
                let cand = refine_for_rho(init_rho);
                if cand.0 + 2.0 < best.0 {
                    best = cand;
                }
            }
        }
        best
    };

    // Fit unblended (4 params: t0, tE, u0, F_s) first; only adopt blended (5 params) if it materially improves chi2!
    let fit_with_mask = |mask: &[bool]| -> (f64, f64, f64, f64, f64, f64, f64) {
        let unb = fit_one_mode(mask, false);
        let n_active = mask.iter().filter(|&&v| v).count();
        let dof = n_active.saturating_sub(4).max(1) as f64;
        if unb.0 / dof <= 1.2 {
            return unb;
        }
        let bl = fit_one_mode(mask, true);
        if bl.0 + 6.0 < unb.0 {
            bl
        } else {
            unb
        }
    };

    let (
        mut best_chi2,
        mut best_t0,
        mut best_te,
        mut best_u0,
        mut best_rho,
        mut best_fs,
        mut best_fb,
    ) = fit_with_mask(&all_mask);
    let mut active_mask = all_mask.clone();

    // Robust outlier-masked refit: if a localized spike (1..=max_anom_pts) is dragging the
    // smooth Paczynski host model, refit with that spike masked out so host parameters stay exact!
    let max_anom_pts = (m / 5).max(3);
    let init_resids: Vec<f64> = (0..m)
        .map(|i| {
            (vf[i]
                - (best_fs * paczynski_amp_fs(vt[i], best_t0, best_te, best_u0, best_rho)
                    + best_fb))
                / vsig[i]
        })
        .collect();
    let max_init_r = init_resids.iter().map(|r| r.abs()).fold(0.0f64, f64::max);
    if max_init_r >= 4.0 {
        let mut ranked_out: Vec<(usize, f64)> = init_resids
            .iter()
            .enumerate()
            .filter(|&(_, &r)| r.abs() >= 3.5)
            .map(|(i, &r)| (i, r.abs()))
            .collect();
        ranked_out.sort_by(|a, b| b.1.total_cmp(&a.1));
        ranked_out.truncate(max_anom_pts);
        let masked_n = ranked_out.len();
        if masked_n >= 1 && m - masked_n >= 6 {
            let mut trimmed_mask = vec![true; m];
            for (idx, _) in ranked_out {
                trimmed_mask[idx] = false;
            }
            let (c2_t, t0_t, te_t, u0_t, rho_t, fs_t, fb_t) = fit_with_mask(&trimmed_mask);
            let n_params = if fb_t > 0.0 { 5 } else { 4 };
            let dof = (m - masked_n).saturating_sub(n_params).max(1) as f64;
            if c2_t / dof <= 2.5 {
                best_chi2 = c2_t;
                best_t0 = t0_t;
                best_te = te_t;
                best_u0 = u0_t;
                best_rho = rho_t;
                best_fs = fs_t;
                best_fb = fb_t;
                active_mask = trimmed_mask;
            }
        }
    }

    // P0.3 FIX: Compute flat baseline chi2 on the EXACT SAME `active_mask` as `best_chi2`,
    // AND evaluate the final lens model on the full unmasked set so Δχ² can NEVER flip sign!
    let sum_w_mask: f64 = (0..m).filter(|&i| active_mask[i]).map(|i| vw[i]).sum();
    let f_const_mask = (0..m)
        .filter(|&i| active_mask[i])
        .map(|i| vw[i] * vf[i])
        .sum::<f64>()
        / sum_w_mask.max(1e-12);
    let mut chi2_flat_same_mask = 0.0f64;
    let mut chi2_lens_all = 0.0f64;
    for i in 0..m {
        if active_mask[i] {
            let rf = (vf[i] - f_const_mask) / vsig[i];
            chi2_flat_same_mask += rf * rf;
        }
        let pred = best_fs * paczynski_amp_fs(vt[i], best_t0, best_te, best_u0, best_rho) + best_fb;
        let rl = (vf[i] - pred) / vsig[i];
        chi2_lens_all += rl * rl;
    }

    let delta_chi2_masked = chi2_flat_same_mask - best_chi2;
    let delta_chi2_all = chi2_flat - chi2_lens_all;
    // Report the conservative same-mask Δχ² (never inflating significance by dropping outliers!)
    let delta_chi2 = delta_chi2_masked.min(delta_chi2_all);
    if delta_chi2 < 15.0 {
        return None;
    }

    let mut dts: Vec<f64> = vt.windows(2).map(|w| (w[1] - w[0]).max(1e-6)).collect();
    dts.sort_by(|a, b| a.total_cmp(b));
    let med_cadence = dts
        .get(dts.len() / 2)
        .copied()
        .unwrap_or(span / (m - 1).max(1) as f64);

    // Resolved & leave-top-2-out robustness gate:
    // - Rejects 1-point and 2-point upward spikes (even at shallow 1.5%-6% amplitudes!).
    // - Allows genuinely resolved shallow/high-u0 events (e.g. 1.77%-6.11% over 10-200 exposures)
    //   when >= 3 magnified epochs exist AND dropping the 2 brightest exposures STILL leaves
    //   integrated significance >= 3.5σ above baseline!
    let f_base = best_fs + best_fb;
    let a_max = paczynski_amp_fs(best_t0, best_t0, best_te, best_u0, best_rho);
    let min_mag_thresh = 1.0 + ((a_max - 1.0) * 0.25).clamp(0.005, 0.05);
    let mut event_sigs: Vec<f64> = (0..m)
        .filter_map(|i| {
            let amp_i = paczynski_amp_fs(vt[i], best_t0, best_te, best_u0, best_rho);
            if amp_i >= min_mag_thresh {
                Some((vf[i] - f_base) / vsig[i])
            } else {
                None
            }
        })
        .collect();
    if event_sigs.len() < 3 || best_te < med_cadence {
        return None;
    }
    event_sigs.sort_by(|a, b| b.total_cmp(a));
    // Leave-top-2-points-out integrated significance (Rubin & Szapudi Section 4 robustness rule):
    let rem_sigs = &event_sigs[2..];
    let l2o_snr = if rem_sigs.is_empty() {
        0.0
    } else {
        rem_sigs.iter().sum::<f64>() / (rem_sigs.len() as f64).sqrt()
    };
    let n_strong = event_sigs.iter().filter(|&&s| s >= 3.0).count();
    if l2o_snr < 3.5 && n_strong < 3 {
        return None;
    }

    let model_rel_flux: Vec<f32> = hours
        .iter()
        .map(|&h| {
            let pred = best_fs * paczynski_amp_fs(h, best_t0, best_te, best_u0, best_rho) + best_fb;
            (pred as f32 * 10000.0).round() / 10000.0
        })
        .collect();

    // P0.4 FIX: Localized coherent multi-epoch anomaly detection!
    // Breaks runs across sign flips AND time gaps > 2.5x median cadence (no artificial 0.5h floor!);
    // updates run length on every coherent step; requires >= 2 coherent same-sign epochs;
    // and withholds planetary mass-ratio claims (`None`) until full binary-lens modeling!
    let mut resids = Vec::with_capacity(m);
    for i in 0..m {
        let pred = best_fs * paczynski_amp_fs(vt[i], best_t0, best_te, best_u0, best_rho) + best_fb;
        resids.push((vf[i] - pred) / vsig[i]);
    }
    let max_gap = med_cadence * 2.5;

    let mut best_run_start = 0usize;
    let mut best_run_len = 0usize;
    let mut best_run_peak = 0.0f64;
    let mut cur_start = 0usize;
    let mut cur_len = 0usize;
    let mut cur_peak = 0.0f64;
    let mut cur_sign = 0.0f64;

    for (i, &r) in resids.iter().enumerate() {
        let same_sign = cur_len > 0 && r.signum() == cur_sign;
        let contiguous_time = cur_len > 0 && (vt[i] - vt[i - 1]) <= max_gap;
        if r.abs() >= 3.5 {
            if same_sign && contiguous_time {
                cur_len += 1;
                if r.abs() > cur_peak {
                    cur_peak = r.abs();
                }
            } else {
                cur_start = i;
                cur_len = 1;
                cur_peak = r.abs();
                cur_sign = r.signum();
            }
            if cur_len > best_run_len || (cur_len == best_run_len && cur_peak > best_run_peak) {
                best_run_peak = cur_peak;
                best_run_start = cur_start;
                best_run_len = cur_len;
            }
        } else {
            cur_len = 0;
            cur_peak = 0.0;
            cur_sign = 0.0;
        }
    }

    let n_params = if best_fb > 0.0 { 5 } else { 4 };
    let mut out_chi2 = 0.0f64;
    let mut out_n = 0usize;
    for (i, &r) in resids.iter().enumerate() {
        let in_best = best_run_len >= 2 && i >= best_run_start && i < best_run_start + best_run_len;
        if !in_best {
            out_chi2 += r * r;
            out_n += 1;
        }
    }
    let outside_chi2_red = if out_n > n_params {
        out_chi2 / (out_n - n_params) as f64
    } else {
        best_chi2 / (m.saturating_sub(n_params).max(1)) as f64
    };

    // Require >= 2 coherent same-sign contiguous epochs for a residual anomaly (never a 1-point outlier!).
    let is_localized_caustic = best_run_len >= 2
        && best_run_len <= max_anom_pts
        && best_run_peak >= 5.0
        && outside_chi2_red <= 3.0;

    let anom_dur = if is_localized_caustic {
        let t_p = (vt[best_run_start + best_run_len - 1] - vt[best_run_start]).max(med_cadence);
        Some((t_p * 1000.0).round() / 1000.0)
    } else {
        None
    };

    // Withhold `est_mass_ratio_q` / `est_mass_earth` / `est_mass_jupiter` until binary-lens + finite-source modeling!
    let _ = assumed_host_m_sun;
    let (est_q, est_me, est_mj) = (None, None, None);

    Some(MicrolensingFit {
        t0_hr: (best_t0 * 1000.0).round() / 1000.0,
        t_e_hr: (best_te * 1000.0).round() / 1000.0,
        u0: (best_u0 * 1000.0).round() / 1000.0,
        a_max: (a_max * 1000.0).round() / 1000.0,
        f_source: (best_fs * 10000.0).round() / 10000.0,
        f_blend: (best_fb * 10000.0).round() / 10000.0,
        delta_chi2: (delta_chi2 * 10.0).round() / 10.0,
        outside_chi2_red: (outside_chi2_red * 1000.0).round() / 1000.0,
        anomaly_snr: (best_run_peak * 100.0).round() / 100.0,
        anomaly_duration_hr: anom_dur,
        est_mass_ratio_q: est_q,
        est_mass_earth: est_me,
        est_mass_jupiter: est_mj,
        model_rel_flux,
    })
}

#[inline]
pub fn paczynski_amp(t: f64, t0: f64, te: f64, u0: f64) -> f64 {
    let dt = (t - t0) / te;
    let u2 = u0 * u0 + dt * dt;
    let u = u2.sqrt().max(1e-6);
    (u2 + 2.0) / (u * (u2 + 4.0).sqrt())
}

/// Finite-source broadened Paczyński amplification approximation (`rho` in Einstein radii).
/// Reduces cleanly to exact `paczynski_amp` when `rho == 0.0`, while capturing flat-topped
/// finite-source broadening for small/planetary-mass lenses (e.g. Rubin & Szapudi 2026).
#[inline]
pub fn paczynski_amp_fs(t: f64, t0: f64, te: f64, u0: f64, rho: f64) -> f64 {
    let dt = (t - t0) / te;
    let u2 = u0 * u0 + dt * dt + 0.5 * rho * rho;
    let u = u2.sqrt().max(1e-6);
    (u2 + 2.0) / (u * (u2 + 4.0).sqrt())
}
