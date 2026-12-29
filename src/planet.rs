use serde::{Deserialize, Serialize};

/// Transit fit & planet size / approximate mass estimate from a light curve.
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
    /// Fractional flux depth `dF / F` (e.g., 0.01 = 1% dip).
    pub depth: f64,
    /// Detection significance of the box dip in sigma.
    pub bls_snr: f64,
    /// Planet-to-star radius ratio `sqrt(depth)`.
    pub rp_over_rs: f64,
    /// Estimated planet radius in Earth radii (assuming nominal host radius `R_star`).
    pub est_radius_earth: f64,
    /// Estimated planet radius in Jupiter radii.
    pub est_radius_jupiter: f64,
    /// Approximate planet mass in Earth masses via Chen & Kipping (2017) Forecaster M-R relation.
    pub est_mass_earth: f64,
    /// Approximate planet mass in Jupiter masses.
    pub est_mass_jupiter: f64,
    /// Assumed host star radius in solar radii used for conversion.
    pub assumed_host_r_sun: f64,
    /// Human-readable physical regime (`terrestrial`, `sub-neptune`, `neptune`, `jupiter`, `eclipsing_binary`).
    pub regime: String,
    /// Model relative flux evaluated at every observation timestamp (for plotting overlay).
    pub model_rel_flux: Vec<f32>,
}

/// Gravitational microlensing Paczyński point-lens fit + planetary anomaly estimate.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MicrolensingFit {
    /// Peak magnification time `t0` (hours since epoch 0).
    pub t0_hr: f64,
    /// Einstein crossing time `tE` (hours).
    pub t_e_hr: f64,
    /// Impact parameter `u0` (smaller = higher peak magnification).
    pub u0: f64,
    /// Peak magnification `A_max`.
    pub a_max: f64,
    /// Improvement in chi-squared over a flat baseline (`chi2_flat - chi2_lens`).
    pub delta_chi2: f64,
    /// Peak residual planetary anomaly significance (sigma above/below Paczyński curve).
    pub anomaly_snr: f64,
    /// Estimated duration of any planetary caustic anomaly (hours).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anomaly_duration_hr: Option<f64>,
    /// Approximate planet-to-star mass ratio `q = M_p / M_star` (if anomaly detected).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub est_mass_ratio_q: Option<f64>,
    /// Approximate planet mass in Earth masses assuming `M_star = 0.5 M_sun`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub est_mass_earth: Option<f64>,
    /// Approximate planet mass in Jupiter masses assuming `M_star = 0.5 M_sun`.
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
    pub summary_note: String,
}

/// Runs both Box-Least-Squares transit search and Paczyński microlensing + planetary
/// anomaly fitting on a normalized light curve `(hours, rel_flux, rel_err)`.
pub fn analyze_light_curve(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    assumed_host_r_sun: f64,
    assumed_host_m_sun: f64,
) -> PlanetAnalysis {
    if hours.len() < 4 || hours.len() != rel_flux.len() || hours.len() != rel_err.len() {
        return PlanetAnalysis {
            transit: None,
            microlensing: None,
            summary_note: "Too few epochs for planetary model fitting.".to_string(),
        };
    }

    let transit = fit_transit_bls(hours, rel_flux, rel_err, assumed_host_r_sun);
    let microlensing = fit_paczynski_microlensing(hours, rel_flux, rel_err, assumed_host_m_sun);

    let summary_note = match (&transit, &microlensing) {
        (Some(tr), _) if tr.bls_snr >= 6.0 && tr.regime != "eclipsing_binary" => format!(
            "Transit-like dip ({:.2}% depth, {:.1}σ): ~{:.1} R⊕ (~{:.1} M⊕, {}).",
            tr.depth * 100.0,
            tr.bls_snr,
            tr.est_radius_earth,
            tr.est_mass_earth,
            tr.regime
        ),
        (Some(tr), _) if tr.bls_snr >= 6.0 => format!(
            "Deep eclipse ({:.1}% depth, {:.1}σ): likely eclipsing binary (~{:.1} R_J).",
            tr.depth * 100.0,
            tr.bls_snr,
            tr.est_radius_jupiter
        ),
        (_, Some(ml)) if ml.delta_chi2 >= 25.0 => {
            if let (Some(q), Some(me)) = (ml.est_mass_ratio_q, ml.est_mass_earth) {
                format!(
                    "Microlensing-like brightening (A_max={:.2}×, Δχ²={:.0}) with {:.1}σ anomaly (q≈{:.2e}, ~{:.1} M⊕).",
                    ml.a_max, ml.delta_chi2, ml.anomaly_snr, q, me
                )
            } else {
                format!(
                    "Single-lens Paczyński brightening (A_max={:.2}×, tE={:.1}h, Δχ²={:.0}).",
                    ml.a_max, ml.t_e_hr, ml.delta_chi2
                )
            }
        }
        _ => "Stellar variability / baseline scatter (no high-significance planet model fit)."
            .to_string(),
    };

    PlanetAnalysis {
        transit,
        microlensing,
        summary_note,
    }
}

/// Box Least Squares (BLS) single-event & periodic transit search + Chen & Kipping mass-radius estimate.
pub fn fit_transit_bls(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    assumed_host_r_sun: f64,
) -> Option<TransitFit> {
    let n = hours.len();
    let span = hours.last().copied().unwrap_or(0.0) - hours.first().copied().unwrap_or(0.0);
    if span <= 0.0 || n < 4 {
        return None;
    }

    // Estimate out-of-transit baseline using upper 70th percentile so deep dips don't drag baseline down.
    let mut sorted: Vec<f64> = rel_flux.iter().map(|&v| v as f64).collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let baseline = sorted[(n * 70 / 100).min(n - 1)].max(1e-4);

    let mut best_snr = 0.0f64;
    let mut best_tmid = 0.0f64;
    let mut best_dur = 0.0f64;
    let mut best_period: Option<f64> = None;
    let mut best_depth = 0.0f64;

    // Candidate durations from 0.4h up to 35% of total span.
    let dur_fracs = [0.05, 0.08, 0.12, 0.18, 0.25, 0.35];

    // 1. Single-transit box scan across all observed timestamps.
    for &df in &dur_fracs {
        let dur = (span * df).max(0.35);
        for &t_mid in hours {
            let mut sum_w_in = 0.0f64;
            let mut sum_wd_in = 0.0f64;
            let mut n_in = 0usize;
            for i in 0..n {
                if (hours[i] - t_mid).abs() <= 0.5 * dur {
                    let sig = (rel_err[i] as f64).max(0.003);
                    let w = 1.0 / (sig * sig);
                    let dip = (baseline - rel_flux[i] as f64) / baseline;
                    sum_w_in += w;
                    sum_wd_in += w * dip;
                    n_in += 1;
                }
            }
            if n_in == 0 || n_in > n * 45 / 100 || sum_w_in <= 0.0 {
                continue;
            }
            let depth = sum_wd_in / sum_w_in;
            if depth <= 0.0005 || depth >= 0.95 {
                continue;
            }
            let snr = depth * sum_w_in.sqrt();
            if snr > best_snr {
                best_snr = snr;
                best_tmid = t_mid;
                best_dur = dur;
                best_period = None;
                best_depth = depth;
            }
        }
    }

    // 2. Periodic BLS scan if time span >= 6 hours (periods from 2.0h up to span/1.8).
    if span >= 6.0 {
        let p_min = 2.0f64;
        let p_max = span / 1.8;
        let n_periods = 60usize;
        for pi in 0..n_periods {
            let p = p_min + (p_max - p_min) * (pi as f64 / (n_periods - 1).max(1) as f64);
            for &q in &[0.06f64, 0.10, 0.16] {
                let dur = p * q;
                for phase_i in 0..24 {
                    let t0 = hours[0] + p * (phase_i as f64 / 24.0);
                    let mut sum_w_in = 0.0f64;
                    let mut sum_wd_in = 0.0f64;
                    let mut n_in = 0usize;
                    let mut distinct_transits = 0usize;
                    let mut last_cycle = i64::MIN;

                    for i in 0..n {
                        let dt = hours[i] - t0;
                        let cycle = (dt / p).round() as i64;
                        let off = (dt - cycle as f64 * p).abs();
                        if off <= 0.5 * dur {
                            let sig = (rel_err[i] as f64).max(0.003);
                            let w = 1.0 / (sig * sig);
                            let dip = (baseline - rel_flux[i] as f64) / baseline;
                            sum_w_in += w;
                            sum_wd_in += w * dip;
                            n_in += 1;
                            if cycle != last_cycle {
                                distinct_transits += 1;
                                last_cycle = cycle;
                            }
                        }
                    }
                    if distinct_transits < 2 || n_in < 2 || n_in > n * 45 / 100 {
                        continue;
                    }
                    let depth = sum_wd_in / sum_w_in;
                    if depth <= 0.0005 || depth >= 0.95 {
                        continue;
                    }
                    let snr = depth * sum_w_in.sqrt();
                    if snr > best_snr * 1.05 {
                        best_snr = snr;
                        best_tmid = t0;
                        best_dur = dur;
                        best_period = Some(p);
                        best_depth = depth;
                    }
                }
            }
        }
    }

    if best_snr < 3.0 {
        return None;
    }

    // Physical radius & Chen-Kipping (2017) Forecaster approximate mass estimate.
    // 1 R_sun = 109.076 R_earth; 1 R_jupiter = 11.209 R_earth; 1 M_jupiter = 317.828 M_earth.
    let rp_over_rs = best_depth.sqrt();
    let est_radius_earth = rp_over_rs * assumed_host_r_sun * 109.076;
    let est_radius_jupiter = est_radius_earth / 11.209;
    let est_mass_earth = chen_kipping_mass_earth(est_radius_earth);
    let est_mass_jupiter = est_mass_earth / 317.828;

    let regime = if est_radius_earth < 1.6 {
        "terrestrial"
    } else if est_radius_earth < 3.8 {
        "sub_neptune"
    } else if est_radius_earth < 8.0 {
        "neptune"
    } else if est_radius_earth <= 22.0 {
        "jupiter"
    } else {
        "eclipsing_binary"
    }
    .to_string();

    let model_rel_flux: Vec<f32> = hours
        .iter()
        .map(|&h| {
            let in_tr = match best_period {
                Some(p) => {
                    let dt = h - best_tmid;
                    let cycle = (dt / p).round();
                    (dt - cycle * p).abs() <= 0.5 * best_dur
                }
                None => (h - best_tmid).abs() <= 0.5 * best_dur,
            };
            let v = if in_tr {
                baseline * (1.0 - best_depth)
            } else {
                baseline
            };
            (v as f32 * 10000.0).round() / 10000.0
        })
        .collect();

    Some(TransitFit {
        t_mid_hr: (best_tmid * 1000.0).round() / 1000.0,
        duration_hr: (best_dur * 1000.0).round() / 1000.0,
        period_hr: best_period.map(|p| (p * 1000.0).round() / 1000.0),
        depth: (best_depth * 100000.0).round() / 100000.0,
        bls_snr: (best_snr * 100.0).round() / 100.0,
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

/// Empirical Chen & Kipping (2017) piecewise mass-radius relation (`R` in `R_earth` -> `M` in `M_earth`).
fn chen_kipping_mass_earth(r_earth: f64) -> f64 {
    if r_earth <= 0.0 {
        return 0.0;
    }
    if r_earth < 1.23 {
        // Terran worlds: R = 1.008 * M^0.279  =>  M = (R / 1.008)^(1/0.279)
        (r_earth / 1.008).powf(1.0 / 0.279)
    } else if r_earth < 11.1 {
        // Neptunian worlds: R = 0.808 * M^0.589  =>  M = (R / 0.808)^(1/0.589)
        (r_earth / 0.808).powf(1.0 / 0.589)
    } else if r_earth < 16.0 {
        // Jovian giant plateau (~0.3 to 5 M_J; radius barely changes with mass due to electron degeneracy).
        317.828 * ((r_earth / 11.209).powf(2.0)).clamp(0.4, 8.0)
    } else {
        // Brown dwarf / low-mass stellar companion regime.
        317.828 * 15.0 * (r_earth / 16.0).powf(1.5)
    }
}

/// Paczyński point-source point-lens gravitational microlensing fitter + planetary anomaly check.
pub fn fit_paczynski_microlensing(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    assumed_host_m_sun: f64,
) -> Option<MicrolensingFit> {
    let n = hours.len();
    let span = hours.last().copied().unwrap_or(0.0) - hours.first().copied().unwrap_or(0.0);
    if span <= 0.0 || n < 5 {
        return None;
    }

    // Baseline = lower 30th percentile (unmagnified flux).
    let mut sorted: Vec<f64> = rel_flux.iter().map(|&v| v as f64).collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let f_base = sorted[(n * 30 / 100).min(n - 1)].max(1e-4);

    let mut chi2_flat = 0.0f64;
    let mut peak_idx = 0usize;
    let mut peak_val = f64::NEG_INFINITY;
    for i in 0..n {
        let f = rel_flux[i] as f64;
        let sig = (rel_err[i] as f64).max(0.005);
        let r = (f - f_base) / sig;
        chi2_flat += r * r;
        if f > peak_val {
            peak_val = f;
            peak_idx = i;
        }
    }

    let approx_a_max = (peak_val / f_base).max(1.01);
    if approx_a_max < 1.06 {
        return None;
    }

    // Grid search over `(t0, tE, u0)` around the observed peak.
    let t0_center = hours[peak_idx];
    let mut best_chi2 = f64::INFINITY;
    let mut best_params = (t0_center, span * 0.25, 0.8f64);

    let te_grid = [
        span * 0.08,
        span * 0.15,
        span * 0.25,
        span * 0.45,
        span * 0.80,
        span * 1.50,
    ];
    let u0_grid = [0.1, 0.2, 0.35, 0.5, 0.7, 0.95, 1.2, 1.5, 1.9];
    let dt0_offsets = [-0.15, -0.05, 0.0, 0.05, 0.15];

    for &te in &te_grid {
        let te = te.max(0.25);
        for &dt0_f in &dt0_offsets {
            let t0 = t0_center + dt0_f * te;
            for &u0 in &u0_grid {
                let mut c2 = 0.0f64;
                for i in 0..n {
                    let a = paczynski_amp(hours[i], t0, te, u0);
                    let model = f_base * a;
                    let sig = (rel_err[i] as f64).max(0.005);
                    let r = (rel_flux[i] as f64 - model) / sig;
                    c2 += r * r;
                }
                if c2 < best_chi2 {
                    best_chi2 = c2;
                    best_params = (t0, te, u0);
                }
            }
        }
    }

    let delta_chi2 = chi2_flat - best_chi2;
    if delta_chi2 < 12.0 {
        return None;
    }

    let (t0, te, u0) = best_params;
    let a_max = paczynski_amp(t0, t0, te, u0);
    let mut model_rel_flux = Vec::with_capacity(n);
    let mut max_anom_snr = 0.0f64;
    let mut anom_points = 0usize;

    for i in 0..n {
        let model = f_base * paczynski_amp(hours[i], t0, te, u0);
        model_rel_flux.push((model as f32 * 10000.0).round() / 10000.0);
        let sig = (rel_err[i] as f64).max(0.005);
        let dev = (rel_flux[i] as f64 - model).abs() / sig;
        if dev > max_anom_snr {
            max_anom_snr = dev;
        }
        if dev >= 3.5 {
            anom_points += 1;
        }
    }

    // If a sharp planetary caustic anomaly (>= 4.5 sigma) appears on top of the host event,
    // estimate mass ratio q ≈ (t_p / t_E)^2 and planet mass M_p = q * M_star.
    let (anom_dur, est_q, est_me, est_mj) = if max_anom_snr >= 4.5 && anom_points >= 1 {
        let cadence = span / (n - 1).max(1) as f64;
        let t_p = (anom_points as f64 * cadence).min(te * 0.35);
        let q = (t_p / te).powi(2).clamp(1e-6, 0.05);
        // 1 M_sun = 332,946 M_earth; 1 M_jupiter = 317.828 M_earth.
        let m_earth = q * assumed_host_m_sun * 332_946.0;
        let m_jup = m_earth / 317.828;
        (
            Some((t_p * 1000.0).round() / 1000.0),
            Some(q),
            Some((m_earth * 10.0).round() / 10.0),
            Some((m_jup * 10000.0).round() / 10000.0),
        )
    } else {
        (None, None, None, None)
    };

    Some(MicrolensingFit {
        t0_hr: (t0 * 1000.0).round() / 1000.0,
        t_e_hr: (te * 1000.0).round() / 1000.0,
        u0: (u0 * 1000.0).round() / 1000.0,
        a_max: (a_max * 1000.0).round() / 1000.0,
        delta_chi2: (delta_chi2 * 10.0).round() / 10.0,
        anomaly_snr: (max_anom_snr * 100.0).round() / 100.0,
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
