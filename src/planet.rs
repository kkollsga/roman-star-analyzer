use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Minimum clean observational epochs required for a vetted stellar signal to cross the
/// `HIGH` confidence Discovery Boundary. Signals with fewer epochs that pass all active
/// physical vetoes are retained (not dropped!) at `LOW` confidence for priority follow-up infill.
pub const DISCOVERY_CONFIDENCE_MIN_EPOCHS: usize = 16;

/// Maps clean observational epoch depth into the canonical discovery confidence tier.
pub fn confidence_tier_for_epochs(epochs: usize) -> &'static str {
    if epochs >= DISCOVERY_CONFIDENCE_MIN_EPOCHS {
        "HIGH"
    } else {
        "LOW"
    }
}

/// Canonical 7-group discovery taxonomy shared identically across Rust (`ProofPacket`,
/// `CommunityInventory`, `CandidateRegistry`) and Explorer UI (`discoveries_db.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryGroup {
    /// Group 1: Transiting planet candidates & gravitational microlensing events.
    PlanetOrLens,
    /// Group 2: Moving Solar System objects (asteroids, Trojans, KBOs — MPC code 289).
    SolarSystemMover,
    /// Group 3: Supernovae, novae, TDEs, and eruptive cosmic transients.
    ExplosionTransient,
    /// Group 4: Fast-rise exponential-decay (FRED) stellar flares.
    StellarFlare,
    /// Group 5: Deep, alternating, or PSF-resolved blended eclipsing binaries.
    EclipsingBinary,
    /// Group 6: Periodic pulsating & rotating variable stars.
    PulsatingRotatingVariable,
    /// Group 7: Statistically real, vetted-PASS unexplained dimming/brightening (P2 follow-up).
    UnexplainedSignal,
}

impl DiscoveryGroup {
    pub fn as_str(&self) -> &'static str {
        match self {
            DiscoveryGroup::PlanetOrLens => "planet_or_lens",
            DiscoveryGroup::SolarSystemMover => "solar_system_mover",
            DiscoveryGroup::ExplosionTransient => "explosion_transient",
            DiscoveryGroup::StellarFlare => "stellar_flare",
            DiscoveryGroup::EclipsingBinary => "eclipsing_binary",
            DiscoveryGroup::PulsatingRotatingVariable => "pulsating_rotating_variable",
            DiscoveryGroup::UnexplainedSignal => "unexplained_signal",
        }
    }
}

/// Orthogonal physical evidence badge explaining *how* a discovery was detected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EvidenceBadge {
    TransitDip,
    BinaryCaustic,
    CompactSingleLens,
    MovingTrackAdes,
    NewSourceTransient,
    EruptiveOutburst,
    FredStellarFlare,
    DeepEclipse,
    PsfBlendedEclipse,
    PeriodicWave,
    SmoothDriftVariable,
    UnclassifiedDimming,
    UnclassifiedBrightening,
}

impl EvidenceBadge {
    pub fn as_str(&self) -> &'static str {
        match self {
            EvidenceBadge::TransitDip => "TRANSIT_DIP",
            EvidenceBadge::BinaryCaustic => "BINARY_CAUSTIC",
            EvidenceBadge::CompactSingleLens => "COMPACT_SINGLE_LENS",
            EvidenceBadge::MovingTrackAdes => "MOVING_TRACK_ADES",
            EvidenceBadge::NewSourceTransient => "NEW_SOURCE_TRANSIENT",
            EvidenceBadge::EruptiveOutburst => "ERUPTIVE_OUTBURST",
            EvidenceBadge::FredStellarFlare => "FRED_STELLAR_FLARE",
            EvidenceBadge::DeepEclipse => "DEEP_ECLIPSE",
            EvidenceBadge::PsfBlendedEclipse => "PSF_BLENDED_ECLIPSE",
            EvidenceBadge::PeriodicWave => "PERIODIC_WAVE",
            EvidenceBadge::SmoothDriftVariable => "SMOOTH_DRIFT_VARIABLE",
            EvidenceBadge::UnclassifiedDimming => "UNCLASSIFIED_DIMMING",
            EvidenceBadge::UnclassifiedBrightening => "UNCLASSIFIED_BRIGHTENING",
        }
    }
}

/// Orthogonal novelty status separating genuine new candidates from known catalog re-detections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NoveltyStatus {
    ConfirmedExoplanetRedetected,
    KnownPlanetHostNearby,
    KnownMpcMover,
    KnownTnsTransient,
    KnownVariable,
    NovelCandidate,
    NeedsFollowup,
    UnverifiedCatalogError,
    UnverifiedCatalogSkipped,
}

impl NoveltyStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            NoveltyStatus::ConfirmedExoplanetRedetected => "CONFIRMED_EXOPLANET_REDETECTED",
            NoveltyStatus::KnownPlanetHostNearby => "KNOWN_PLANET_HOST_NEARBY",
            NoveltyStatus::KnownMpcMover => "KNOWN_MPC_MOVER",
            NoveltyStatus::KnownTnsTransient => "KNOWN_TNS_TRANSIENT",
            NoveltyStatus::KnownVariable => "KNOWN_VARIABLE",
            NoveltyStatus::NovelCandidate => "NOVEL_CANDIDATE",
            NoveltyStatus::NeedsFollowup => "NEEDS_FOLLOWUP",
            NoveltyStatus::UnverifiedCatalogError => "UNVERIFIED_CATALOG_ERROR",
            NoveltyStatus::UnverifiedCatalogSkipped => "UNVERIFIED_CATALOG_SKIPPED",
        }
    }
}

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
    /// Secondary eclipse significance at phase 0.5 (sigma; >= 4.0 indicates eclipsing binary).
    #[serde(default)]
    pub sec_eclipse_snr: f64,
    /// Pont et al. (2006) correlated red-noise beta factor applied to `bls_snr`.
    #[serde(default)]
    pub beta_red: f64,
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
    /// Finite-source angular radius `rho` in Einstein radii (`0.0` for point-source Paczyński).
    #[serde(default)]
    pub rho: f64,
    /// Full-width at half-maximum of the fitted flux excess `A(t) - 1` (hours).
    #[serde(default)]
    pub fwhm_hr: f64,
    /// Peak source magnification `A_max`.
    pub a_max: f64,
    /// Observed fractional peak flux excess `(F_peak - F_base) / F_base` (accounts for blending).
    #[serde(default)]
    pub obs_peak_excess: f64,
    /// Unconditional leave-top-2-points-out integrated significance (sigma, red-noise scaled).
    #[serde(default)]
    pub l2o_snr: f64,
    /// True when timescale/finite-source regime probes planetary/free-floating masses (`tE < 12h` or `rho >= 0.5`).
    #[serde(default)]
    pub is_ffp_regime: bool,
    /// Fitted source baseline flux `F_s` (relative units).
    pub f_source: f64,
    /// Fitted unmagnified blend flux `F_b` (relative units).
    pub f_blend: f64,
    /// Improvement in chi-squared over weighted flat baseline (`chi2_flat - chi2_lens`).
    pub delta_chi2: f64,
    /// Reduced chi-squared of the smooth Paczyński fit outside any localized anomaly.
    pub outside_chi2_red: f64,
    /// Improvement of symmetric Paczyński lens over the best fast-rise exponential-decay
    /// stellar flare model (`chi2_flare - chi2_lens`; positive favors true microlensing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_chi2_vs_flare: Option<f64>,
    /// Improvement of Paczyński lens over the best 1-harmonic periodic variable model
    /// (`chi2_sinusoid - chi2_lens`; positive favors an isolated lens over smooth pulsation/rotation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_chi2_vs_harmonic: Option<f64>,
    /// Improvement of Paczyński lens over a smooth quadratic baseline drift
    /// (`chi2_poly_drift - chi2_lens`; positive rejects slow monotonic trends & visit-wide humps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_chi2_vs_drift: Option<f64>,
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

/// First-class Fast-Rise Exponential-Decay (FRED) stellar flare model fit (Group 4).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlareFit {
    pub t_peak_hr: f64,
    pub tau_rise_hr: f64,
    pub tau_decay_hr: f64,
    pub amp_rel: f64,
    pub delta_chi2: f64,
    pub l1o_snr: f64,
    pub model_rel_flux: Vec<f32>,
}

/// First-class periodic sinusoidal variable star model fit (Group 6).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodicFit {
    pub period_hr: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period_uncertainty_hr: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_alias_power: Option<f64>,
    pub amplitude_rel: f64,
    pub delta_chi2: f64,
    pub cycles_covered: f64,
    pub model_rel_flux: Vec<f32>,
}

/// Lightweight Gaia DR3-style (Mowlavi et al. 2023) geometric eclipsing-binary model:
/// primary inverted Gaussian + optional secondary inverted Gaussian + optional ellipsoidal cosine.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EclipsingBinaryFit {
    pub t_primary_hr: f64,
    pub primary_sigma_hr: f64,
    pub primary_depth: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t_secondary_hr: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_depth: Option<f64>,
    pub ellipsoidal_amp: f64,
    pub baseline_flux: f64,
    pub delta_chi2: f64,
    pub chi2_red: f64,
    pub morphology: String,
    pub model_rel_flux: Vec<f32>,
}

/// Preserved model-ambiguity evidence for genuine physical signals that did not satisfy
/// strict HIGH-confidence separation (e.g., lens vs 2-harmonic variable, or visit-edge flare).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FitAmbiguity {
    pub kind: String,
    pub reason: String,
    pub delta_chi2: f64,
    pub competitor_margin: f64,
    pub detail: String,
}

/// Combined planetary & astrophysical model evaluation attached to a Proof Packet.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanetAnalysis {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transit: Option<TransitFit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microlensing: Option<MicrolensingFit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flare: Option<FlareFit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub periodic: Option<PeriodicFit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eclipsing_binary: Option<EclipsingBinaryFit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambiguity: Option<FitAmbiguity>,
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
            flare: None,
            periodic: None,
            eclipsing_binary: None,
            ambiguity: None,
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
            flare: None,
            periodic: None,
            eclipsing_binary: None,
            ambiguity: None,
            valid_epochs_used,
            summary_note: "Too few clean valid epochs for planetary model fitting.".to_string(),
            model_caveat: "Masked invalid/DQ-flagged epochs excluded.".to_string(),
        };
    }

    let transit = fit_transit_bls(hours, rel_flux, rel_err, &valid_mask, assumed_host_r_sun);
    let mut ml_amb: Option<FitAmbiguity> = None;
    let microlensing = fit_paczynski_microlensing_impl(
        hours,
        rel_flux,
        rel_err,
        &valid_mask,
        assumed_host_m_sun,
        Some(&mut ml_amb),
    );
    let mut fl_amb: Option<FitAmbiguity> = None;
    let flare = if microlensing.is_none() {
        fit_fred_stellar_flare_impl(hours, rel_flux, rel_err, &valid_mask, Some(&mut fl_amb))
    } else {
        None
    };
    let periodic = fit_periodic_wave(hours, rel_flux, rel_err, &valid_mask);
    let eclipsing_binary = fit_geometric_eb_model(hours, rel_flux, rel_err, &valid_mask);
    let ambiguity = ml_amb.or(fl_amb);

    let summary_note = match (&transit, &microlensing, &flare, &periodic) {
        (Some(tr), _, _, _) if tr.bls_snr >= 6.0 && tr.regime != "eclipsing_binary" => format!(
            "Transit-like dip ({:.2}% depth, {:.1}σ, {} clean pts): exploratory ~{:.1} R⊕ ({}).",
            tr.depth * 100.0,
            tr.bls_snr,
            tr.valid_in_transit,
            tr.est_radius_earth,
            tr.regime
        ),
        (Some(tr), _, _, _) if tr.bls_snr >= 6.0 => format!(
            "Deep eclipse ({:.1}% depth, {:.1}σ, {} clean pts): likely eclipsing binary (~{:.1} R_J).",
            tr.depth * 100.0,
            tr.bls_snr,
            tr.valid_in_transit,
            tr.est_radius_jupiter
        ),
        (_, Some(ml), _, _) if ml.delta_chi2 >= 25.0 => {
            if let (Some(q), Some(me)) = (ml.est_mass_ratio_q, ml.est_mass_earth) {
                format!(
                    "Blended Paczyński brightening (A_max={:.2}×, Δχ²={:.0}) with localized {:.1}σ anomaly (exploratory q≈{:.2e}, ~{:.1} M⊕).",
                    ml.a_max, ml.delta_chi2, ml.anomaly_snr, q, me
                )
            } else {
                format!(
                    "Smooth blended FSPL/Paczyński brightening (A_max={:.2}×, tE={:.2}h, ρ={:.2}, Δχ²={:.0}, χ²_red={:.2}).",
                    ml.a_max, ml.t_e_hr, ml.rho, ml.delta_chi2, ml.outside_chi2_red
                )
            }
        }
        (_, _, Some(fl), _) if fl.delta_chi2 >= 25.0 => format!(
            "Fast-rise stellar flare (+{:.1}% peak, τ_decay={:.2}h, Δχ²={:.0}).",
            fl.amp_rel * 100.0,
            fl.tau_decay_hr,
            fl.delta_chi2
        ),
        (_, _, _, Some(pw)) if pw.delta_chi2 >= 25.0 => format!(
            "Periodic stellar wave (P={:.2}h, ±{:.1}%, Δχ²={:.0}).",
            pw.period_hr,
            pw.amplitude_rel * 100.0,
            pw.delta_chi2
        ),
        _ => "Stellar variability / baseline scatter (no high-significance planet model fit)."
            .to_string(),
    };

    PlanetAnalysis {
        transit,
        microlensing,
        flare,
        periodic,
        eclipsing_binary,
        ambiguity,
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
                    // Leave-deepest-1-point-out (L1O) guard: prevents a single bad-pixel dropout
                    // (`rel_flux ~ 0.01` on 1 isolated frame) from inflating a 3+ epoch window
                    // into a fake transit/dip candidate while preserving all real multi-epoch dips.
                    let mut min_f = f64::INFINITY;
                    let mut min_w = 0.0f64;
                    let mut min_wf = 0.0f64;
                    for k in l..r {
                        if vf[k] < min_f {
                            min_f = vf[k];
                            min_w = vw[k];
                            min_wf = vw[k] * vf[k];
                        }
                    }
                    let w_in_l1o = w_in - min_w;
                    let l1o_ok = if w_in_l1o > 0.0 {
                        let f_in_l1o = ((pref_wf[r] - pref_wf[l]) - min_wf) / w_in_l1o;
                        let sig_l1o = (1.0 / w_in_l1o + 1.0 / w_out).sqrt();
                        f_in_l1o < f_out && ((f_out - f_in_l1o) / sig_l1o) >= 2.5
                    } else {
                        false
                    };
                    if l1o_ok {
                        out.dip_snr = snr as f32;
                        out.dip_depth = depth as f32;
                        out.dip_n = n_in;
                    }
                }
            } else if diff > 0.0 {
                let snr = diff / sigma_diff;
                let amp = diff / f_out;
                // Trigger brightenings on either window-average >= 0.6% OR top-3 peak excess >= 1.2%
                // so narrow/peaked faint finite-source microlensing events aren't missed by box dilution,
                // while enforcing an UNCONDITIONAL leave-top-2-points-out gate (l2o_snr >= 3.5)!
                if snr > out.bright_snr as f64 {
                    let (mut max1_w, mut max1_wf) = (0.0f64, 0.0f64);
                    let (mut max2_w, mut max2_wf) = (0.0f64, 0.0f64);
                    let (mut max1_f, mut max2_f, mut max3_f) =
                        (f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
                    for k in l..r {
                        if vf[k] > max1_f {
                            max3_f = max2_f;
                            max2_f = max1_f;
                            max2_w = max1_w;
                            max2_wf = max1_wf;
                            max1_f = vf[k];
                            max1_w = vw[k];
                            max1_wf = vw[k] * vf[k];
                        } else if vf[k] > max2_f {
                            max3_f = max2_f;
                            max2_f = vf[k];
                            max2_w = vw[k];
                            max2_wf = vw[k] * vf[k];
                        } else if vf[k] > max3_f {
                            max3_f = vf[k];
                        }
                    }
                    let top3_amp = if max3_f.is_finite() {
                        (max3_f - f_out) / f_out
                    } else {
                        0.0
                    };
                    if amp >= 0.006 || top3_amp >= 0.012 {
                        let w_rem = w_in - max1_w - max2_w;
                        if w_rem > 0.0 {
                            let f_rem = ((pref_wf[r] - pref_wf[l]) - max1_wf - max2_wf) / w_rem;
                            let l2o_snr = (f_rem - f_out) / (1.0 / w_rem + 1.0 / w_out).sqrt();
                            if l2o_snr >= 3.5 {
                                out.bright_snr = snr as f32;
                                out.bright_amp = amp.max(top3_amp) as f32;
                                out.bright_n = n_in;
                            }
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

    // Adversarial false-positive vetoes (Phase 2):
    // 1. Compute exact transit model chi2 and out-of-transit standardized residuals.
    let mut chi2_transit = 0.0f64;
    let mut out_resids = Vec::with_capacity(m);
    let mut vsig_vec = Vec::with_capacity(m);
    for i in 0..m {
        let sig = (1.0 / vw[i]).sqrt();
        vsig_vec.push(sig);
        let in_tr = match best_period {
            Some(p) => {
                let dt = vt[i] - best_tmid;
                let cyc = (dt / p).round();
                (dt - cyc * p).abs() <= 0.5 * best_dur
            }
            None => (vt[i] - best_tmid).abs() <= 0.5 * best_dur,
        };
        let pred = if in_tr {
            best_f_out * (1.0 - best_depth)
        } else {
            best_f_out
        };
        let r = (vf[i] - pred) / sig;
        chi2_transit += r * r;
        let near_edge = match best_period {
            Some(p) => {
                let dt = vt[i] - best_tmid;
                let cyc = (dt / p).round();
                (dt - cyc * p).abs() <= 0.75 * best_dur
            }
            None => (vt[i] - best_tmid).abs() <= 0.75 * best_dur,
        };
        if !near_edge {
            out_resids.push(r);
        }
    }

    // 2. Permanent step-jump competitor: reject baseline step discontinuities that mimic a box dip!
    if let Some(chi2_step) = fit_step_jump_chi2(&vt, &vf, &vsig_vec, &vw) {
        let step_margin = if best_period.is_none() { 2.0 } else { -4.0 };
        if chi2_step <= chi2_transit + step_margin {
            return None;
        }
    }

    // 3. Pont et al. (2006) correlated red-noise beta factor on out-of-transit residuals:
    // preserves white-noise SNR (beta ≈ 1.0) while suppressing AR(1) red-noise false transits!
    let beta_red = pont_red_noise_beta(&out_resids, best_n_in.max(2));
    best_snr /= beta_red;
    if best_snr < 3.5 {
        return None;
    }

    // 4. High-coverage transit quality vetoes (Astra P1 #6, zero rescan):
    //    - Leave-one-out SNR >= 4.0 when `m >= 16` and `best_n_in >= 3` (rejects single-point dips)
    //    - Bilateral pre- and post-event baseline (`>= 2` clean OOT points on each side for
    //      single events; reject periodic aliases where >= 50% of in-transit points sit at the
    //      first/last 2 boundary exposures!)
    //    - Smooth sinusoidal variable competition (`chi2_sin <= chi2_transit + 4.0` -> smooth
    //      pulsator/rotator, not a box transit!).
    if m >= 16 && best_n_in >= 3 {
        let mut in_indices = Vec::new();
        let mut in_sigs = Vec::new();
        for i in 0..m {
            let in_tr = match best_period {
                Some(p) => {
                    let dt = vt[i] - best_tmid;
                    let cyc = (dt / p).round();
                    (dt - cyc * p).abs() <= 0.5 * best_dur
                }
                None => (vt[i] - best_tmid).abs() <= 0.5 * best_dur,
            };
            if in_tr {
                in_indices.push(i);
                in_sigs.push((best_f_out - vf[i]) / vsig_vec[i]);
            }
        }
        if in_sigs.len() >= 3 {
            in_sigs.sort_by(|a, b| b.total_cmp(a));
            let rem = &in_sigs[1..];
            let l1o_snr = (rem.iter().sum::<f64>() / (rem.len() as f64).sqrt()) / beta_red;
            if l1o_snr < 4.0 {
                return None;
            }
        }
        if best_period.is_none() && !in_indices.is_empty() {
            let first_in = in_indices[0];
            let last_in = *in_indices.last().unwrap();
            let pre_oot = first_in;
            let post_oot = m.saturating_sub(last_in + 1);
            if pre_oot < 2 || post_oot < 2 {
                return None;
            }
        } else if best_period.is_some() && !in_indices.is_empty() {
            let boundary_in = in_indices
                .iter()
                .filter(|&&idx| idx < 2 || idx + 2 >= m)
                .count();
            if boundary_in * 2 >= in_indices.len() {
                return None;
            }
        }
        let mut dts_tr: Vec<f64> = vt.windows(2).map(|w| (w[1] - w[0]).max(1e-6)).collect();
        dts_tr.sort_by(|a, b| a.total_cmp(b));
        let med_cad_tr = dts_tr
            .get(dts_tr.len() / 2)
            .copied()
            .unwrap_or(span / (m - 1).max(1) as f64);
        if let Some(chi2_sin) = fit_sinusoid_chi2(&vt, &vf, &vsig_vec, &vw, span, med_cad_tr) {
            if chi2_sin <= chi2_transit + 4.0 {
                return None;
            }
        }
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
    let mut sec_eclipse_snr = 0.0f64;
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
            sec_eclipse_snr = snr_sec.max(0.0);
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
        sec_eclipse_snr: (sec_eclipse_snr * 100.0).round() / 100.0,
        beta_red: (beta_red * 1000.0).round() / 1000.0,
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
    fit_paczynski_microlensing_impl(hours, rel_flux, rel_err, valid, assumed_host_m_sun, None)
}

fn fit_paczynski_microlensing_impl(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    valid: &[bool],
    assumed_host_m_sun: f64,
    out_ambiguity: Option<&mut Option<FitAmbiguity>>,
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
        // Baseline-independent Einstein timescale grid (0.08h .. 24h) PLUS span-relative seeds,
        // so short 1–4h Roman LMC events stay finely resolved even on multi-week baselines!
        let mut te_grid = vec![
            0.08,
            0.22,
            0.60,
            1.60,
            4.5,
            12.0,
            (span * 0.12).max(0.35),
            (span * 0.50).max(1.0),
            span * 1.5,
        ];
        te_grid.retain(|&t| t >= 0.05 && t <= (span * 4.0).max(24.0));
        // Extended u0 grid up to 12.0 so high-u0 finite-source Roman LMC lenses (Rubin & Szapudi Table 3) fit cleanly!
        let u0_grid = [0.08, 0.25, 0.65, 1.4, 2.8, 5.0, 8.5, 12.0];
        let dt0_fracs = [-0.15, 0.0, 0.15];

        let refine_coords = |mut best_chi2: f64,
                             mut best_t0: f64,
                             mut best_te: f64,
                             mut best_u0: f64,
                             mut best_rho: f64,
                             mut best_fs: f64,
                             mut best_fb: f64|
         -> (f64, f64, f64, f64, f64, f64, f64) {
            let mut step_t0 = (best_te * 0.18).max(0.03);
            let mut step_log_te = 0.28f64;
            let mut step_log_u0 = 0.28f64;
            let mut step_rho = if best_rho > 0.0 {
                (best_rho * 0.32).max(0.25)
            } else {
                0.0f64
            };
            for _ in 0..24 {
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
                    let cand_te =
                        (best_te * (dir * step_log_te).exp()).clamp(0.05, (span * 10.0).max(48.0));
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
                    let cand_u0 = (best_u0 * (dir * step_log_u0).exp()).clamp(0.005, 14.0);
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
                        let cand_rho = (best_rho + dir * step_rho).clamp(0.0, 14.0);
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
                    if step_log_te < 2e-4 {
                        break;
                    }
                }
            }
            (
                best_chi2, best_t0, best_te, best_u0, best_rho, best_fs, best_fb,
            )
        };

        // 1. Always fit exact point-source Paczyński (rho = 0) across the full coarse grid first.
        let mut best_ps = (
            f64::INFINITY,
            t0_center,
            (span * 0.25).max(0.5),
            0.5,
            0.0,
            f_const,
            0.0,
        );
        for &te in &te_grid {
            for &dt_f in &dt0_fracs {
                let t0 = t0_center + dt_f * te;
                for &u0 in &u0_grid {
                    let (c2, fs, fb) = eval_trial_masked(t0, te, u0, 0.0, mask, allow_blend);
                    if c2 < best_ps.0 {
                        best_ps = (c2, t0, te, u0, 0.0, fs, fb);
                    }
                }
            }
        }
        let mut best = refine_coords(
            best_ps.0, best_ps.1, best_ps.2, best_ps.3, 0.0, best_ps.5, best_ps.6,
        );

        // 2. Evaluate genuine uniform-disk-integrated FSPL seeds anchored around the converged peak
        // (covers small- to large-rho up to rho=12 planetary/free-floating lens events in <30 trials!).
        if best.0 > 2.0 {
            let fs_te_seeds = [
                (best.2 * 0.35).max(0.08),
                best.2,
                (best.2 * 2.5).min((span * 4.0).max(24.0)),
                0.25,
                1.0,
            ];
            for &init_rho in &[1.0f64, 4.0, 9.0] {
                let fs_u0_seeds = [
                    0.2 * init_rho,
                    0.65 * init_rho,
                    0.95 * init_rho,
                    1.25 * init_rho,
                ];
                let mut seed = (
                    f64::INFINITY,
                    best.1,
                    best.2,
                    0.5 * init_rho,
                    init_rho,
                    f_const,
                    0.0,
                );
                for &te in &fs_te_seeds {
                    for &u0 in &fs_u0_seeds {
                        let (c2, fs, fb) =
                            eval_trial_masked(best.1, te, u0, init_rho, mask, allow_blend);
                        if c2 < seed.0 {
                            seed = (c2, best.1, te, u0, init_rho, fs, fb);
                        }
                    }
                }
                let cand = refine_coords(seed.0, seed.1, seed.2, seed.3, init_rho, seed.5, seed.6);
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
        if unb.0 / dof <= 1.2 || chi2_flat - unb.0 < 8.0 {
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
    // - Thresholds strictly on OBSERVED flux excess `(pred_i - f_base) / f_base` (not unblended `amp_i`)
    //   so extreme blend degeneracy (`f_source << f_blend`, `a_max = 20..85`) can NEVER swallow the
    //   entire curve into `event_sigs` and bypass `pont_red_noise_beta`!
    // - Rejects 1-point and 2-point upward spikes (unconditional leave-top-2-points-out).
    // - Rejects unresolved edge-centered one-sided steps (`best_t0` outside observed span).
    let f_base = best_fs + best_fb;
    if f_base <= 1e-6 || best_t0 < vt[0] || best_t0 > vt[m - 1] {
        return None;
    }
    let a_max = paczynski_amp_fs(best_t0, best_t0, best_te, best_u0, best_rho);
    let pred_peak = best_fs * a_max + best_fb;
    let obs_peak_excess = (pred_peak - f_base) / f_base;
    if obs_peak_excess < 0.012 {
        return None;
    }
    let obs_exc_thresh = (obs_peak_excess * 0.25).clamp(0.004, 0.05);
    let mut event_sigs = Vec::new();
    let mut baseline_resids = Vec::new();
    let mut all_resids = Vec::with_capacity(m);
    for i in 0..m {
        let amp_i = paczynski_amp_fs(vt[i], best_t0, best_te, best_u0, best_rho);
        let pred_i = best_fs * amp_i + best_fb;
        let obs_exc_i = (pred_i - f_base) / f_base;
        let res_i = (vf[i] - pred_i) / vsig[i];
        all_resids.push(res_i);
        if obs_exc_i >= obs_exc_thresh {
            event_sigs.push((vf[i] - f_base) / vsig[i]);
        } else {
            baseline_resids.push(res_i);
        }
    }
    // For finite-source events (rho > 0, e.g. Earth/lunar-mass FFP crossing a giant star),
    // the physical resolved duration is `t_eff = t_E * (1 + rho)` rather than `t_E` alone.
    // Sub-cadence `t_E < med_cadence` solutions rely entirely on finite-source plateau width,
    // so they must prove genuine multi-epoch finite-source support (`rho >= 1.5`, `>= 4` event
    // points, `fwhm >= 3 * med_cadence`, stronger L2O + red-noise significance) so 2-spike +
    // 1-noise-neighbor glitches and AR(1) bumps can never masquerade as large-rho FSPL lenses!
    let subcadence_te = best_te < med_cadence;
    let te_eff_res = best_te * (1.0 + best_rho);
    if event_sigs.len() < 3 || te_eff_res < med_cadence {
        return None;
    }
    if subcadence_te && (best_rho < 1.5 || event_sigs.len() < 4) {
        return None;
    }

    // Guard against one-sided boundary steps (e.g. an edge-centered large-rho FSPL placing its
    // declining limb past `vt[m-1]` to mimic a permanent upward step jump!):
    let pred_start_exc =
        (best_fs * paczynski_amp_fs(vt[0], best_t0, best_te, best_u0, best_rho) + best_fb - f_base)
            / f_base;
    let pred_end_exc = (best_fs * paczynski_amp_fs(vt[m - 1], best_t0, best_te, best_u0, best_rho)
        + best_fb
        - f_base)
        / f_base;
    let one_sided_edge_step = (pred_end_exc > 0.60 * obs_peak_excess
        && pred_start_exc < 0.25 * obs_peak_excess)
        || (pred_start_exc > 0.60 * obs_peak_excess && pred_end_exc < 0.25 * obs_peak_excess);

    // Pont et al. (2006) correlated red-noise beta factor:
    // Use `baseline_resids` when >= 8 baseline points exist, otherwise fall back to `all_resids`
    // so extreme blend or wide-event fits can NEVER zero out the red-noise beta veto to 1.0!
    let red_pool = if baseline_resids.len() >= 8 {
        &baseline_resids
    } else {
        &all_resids
    };
    let beta_red = pont_red_noise_beta(red_pool, event_sigs.len().max(3));
    let delta_chi2 = delta_chi2 / (beta_red * beta_red);
    let min_dchi2 = if subcadence_te { 25.0 } else { 15.0 };
    if delta_chi2 < min_dchi2 {
        return None;
    }

    event_sigs.sort_by(|a, b| b.total_cmp(a));
    // UNCONDITIONAL leave-top-2-points-out integrated significance (Rubin & Szapudi Section 4):
    // no escape hatch for 1-2 point spikes or red-noise bumps!
    let rem_sigs = &event_sigs[2..];
    let l2o_snr = if rem_sigs.is_empty() {
        0.0
    } else {
        (rem_sigs.iter().sum::<f64>() / (rem_sigs.len() as f64).sqrt()) / beta_red
    };
    let min_l2o = if subcadence_te { 4.5 } else { 3.5 };
    if l2o_snr < min_l2o {
        return None;
    }
    if subcadence_te {
        let strong_rem = rem_sigs.iter().filter(|&&s| s / beta_red >= 2.0).count();
        if strong_rem < 2 {
            return None;
        }
    }

    // Compute exact full-width at half-maximum (FWHM) of the fitted FSPL flux excess `A(t) - 1`
    // via bisection on `dt > 0`.
    let peak_exc_model = (a_max - 1.0).max(0.0);
    let fwhm_hr = if peak_exc_model > 1e-6 {
        let half_target = 1.0 + 0.5 * peak_exc_model;
        let mut lo = 0.0f64;
        let mut hi = (best_te * (1.0 + best_rho).max(1.0) * 2.0).max(med_cadence);
        for _ in 0..20 {
            if paczynski_amp_fs(best_t0 + hi, best_t0, best_te, best_u0, best_rho) <= half_target {
                break;
            }
            hi *= 2.0;
            if hi > span.max(10.0) * 4.0 {
                break;
            }
        }
        for _ in 0..32 {
            let mid = 0.5 * (lo + hi);
            if paczynski_amp_fs(best_t0 + mid, best_t0, best_te, best_u0, best_rho) > half_target {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        2.0 * 0.5 * (lo + hi)
    } else {
        0.0
    };

    // Sub-cadence `t_E` finite-source solutions must span at least 3 full cadences in FWHM
    // (blocking 2.5-cadence 3-point spike mimics while passing genuine 4-6 cadence FSPL plateaus!).
    if subcadence_te && fwhm_hr < 3.0 * med_cadence {
        return None;
    }

    // Baseline-confinement gate on multi-hour visits (`m >= 7`, not only `m >= 16`!):
    // reject visit-wide humps (`fwhm > 0.65*span`), one-sided edge plateaus lacking rising or
    // falling baseline, and slow trends wider than the observing window!
    if span >= 4.0 && m >= 7 {
        if fwhm_hr > 0.65 * span || one_sided_edge_step {
            return None;
        }
        let off_mult = if m >= 16 { 1.15 } else { 0.80 };
        let off_event_pts = vt
            .iter()
            .filter(|&&t| (t - best_t0).abs() > off_mult * fwhm_hr)
            .count();
        let too_few_off = if m >= 16 {
            off_event_pts < 6 || off_event_pts * 4 < m
        } else {
            off_event_pts < 2
        };
        if too_few_off {
            return None;
        }
    }

    // Explicit astrophysical model competition (all evaluated on the same unmasked curve):
    // 1. Fast-rise exponential-decay (FRED) stellar flare competitor using effective FSPL
    //    duration `te_eff = best_te * (1.0 + best_rho)` so large-rho FSPL fits cannot undercut
    //    the flare decay timescale search!
    let te_eff = best_te * (1.0 + best_rho);
    let chi2_flare = fit_fred_flare_chi2(&vt, &vf, &vsig, &vw, peak_idx, best_t0, te_eff, span);
    let delta_chi2_vs_flare = chi2_flare.map(|cf| ((cf - chi2_lens_all) * 10.0).round() / 10.0);
    if let Some(d_fl) = delta_chi2_vs_flare {
        let min_flare_margin = if m >= 16 { 8.0 } else { 4.0 };
        if d_fl < min_flare_margin {
            return None;
        }
    }
    // 2. Permanent baseline step-jump competitor (rejects upward calibration/detector steps,
    //    with extra margin against one-sided edge-centered FSPL step mimics!).
    if let Some(chi2_step) = fit_step_jump_chi2(&vt, &vf, &vsig, &vw) {
        let step_margin = if one_sided_edge_step { 25.0 } else { 6.0 };
        if chi2_step <= chi2_lens_all + step_margin {
            return None;
        }
    }
    // 3. Smooth quadratic baseline drift competitor (`c0 + c1*u + c2*u^2`, 3 params):
    //    rejects monotonic declines, gradual rises, and broad visit-wide humps (down to m >= 7)!
    let chi2_drift = fit_poly_drift_chi2(&vt, &vf, &vsig, &vw, span);
    let delta_chi2_vs_drift = chi2_drift.map(|cd| ((cd - chi2_lens_all) * 10.0).round() / 10.0);
    if let Some(d_dr) = delta_chi2_vs_drift {
        let min_drift_margin = if m >= 16 { 8.0 } else { 6.0 };
        if d_dr < min_drift_margin {
            return None;
        }
    }
    // 4. Periodic sinusoidal & two-harmonic variable competitor (`P` up to `3.0 * span`,
    //    covering incomplete cycles like LMC11 #9858's 20.9h harmonic over a 21.2h visit!):
    //    microlensing MUST beat both 1-harmonic and 2-harmonic variable models cleanly (ΔBIC ≥ 10)!
    let chi2_sin = fit_sinusoid_chi2(&vt, &vf, &vsig, &vw, span, med_cadence);
    let chi2_f2 = if m >= 16 && span >= 4.0 {
        fit_fourier2_chi2_with_max(&vt, &vf, &vsig, &vw, span, med_cadence, 3.0)
    } else {
        None
    };
    let best_harm_chi2 = match (chi2_sin, chi2_f2) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let delta_chi2_vs_harmonic =
        best_harm_chi2.map(|cs| ((cs - chi2_lens_all) * 10.0).round() / 10.0);
    if let Some(d_sin) = chi2_sin.map(|cs| cs - chi2_lens_all) {
        let min_harm_margin = if m >= 16 { 8.0 } else { 5.0 };
        if d_sin < min_harm_margin {
            return None;
        }
    }
    if let Some(d_f2) = chi2_f2.map(|cf| cf - chi2_lens_all) {
        // Two-harmonic variable competition (`P` up to `3 * span`, Astra P1 #7):
        // rejects wide ambiguous pulsators/ellipsoidals (e.g. LMC11 #9858 where Δχ²_2harm ≈ 0.9)
        // while preserving genuine shallow high-u0 Rubin-Szapudi & compact FSPL microlensing!
        // Retain explicit `FitAmbiguity` so `src/confidence.rs` can surface genuine follow-up
        // brightenings at MEDIUM without claiming a planetary/FFP lens.
        if d_f2 < 4.0 {
            if let Some(slot) = out_ambiguity {
                *slot = Some(FitAmbiguity {
                    kind: "microlensing_vs_harmonic".to_string(),
                    reason: "LENS_VS_HARMONIC".to_string(),
                    delta_chi2: (delta_chi2 * 10.0).round() / 10.0,
                    competitor_margin: (d_f2 * 10.0).round() / 10.0,
                    detail: format!(
                        "Smooth FSPL brightening (Δχ²={delta_chi2:.1}, FWHM={fwhm_hr:.2}h) matches 2-harmonic variable within Δχ²={d_f2:.1}"
                    ),
                });
            }
            return None;
        }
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
        rho: (best_rho * 1000.0).round() / 1000.0,
        fwhm_hr: (fwhm_hr * 1000.0).round() / 1000.0,
        a_max: (a_max * 1000.0).round() / 1000.0,
        obs_peak_excess: (obs_peak_excess * 10000.0).round() / 10000.0,
        l2o_snr: (l2o_snr * 100.0).round() / 100.0,
        is_ffp_regime: best_te < 12.0 || best_rho >= 0.5,
        f_source: (best_fs * 10000.0).round() / 10000.0,
        f_blend: (best_fb * 10000.0).round() / 10000.0,
        delta_chi2: (delta_chi2 * 10.0).round() / 10.0,
        outside_chi2_red: (outside_chi2_red * 1000.0).round() / 1000.0,
        delta_chi2_vs_flare,
        delta_chi2_vs_harmonic,
        delta_chi2_vs_drift,
        anomaly_snr: (best_run_peak * 100.0).round() / 100.0,
        anomaly_duration_hr: anom_dur,
        est_mass_ratio_q: est_q,
        est_mass_earth: est_me,
        est_mass_jupiter: est_mj,
        model_rel_flux,
    })
}

/// First-class Fast-Rise Exponential-Decay (FRED) stellar flare fitter (Group 4).
/// Requires `>= 3%` peak amplitude, `tau_rise <= 0.35 * tau_decay`, `tau_decay <= 12h`,
/// leave-1-out significance `>= 4.0σ` (rejecting single-point cosmic rays!), and red-noise
/// corrected `Δχ² >= 25.0`, while beating permanent step jumps!
pub fn fit_fred_stellar_flare(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    valid: &[bool],
) -> Option<FlareFit> {
    fit_fred_stellar_flare_impl(hours, rel_flux, rel_err, valid, None)
}

fn fit_fred_stellar_flare_impl(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    valid: &[bool],
    out_ambiguity: Option<&mut Option<FitAmbiguity>>,
) -> Option<FlareFit> {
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
    if m < 7 {
        return None;
    }
    let span = vt[m - 1] - vt[0];
    if span <= 0.0 {
        return None;
    }

    let sum_w: f64 = vw.iter().sum();
    let f_const = vw.iter().zip(vf.iter()).map(|(&w, &f)| w * f).sum::<f64>() / sum_w;
    let mut chi2_flat = 0.0;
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
    let f_med = sorted[m / 2].max(1e-4);
    if (peak_val - f_med) / f_med < 0.03 {
        return None;
    }

    let t_pk = vt[peak_idx];
    let mut tp_cands = vec![t_pk];
    if peak_idx > 0 {
        tp_cands.push(vt[peak_idx - 1]);
        tp_cands.push(0.5 * (vt[peak_idx - 1] + t_pk));
    }
    if peak_idx + 1 < m {
        tp_cands.push(0.5 * (t_pk + vt[peak_idx + 1]));
    }
    let tau_grid = [0.08, 0.18, 0.40, 0.90, 1.8, 3.6, 7.2, 12.0];
    let rise_fracs = [0.02, 0.08, 0.20, 0.32];

    let mut best_c2 = f64::INFINITY;
    let mut best_tp = t_pk;
    let mut best_tr = 0.05;
    let mut best_td = 0.5;
    let mut best_base = f_med;
    let mut best_amp = 0.0;

    let td_max = (span * 1.5).max(0.5);
    let eval_fred = |tp: f64, tr: f64, td: f64| -> Option<(f64, f64, f64)> {
        if !(tr >= 0.005 && td >= 0.02 && td <= td_max && tr <= td * 0.45) {
            return None;
        }
        let (mut s_gg, mut s_g1, mut s_11, mut s_gf, mut s_1f) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for i in 0..m {
            let dt = vt[i] - tp;
            let g = if dt < 0.0 {
                (dt / tr).exp()
            } else {
                (-dt / td).exp()
            };
            let w = vw[i];
            s_gg += w * g * g;
            s_g1 += w * g;
            s_11 += w;
            s_gf += w * g * vf[i];
            s_1f += w * vf[i];
        }
        let det = s_gg * s_11 - s_g1 * s_g1;
        if det <= 1e-12 {
            return None;
        }
        let amp = (s_11 * s_gf - s_g1 * s_1f) / det;
        let base = (s_gg * s_1f - s_g1 * s_gf) / det;
        if amp <= 0.0 || base <= 0.0 || amp / base < 0.03 {
            return None;
        }
        let mut c2 = 0.0;
        for i in 0..m {
            let dt = vt[i] - tp;
            let g = if dt < 0.0 {
                (dt / tr).exp()
            } else {
                (-dt / td).exp()
            };
            let r = (vf[i] - (base + amp * g)) / vsig[i];
            c2 += r * r;
        }
        c2.is_finite().then_some((c2, base, amp))
    };

    for &tp in &tp_cands {
        for &td in &tau_grid {
            if td > td_max {
                continue;
            }
            for &rf in &rise_fracs {
                let tr = (td * rf).max(0.005);
                if let Some((c2, base, amp)) = eval_fred(tp, tr, td) {
                    if c2 < best_c2 {
                        best_c2 = c2;
                        best_tp = tp;
                        best_tr = tr;
                        best_td = td;
                        best_base = base;
                        best_amp = amp;
                    }
                }
            }
        }
    }
    if !best_c2.is_finite() {
        return None;
    }

    // Keep the coarse-grid FRED fit for all physical gates (`best_td`, `ev_sigs`, `base_resids`,
    // `l1o_snr`, step/drift/sinusoid competitors) so baseline/event membership never regresses on
    // narrow flares or widens into periodic sawtooths; compute a locally refined `refined_c2`
    // ONLY for fair continuous competition against the 5-parameter `fit_fourier2_chi2`!
    let mut refined_c2 = best_c2;
    let mut ref_tp = best_tp;
    let mut ref_td = best_td;
    let mut ref_tr = best_tr;
    let mut step_tp = (span / (m - 1).max(1) as f64) * 0.45;
    let mut step_log_td = 0.35f64;
    let mut step_log_tr = 0.40f64;
    for _ in 0..10 {
        let mut improved = false;
        for &dir in &[-1.0f64, 1.0] {
            let cand_tp = (ref_tp + dir * step_tp).clamp(vt[0], vt[m - 1]);
            if let Some((c2, _, _)) = eval_fred(cand_tp, ref_tr, ref_td) {
                if c2 + 1e-6 < refined_c2 {
                    refined_c2 = c2;
                    ref_tp = cand_tp;
                    improved = true;
                }
            }
        }
        for &dir in &[-1.0f64, 1.0] {
            let cand_td = (ref_td * (dir * step_log_td).exp()).clamp(0.02, td_max);
            let cand_tr = ref_tr.min(cand_td * 0.45).max(0.005);
            if let Some((c2, _, _)) = eval_fred(ref_tp, cand_tr, cand_td) {
                if c2 + 1e-6 < refined_c2 {
                    refined_c2 = c2;
                    ref_td = cand_td;
                    ref_tr = cand_tr;
                    improved = true;
                }
            }
        }
        for &dir in &[-1.0f64, 1.0] {
            let cand_tr = (ref_tr * (dir * step_log_tr).exp()).clamp(0.005, ref_td * 0.45);
            if let Some((c2, _, _)) = eval_fred(ref_tp, cand_tr, ref_td) {
                if c2 + 1e-6 < refined_c2 {
                    refined_c2 = c2;
                    ref_tr = cand_tr;
                    improved = true;
                }
            }
        }
        if !improved {
            step_tp *= 0.5;
            step_log_td *= 0.5;
            step_log_tr *= 0.5;
        }
    }

    // Must beat permanent step jump cleanly so calibration jumps never masquerade as flares!
    if let Some(chi2_step) = fit_step_jump_chi2(&vt, &vf, &vsig, &vw) {
        if chi2_step <= best_c2 + 6.0 {
            return None;
        }
    }
    // Reject visit-wide slow decays & smooth quadratic trends down to m >= 7,
    // and periodic pulsating stars (e.g. sawtooth RR Lyrae) down to m >= 10!
    if span >= 4.0 && m >= 7 && best_td > 0.65 * span {
        return None;
    }
    if span >= 2.0 && m >= 7 {
        if let Some(chi2_drift) = fit_poly_drift_chi2(&vt, &vf, &vsig, &vw, span) {
            if chi2_drift <= best_c2 + 6.0 {
                return None;
            }
        }
    }
    if span >= 4.0 && m >= 10 {
        let mut dts_fl: Vec<f64> = vt.windows(2).map(|w| (w[1] - w[0]).max(1e-6)).collect();
        dts_fl.sort_by(|a, b| a.total_cmp(b));
        let med_cad_fl = dts_fl
            .get(dts_fl.len() / 2)
            .copied()
            .unwrap_or(span / (m - 1).max(1) as f64);
        if let Some(chi2_sin) = fit_sinusoid_chi2(&vt, &vf, &vsig, &vw, span, med_cad_fl) {
            if chi2_sin <= best_c2 + 6.0 {
                return None;
            }
        }
        // Asymmetric periodic sawtooth variables (e.g., RR Lyrae repeating within `P <= 0.90*span`)
        // have strong 2nd-harmonic & triangular-wave power that beats even a continuously refined
        // isolated FRED flare!
        if let Some(chi2_f2) = fit_fourier2_chi2(&vt, &vf, &vsig, &vw, span, med_cad_fl) {
            if chi2_f2 <= refined_c2 + 6.0 {
                return None;
            }
        }
        if let Some(chi2_saw) = fit_periodic_sawtooth_chi2(&vt, &vf, &vsig, &vw, span, med_cad_fl) {
            if chi2_saw <= refined_c2 + 6.0 {
                return None;
            }
        }
    }

    // Compute event vs baseline points and require leave-1-out >= 4.0σ (no 1-point cosmic rays!)
    let mut ev_sigs = Vec::new();
    let mut base_resids = Vec::new();
    let mut pre_base_cnt = 0usize;
    let mut post_base_cnt = 0usize;
    let mut all_resids = Vec::with_capacity(m);
    for i in 0..m {
        let dt = vt[i] - best_tp;
        let g = if dt < 0.0 {
            (dt / best_tr).exp()
        } else {
            (-dt / best_td).exp()
        };
        let pred = best_base + best_amp * g;
        let res = (vf[i] - pred) / vsig[i];
        all_resids.push(res);
        if g >= 0.15 {
            ev_sigs.push((vf[i] - best_base) / vsig[i]);
        } else {
            base_resids.push(res);
            if vt[i] < best_tp {
                pre_base_cnt += 1;
            } else if vt[i] > best_tp {
                post_base_cnt += 1;
            }
        }
    }
    if ev_sigs.len() < 2 {
        return None;
    }
    let min_flare_base = if m >= 16 {
        4
    } else if m >= 7 {
        2
    } else {
        1
    };
    if base_resids.len() < min_flare_base {
        return None;
    }
    let red_pool = if base_resids.len() >= 8 {
        &base_resids
    } else {
        &all_resids
    };
    let beta = pont_red_noise_beta(red_pool, ev_sigs.len().max(2));
    let delta_chi2 = (chi2_flat - best_c2) / (beta * beta);
    if delta_chi2 < 25.0 {
        return None;
    }
    ev_sigs.sort_by(|a, b| b.total_cmp(a));
    let rem = &ev_sigs[1..];
    let l1o_snr = if rem.is_empty() {
        0.0
    } else {
        (rem.iter().sum::<f64>() / (rem.len() as f64).sqrt()) / beta
    };
    if l1o_snr < 4.0 {
        return None;
    }
    // High-coverage flares (`m >= 16`) must be bracketed by >= 2 clean baseline points on BOTH
    // sides of the peak (Astra P1 #7: rejects truncated rises/decays like F6/06 #2887 & F5/08 #3020),
    // while retaining `FitAmbiguity(INCOMPLETE_BASELINE)` so PSF-confirmed brightenings surface in MEDIUM!
    if m >= 16 && (pre_base_cnt < 2 || post_base_cnt < 2) {
        if let Some(slot) = out_ambiguity {
            *slot = Some(FitAmbiguity {
                kind: "incomplete_flare".to_string(),
                reason: "INCOMPLETE_BASELINE".to_string(),
                delta_chi2: (delta_chi2 * 10.0).round() / 10.0,
                competitor_margin: (l1o_snr * 10.0).round() / 10.0,
                detail: format!(
                    "Brightening (+{:.1}%, Δχ²={delta_chi2:.1}) has incomplete baseline (pre={pre_base_cnt}, post={post_base_cnt})",
                    (best_amp / best_base) * 100.0
                ),
            });
        }
        return None;
    }

    let model_rel_flux: Vec<f32> = hours
        .iter()
        .map(|&h| {
            let dt = h - best_tp;
            let g = if dt < 0.0 {
                (dt / best_tr).exp()
            } else {
                (-dt / best_td).exp()
            };
            ((best_base + best_amp * g) as f32 * 10000.0).round() / 10000.0
        })
        .collect();

    Some(FlareFit {
        t_peak_hr: (best_tp * 1000.0).round() / 1000.0,
        tau_rise_hr: (best_tr * 1000.0).round() / 1000.0,
        tau_decay_hr: (best_td * 1000.0).round() / 1000.0,
        amp_rel: ((best_amp / best_base) * 10000.0).round() / 10000.0,
        delta_chi2: (delta_chi2 * 10.0).round() / 10.0,
        l1o_snr: (l1o_snr * 100.0).round() / 100.0,
        model_rel_flux,
    })
}

/// First-class weighted sinusoidal periodic variable star fitter (Group 6: RR Lyrae, Cepheids,
/// Delta Scuti, rotating spotted stars). Requires `>= 0.7` cycles covered and `Δχ²_red >= 25.0`.
pub fn fit_periodic_wave(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    valid: &[bool],
) -> Option<PeriodicFit> {
    let n = hours.len();
    if n < 10 || rel_flux.len() != n || rel_err.len() != n || valid.len() != n {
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
            let sig = (rel_err[i] as f64).max(0.002);
            vt.push(hours[i]);
            vf.push(rel_flux[i] as f64);
            vsig.push(sig);
            vw.push(1.0 / (sig * sig));
        }
    }
    let m = vt.len();
    if m < 10 {
        return None;
    }
    let span = vt[m - 1] - vt[0];
    if span <= 0.0 {
        return None;
    }
    let mut dts: Vec<f64> = vt.windows(2).map(|w| (w[1] - w[0]).max(1e-6)).collect();
    dts.sort_by(|a, b| a.total_cmp(b));
    let med_cad = dts[dts.len() / 2];

    let sum_w: f64 = vw.iter().sum();
    let f_const = vw.iter().zip(vf.iter()).map(|(&w, &f)| w * f).sum::<f64>() / sum_w;
    let mut chi2_flat = 0.0;
    for i in 0..m {
        let r = (vf[i] - f_const) / vsig[i];
        chi2_flat += r * r;
    }

    let p_min = (med_cad * 4.0).max(0.25);
    let p_max = (span / 0.7).max(p_min * 1.5);
    let f_min = 1.0 / p_max;
    let f_max = (1.0 / p_min).min(24.0 / span.max(0.5));
    if f_max <= f_min {
        return None;
    }

    let n_freq = 64usize;
    let t_ref = vt[0];
    let eval_sinusoid = |freq: f64| -> Option<(f64, [f64; 3])> {
        let omega = std::f64::consts::TAU * freq;
        let mut a = [[0.0f64; 3]; 3];
        let mut b = [0.0f64; 3];
        for i in 0..m {
            let (s, c) = (omega * (vt[i] - t_ref)).sin_cos();
            let w = vw[i];
            let f = vf[i];
            let basis = [1.0, c, s];
            for r in 0..3 {
                b[r] += w * basis[r] * f;
                for col in 0..3 {
                    a[r][col] += w * basis[r] * basis[col];
                }
            }
        }
        for (r, row) in a.iter_mut().enumerate() {
            row[r] += 1e-10;
        }
        let coef = solve_3x3(a, b)?;
        let mut c2 = 0.0;
        for i in 0..m {
            let (s, c) = (omega * (vt[i] - t_ref)).sin_cos();
            let pred = coef[0] + coef[1] * c + coef[2] * s;
            let r = (vf[i] - pred) / vsig[i];
            c2 += r * r;
        }
        Some((c2, coef))
    };

    let mut best_c2 = f64::INFINITY;
    let mut best_freq = f_min;
    let mut best_coef = [f_const, 0.0, 0.0];

    // Stage 1: Coarse 65-point frequency scan across [f_min, f_max]
    for fi in 0..=n_freq {
        let freq = f_min + (fi as f64 / n_freq as f64) * (f_max - f_min);
        if let Some((c2, coef)) = eval_sinusoid(freq) {
            if c2 < best_c2 {
                best_c2 = c2;
                best_freq = freq;
                best_coef = coef;
            }
        }
    }
    if !best_c2.is_finite() || best_coef[0] <= 1e-4 {
        return None;
    }

    // Stage 2: Adaptive two-level local frequency refinement around the coarse peak
    let df_coarse = (f_max - f_min) / n_freq as f64;
    let lo1 = (best_freq - df_coarse).max(f_min);
    let hi1 = (best_freq + df_coarse).min(f_max);
    let n_fine1 = 40usize;
    for fi in 0..=n_fine1 {
        let freq = lo1 + (fi as f64 / n_fine1 as f64) * (hi1 - lo1);
        if let Some((c2, coef)) = eval_sinusoid(freq) {
            if c2 < best_c2 {
                best_c2 = c2;
                best_freq = freq;
                best_coef = coef;
            }
        }
    }
    let df_fine1 = (hi1 - lo1) / n_fine1 as f64;
    let lo2 = (best_freq - df_fine1).max(f_min);
    let hi2 = (best_freq + df_fine1).min(f_max);
    let n_fine2 = 16usize;
    for fi in 0..=n_fine2 {
        let freq = lo2 + (fi as f64 / n_fine2 as f64) * (hi2 - lo2);
        if let Some((c2, coef)) = eval_sinusoid(freq) {
            if c2 < best_c2 {
                best_c2 = c2;
                best_freq = freq;
                best_coef = coef;
            }
        }
    }
    if !best_c2.is_finite() || best_coef[0] <= 1e-4 {
        return None;
    }

    // Must beat permanent step jump so a step discontinuity never becomes a periodic wave!
    if let Some(chi2_step) = fit_step_jump_chi2(&vt, &vf, &vsig, &vw) {
        if chi2_step <= best_c2 + 4.0 {
            return None;
        }
    }

    let omega = std::f64::consts::TAU * best_freq;
    let resids: Vec<f64> = (0..m)
        .map(|i| {
            let (s, c) = (omega * (vt[i] - t_ref)).sin_cos();
            (vf[i] - (best_coef[0] + best_coef[1] * c + best_coef[2] * s)) / vsig[i]
        })
        .collect();
    let beta = pont_red_noise_beta(&resids, (m / 6).max(3));
    let delta_chi2 = (chi2_flat - best_c2) / (beta * beta);
    let amp_rel = best_coef[1].hypot(best_coef[2]) / best_coef[0];
    let period_hr = 1.0 / best_freq;
    let cycles_covered = span / period_hr;
    if delta_chi2 < 25.0 || amp_rel < 0.004 || cycles_covered < 0.7 {
        return None;
    }

    // Local curvature period uncertainty: sigma_f = sqrt(2 * s2 / (d2 chi2 / df2)), sigma_P = sigma_f / f^2.
    // Omit uncertainty if best_freq sits on a search boundary (curvature is one-sided there), and
    // format positive uncertainty to 4 significant digits so tiny real uncertainties never collapse to 0.0.
    let at_boundary = best_freq <= f_min * 1.001 || best_freq >= f_max * 0.999;
    let period_uncertainty_hr = if at_boundary {
        None
    } else {
        let h_curv = ((hi2 - lo2) / n_fine2 as f64).max(best_freq * 1e-3);
        let f_lo_c = (best_freq - h_curv).max(f_min);
        let f_hi_c = (best_freq + h_curv).min(f_max);
        match (eval_sinusoid(f_lo_c), eval_sinusoid(f_hi_c)) {
            (Some((c_lo, _)), Some((c_hi, _))) => {
                let d_lo = best_freq - f_lo_c;
                let d_hi = f_hi_c - best_freq;
                if d_lo > 0.0 && d_hi > 0.0 && c_lo >= best_c2 && c_hi >= best_c2 {
                    let d2 =
                        2.0 * ((c_hi - best_c2) / d_hi + (c_lo - best_c2) / d_lo) / (d_lo + d_hi);
                    if d2.is_finite() && d2 > 1e-9 {
                        let dof = (m as f64 - 4.0).max(1.0);
                        let s2 = (best_c2 / dof).max(1.0);
                        let sigma_f = (2.0 * s2 / d2).sqrt();
                        let sigma_p = (sigma_f / (best_freq * best_freq)).clamp(1e-7, period_hr);
                        let exp10 = sigma_p.abs().log10().floor();
                        let scale = 10.0_f64.powf(3.0 - exp10);
                        Some((sigma_p * scale).round() / scale)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ => None,
        }
    };

    // Normalized spectral window function power W(f) in [0, 1] at winning frequency (Deeming 1975 /
    // VanderPlas 2018): W(f) -> 1 warns that the fitted period aligns with cadence sampling aliases.
    let mut win_c = 0.0f64;
    let mut win_s = 0.0f64;
    for i in 0..m {
        let (s, c) = (omega * (vt[i] - t_ref)).sin_cos();
        win_c += vw[i] * c;
        win_s += vw[i] * s;
    }
    let window_alias_power = if sum_w > 0.0 {
        let wp = ((win_c * win_c + win_s * win_s) / (sum_w * sum_w)).clamp(0.0, 1.0);
        Some((wp * 10_000.0).round() / 10_000.0)
    } else {
        None
    };

    let model_rel_flux: Vec<f32> = hours
        .iter()
        .map(|&h| {
            let (s, c) = (omega * (h - t_ref)).sin_cos();
            ((best_coef[0] + best_coef[1] * c + best_coef[2] * s) as f32 * 10000.0).round()
                / 10000.0
        })
        .collect();

    Some(PeriodicFit {
        period_hr: (period_hr * 1000.0).round() / 1000.0,
        period_uncertainty_hr,
        window_alias_power,
        amplitude_rel: (amp_rel * 10000.0).round() / 10000.0,
        delta_chi2: (delta_chi2 * 10.0).round() / 10.0,
        cycles_covered: (cycles_covered * 100.0).round() / 100.0,
        model_rel_flux,
    })
}

/// Lightweight Gaia DR3-style geometric eclipsing-binary fitter (Mowlavi et al. 2023):
/// fits a primary inverted Gaussian eclipse + optional secondary inverted Gaussian + optional
/// out-of-eclipse ellipsoidal cosine modulation on dip-dominated light curves (`>= 6%` drop).
pub fn fit_geometric_eb_model(
    hours: &[f64],
    rel_flux: &[f32],
    rel_err: &[f32],
    valid: &[bool],
) -> Option<EclipsingBinaryFit> {
    let n = hours.len();
    if n < 8 || rel_flux.len() != n || rel_err.len() != n || valid.len() != n {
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
            let sig = (rel_err[i] as f64).max(0.002);
            vt.push(hours[i]);
            vf.push(rel_flux[i] as f64);
            vsig.push(sig);
            vw.push(1.0 / (sig * sig));
        }
    }
    let m = vt.len();
    if m < 8 {
        return None;
    }
    let span = vt[m - 1] - vt[0];
    if span <= 1e-4 {
        return None;
    }
    let (min_idx, min_f) =
        vf.iter()
            .enumerate()
            .fold((0usize, f64::INFINITY), |(bi, bf), (i, &f)| {
                if f < bf {
                    (i, f)
                } else {
                    (bi, bf)
                }
            });
    let max_f = vf.iter().copied().fold(0.0f64, f64::max);
    // Only invoke geometric EB fitting on genuinely deep dips (>= 6% below upper continuum)
    if max_f <= 0.0 || (max_f - min_f) / max_f < 0.06 {
        return None;
    }

    let sum_w: f64 = vw.iter().sum();
    let f_const = vw.iter().zip(vf.iter()).map(|(&w, &f)| w * f).sum::<f64>() / sum_w;
    let chi2_flat: f64 = (0..m)
        .map(|i| {
            let r = (vf[i] - f_const) / vsig[i];
            r * r
        })
        .sum();

    let mut dts: Vec<f64> = vt.windows(2).map(|w| (w[1] - w[0]).max(1e-5)).collect();
    dts.sort_by(|a, b| a.total_cmp(b));
    let med_cad = dts[dts.len() / 2];

    // Step 1: Primary inverted Gaussian F(t) = B - d1 * exp(-0.5 * ((t - t1) / s1)^2)
    let t_seed = vt[min_idx];
    let mut t1_cands = vec![t_seed];
    for step in [-2, -1, 1, 2] {
        let tc = t_seed + step as f64 * (med_cad * 0.6).max(span * 0.02);
        if tc >= vt[0] && tc <= vt[m - 1] {
            t1_cands.push(tc);
        }
    }
    let s_min = (med_cad * 0.5).max(0.04);
    let s_max = (span * 0.45).max(s_min * 2.0);
    let n_sig = 14usize;
    let mut best_c2 = f64::INFINITY;
    let mut best_t1 = t_seed;
    let mut best_s1 = s_min;
    let mut best_b = max_f;
    let mut best_d1 = 0.0f64;

    for &t1 in &t1_cands {
        for si in 0..=n_sig {
            let frac = si as f64 / n_sig as f64;
            let s1 = s_min * (s_max / s_min).powf(frac);
            let inv2s2 = 0.5 / (s1 * s1);
            let mut s_w = 0.0;
            let mut s_wg = 0.0;
            let mut s_wgg = 0.0;
            let mut s_wf = 0.0;
            let mut s_wgf = 0.0;
            for i in 0..m {
                let dt = vt[i] - t1;
                let g = (-dt * dt * inv2s2).exp();
                let w = vw[i];
                s_w += w;
                s_wg += w * g;
                s_wgg += w * g * g;
                s_wf += w * vf[i];
                s_wgf += w * g * vf[i];
            }
            let det = s_w * s_wgg - s_wg * s_wg;
            if det.abs() <= 1e-12 {
                continue;
            }
            let b_fit = (s_wgg * s_wf - s_wg * s_wgf) / det;
            let neg_d1 = (-s_wg * s_wf + s_w * s_wgf) / det;
            let d1_fit = -neg_d1;
            if !b_fit.is_finite() || b_fit <= 0.1 || d1_fit < 0.05 * b_fit || d1_fit > 0.98 * b_fit
            {
                continue;
            }
            let mut c2 = 0.0;
            for i in 0..m {
                let dt = vt[i] - t1;
                let g = (-dt * dt * inv2s2).exp();
                let r = (vf[i] - (b_fit - d1_fit * g)) / vsig[i];
                c2 += r * r;
            }
            if c2 < best_c2 {
                best_c2 = c2;
                best_t1 = t1;
                best_s1 = s1;
                best_b = b_fit;
                best_d1 = d1_fit;
            }
        }
    }
    if !best_c2.is_finite() || best_d1 <= 0.0 {
        return None;
    }

    // Step 2: Compare competing second-order EB components (Mowlavi+ 2023 nested-model order):
    //   - Model E: Jointly optimized Primary Gaussian + out-of-eclipse ellipsoidal cosine
    //              `F(t) = B - d1 * g1(t; s1) + c_ell * cos(2*pi*(t - t1) / P_ell)` across a
    //              dense log-spaced period grid `[max(4*med_cad, 0.25*span), 2.5*span]` plus
    //              local refinement and `s1` width adjustment.
    //   - Model S: Primary Gaussian + distinct secondary inverted Gaussian (`>= 2.5 * s1` away,
    //              `>= 2` clean points inside `1.5 * s2`) which must beat BOTH primary-only AND
    //              jointly-optimized Model E by `>= 16.0` in chi-squared.
    let inv2s1_init = 0.5 / (best_s1 * best_s1);
    let mut ell_only_c2 = best_c2;
    let mut ell_only_b = best_b;
    let mut ell_only_d1 = best_d1;
    let mut ell_only_s1 = best_s1;
    let mut ell_only_amp = 0.0f64;
    let mut ell_only_period = span * 2.0;
    let mut ell_only_won = false;

    let eval_joint_ell = |pe: f64, s1_try: f64| -> Option<(f64, f64, f64, f64)> {
        if pe <= med_cad * 4.0 {
            return None;
        }
        let inv2s = 0.5 / (s1_try * s1_try);
        let omega = std::f64::consts::TAU / pe;
        let mut a = [[0.0f64; 3]; 3];
        let mut rhs = [0.0f64; 3];
        for i in 0..m {
            let dt = vt[i] - best_t1;
            let g1 = (-dt * dt * inv2s).exp();
            let cs = (omega * dt).cos();
            let basis = [1.0, -g1, cs];
            let w = vw[i];
            for r in 0..3 {
                rhs[r] += w * basis[r] * vf[i];
                for col in 0..3 {
                    a[r][col] += w * basis[r] * basis[col];
                }
            }
        }
        for (r, row) in a.iter_mut().enumerate() {
            row[r] += 1e-10;
        }
        let coef = solve_3x3(a, rhs)?;
        let (bf, d1f, ce) = (coef[0], coef[1], coef[2]);
        if !bf.is_finite()
            || !d1f.is_finite()
            || !ce.is_finite()
            || bf <= 0.1
            || d1f < 0.05 * bf
            || d1f > 0.98 * bf
            || ce.abs() / bf < 0.01
            || ce.abs() / bf > 0.30
        {
            return None;
        }
        let mut c2 = 0.0;
        for i in 0..m {
            let dt = vt[i] - best_t1;
            let g1 = (-dt * dt * inv2s).exp();
            let pred = bf - d1f * g1 + ce * (omega * dt).cos();
            let r = (vf[i] - pred) / vsig[i];
            c2 += r * r;
        }
        Some((c2, bf, d1f, ce))
    };

    let p_ell_min = (med_cad * 4.0).max(span * 0.25);
    let p_ell_max = (span * 2.5).max(p_ell_min * 1.5);
    let n_ell_grid = 36usize;
    let s1_scales = [
        (best_s1 * 0.70).clamp(s_min, s_max),
        best_s1,
        (best_s1 * 1.40).clamp(s_min, s_max),
    ];
    let mut best_ell_raw_c2 = f64::INFINITY;
    let mut best_ell_pe = p_ell_max;
    for pi in 0..=n_ell_grid {
        let frac = pi as f64 / n_ell_grid as f64;
        let pe = p_ell_min * (p_ell_max / p_ell_min).powf(frac);
        for &s1_try in &s1_scales {
            if let Some((c2_e, bf, d1f, ce)) = eval_joint_ell(pe, s1_try) {
                if c2_e < best_ell_raw_c2 {
                    best_ell_raw_c2 = c2_e;
                    best_ell_pe = pe;
                }
                if c2_e + 9.0 < best_c2 && c2_e < ell_only_c2 {
                    ell_only_c2 = c2_e;
                    ell_only_b = bf;
                    ell_only_d1 = d1f;
                    ell_only_s1 = s1_try;
                    ell_only_amp = ce;
                    ell_only_period = pe;
                    ell_only_won = true;
                }
            }
        }
    }
    if best_ell_raw_c2.is_finite() {
        let ratio_step = (p_ell_max / p_ell_min).powf(1.5 / n_ell_grid as f64);
        let p_lo = (best_ell_pe / ratio_step).max(p_ell_min);
        let p_hi = (best_ell_pe * ratio_step).min(p_ell_max);
        let n_ref = 16usize;
        let s1_fine = [
            (ell_only_s1 * 0.85).clamp(s_min, s_max),
            ell_only_s1,
            (ell_only_s1 * 1.15).clamp(s_min, s_max),
        ];
        for ri in 0..=n_ref {
            let pe = p_lo + (ri as f64 / n_ref as f64) * (p_hi - p_lo);
            for &s1_try in &s1_fine {
                if let Some((c2_e, bf, d1f, ce)) = eval_joint_ell(pe, s1_try) {
                    if c2_e + 9.0 < best_c2 && c2_e < ell_only_c2 {
                        ell_only_c2 = c2_e;
                        ell_only_b = bf;
                        ell_only_d1 = d1f;
                        ell_only_s1 = s1_try;
                        ell_only_amp = ce;
                        ell_only_period = pe;
                        ell_only_won = true;
                    }
                }
            }
        }
    }

    // Check for a distinct secondary inverted Gaussian eclipse (>= 2.5 * s1 away)
    let mut best_sec_idx = None;
    let mut worst_sec_res = -0.03 * best_b;
    for i in 0..m {
        if (vt[i] - best_t1).abs() < (2.5 * best_s1).max(med_cad * 2.0) {
            continue;
        }
        let g1 = (-(vt[i] - best_t1).powi(2) * inv2s1_init).exp();
        let res = vf[i] - (best_b - best_d1 * g1);
        if res < worst_sec_res {
            worst_sec_res = res;
            best_sec_idx = Some(i);
        }
    }
    let mut t2_opt: Option<f64> = None;
    let mut s2_val = best_s1;
    let mut d2_opt: Option<f64> = None;
    if let Some(si2) = best_sec_idx {
        let t2 = vt[si2];
        // Secondary Gaussian must beat BOTH primary-only AND jointly-optimized ellipsoidal Model E by >= 16.0!
        let sec_bar = best_c2.min(ell_only_c2);
        let mut best_c2_sec = sec_bar;
        let mut best_sec_params: Option<(f64, f64, f64, f64)> = None;
        for &mult in &[0.6, 1.0, 1.4] {
            let s2 = (best_s1 * mult).clamp(s_min, s_max);
            let n_in_sec = vt.iter().filter(|&&t| (t - t2).abs() <= 1.5 * s2).count();
            if n_in_sec < 2 {
                continue;
            }
            let inv2s2 = 0.5 / (s2 * s2);
            let mut a = [[0.0f64; 3]; 3];
            let mut rhs = [0.0f64; 3];
            for i in 0..m {
                let g1 = (-(vt[i] - best_t1).powi(2) * inv2s1_init).exp();
                let g2 = (-(vt[i] - t2).powi(2) * inv2s2).exp();
                let basis = [1.0, -g1, -g2];
                let w = vw[i];
                for r in 0..3 {
                    rhs[r] += w * basis[r] * vf[i];
                    for col in 0..3 {
                        a[r][col] += w * basis[r] * basis[col];
                    }
                }
            }
            for (r, row) in a.iter_mut().enumerate() {
                row[r] += 1e-10;
            }
            if let Some(coef) = solve_3x3(a, rhs) {
                let (bf, d1f, d2f) = (coef[0], coef[1], coef[2]);
                if bf > 0.1
                    && d1f >= 0.05 * bf
                    && d2f >= 0.02 * bf
                    && d1f <= 0.98 * bf
                    && d2f <= d1f * 1.15
                {
                    // Require >= 2 genuinely dipped exposures inside the secondary trough so a
                    // single isolated outlier can never fabricate a detached secondary eclipse.
                    let n_sec_dipped = (0..m)
                        .filter(|&i| {
                            if (vt[i] - t2).abs() > 1.5 * s2 {
                                return false;
                            }
                            let g1 = (-(vt[i] - best_t1).powi(2) * inv2s1_init).exp();
                            let drop_below = (bf - d1f * g1) - vf[i];
                            drop_below >= (0.20 * d2f).max(2.0 * vsig[i])
                        })
                        .count();
                    if n_sec_dipped < 2 {
                        continue;
                    }
                    let mut c2 = 0.0;
                    for i in 0..m {
                        let g1 = (-(vt[i] - best_t1).powi(2) * inv2s1_init).exp();
                        let g2 = (-(vt[i] - t2).powi(2) * inv2s2).exp();
                        let r = (vf[i] - (bf - d1f * g1 - d2f * g2)) / vsig[i];
                        c2 += r * r;
                    }
                    if c2 + 16.0 < sec_bar && c2 < best_c2_sec {
                        best_c2_sec = c2;
                        best_sec_params = Some((bf, d1f, d2f, s2));
                    }
                }
            }
        }
        if let Some((bf, d1f, d2f, s2)) = best_sec_params {
            best_c2 = best_c2_sec;
            best_b = bf;
            best_d1 = d1f;
            t2_opt = Some(t2);
            s2_val = s2;
            d2_opt = Some(d2f);
        }
    }

    // Step 3: Commit ellipsoidal cosine term (either winning alone when no secondary eclipse beat
    // it, or as an additional improvement on top of a confirmed double-eclipse model).
    let mut ell_amp = 0.0f64;
    let mut ell_period = span * 2.0;
    let inv2s2 = 0.5 / (s2_val * s2_val);
    if t2_opt.is_none() && ell_only_won {
        best_c2 = ell_only_c2;
        best_b = ell_only_b;
        best_d1 = ell_only_d1;
        best_s1 = ell_only_s1;
        ell_amp = ell_only_amp;
        ell_period = ell_only_period;
    } else if let Some(t2) = t2_opt {
        let inv2s1_cur = 0.5 / (best_s1 * best_s1);
        for &pe in &[
            span * 0.5,
            span * 0.8,
            span,
            span * 1.5,
            span * 2.0,
            (t2 - best_t1).abs() * 2.0,
        ] {
            if pe <= med_cad * 4.0 {
                continue;
            }
            let omega = std::f64::consts::TAU / pe;
            let mut num = 0.0;
            let mut den = 0.0;
            for i in 0..m {
                let g1 = (-(vt[i] - best_t1).powi(2) * inv2s1_cur).exp();
                let g2 = (-(vt[i] - t2).powi(2) * inv2s2).exp();
                let pred0 = best_b - best_d1 * g1 - d2_opt.unwrap_or(0.0) * g2;
                let basis = (omega * (vt[i] - best_t1)).cos();
                num += vw[i] * basis * (vf[i] - pred0);
                den += vw[i] * basis * basis;
            }
            if den > 1e-12 {
                let c_e = num / den;
                if c_e.abs() / best_b >= 0.01 && c_e.abs() / best_b <= 0.25 {
                    let mut c2_e = 0.0;
                    for i in 0..m {
                        let g1 = (-(vt[i] - best_t1).powi(2) * inv2s1_cur).exp();
                        let g2 = (-(vt[i] - t2).powi(2) * inv2s2).exp();
                        let pred = best_b - best_d1 * g1 - d2_opt.unwrap_or(0.0) * g2
                            + c_e * (omega * (vt[i] - best_t1)).cos();
                        let r = (vf[i] - pred) / vsig[i];
                        c2_e += r * r;
                    }
                    if c2_e + 12.0 < best_c2 {
                        best_c2 = c2_e;
                        ell_amp = c_e;
                        ell_period = pe;
                    }
                }
            }
        }
    }

    // Must decisively beat a 2-level permanent step discontinuity (e.g. detector gain/zeropoint jump).
    if let Some(chi2_step) = fit_step_jump_chi2(&vt, &vf, &vsig, &vw) {
        if chi2_step <= best_c2 + 9.0 {
            return None;
        }
    }

    let inv2s1 = 0.5 / (best_s1 * best_s1);
    let omega_ell = std::f64::consts::TAU / ell_period;
    let eval_model = |t: f64| -> f64 {
        let g1 = (-(t - best_t1).powi(2) * inv2s1).exp();
        let g2 = t2_opt
            .map(|t2| (-(t - t2).powi(2) * inv2s2).exp())
            .unwrap_or(0.0);
        let ell = if ell_amp.abs() > 0.0 {
            ell_amp * (omega_ell * (t - best_t1)).cos()
        } else {
            0.0
        };
        best_b - best_d1 * g1 - d2_opt.unwrap_or(0.0) * g2 + ell
    };
    let resids: Vec<f64> = (0..m)
        .map(|i| (vf[i] - eval_model(vt[i])) / vsig[i])
        .collect();
    let beta = pont_red_noise_beta(&resids, (m / 6).max(3));
    let delta_chi2 = (chi2_flat - best_c2) / (beta * beta);
    let primary_depth = best_d1 / best_b;
    if delta_chi2 < 25.0 || primary_depth < 0.05 {
        return None;
    }
    let n_params = 3.0
        + if t2_opt.is_some() { 2.0 } else { 0.0 }
        + if ell_amp.abs() > 0.0 { 1.0 } else { 0.0 };
    let dof = (m as f64 - n_params).max(1.0);
    let chi2_red = best_c2 / dof;
    let morphology = if t2_opt.is_some() {
        "detached_double"
    } else if ell_amp.abs() / best_b >= 0.015 {
        "ellipsoidal_binary"
    } else {
        "detached_primary"
    }
    .to_string();

    let model_rel_flux: Vec<f32> = hours
        .iter()
        .map(|&h| (eval_model(h) as f32 * 10_000.0).round() / 10_000.0)
        .collect();

    Some(EclipsingBinaryFit {
        t_primary_hr: (best_t1 * 1000.0).round() / 1000.0,
        primary_sigma_hr: (best_s1 * 1000.0).round() / 1000.0,
        primary_depth: (primary_depth * 10_000.0).round() / 10_000.0,
        t_secondary_hr: t2_opt.map(|t| (t * 1000.0).round() / 1000.0),
        secondary_depth: d2_opt.map(|d| ((d / best_b) * 10_000.0).round() / 10_000.0),
        ellipsoidal_amp: ((ell_amp.abs() / best_b) * 10_000.0).round() / 10_000.0,
        baseline_flux: (best_b * 10_000.0).round() / 10_000.0,
        delta_chi2: (delta_chi2 * 10.0).round() / 10.0,
        chi2_red: (chi2_red * 100.0).round() / 100.0,
        morphology,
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

/// Exact uniform-disk-integrated Finite-Source Point-Lens (FSPL) amplification `A_FSPL(u, rho)`
/// computed via the exact Witt & Mao (1994) / Lee et al. (2009) 1D boundary integral using the
/// analytic radial antiderivative `F(s) = 0.5 * s * sqrt(s^2 + 4)` (spectral midpoint quadrature).
///
/// Matches direct 2D disk integration to `< 1e-7` across all `(u, rho)` including limb crossings
/// (`u == rho`) and large finite sources (`rho = 5..12`, e.g. Rubin & Szapudi 2026 Table 3).
pub fn fspl_uniform_disk_exact(u: f64, rho: f64) -> f64 {
    let u = u.abs();
    if rho <= 1e-5 {
        let u2 = (u * u).max(1e-12);
        return (u2 + 2.0) / (u2.sqrt() * (u2 + 4.0).sqrt());
    }
    if u < 1e-9 {
        return (1.0 + 4.0 / (rho * rho)).sqrt();
    }
    let z = u / rho;
    // Far outside the disk (z >= 12), quadrupole correction is < 1e-5 of (A - 1).
    if z >= 12.0 {
        let u2 = u * u;
        let a_ps = (u2 + 2.0) / (u * (u2 + 4.0).sqrt());
        return a_ps;
    }
    const PI: f64 = std::f64::consts::PI;
    const HALF_PI: f64 = std::f64::consts::FRAC_PI_2;
    let n_quad: usize = if (z - 1.0).abs() < 0.08 { 32 } else { 16 };

    if u < rho {
        // Lens inside source disk: exact integral (1 / (pi * rho^2)) * int_0^pi s+(phi) sqrt(s+(phi)^2 + 4) dphi
        let mut sum = 0.0f64;
        for k in 0..n_quad {
            let phi = (k as f64 + 0.5) * PI / (n_quad as f64);
            let sin_p = phi.sin();
            let cos_p = phi.cos();
            let disc = (rho * rho - u * u * sin_p * sin_p).max(0.0).sqrt();
            let s_plus = u * cos_p + disc;
            sum += s_plus * (s_plus * s_plus + 4.0).sqrt();
        }
        sum / (n_quad as f64 * rho * rho)
    } else {
        // Lens on or outside source disk: algebraically cancelled singularity-free integral
        // A = (8 / pi) * int_0^(pi/2) [ cos^2(psi) * (c^2 + d^2 + 2) / (s+*sqrt(s+^2+4) + s-*sqrt(s-^2+4)) ] dpsi
        // where d = rho * cos(psi), c = sqrt(u^2 - rho^2 * sin^2(psi)), s+ = c + d, s- = c - d.
        let mut sum = 0.0f64;
        for k in 0..n_quad {
            let psi = (k as f64 + 0.5) * HALF_PI / (n_quad as f64);
            let sin_p = psi.sin();
            let cos_p = psi.cos();
            let d = rho * cos_p;
            let c2 = (u * u - rho * rho * sin_p * sin_p).max(0.0);
            let c = c2.sqrt();
            let sp = c + d;
            let sm = (c - d).max(0.0);
            let denom = sp * (sp * sp + 4.0).sqrt() + sm * (sm * sm + 4.0).sqrt();
            if denom > 1e-18 {
                sum += (cos_p * cos_p) * (c2 + d * d + 2.0) / denom;
            }
        }
        (4.0 / n_quad as f64) * sum
    }
}

struct FsplTable {
    nz: usize,
    nrho: usize,
    z_max: f64,
    log_rho_min: f64,
    log_rho_max: f64,
    /// Stored as `A - 1` so interpolation preserves precision for small `1%` brightenings!
    excess: Vec<f64>,
}

impl FsplTable {
    fn global() -> &'static Self {
        static TABLE: OnceLock<FsplTable> = OnceLock::new();
        TABLE.get_or_init(|| {
            let nz = 241usize;
            let nrho = 97usize;
            let z_max = 6.0f64;
            let log_rho_min = (0.01f64).ln();
            let log_rho_max = (20.0f64).ln();
            let mut excess = vec![0.0f64; nz * nrho];
            for ir in 0..nrho {
                let frac_r = ir as f64 / (nrho - 1) as f64;
                let rho = (log_rho_min + frac_r * (log_rho_max - log_rho_min)).exp();
                for iz in 0..nz {
                    let z = (iz as f64 / (nz - 1) as f64) * z_max;
                    excess[ir * nz + iz] = (fspl_uniform_disk_exact(z * rho, rho) - 1.0).max(0.0);
                }
            }
            FsplTable {
                nz,
                nrho,
                z_max,
                log_rho_min,
                log_rho_max,
                excess,
            }
        })
    }

    #[inline]
    fn eval(&self, u: f64, rho: f64) -> f64 {
        let z = u / rho;
        if z >= self.z_max {
            let u2 = (u * u).max(1e-12);
            return (u2 + 2.0) / (u2.sqrt() * (u2 + 4.0).sqrt());
        }
        if rho < 0.01 || rho > 20.0 {
            return fspl_uniform_disk_exact(u, rho);
        }
        let fz = (z / self.z_max) * (self.nz - 1) as f64;
        let iz = (fz as usize).min(self.nz - 2);
        let tz = fz - iz as f64;

        let fr = ((rho.ln() - self.log_rho_min) / (self.log_rho_max - self.log_rho_min))
            * (self.nrho - 1) as f64;
        let ir = (fr as usize).min(self.nrho - 2);
        let tr = fr - ir as f64;

        let r0 = ir * self.nz;
        let r1 = (ir + 1) * self.nz;
        let v00 = self.excess[r0 + iz];
        let v01 = self.excess[r0 + iz + 1];
        let v10 = self.excess[r1 + iz];
        let v11 = self.excess[r1 + iz + 1];
        let v0 = v00 + tz * (v01 - v00);
        let v1 = v10 + tz * (v11 - v10);
        1.0 + v0 + tr * (v1 - v0)
    }
}

/// Genuine uniform-disk-integrated Finite-Source Point-Lens (FSPL) amplification (`rho` in Einstein radii).
/// Reduces cleanly to exact `paczynski_amp` when `rho <= 1e-4`, uses a precomputed 2D bilinear table
/// over `z in [0, 6.0], rho in [0.01, 20.0]` backed by the exact Witt & Mao (1994) boundary integral,
/// falls back to exact quadrature outside `rho in [0.01, 20.0]`, and uses the point-source limit for `z >= 6.0`.
#[inline]
pub fn paczynski_amp_fs(t: f64, t0: f64, te: f64, u0: f64, rho: f64) -> f64 {
    if rho <= 1e-4 {
        return paczynski_amp(t, t0, te, u0);
    }
    let dt = (t - t0) / te;
    let u = (u0 * u0 + dt * dt).sqrt();
    FsplTable::global().eval(u, rho)
}

/// Exact O(m) two-level permanent step-jump competitor (`F = c_left` for `i < k`, `c_right` for `i >= k`).
/// Catches permanent baseline/calibration discontinuities that would otherwise mimic transits or lenses.
fn fit_step_jump_chi2(vt: &[f64], vf: &[f64], vsig: &[f64], vw: &[f64]) -> Option<f64> {
    let m = vt.len();
    if m < 7 {
        return None;
    }
    let mut pref_w = vec![0.0f64; m + 1];
    let mut pref_wf = vec![0.0f64; m + 1];
    let mut pref_wf2 = vec![0.0f64; m + 1];
    for i in 0..m {
        let w = vw[i];
        let f = vf[i];
        pref_w[i + 1] = pref_w[i] + w;
        pref_wf[i + 1] = pref_wf[i] + w * f;
        pref_wf2[i + 1] = pref_wf2[i] + w * f * f;
    }
    let tot_w = pref_w[m];
    let tot_wf = pref_wf[m];
    let tot_wf2 = pref_wf2[m];
    let mut best_c2 = f64::INFINITY;
    for k in 3..=(m - 3) {
        let wl = pref_w[k];
        let wr = tot_w - wl;
        if wl <= 0.0 || wr <= 0.0 {
            continue;
        }
        let ml = pref_wf[k] / wl;
        let mr = (tot_wf - pref_wf[k]) / wr;
        let c2_l = (pref_wf2[k] - wl * ml * ml).max(0.0);
        let c2_r = ((tot_wf2 - pref_wf2[k]) - wr * mr * mr).max(0.0);
        let c2 = c2_l + c2_r;
        if c2 < best_c2 {
            best_c2 = c2;
        }
    }
    let _ = vsig;
    if best_c2.is_finite() {
        Some(best_c2)
    } else {
        None
    }
}

/// Weighted quadratic polynomial baseline drift competitor (`c0 + c1*u + c2*u^2`, 3 params).
/// Cleanly explains monotonic declines, gradual rises, and broad visit-wide humps so smooth
/// long-timescale stellar trends are never misclassified as isolated microlensing events.
fn fit_poly_drift_chi2(vt: &[f64], vf: &[f64], vsig: &[f64], vw: &[f64], span: f64) -> Option<f64> {
    let m = vt.len();
    if m < 7 || span <= 0.0 {
        return None;
    }
    let t_mid = 0.5 * (vt[0] + vt[m - 1]);
    let half_span = (0.5 * span).max(1e-6);
    let mut a = [[0.0f64; 3]; 3];
    let mut b = [0.0f64; 3];
    for i in 0..m {
        let u = (vt[i] - t_mid) / half_span;
        let basis = [1.0, u, u * u];
        let w = vw[i];
        let f = vf[i];
        for r in 0..3 {
            b[r] += w * basis[r] * f;
            for col in 0..3 {
                a[r][col] += w * basis[r] * basis[col];
            }
        }
    }
    for (r, row) in a.iter_mut().enumerate() {
        row[r] += 1e-10;
    }
    let coef = solve_3x3(a, b)?;
    let mut c2 = 0.0f64;
    for i in 0..m {
        let u = (vt[i] - t_mid) / half_span;
        let pred = coef[0] + coef[1] * u + coef[2] * u * u;
        let r = (vf[i] - pred) / vsig[i];
        c2 += r * r;
    }
    c2.is_finite().then_some(c2)
}

/// Periodic sinusoidal competitor (`c0 + c1*cos(2pi f t) + c2*sin(2pi f t)`) via weighted 3x3
/// normal equations across periods from `4 * med_cadence` up to `2.5 * span`.
fn fit_sinusoid_chi2(
    vt: &[f64],
    vf: &[f64],
    vsig: &[f64],
    vw: &[f64],
    span: f64,
    med_cadence: f64,
) -> Option<f64> {
    let m = vt.len();
    if m < 10 || span <= 0.0 {
        return None;
    }
    let p_min = (med_cadence * 4.0).max(0.2);
    let p_max = (span * 2.5).max(p_min * 1.5);
    let f_min = 1.0 / p_max;
    let f_max = (1.0 / p_min).min(24.0 / span.max(0.5));
    if f_max <= f_min {
        return None;
    }
    let df_target = 0.20 / span.max(0.5);
    let n_freq = (((f_max - f_min) / df_target).ceil() as usize).clamp(64, 192);
    let t_ref = vt[0];
    let eval_freq = |freq: f64| -> Option<f64> {
        let omega = 2.0 * std::f64::consts::PI * freq;
        let mut a = [[0.0f64; 3]; 3];
        let mut b = [0.0f64; 3];
        for i in 0..m {
            let ph = omega * (vt[i] - t_ref);
            let c = ph.cos();
            let s = ph.sin();
            let w = vw[i];
            let f = vf[i];
            let basis = [1.0, c, s];
            for r in 0..3 {
                b[r] += w * basis[r] * f;
                for col in 0..3 {
                    a[r][col] += w * basis[r] * basis[col];
                }
            }
        }
        for (r, row) in a.iter_mut().enumerate() {
            row[r] += 1e-10;
        }
        let coef = solve_3x3(a, b)?;
        let mut c2 = 0.0f64;
        for i in 0..m {
            let ph = omega * (vt[i] - t_ref);
            let pred = coef[0] + coef[1] * ph.cos() + coef[2] * ph.sin();
            let r = (vf[i] - pred) / vsig[i];
            c2 += r * r;
        }
        c2.is_finite().then_some(c2)
    };
    let mut best_c2 = f64::INFINITY;
    let mut best_freq = f_min;
    for fi in 0..=n_freq {
        let freq = f_min + (fi as f64 / n_freq as f64) * (f_max - f_min);
        if let Some(c2) = eval_freq(freq) {
            if c2 < best_c2 {
                best_c2 = c2;
                best_freq = freq;
            }
        }
    }
    if best_c2.is_finite() {
        let mut step = (f_max - f_min) / n_freq as f64;
        for _ in 0..8 {
            let mut improved = false;
            for &dir in &[-1.0f64, 1.0] {
                let cand = (best_freq + dir * step).clamp(f_min, f_max);
                if let Some(c2) = eval_freq(cand) {
                    if c2 + 1e-9 < best_c2 {
                        best_c2 = c2;
                        best_freq = cand;
                        improved = true;
                    }
                }
            }
            if !improved {
                step *= 0.5;
            }
        }
    }
    best_c2.is_finite().then_some(best_c2)
}

/// Two-harmonic periodic Fourier competitor (`c0 + a1 cos(wt) + b1 sin(wt) + a2 cos(2wt) + b2 sin(2wt)`)
/// strictly over repeating periods (`P <= 0.90 * span`, >= 1.11 cycles in window) to defeat
/// asymmetric sawtooth variables (RR Lyrae / Cepheids) without hurting isolated FRED flares.
fn fit_fourier2_chi2(
    vt: &[f64],
    vf: &[f64],
    vsig: &[f64],
    vw: &[f64],
    span: f64,
    med_cadence: f64,
) -> Option<f64> {
    fit_fourier2_chi2_with_max(vt, vf, vsig, vw, span, med_cadence, 0.90)
}

/// Parameterized 2-harmonic Fourier competitor supporting wider period searches (`p_max_mult` up
/// to `3.0 * span`) for microlensing/outburst competition against incomplete-cycle pulsators.
fn fit_fourier2_chi2_with_max(
    vt: &[f64],
    vf: &[f64],
    vsig: &[f64],
    vw: &[f64],
    span: f64,
    med_cadence: f64,
    p_max_mult: f64,
) -> Option<f64> {
    let m = vt.len();
    if m < 10 || span <= 0.0 {
        return None;
    }
    let p_min = (med_cadence * 4.0).max(0.25);
    let p_max = (span * p_max_mult).max(p_min * 1.1);
    if p_max <= p_min {
        return None;
    }
    let f_min = 1.0 / p_max;
    let f_max = (1.0 / p_min).min(18.0 / span.max(0.5));
    if f_max <= f_min {
        return None;
    }
    let df_target = 0.18 / span.max(0.5);
    let n_freq = (((f_max - f_min) / df_target).ceil() as usize).clamp(48, 160);
    let t_ref = vt[0];
    let eval_freq = |freq: f64| -> Option<f64> {
        let omega = 2.0 * std::f64::consts::PI * freq;
        let mut a = [[0.0f64; 5]; 5];
        let mut b = [0.0f64; 5];
        for i in 0..m {
            let ph = omega * (vt[i] - t_ref);
            let ph2 = 2.0 * ph;
            let basis = [1.0, ph.cos(), ph.sin(), ph2.cos(), ph2.sin()];
            let w = vw[i];
            let f = vf[i];
            for r in 0..5 {
                b[r] += w * basis[r] * f;
                for col in 0..5 {
                    a[r][col] += w * basis[r] * basis[col];
                }
            }
        }
        for (r, row) in a.iter_mut().enumerate() {
            row[r] += 1e-8;
        }
        let coef = solve_5x5(a, b)?;
        let mut c2 = 0.0f64;
        for i in 0..m {
            let ph = omega * (vt[i] - t_ref);
            let ph2 = 2.0 * ph;
            let pred = coef[0]
                + coef[1] * ph.cos()
                + coef[2] * ph.sin()
                + coef[3] * ph2.cos()
                + coef[4] * ph2.sin();
            let r = (vf[i] - pred) / vsig[i];
            c2 += r * r;
        }
        c2.is_finite().then_some(c2)
    };
    let mut best_c2 = f64::INFINITY;
    let mut best_freq = f_min;
    for fi in 0..=n_freq {
        let freq = f_min + (fi as f64 / n_freq as f64) * (f_max - f_min);
        if let Some(c2) = eval_freq(freq) {
            if c2 < best_c2 {
                best_c2 = c2;
                best_freq = freq;
            }
        }
    }
    if best_c2.is_finite() {
        let mut step = (f_max - f_min) / n_freq as f64;
        for _ in 0..8 {
            let mut improved = false;
            for &dir in &[-1.0f64, 1.0] {
                let cand = (best_freq + dir * step).clamp(f_min, f_max);
                if let Some(c2) = eval_freq(cand) {
                    if c2 + 1e-9 < best_c2 {
                        best_c2 = c2;
                        best_freq = cand;
                        improved = true;
                    }
                }
            }
            if !improved {
                step *= 0.5;
            }
        }
    }
    best_c2.is_finite().then_some(best_c2)
}

/// Explicit 2-parameter periodic asymmetric sawtooth competitor (`base + amp * saw(freq*t + phi)`)
/// over repeating periods (`P <= 0.90 * span`, >= 1.11 cycles in window) to defeat sharp-cornered
/// RR Lyrae sawtooths that leave small Gibbs residuals in 2-harmonic Fourier fits, without ever
/// overfitting genuine isolated FRED flares.
fn fit_periodic_sawtooth_chi2(
    vt: &[f64],
    vf: &[f64],
    vsig: &[f64],
    vw: &[f64],
    span: f64,
    med_cadence: f64,
) -> Option<f64> {
    let m = vt.len();
    if m < 10 || span <= 0.0 {
        return None;
    }
    let p_min = (med_cadence * 4.0).max(0.25);
    let p_max = (span * 1.35).max(p_min * 1.5);
    if p_max <= p_min {
        return None;
    }
    let f_min = 1.0 / p_max;
    let f_max = (1.0 / p_min).min(14.0 / span.max(0.5));
    if f_max <= f_min {
        return None;
    }
    let df_target = 0.22 / span.max(0.5);
    let n_freq = (((f_max - f_min) / df_target).ceil() as usize).clamp(32, 96);
    let t_ref = vt[0];
    let rise_fracs = [0.10f64, 0.15, 0.22, 0.30];

    let eval_saw = |freq: f64, ph0: f64, rf: f64| -> Option<f64> {
        let inv_rf = 1.0 / rf;
        let inv_fall = 1.0 / (1.0 - rf);
        let (mut s_gg, mut s_g1, mut s_11, mut s_gf, mut s_1f) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for i in 0..m {
            let mut ph = (freq * (vt[i] - t_ref) + ph0).fract();
            if ph < 0.0 {
                ph += 1.0;
            }
            let g = if ph < rf {
                ph * inv_rf
            } else {
                1.0 - (ph - rf) * inv_fall
            };
            let w = vw[i];
            s_gg += w * g * g;
            s_g1 += w * g;
            s_11 += w;
            s_gf += w * g * vf[i];
            s_1f += w * vf[i];
        }
        let det = s_gg * s_11 - s_g1 * s_g1;
        if det <= 1e-12 {
            return None;
        }
        let amp = (s_11 * s_gf - s_g1 * s_1f) / det;
        let base = (s_gg * s_1f - s_g1 * s_gf) / det;
        if amp <= 0.0 {
            return None;
        }
        let mut c2 = 0.0;
        for i in 0..m {
            let mut ph = (freq * (vt[i] - t_ref) + ph0).fract();
            if ph < 0.0 {
                ph += 1.0;
            }
            let g = if ph < rf {
                ph * inv_rf
            } else {
                1.0 - (ph - rf) * inv_fall
            };
            let r = (vf[i] - (base + amp * g)) / vsig[i];
            c2 += r * r;
        }
        c2.is_finite().then_some(c2)
    };

    let mut best_c2 = f64::INFINITY;
    let mut best_f = f_min;
    let mut best_ph = 0.0;
    let mut best_rf = 0.15;
    for fi in 0..=n_freq {
        let freq = f_min + (fi as f64 / n_freq as f64) * (f_max - f_min);
        for pi in 0..16 {
            let ph0 = pi as f64 / 16.0;
            for &rf in &rise_fracs {
                if let Some(c2) = eval_saw(freq, ph0, rf) {
                    if c2 < best_c2 {
                        best_c2 = c2;
                        best_f = freq;
                        best_ph = ph0;
                        best_rf = rf;
                    }
                }
            }
        }
    }
    if best_c2.is_finite() {
        let mut df = (f_max - f_min) / n_freq as f64;
        let mut dph = 1.0 / 16.0;
        for _ in 0..7 {
            let mut improved = false;
            for &dir in &[-1.0f64, 1.0] {
                let cf = (best_f + dir * df).clamp(f_min, f_max);
                if let Some(c2) = eval_saw(cf, best_ph, best_rf) {
                    if c2 + 1e-6 < best_c2 {
                        best_c2 = c2;
                        best_f = cf;
                        improved = true;
                    }
                }
                let cph = (best_ph + dir * dph).rem_euclid(1.0);
                if let Some(c2) = eval_saw(best_f, cph, best_rf) {
                    if c2 + 1e-6 < best_c2 {
                        best_c2 = c2;
                        best_ph = cph;
                        improved = true;
                    }
                }
            }
            if !improved {
                df *= 0.5;
                dph *= 0.5;
            }
        }
    }
    best_c2.is_finite().then_some(best_c2)
}

fn solve_5x5(mut a: [[f64; 5]; 5], mut b: [f64; 5]) -> Option<[f64; 5]> {
    for col in 0..5 {
        let mut piv = col;
        for row in (col + 1)..5 {
            if a[row][col].abs() > a[piv][col].abs() {
                piv = row;
            }
        }
        if a[piv][col].abs() < 1e-14 {
            return None;
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let inv = 1.0 / a[col][col];
        for row in (col + 1)..5 {
            let factor = a[row][col] * inv;
            if factor == 0.0 {
                continue;
            }
            for c in col..5 {
                a[row][c] -= factor * a[col][c];
            }
            b[row] -= factor * b[col];
        }
    }
    let mut x = [0.0f64; 5];
    for i in (0..5).rev() {
        let mut sum = b[i];
        for c in (i + 1)..5 {
            sum -= a[i][c] * x[c];
        }
        x[i] = sum / a[i][i];
        if !x[i].is_finite() {
            return None;
        }
    }
    Some(x)
}

fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut piv = col;
        for row in (col + 1)..3 {
            if a[row][col].abs() > a[piv][col].abs() {
                piv = row;
            }
        }
        if a[piv][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        let diag = a[col][col];
        for row in (col + 1)..3 {
            let f = a[row][col] / diag;
            for k in col..3 {
                a[row][k] -= f * a[col][k];
            }
            b[row] -= f * b[col];
        }
    }
    let mut x = [0.0f64; 3];
    for i in (0..3).rev() {
        let mut s = b[i];
        for k in (i + 1)..3 {
            s -= a[i][k] * x[k];
        }
        x[i] = s / a[i][i];
    }
    Some(x)
}

/// Pont, Zucker & Queloz (2006) empirical red-noise `beta >= 1.0` factor computed from
/// out-of-event standardized residuals.
///
/// On pure white noise (`r = 0`), lag-1 autocorrelation stays below the `2/sqrt(n)` significance
/// threshold and `beta ≈ 1.0` (zero sensitivity loss on real planets/lenses!).
/// On correlated AR(1) red noise (`r = 0.5..0.95`), `beta` scales up smoothly with both lag-1
/// autocorrelation and empirical binned scatter, suppressing red-noise false positives.
pub fn pont_red_noise_beta(out_resids: &[f64], event_n: usize) -> f64 {
    let n = out_resids.len();
    if n < 8 {
        return 1.0;
    }
    let mean = out_resids.iter().sum::<f64>() / n as f64;
    let mut var = 0.0f64;
    let mut cov1 = 0.0f64;
    for i in 0..n {
        let d0 = out_resids[i] - mean;
        var += d0 * d0;
        if i + 1 < n {
            cov1 += d0 * (out_resids[i + 1] - mean);
        }
    }
    if var <= 1e-12 {
        return 1.0;
    }
    let rho1 = (cov1 / var).clamp(0.0, 0.94);
    let sig_rho = 2.0 / (n as f64).sqrt();
    let k = event_n.clamp(2, (n / 4).max(2));
    let k_ar1 = event_n.clamp(2, (n / 2).max(2));

    // Exact Pont et al. (2006) ratio of empirical correlated binned noise to formal white-noise
    // binned error (`1 / sqrt(k)` in standardized residual units!).
    // Scaling by `rms_unbinned = sqrt(var / n)` ensures a noiseless or over-error-barred curve
    // never gets falsely penalized, while genuine AR(1) red noise scales up cleanly!
    let rms_unbinned = (var / n as f64).sqrt();
    let mut abs_dev: Vec<f64> = out_resids.iter().map(|&r| (r - mean).abs()).collect();
    abs_dev.sort_by(|a, b| a.total_cmp(b));
    let mad_sig = (1.4826 * abs_dev[n / 2]).max(1.0);

    if rho1 <= sig_rho {
        return mad_sig.min(2.5);
    }

    // Exact AR(1) variance inflation for a k_ar1-point average relative to formal white variance (1/k_ar1):
    // beta_ar1 = sqrt( (var/n) * (1 + 2 * sum_{j=1}^{k_ar1-1} (1 - j/k_ar1) * rho1^j) )
    let mut ar1_var_mult = 1.0f64;
    let mut p = rho1;
    for j in 1..k_ar1 {
        ar1_var_mult += 2.0 * (1.0 - j as f64 / k_ar1 as f64) * p;
        p *= rho1;
    }
    let beta_ar1 = (rms_unbinned * ar1_var_mult.max(1.0).sqrt()).max(1.0);

    // Empirical binned RMS ratio on overlapping k-point bins vs formal white-noise 1/sqrt(k)
    let mut bin_sq = 0.0f64;
    let n_bins = n.saturating_sub(k) + 1;
    if n_bins >= 4 {
        let mut s: f64 = out_resids[..k].iter().map(|&r| r - mean).sum();
        for start in 0..n_bins {
            let avg = s / k as f64;
            bin_sq += avg * avg;
            if start + k < n {
                s += (out_resids[start + k] - mean) - (out_resids[start] - mean);
            }
        }
        let rms_binned = (bin_sq / n_bins as f64).sqrt();
        let beta_bin = (rms_binned * (k as f64).sqrt()).max(1.0);
        beta_ar1.max(beta_bin).max(mad_sig).min(8.0)
    } else {
        beta_ar1.max(mad_sig).min(8.0)
    }
}

/// Fast-rise exponential-decay (FRED) stellar flare competitor model:
/// `F_flare(t) = F_0 + A * g(t; t_peak, tau_rise, tau_decay)` where `tau_rise <= 0.20 * tau_decay`.
/// Searches peak times anchored at both `t_peak_obs` and `t0_hint` across instantaneous-step and
/// fast-rise shapes so asymmetric flares are robustly distinguished from symmetric microlensing.
#[allow(clippy::too_many_arguments)]
fn fit_fred_flare_chi2(
    vt: &[f64],
    vf: &[f64],
    vsig: &[f64],
    vw: &[f64],
    peak_idx: usize,
    t0_hint: f64,
    te_hint: f64,
    span: f64,
) -> Option<f64> {
    let m = vt.len();
    if m < 7 {
        return None;
    }
    let t_peak_obs = vt[peak_idx];
    let mut tp_candidates = vec![
        t_peak_obs,
        t_peak_obs - 0.15 * te_hint,
        t_peak_obs + 0.15 * te_hint,
    ];
    // Include adjacent sample timestamps and midpoints so sharp instantaneous-rise flares
    // peaking between two exposures never miss their onset sample!
    if peak_idx > 1 {
        tp_candidates.push(vt[peak_idx - 2]);
    }
    if peak_idx > 0 {
        tp_candidates.push(vt[peak_idx - 1]);
        tp_candidates.push(0.5 * (vt[peak_idx - 1] + t_peak_obs));
    }
    if peak_idx + 1 < m {
        tp_candidates.push(0.5 * (t_peak_obs + vt[peak_idx + 1]));
        tp_candidates.push(vt[peak_idx + 1]);
    }
    for &dt_f in &[-0.9, -0.5, -0.25, 0.0, 0.2] {
        tp_candidates.push(t0_hint + dt_f * te_hint);
    }
    // Search BOTH `te_eff`-relative decay scales AND span-relative scales so large-rho FSPL
    // fits can never undercut exponential flare tails!
    let tau_grid = [
        (te_hint * 0.12).max(0.05),
        (te_hint * 0.28).max(0.10),
        (te_hint * 0.60).max(0.20),
        (te_hint * 1.25).max(0.45),
        (te_hint * 2.50).max(0.90).min(span.max(0.90)),
        (span * 0.06).max(0.15),
        (span * 0.15).max(0.35),
    ];
    let rise_fracs = [0.015f64, 0.07, 0.15, 0.28];

    let eval_fred = |tp: f64, tau_r: f64, tau_d: f64| -> Option<f64> {
        if tau_r < 0.002 || tau_d < 0.02 || tau_r > 0.35 * tau_d {
            return None;
        }
        let mut s_gg = 0.0;
        let mut s_g1 = 0.0;
        let mut s_11 = 0.0;
        let mut s_gf = 0.0;
        let mut s_1f = 0.0;
        for i in 0..m {
            let dt = vt[i] - tp;
            let g = if dt < 0.0 {
                (dt / tau_r).exp()
            } else {
                (-dt / tau_d).exp()
            };
            let w = vw[i];
            s_gg += w * g * g;
            s_g1 += w * g;
            s_11 += w;
            s_gf += w * g * vf[i];
            s_1f += w * vf[i];
        }
        let det = s_gg * s_11 - s_g1 * s_g1;
        if det <= 1e-12 {
            return None;
        }
        let amp = (s_11 * s_gf - s_g1 * s_1f) / det;
        let base = (s_gg * s_1f - s_g1 * s_gf) / det;
        if amp <= 0.0 || base <= 0.0 {
            return None;
        }
        let mut c2 = 0.0;
        for i in 0..m {
            let dt = vt[i] - tp;
            let g = if dt < 0.0 {
                (dt / tau_r).exp()
            } else {
                (-dt / tau_d).exp()
            };
            let r = (vf[i] - (base + amp * g)) / vsig[i];
            c2 += r * r;
        }
        c2.is_finite().then_some(c2)
    };

    // Track the best coarse seed globally AND inside each inter-exposure interval around `peak_idx`
    // because `g(t; tp, tr, td)` has a cusp at every sample `vt[k]`, creating distinct local minima
    // across adjacent intervals `(vt[k], vt[k+1])`!
    let mut seeds: Vec<(f64, f64, f64, f64)> = Vec::new();
    let mut global_best = (f64::INFINITY, t_peak_obs, 0.02f64, 0.25f64);
    let interval_start = peak_idx.saturating_sub(2);
    let interval_end = (peak_idx + 1).min(m - 1);
    let mut interval_bests: Vec<(f64, f64, f64, f64)> =
        vec![(f64::INFINITY, t_peak_obs, 0.02, 0.25); interval_end - interval_start + 1];

    // Ensure every adjacent inter-exposure interval has explicit sub-interval interior seeds
    let mut all_tp = tp_candidates;
    for k in interval_start..interval_end {
        let a = vt[k];
        let b = vt[k + 1];
        all_tp.push(a + 0.15 * (b - a));
        all_tp.push(a + 0.50 * (b - a));
        all_tp.push(a + 0.85 * (b - a));
    }

    for &tp in &all_tp {
        let slot = (interval_start..=interval_end)
            .find(|&k| {
                let lo = if k == interval_start {
                    f64::NEG_INFINITY
                } else {
                    vt[k]
                };
                let hi = if k == interval_end {
                    f64::INFINITY
                } else {
                    vt[k + 1]
                };
                tp >= lo && tp <= hi
            })
            .map(|k| k - interval_start);
        for &tau_d in &tau_grid {
            for &rf in &rise_fracs {
                let tau_r = (tau_d * rf).max(0.005);
                if let Some(c2) = eval_fred(tp, tau_r, tau_d) {
                    if c2 < global_best.0 {
                        global_best = (c2, tp, tau_r, tau_d);
                    }
                    if let Some(s) = slot {
                        if c2 < interval_bests[s].0 {
                            interval_bests[s] = (c2, tp, tau_r, tau_d);
                        }
                    }
                }
            }
        }
    }
    if global_best.0.is_finite() {
        seeds.push(global_best);
    }
    for cand in interval_bests {
        if cand.0.is_finite()
            && !seeds
                .iter()
                .any(|s| (s.1 - cand.1).abs() < 1e-4 && (s.3 - cand.3).abs() < 1e-4)
        {
            seeds.push(cand);
        }
    }

    // Multi-start continuous local coordinate refinement on `(t_peak, log(tau_rise), log(tau_decay))`
    // across every inter-exposure cusp interval around the peak!
    let max_td = (span * 1.5).max(1.0);
    let mut best_c2 = global_best.0;
    for (_, mut cur_tp, mut cur_tr, mut cur_td) in seeds {
        let Some(mut cur_c2) = eval_fred(cur_tp, cur_tr, cur_td) else {
            continue;
        };
        let mut step_tp = (te_hint * 0.20).clamp(0.03, 0.35);
        let mut step_log_tr = 0.45f64;
        let mut step_log_td = 0.45f64;
        for _ in 0..16 {
            let mut improved = false;
            for &dir in &[-1.0f64, 1.0] {
                let cand_tp = (cur_tp + dir * step_tp).clamp(vt[0], vt[m - 1]);
                if let Some(c2) = eval_fred(cand_tp, cur_tr, cur_td) {
                    if c2 + 1e-9 < cur_c2 {
                        cur_c2 = c2;
                        cur_tp = cand_tp;
                        improved = true;
                    }
                }
            }
            for &dir in &[-1.0f64, 1.0] {
                let cand_td = (cur_td * (dir * step_log_td).exp()).clamp(0.02, max_td);
                let cand_tr = cur_tr.min(0.35 * cand_td).max(0.002);
                if let Some(c2) = eval_fred(cur_tp, cand_tr, cand_td) {
                    if c2 + 1e-9 < cur_c2 {
                        cur_c2 = c2;
                        cur_td = cand_td;
                        cur_tr = cand_tr;
                        improved = true;
                    }
                }
            }
            for &dir in &[-1.0f64, 1.0] {
                let cand_tr =
                    (cur_tr * (dir * step_log_tr).exp()).clamp(0.002, (0.35 * cur_td).max(0.002));
                if let Some(c2) = eval_fred(cur_tp, cand_tr, cur_td) {
                    if c2 + 1e-9 < cur_c2 {
                        cur_c2 = c2;
                        cur_tr = cand_tr;
                        improved = true;
                    }
                }
            }
            if !improved {
                step_tp *= 0.5;
                step_log_tr *= 0.5;
                step_log_td *= 0.5;
                if step_tp < 1e-4 && step_log_td < 5e-3 {
                    break;
                }
            }
        }
        if cur_c2 < best_c2 {
            best_c2 = cur_c2;
        }
    }
    best_c2.is_finite().then_some(best_c2)
}

/// Summary of the self-contained synthetic recovery & adversarial false-positive benchmark suite.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyntheticRecoverySuiteReport {
    pub trials_per_cell: usize,
    pub seed: u64,
    pub shallow_transit_recovery_pct: f64,
    pub fspl_microlensing_recovery_pct: f64,
    pub flare_false_positives: usize,
    pub step_jump_false_positives: usize,
    pub ar1_red_noise_false_positives: usize,
}

/// Runs a deterministic self-contained recovery & adversarial false-positive benchmark
/// (shallow 0.35% transits, Rubin & Szapudi-scale FSPL microlensing, 6% FRED flares,
/// 2.5% permanent step jumps, and `r = 0.85` AR(1) red noise).
pub fn run_synthetic_recovery_suite(
    trials_per_cell: usize,
    seed: u64,
) -> SyntheticRecoverySuiteReport {
    let n = 120usize;
    let hours: Vec<f64> = (0..n).map(|i| i as f64 * (20.0 / (n - 1) as f64)).collect();
    let valid = vec![true; n];
    let mut state = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut next_gauss = || -> f64 {
        let mut next_u = || -> f64 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (((state >> 11) as f64) / ((1u64 << 53) as f64)).clamp(1e-12, 1.0 - 1e-12)
        };
        let u1 = next_u();
        let u2 = next_u();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    };

    let mut tr_ok = 0usize;
    let mut ml_ok = 0usize;
    let mut flare_fp = 0usize;
    let mut step_fp = 0usize;
    let mut ar1_fp = 0usize;

    for t in 0..trials_per_cell {
        let t_center = 5.0 + 10.0 * ((t as f64 + 0.5) / trials_per_cell as f64);

        // 1. Shallow 0.35% transit with 0.15% white noise
        let sig_tr = 0.0015f64;
        let rf_tr: Vec<f32> = hours
            .iter()
            .map(|&h| {
                let dip = if (h - t_center).abs() <= 1.0 {
                    0.0035
                } else {
                    0.0
                };
                (1.0 - dip + sig_tr * next_gauss()) as f32
            })
            .collect();
        let re_tr = vec![sig_tr as f32; n];
        if let Some(fit) = fit_transit_bls(&hours, &rf_tr, &re_tr, &valid, 1.0) {
            if fit.bls_snr >= 6.0 && (fit.t_mid_hr - t_center).abs() <= 1.2 {
                tr_ok += 1;
            }
        }

        // 2. Finite-source microlensing (u0=1.2, rho=4.0, te=0.6h -> ~10.8% FSPL excess)
        let sig_ml = 0.005f64;
        let rf_ml: Vec<f32> = hours
            .iter()
            .map(|&h| {
                let a = paczynski_amp_fs(h, t_center, 0.6, 1.2, 4.0);
                (a + sig_ml * next_gauss()) as f32
            })
            .collect();
        let re_ml = vec![sig_ml as f32; n];
        if let Some(fit) = fit_paczynski_microlensing(&hours, &rf_ml, &re_ml, &valid, 0.5) {
            if fit.delta_chi2 >= 25.0 && (fit.t0_hr - t_center).abs() <= 1.5 {
                ml_ok += 1;
            }
        }

        // 3. Adversarial 6% asymmetric FRED flare
        let rf_fl: Vec<f32> = hours
            .iter()
            .map(|&h| {
                let dt = h - t_center;
                let g = if dt < 0.0 {
                    (dt / 0.04).exp()
                } else {
                    (-dt / 1.8).exp()
                };
                (1.0 + 0.06 * g + sig_ml * next_gauss()) as f32
            })
            .collect();
        if fit_paczynski_microlensing(&hours, &rf_fl, &re_ml, &valid, 0.5).is_some() {
            flare_fp += 1;
        }

        // 4. Adversarial 2.5% permanent step jump
        let rf_st: Vec<f32> = hours
            .iter()
            .map(|&h| {
                let base = if h >= t_center { 0.975 } else { 1.0 };
                (base + sig_ml * next_gauss()) as f32
            })
            .collect();
        if fit_transit_bls(&hours, &rf_st, &re_ml, &valid, 1.0).is_some() {
            step_fp += 1;
        }

        // 5. Adversarial AR(1) red noise (r = 0.85)
        let mut x = 0.0f64;
        let r_ar = 0.85f64;
        let innov = (1.0 - r_ar * r_ar).sqrt();
        let rf_ar: Vec<f32> = (0..n)
            .map(|_| {
                x = r_ar * x + innov * next_gauss();
                (1.0 + 0.008 * x) as f32
            })
            .collect();
        let re_ar = vec![0.005f32; n];
        if fit_transit_bls(&hours, &rf_ar, &re_ar, &valid, 1.0).is_some_and(|f| f.bls_snr >= 6.0)
            || fit_paczynski_microlensing(&hours, &rf_ar, &re_ar, &valid, 0.5)
                .is_some_and(|f| f.delta_chi2 >= 25.0)
        {
            ar1_fp += 1;
        }
    }

    let denom = trials_per_cell.max(1) as f64;
    SyntheticRecoverySuiteReport {
        trials_per_cell,
        seed,
        shallow_transit_recovery_pct: ((tr_ok as f64 / denom) * 10000.0).round() / 100.0,
        fspl_microlensing_recovery_pct: ((ml_ok as f64 / denom) * 10000.0).round() / 100.0,
        flare_false_positives: flare_fp,
        step_jump_false_positives: step_fp,
        ar1_red_noise_false_positives: ar1_fp,
    }
}

/// Summary of a deterministic injection-recovery calibration run (Phase 2 scientific validation).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InjectionRecoveryReport {
    pub trials: usize,
    pub injected_depth: f64,
    pub injected_duration_hr: f64,
    pub recovered_count: usize,
    pub recovery_rate_pct: f64,
    pub median_depth_bias_pct: f64,
    pub inverted_false_positives: usize,
}

/// Runs a deterministic synthetic transit injection-recovery & inverted-curve false-alarm
/// benchmark across a set of real quiet light curves `(hours, rel_flux, rel_err, valid)`.
pub fn run_injection_recovery_benchmark(
    hours: &[f64],
    quiet_curves: &[(Vec<f32>, Vec<f32>, Vec<bool>)],
    injected_depth: f64,
    injected_duration_hr: f64,
    snr_threshold: f64,
) -> InjectionRecoveryReport {
    let trials = quiet_curves.len();
    if trials == 0 || hours.len() < 8 {
        return InjectionRecoveryReport {
            trials: 0,
            injected_depth,
            injected_duration_hr,
            recovered_count: 0,
            recovery_rate_pct: 0.0,
            median_depth_bias_pct: 0.0,
            inverted_false_positives: 0,
        };
    }
    let span = hours[hours.len() - 1] - hours[0];
    let mut recovered = 0usize;
    let mut biases = Vec::new();
    let mut inv_fps = 0usize;

    for (ti, (rf, re, val)) in quiet_curves.iter().enumerate() {
        // Place synthetic transit deterministically across the interior [20%, 80%] of the baseline.
        let frac = 0.2 + 0.6 * ((ti as f64 + 0.5) / trials as f64);
        let t_mid = hours[0] + span * frac;
        let injected: Vec<f32> = rf
            .iter()
            .enumerate()
            .map(|(i, &f)| {
                if (hours[i] - t_mid).abs() <= 0.5 * injected_duration_hr {
                    f * (1.0 - injected_depth as f32)
                } else {
                    f
                }
            })
            .collect();
        if let Some(tr) = fit_transit_bls(hours, &injected, re, val, 1.0) {
            let time_ok = (tr.t_mid_hr - t_mid).abs() <= injected_duration_hr;
            if tr.bls_snr >= snr_threshold && time_ok {
                recovered += 1;
                if injected_depth > 0.0 {
                    biases.push(((tr.depth - injected_depth) / injected_depth) * 100.0);
                }
            }
        }
        // Inverted-curve null control (reflect around 1.0 to measure realistic red-noise false alarms).
        let inverted: Vec<f32> = rf.iter().map(|&f| (2.0 - f).max(0.05)).collect();
        if let Some(tr_inv) = fit_transit_bls(hours, &inverted, re, val, 1.0) {
            if tr_inv.bls_snr >= snr_threshold && tr_inv.valid_in_transit >= 3 {
                inv_fps += 1;
            }
        }
    }

    biases.sort_by(|a, b| a.total_cmp(b));
    let med_bias = if biases.is_empty() {
        0.0
    } else {
        (biases[biases.len() / 2] * 100.0).round() / 100.0
    };
    let rate = ((recovered as f64 / trials as f64) * 10000.0).round() / 100.0;
    InjectionRecoveryReport {
        trials,
        injected_depth,
        injected_duration_hr,
        recovered_count: recovered,
        recovery_rate_pct: rate,
        median_depth_bias_pct: med_bias,
        inverted_false_positives: inv_fps,
    }
}
